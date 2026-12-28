"""Self-update for the Decky plugin (stdlib only)."""
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import urllib.request
import zipfile

REPO = "D0minatorX/route-switcher"
API = "https://api.github.com/repos/%s/releases/latest" % REPO
ALLOWED_PREFIX = "https://github.com/%s/releases/download/" % REPO
TOP = "Route Switcher"
HASH_FILE = "installed_zip.sha256"
ASSET_RE = re.compile(r"^route-switcher-decky-(\d+\.\d+\.\d+)\.zip$")


def parse_ver(v):
    m = re.match(r"^v?(\d+)\.(\d+)\.(\d+)", str(v or ""))
    return tuple(int(x) for x in m.groups()) if m else (0, 0, 0)


def compare(a, b):
    a, b = parse_ver(a), parse_ver(b)
    return (a > b) - (a < b)


def installed_version(plugin_dir):
    try:
        with open(os.path.join(plugin_dir, "package.json")) as fh:
            return json.load(fh).get("version", "0.0.0")
    except (OSError, ValueError):
        return "0.0.0"


def _get(url, timeout=15, limit=None):
    req = urllib.request.Request(url, headers={"User-Agent": "route-switcher-decky"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        data = r.read() if limit is None else r.read(limit)
    return data


def _parse_sums(text):
    out = {}
    for line in text.splitlines():
        p = line.strip().split(None, 1)
        if len(p) == 2:
            out[p[1].lstrip("*").strip()] = p[0].lower()
    return out


def _stored_hash(settings_dir):
    try:
        with open(os.path.join(settings_dir, HASH_FILE)) as fh:
            return fh.read().strip().lower() or None
    except OSError:
        return None


def check(plugin_dir, settings_dir, fetch=_get):
    cur = installed_version(plugin_dir)
    base = {"ok": True, "current": cur, "available": False, "latest": None,
            "url": None, "sha256": None, "message": ""}
    try:
        rel = json.loads(fetch(API, 15, 1 << 20))
    except Exception as e:
        code = getattr(e, "code", None)
        msg = "GitHub rate limit reached, try later" if code in (403, 429) else "Could not reach GitHub"
        return {**base, "ok": False, "message": msg}
    asset, sums = None, None
    for a in rel.get("assets", []):
        n = a.get("name", "")
        if ASSET_RE.match(n):
            asset = a
        elif n == "SHA256SUMS":
            sums = a
    if not asset or not sums:
        return {**base, "message": "No plugin package in latest release"}
    ver = ASSET_RE.match(asset["name"]).group(1)
    try:
        sha = _parse_sums(fetch(sums["browser_download_url"], 15, 1 << 20).decode("utf-8", "replace")).get(asset["name"])
    except Exception:
        return {**base, "ok": False, "message": "Could not read checksums"}
    if not sha:
        return {**base, "message": "Checksum missing for package"}
    url = asset["browser_download_url"]
    if not url.startswith(ALLOWED_PREFIX):
        return {**base, "ok": False, "message": "Untrusted download URL"}
    c = compare(ver, cur)
    stored = _stored_hash(settings_dir)
    avail = c > 0 or (c == 0 and stored is not None and stored != sha)
    return {**base, "latest": ver, "url": url, "sha256": sha, "available": avail,
            "message": ("Update %s available" % ver) if avail else "Up to date"}


def _safe_extract(zpath, dest):
    with zipfile.ZipFile(zpath) as z:
        infos = z.infolist()
        for i in infos:
            n = i.filename
            if n.startswith("/") or "\\" in n or ".." in n.split("/") or re.match(r"^[A-Za-z]:", n):
                raise ValueError("Unsafe path in package: " + n)
            if stat.S_ISLNK(i.external_attr >> 16):
                raise ValueError("Symlink in package: " + n)
            if n.split("/")[0] != TOP:
                raise ValueError("Unexpected layout in package")
        z.extractall(dest)
    root = os.path.join(dest, TOP)
    if not os.path.isfile(os.path.join(root, "plugin.json")):
        raise ValueError("Package has no plugin.json")
    return root


def apply(plugin_dir, settings_dir, fetch=_get, restart=None):
    info = check(plugin_dir, settings_dir, fetch)
    if not info["ok"]:
        raise RuntimeError(info["message"])
    if not info["available"]:
        return {"ok": True, "message": "Already up to date", "restarting": False}
    url, want = info["url"], info["sha256"]
    plugin_dir = os.path.realpath(plugin_dir)
    # Keep staging and backup outside Decky's plugins folder so a stray copy
    # is never loaded as a duplicate plugin.
    os.makedirs(settings_dir, exist_ok=True)
    work = os.path.join(settings_dir, ".update-stage")
    backup = os.path.join(settings_dir, ".update-backup")
    for leftover in (work, backup):
        shutil.rmtree(leftover, ignore_errors=True)
    os.makedirs(work)
    try:
        data = fetch(url, 60, 64 << 20)
        if hashlib.sha256(data).hexdigest() != want:
            raise RuntimeError("Checksum mismatch, update refused")
        zpath = os.path.join(work, "pkg.zip")
        with open(zpath, "wb") as fh:
            fh.write(data)
        new_root = _safe_extract(zpath, os.path.join(work, "x"))
        shutil.move(plugin_dir, backup)
        try:
            shutil.move(new_root, plugin_dir)
        except Exception:
            shutil.rmtree(plugin_dir, ignore_errors=True)
            shutil.move(backup, plugin_dir)
            raise
        try:
            with open(os.path.join(settings_dir, HASH_FILE), "w") as fh:
                fh.write(want)
        except OSError:
            pass
        shutil.rmtree(backup, ignore_errors=True)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    (restart or schedule_restart)()
    return {"ok": True, "message": "Updated to %s, restarting" % info["latest"], "restarting": True}


def schedule_restart():
    subprocess.Popen(["sh", "-c", "sleep 2; systemctl restart plugin_loader"],
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                     stderr=subprocess.DEVNULL, start_new_session=True)
