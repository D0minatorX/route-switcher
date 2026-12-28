"""Config storage shared with the Route Switcher desktop app.

Same file names and JSON schema as the desktop app:
  config dir: apps.json, split.json     (~/.config/route-switcher)
  state dir : preference.json, original.json (~/.local/state/route-switcher)
When the desktop app is absent, the plugin keeps these in its own settings dir.
"""
import json
import os
import tempfile

DEFAULT_SPLIT = {"version": 1, "mode": "off", "apps": {}, "cidrs": [], "domains_ignored": True}
DEFAULT_MIX = {"mode": "off", "devs": {}}
APP_ROUTES = ("system", "vpn", "direct", "wifi", "ethernet")


def atomic_write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path), prefix=".rs-")
    try:
        with os.fdopen(fd, "w") as fh:
            json.dump(data, fh, indent=2)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp, path)
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise


def read_json(path, default):
    try:
        with open(path) as fh:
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
        elif os.path.exists(self._state("original.json")):
            os.unlink(self._state("original.json"))

    # applied-rule record for recovery after crash/reboot (plugin-private)
    def get_applied(self):
        return read_json(os.path.join(self.own_dir, "split-applied.json"), {})

    def save_applied(self, data):
        p = os.path.join(self.own_dir, "split-applied.json")
        if data:
            atomic_write(p, data)
        elif os.path.exists(p):
            os.unlink(p)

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
        elif os.path.exists(p):
            os.unlink(p)
