import asyncio
import os
import sys

import decky  # type: ignore

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "py_modules"))

import rs_bridge  # noqa: E402
import rs_mix  # noqa: E402
import rs_net  # noqa: E402
import rs_split  # noqa: E402
import rs_update  # noqa: E402
from rs_store import Store  # noqa: E402


def _home():
    return getattr(decky, "DECKY_USER_HOME", None) or os.path.expanduser("~")


class Plugin:
    store = None
    bridge = None
    last_change = None  # for undo
    _lock = None
    _watch = None

    def _mix_lock(self):
        if self._lock is None:
            self._lock = asyncio.Lock()
        return self._lock

    def _stop_watch(self):
        if self._watch is not None:
            self._watch.cancel()
            self._watch = None

    def _start_watch(self):
        self._stop_watch()
        self._watch = asyncio.ensure_future(self._watch_loop())

    async def _watch_loop(self):
        while True:
            await asyncio.sleep(5)
            try:
                async with self._mix_lock():
                    def work():
                        return rs_mix.watch_step(self._refresh())
                    act = await asyncio.to_thread(work)
                if act == "clear":
                    self._watch = None
                    return
            except asyncio.CancelledError:
                raise
            except Exception as e:
                decky.logger.error("mix watch: %s", e)

    def _refresh(self):
        self.bridge = rs_bridge.detect(_home())
        self.store = Store(
            decky.DECKY_PLUGIN_SETTINGS_DIR,
            self.bridge["config_dir"] if self.bridge["present"] else None,
            self.bridge["state_dir"] if self.bridge["present"] else None,
        )
        return self.store

    async def _main(self):
        try:
            store = self._refresh()
            if store.linked:
                store.import_own_once()
            # Stale rules from a previous session must not linger.
            await asyncio.to_thread(rs_split.clear, store)
        except Exception as e:
            decky.logger.error("startup: %s", e)
        try:
            await asyncio.to_thread(rs_mix.clear, self.store or self._refresh())
        except Exception as e:
            decky.logger.error("startup mix: %s", e)

    async def _unload(self):
        try:
            await asyncio.to_thread(rs_split.clear, self._refresh())
        except Exception as e:
            decky.logger.error("unload: %s", e)
        async with self._mix_lock():
            self._stop_watch()
            try:
                await asyncio.to_thread(rs_mix.clear, self._refresh())
            except Exception as e:
                decky.logger.error("unload mix: %s", e)

    async def get_status(self):
        def work():
            store = self._refresh()
            net = rs_net.status()
            split = store.get_split()
            applied = store.get_applied()
            return {
                **net,
                "preferred": store.get_preference(),
                "split": {**split, "applied": bool(applied)},
                "mix": {**store.get_mix(), "applied": bool(store.get_mix_applied())},
                "app_routes": store.get_app_routes(),
                "bridge": {
                    "present": self.bridge["present"],
                    "version": self.bridge["version"],
                    "running": self.bridge["running"],
                    "config_path": store.config_dir,
                },
                "can_undo": self.last_change is not None,
            }
        return await asyncio.to_thread(work)

    async def set_preference(self, mode: str):
        def work():
            store = self._refresh()
            prev = store.get_preference()
            n = rs_net.apply_preference(mode, store)
            self.last_change = {"kind": "preference", "prev": prev}
            return {"ok": True, "message": "Updated %d connection(s)" % n}
        return await self._safe(work)

    async def restore_priorities(self):
        return await self.set_preference("system")

    async def get_split(self):
        return self._refresh().get_split()

    async def set_split_mode(self, mode: str):
        def work():
            if mode not in ("off", "include", "exclude"):
                raise ValueError("Invalid mode")
            store = self._refresh()
            s = store.get_split()
            s["mode"] = mode
            store.save_split(s)
            return {"ok": True, "message": "Mode saved. Press Apply."}
        return await self._safe(work)

    async def add_destination(self, cidr: str):
        def work():
            c = rs_split.validate_cidr(cidr)
            store = self._refresh()
            s = store.get_split()
            if c not in s["cidrs"]:
                s["cidrs"].append(c)
            store.save_split(s)
            return {"ok": True, "message": "Added " + c}
        return await self._safe(work)

    async def remove_destination(self, cidr: str):
        def work():
            store = self._refresh()
            s = store.get_split()
            s["cidrs"] = [c for c in s["cidrs"] if c != cidr]
            store.save_split(s)
            return {"ok": True, "message": "Removed " + cidr}
        return await self._safe(work)

    async def apply_split(self):
        def work():
            store = self._refresh()
            r = rs_split.apply(store.get_split(), store)
            self.last_change = {"kind": "split"}
            return {"ok": True, **r}
        return await self._safe(work)

    async def clear_split(self):
        def work():
            errs = rs_split.clear(self._refresh())
            if errs:
                raise RuntimeError("; ".join(errs))
            return {"ok": True, "message": "Split tunnel cleared"}
        return await self._safe(work)

    async def get_mix(self):
        def work():
            store = self._refresh()
            return {**store.get_mix(), "uplinks": rs_mix.uplinks(),
                    "applied": bool(store.get_mix_applied())}
        return await self._safe(work)

    async def set_mix(self, mode: str, devs: dict):
        def work():
            store = self._refresh()
            store.save_mix({"mode": mode, "devs": devs})
            return {"ok": True, "message": "Saved. Press Apply mix."}
        return await self._safe(work)

    async def apply_mix(self):
        async with self._mix_lock():
            self._stop_watch()
            def work():
                store = self._refresh()
                mix = store.get_mix()
                errs = rs_mix.clear(store) if mix["mode"] != "balance" else []
                if errs:
                    raise RuntimeError("; ".join(errs))
                if mix["mode"] == "balance":
                    r = rs_mix.apply(mix, store)
                elif mix["mode"] == "gaming":
                    r = rs_mix.gaming_preset(store)
                else:
                    r = {"message": "Mix is off"}
                self.last_change = {"kind": "mix"}
                return {"ok": True, **r}
            res = await self._safe(work)
            if res.get("ok") and self.store and self.store.get_mix()["mode"] == "balance":
                self._start_watch()
            return res

    async def clear_mix(self):
        async with self._mix_lock():
            self._stop_watch()
            def work():
                errs = rs_mix.clear(self._refresh())
                if errs:
                    raise RuntimeError("; ".join(errs))
                return {"ok": True, "message": "Mix cleared"}
            return await self._safe(work)

    async def undo(self):
        ch = self.last_change
        if not ch:
            return {"ok": False, "message": "Nothing to undo"}
        self.last_change = None
        if ch["kind"] == "split":
            return await self.clear_split()
        if ch["kind"] == "mix":
            return await self.clear_mix()
        return await self.set_preference(ch["prev"])

    async def list_apps(self):
        def work():
            store = self._refresh()
            routes = store.get_app_routes()
            apps = _steam_games(_home())
            for a in apps:
                a["route"] = routes.get(a["id"], "system")
            return apps
        return await asyncio.to_thread(work)

    async def set_app_route(self, app_id: str, route: str):
        def work():
            store = self._refresh()
            store.set_app_route(app_id, route)
            s = store.get_split()
            s["apps"][str(app_id)] = route in ("vpn", "direct")
            if route == "system":
                s["apps"].pop(str(app_id), None)
            store.save_split(s)
            return {"ok": True, "message": "Saved"}
        return await self._safe(work)

    async def detect_desktop_app(self):
        self._refresh()
        return self.bridge

    async def sync_from_desktop(self):
        def work():
            store = self._refresh()
            if not store.linked:
                raise RuntimeError("Desktop app not found")
            return {"ok": True, "message": "Using desktop config"}
        return await self._safe(work)

    async def sync_to_desktop(self):
        def work():
            store = self._refresh()
            if not store.linked:
                raise RuntimeError("Desktop app not found")
            copied = store.import_own_once()
            return {"ok": True, "message": "Copied: " + (", ".join(copied) or "nothing newer")}
        return await self._safe(work)

    async def check_update(self):
        r = await asyncio.to_thread(
            rs_update.check, os.path.dirname(os.path.abspath(__file__)), decky.DECKY_PLUGIN_SETTINGS_DIR)
        if not r["ok"]:
            decky.logger.error("update check: %s", r.get("error") or r["message"])
        return r

    async def apply_update(self):
        def work():
            r = rs_update.apply(os.path.dirname(os.path.abspath(__file__)), decky.DECKY_PLUGIN_SETTINGS_DIR)
            return r
        return await self._safe(work)

    async def _safe(self, fn):
        try:
            return await asyncio.to_thread(fn)
        except Exception as e:
            decky.logger.error("%s", e)
            return {"ok": False, "message": str(e)}


def _steam_games(home):
    import re
    root = os.path.join(home, ".local", "share", "Steam", "steamapps")
    out = []
    try:
        names = os.listdir(root)
    except OSError:
        return out
    for n in sorted(names):
        if not (n.startswith("appmanifest_") and n.endswith(".acf")):
            continue
        try:
            with open(os.path.join(root, n), errors="replace") as fh:
                txt = fh.read()
        except OSError:
            continue
        m = re.search(r'"name"\s+"([^"]+)"', txt)
        out.append({"id": n[len("appmanifest_"):-4], "name": m.group(1) if m else n})
    return out
