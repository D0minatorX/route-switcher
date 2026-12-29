"""Detect the Route Switcher desktop app so both share one config."""
import os
import re
import stat
import subprocess

from rs_net import run

BINARIES = ("/opt/route-switcher/route-switcher", "/usr/bin/route-switcher",
            "/usr/local/bin/route-switcher", ".local/bin/route-switcher", "dist/route-switcher")


def _first_binary(home):
    for b in BINARIES:
        p = b if b.startswith("/") else os.path.join(home, b)
        if os.path.isfile(p) and os.access(p, os.X_OK):
            return p
    return None


def _process_running():
    try:
        for pid in os.listdir("/proc"):
            if pid.isdigit():
                try:
                    with open("/proc/%s/comm" % pid) as fh:
                        if fh.read().strip() == "route-switcher":
                            return True
                except OSError:
                    continue
    except OSError:
        pass
    return False


def _root_only(path):
    """True if root owns `path` and all its parents and nobody else can write them."""
    while True:
        st = os.stat(path)
        if st.st_uid != 0 or st.st_mode & (stat.S_IWGRP | stat.S_IWOTH):
            return False
        if path == "/":
            return True
        path = os.path.dirname(path)


def _run_as_owner(binary):
    """As root, run the probed binary as its file owner, never as root on trust."""
    try:
        path = os.path.realpath(binary)
        st = os.stat(path)
        if st.st_uid == 0 and not _root_only(path):
            return 1, ""
        env = {k: v for k, v in os.environ.items() if k != "LD_LIBRARY_PATH"}
        p = subprocess.run([path, "--version"], capture_output=True, text=True, timeout=5,
                           user=st.st_uid, group=st.st_gid, extra_groups=[], env=env)
    except (OSError, subprocess.SubprocessError, ValueError):
        return 1, ""
    return p.returncode, p.stdout


def _version(binary):
    if not binary:
        return None
    rc, txt = _run_as_owner(binary) if os.geteuid() == 0 else run([binary, "--version"])
    m = re.search(r"\d+\.\d+\.\d+", txt) if rc == 0 else None
    return m.group(0) if m else None


def detect(home):
    """-> dict(present, version, config_dir, state_dir, binary, running)."""
    binary = _first_binary(home)
    config = os.path.join(home, ".config", "route-switcher")
    state = os.path.join(home, ".local", "state", "route-switcher")
    has_cfg = os.path.isdir(config)
    running = _process_running()
    present = bool(binary or has_cfg or running)
    return {
        "present": present,
        "version": _version(binary),
        "binary": binary,
        "running": running,
        "config_dir": config if present else None,
        "state_dir": state if present else None,
    }
