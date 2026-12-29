"""Config storage shared with the Route Switcher desktop app.

Same file names and JSON schema as the desktop app:
  config dir: apps.json, split.json     (~/.config/route-switcher)
  state dir : preference.json, original.json (~/.local/state/route-switcher)
When the desktop app is absent, the plugin keeps these in its own settings dir.
"""
import json
import os
import stat
import tempfile

DEFAULT_SPLIT = {"version": 1, "mode": "off", "apps": {}, "cidrs": [], "domains_ignored": True}
DEFAULT_MIX = {"mode": "off", "devs": {}}
APP_ROUTES = ("system", "vpn", "direct", "wifi", "ethernet")


def _open_dir(path, create=False):
    """Open directory `path` one component at a time and return its fd.

    Used when running as root inside user-writable trees: a symlink is followed
    only if root owns it or its owner also owns the target. Created directories
    get the owner of their parent."""
    parts = [p for p in os.path.abspath(path).split("/") if p]
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    fd = os.open("/", flags)
    links = 0
    try:
        while parts:
            name = parts.pop(0)
            try:
                st = os.stat(name, dir_fd=fd, follow_symlinks=False)
            except FileNotFoundError:
                if not create:
                    raise
                parent = os.fstat(fd)
                os.mkdir(name, 0o755, dir_fd=fd)
                child = os.open(name, flags, dir_fd=fd)
                os.close(fd)
                fd = child
                os.fchown(fd, parent.st_uid, parent.st_gid)
                continue
            if stat.S_ISLNK(st.st_mode):
                links += 1
                if links > 16:
                    raise PermissionError("Too many symlinks in " + path)
                if st.st_uid == 0 and os.fstat(fd).st_uid == 0:
                    # root's link in root's directory cannot be swapped by a user
                    target = os.readlink(name, dir_fd=fd)
                    parts = [p for p in target.split("/") if p not in ("", ".")] + parts
                    if target.startswith("/"):
                        root = os.open("/", flags)
                        os.close(fd)
                        fd = root
                    continue
                # Check the directory actually opened, so swapping the link cannot help.
                child = os.open(name, os.O_RDONLY | os.O_DIRECTORY, dir_fd=fd)
                if st.st_uid == 0 or os.fstat(child).st_uid != st.st_uid:
                    os.close(child)
                    raise PermissionError("Refusing unsafe symlink in " + path)
                os.close(fd)
                fd = child
                continue
            child = os.open(name, flags, dir_fd=fd)
            os.close(fd)
            fd = child
        return fd
    except BaseException:
        os.close(fd)
        raise


def write_text(path, text):
    """Atomically replace `path`; as root the file belongs to its directory's owner."""
    parent, name = os.path.split(os.path.abspath(path))
    if os.geteuid() != 0:
        os.makedirs(parent, exist_ok=True)
        fd, tmp = tempfile.mkstemp(dir=parent, prefix=".rs-")
        dfd = None
    else:
        dfd = _open_dir(parent, create=True)
        tmp = ".rs-" + os.urandom(8).hex()
        try:
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=dfd)
        except BaseException:
            os.close(dfd)
            raise
    try:
        with os.fdopen(fd, "w") as fh:
            fh.write(text)
            fh.flush()
            if dfd is not None:
                owner = os.fstat(dfd)
                os.fchown(fh.fileno(), owner.st_uid, owner.st_gid)
            os.fsync(fh.fileno())
        os.replace(tmp, path if dfd is None else name, src_dir_fd=dfd, dst_dir_fd=dfd)
    except BaseException:
        try:
            os.unlink(tmp, dir_fd=dfd)
        except FileNotFoundError:
            pass
        raise
    finally:
        if dfd is not None:
            os.close(dfd)


def atomic_write(path, data):
    write_text(path, json.dumps(data, indent=2))


def remove_file(path):
    if os.geteuid() != 0:
        if os.path.exists(path):
            os.unlink(path)
        return
    parent, name = os.path.split(os.path.abspath(path))
    try:
        dfd = _open_dir(parent)
    except FileNotFoundError:
        return
    try:
        os.unlink(name, dir_fd=dfd)
    except FileNotFoundError:
        pass
    finally:
        os.close(dfd)


def _open_read(path):
    if os.geteuid() != 0:
        return open(path)
    # As root, never read through a symlink: contents may be copied to user files.
    parent, name = os.path.split(os.path.abspath(path))
    dfd = _open_dir(parent)
    try:
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=dfd)
    finally:
        os.close(dfd)
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        os.close(fd)
        raise OSError("Not a regular file: " + path)
    return os.fdopen(fd)


def read_json(path, default):
    try:
        with _open_read(path) as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return default


class Store:
    def __init__(self, own_dir, shared_config=None, shared_state=None):
        self.own_dir = own_dir
        self.shared_config = shared_config
        self.shared_state = shared_state

    @property
    def linked(self):
        return bool(self.shared_config)

    @property
    def config_dir(self):
        return self.shared_config if self.linked else os.path.join(self.own_dir, "config")

    @property
    def state_dir(self):
        if self.linked and self.shared_state:
            return self.shared_state
        return os.path.join(self.own_dir, "state")

    def _cfg(self, name):
        return os.path.join(self.config_dir, name)

    def _state(self, name):
        return os.path.join(self.state_dir, name)

    def import_own_once(self):
        """When linked, copy own config into the shared dir if the shared file is missing
        or older (prefer newest mtime)."""
        if not self.linked:
            return []
        copied = []
        own = os.path.join(self.own_dir, "config")
        for name in ("apps.json", "split.json"):
            src, dst = os.path.join(own, name), self._cfg(name)
            if not os.path.exists(src):
                continue
            if not os.path.exists(dst) or os.path.getmtime(src) > os.path.getmtime(dst):
                atomic_write(dst, read_json(src, {}))
                copied.append(name)
        return copied

    def get_split(self):
        data = read_json(self._cfg("split.json"), None)
        out = dict(DEFAULT_SPLIT, apps={}, cidrs=[])
        if isinstance(data, dict):
            if data.get("mode") in ("off", "include", "exclude"):
                out["mode"] = data["mode"]
            if isinstance(data.get("apps"), dict):
                out["apps"] = {str(k): bool(v) for k, v in data["apps"].items()}
            if isinstance(data.get("cidrs"), list):
                out["cidrs"] = [str(c) for c in data["cidrs"]]
        return out

    def save_split(self, split):
        atomic_write(self._cfg("split.json"), split)

    def get_app_routes(self):
        data = read_json(self._cfg("apps.json"), {})
        if not isinstance(data, dict):
            return {}
        # Tolerate bad values individually instead of rejecting the whole file.
        return {str(k): v for k, v in data.items() if v in APP_ROUTES}

    def set_app_route(self, app_id, route):
        if route not in APP_ROUTES:
            raise ValueError("Invalid route: %s" % route)
        raw = read_json(self._cfg("apps.json"), {})
        if not isinstance(raw, dict):
            raw = {}
        if route == "system":
            raw.pop(str(app_id), None)
        else:
            raw[str(app_id)] = route
        atomic_write(self._cfg("apps.json"), raw)

    def get_preference(self):
        data = read_json(self._state("preference.json"), {})
        return data.get("mode", "system") if isinstance(data, dict) else "system"

    def save_preference(self, mode):
        atomic_write(self._state("preference.json"), {"mode": mode})

    def get_original(self):
        data = read_json(self._state("original.json"), {})
        return data if isinstance(data, dict) else {}

    def save_original(self, data):
        if data:
            atomic_write(self._state("original.json"), data)
        else:
            remove_file(self._state("original.json"))

    # applied-rule record for recovery after crash/reboot (plugin-private)
    def get_applied(self):
        return read_json(os.path.join(self.own_dir, "split-applied.json"), {})

    def save_applied(self, data):
        p = os.path.join(self.own_dir, "split-applied.json")
        if data:
            atomic_write(p, data)
        else:
            remove_file(p)

    def get_mix(self):
        data = read_json(self._cfg("mix.json"), None)
        out = {"mode": "off", "devs": {}}
        if isinstance(data, dict):
            if data.get("mode") in ("off", "balance", "gaming"):
                out["mode"] = data["mode"]
            if isinstance(data.get("devs"), dict):
                for k, v in data["devs"].items():
                    v = v if isinstance(v, dict) else {}
                    try:
                        w = int(v.get("weight", 1))
                    except (TypeError, ValueError):
                        w = 1
                    out["devs"][str(k)] = {"enabled": bool(v.get("enabled")), "weight": max(1, min(10, w))}
        return out

    def save_mix(self, mix):
        mode = mix.get("mode")
        if mode not in ("off", "balance", "gaming"):
            raise ValueError("Invalid mode")
        devs = {}
        for k, v in (mix.get("devs") or {}).items():
            try:
                w = int(v.get("weight", 1))
            except (TypeError, ValueError):
                w = 1
            devs[str(k)] = {"enabled": bool(v.get("enabled")), "weight": max(1, min(10, w))}
        atomic_write(self._cfg("mix.json"), {"mode": mode, "devs": devs})

    def get_mix_applied(self):
        d = read_json(os.path.join(self.own_dir, "mix-applied.json"), {})
        return d if isinstance(d, dict) else {}

    def save_mix_applied(self, data):
        p = os.path.join(self.own_dir, "mix-applied.json")
        if data:
            atomic_write(p, data)
        else:
            remove_file(p)
