"""Mix several connections (multipath default route) using table 5254, priorities 5280/5281, proto 254."""
import re

import rs_net
from rs_net import run, status

TABLE = "5254"
# After Tailscale's rules (up to 5270).
PRIO = "5280"
MIX_PRIO = "5281"
OLD_PRIOS = ("5255", "5254")  # used up to 0.0.2
PROTO = "254"
PROBE = "1.1.1.1"
_OK = ("No such", "Cannot find", "No route", "does not exist")
_SYSCTL_KEY = re.compile(r"net/ipv4/(conf/(?!\.\.?/)[A-Za-z0-9_.:@-]+/rp_filter|fib_multipath_hash_policy)")


def uplinks():
    st = status()
    kinds = {d["name"]: d["type"] for d in st["devices"]}
    out, seen = [], set()
    for r in st["default_routes"]:
        dev = r["dev"]
        if rs_net.is_tunnel(dev) or dev in seen:
            continue
        seen.add(dev)
        out.append({"dev": dev, "via": r["via"], "kind": kinds.get(dev, "other"), "up": True})
    return out


def build_commands(selected, weights):
    """selected: [{dev, via}], weights: {dev: int}. Split exclude (5253) stays first;
    the suppress rule keeps LAN/local routes working before the multipath rule."""
    route = ["ip", "-4", "route", "replace", "default", "table", TABLE, "proto", PROTO]
    for u in selected:
        route += ["nexthop"]
        if u.get("via"):
            route += ["via", u["via"]]
        route += ["dev", u["dev"], "weight", str(weights.get(u["dev"], 1))]
    return [route,
            ["ip", "-4", "rule", "add", "priority", PRIO, "lookup", "main", "suppress_prefixlength", "0"],
            ["ip", "-4", "rule", "add", "priority", MIX_PRIO, "lookup", TABLE]]


def _sysctl_keys(devs):
    keys = ["net/ipv4/conf/all/rp_filter"] + ["net/ipv4/conf/%s/rp_filter" % d for d in devs]
    return keys + ["net/ipv4/fib_multipath_hash_policy"]


def _read_sysctl(key):
    rc, txt = run(["sysctl", "-n", key])
    return txt.strip() if rc == 0 else None


def _selected(mix, ups):
    present = {u["dev"]: u for u in ups}
    return [present[d] for d, c in mix.get("devs", {}).items() if d in present and c.get("enabled")]


def _pairs(sel):
    return sorted([u["dev"], u.get("via") or ""] for u in sel)


def check(store):
    """Compare the applied record with the current network: 'ok' | 'reapply' | 'clear'."""
    rec = store.get_mix_applied()
    if rec.get("kind") != "balance":
        return "ok"
    if rs_net.internet_tunnel():
        return "clear"
    sel = _selected(rec.get("mix") or {}, uplinks())
    if len(sel) < 2:
        return "clear"
    return "ok" if _pairs(sel) == [list(p) for p in rec.get("pairs", [])] else "reapply"


def watch_step(store):
    """One watcher tick. Reads the applied mix before apply() clears the record."""
    act = check(store)
    if act == "reapply":
        apply(store.get_mix_applied().get("mix") or store.get_mix(), store)
    elif act == "clear":
        errs = clear(store)
        if errs:
            raise RuntimeError("; ".join(errs))
    return act


def apply(mix, store):
    # Read before clearing: if this fails, the applied record stays for a retry.
    tunnelled = rs_net.internet_tunnel()
    errs = clear(store)
    if errs:
        raise RuntimeError("Could not clear previous rules: " + "; ".join(errs))
    if tunnelled:
        raise RuntimeError("Disconnect the VPN first; mixing would bypass it.")
    sel = _selected(mix, uplinks())
    if len(sel) < 2:
        raise RuntimeError("Pick at least two connections")
    weights = {d: int(c.get("weight", 1)) for d, c in mix.get("devs", {}).items()}
    keys = _sysctl_keys([u["dev"] for u in sel])
    prev = {k: _read_sysctl(k) for k in keys}
    if any(v is None for v in prev.values()):
        raise RuntimeError("Could not read current network settings")
    store.save_mix_applied({"kind": "balance", "table": TABLE, "rule_prio": PRIO,
                            "sysctl_prev": prev, "pairs": _pairs(sel), "mix": mix})
    cmds = [["sysctl", "-w", "%s=%s" % (k, v)] for k, v in (
        [("net/ipv4/conf/all/rp_filter", "2")]
        + [("net/ipv4/conf/%s/rp_filter" % u["dev"], "2") for u in sel]
        + [("net/ipv4/fib_multipath_hash_policy", "1")])]
    cmds += build_commands(sel, weights)
    for cmd in cmds:
        rc, txt = run(cmd)
        if rc != 0:
            clear(store)
            raise RuntimeError(txt.strip() or "Command failed: " + " ".join(cmd))
    return {"applied": True, "message": "Mixing %d connections" % len(sel)}


def clear(store):
    rec = store.get_mix_applied()
    errors = []

    def go(cmd):
        rc, txt = run(cmd)
        if rc != 0 and not any(s in txt for s in _OK):
            errors.append(txt.strip())
        return rc

    for prio in (MIX_PRIO, PRIO) + OLD_PRIOS:
        for _ in range(5):
            if go(["ip", "-4", "rule", "del", "priority", prio]) != 0:
                break
    go(["ip", "-4", "route", "flush", "table", TABLE])
    for k, v in (rec.get("sysctl_prev") or {}).items():
        # The record is user-writable and we are root: only restore our own keys.
        if v is not None and _SYSCTL_KEY.fullmatch(k) and re.fullmatch("[0-3]", str(v)):
            go(["sysctl", "-w", "%s=%s" % (k, v)])
    for uuid, before in (rec.get("gaming_prev") or {}).items():
        try:
            rs_net._modify(uuid, before)
            run(["nmcli", "connection", "up", "uuid", uuid])
        except Exception as e:
            if not any(x in str(e).lower() for x in ("unknown connection", "not found", "no such")):
                errors.append(str(e))
    if not errors:
        store.save_mix_applied({})
    return errors


def parse_rtt(text):
    m = re.search(r"rtt min/avg/max[^=]*=\s*([\d.]+)/([\d.]+)/([\d.]+)", text or "")
    return float(m.group(2)) if m else None


def gaming_preset(store):
    ups = uplinks()
    if len(ups) < 2:
        raise RuntimeError("Pick at least two connections")
    lat = {}
    for u in ups:
        rc, txt = run(["ping", "-c", "3", "-W", "1", "-I", u["dev"], PROBE])
        lat[u["dev"]] = parse_rtt(txt) if rc == 0 else None
    ok = {d: v for d, v in lat.items() if v is not None}
    if not ok:
        raise RuntimeError("No connection reached the internet")
    best = min(ok, key=ok.get)
    original = store.get_original()
    plan = []
    for u in ups:
        rc, uuid = run(["nmcli", "-g", "GENERAL.CON-UUID", "device", "show", u["dev"]])
        uuid = uuid.strip() if rc == 0 else ""
        if not uuid:
            continue
        before = [rs_net._get(uuid, "ipv4.route-metric"), rs_net._get(uuid, "ipv6.route-metric")]
        if uuid not in original:
            original[uuid] = before
        m = "100" if u["dev"] == best else "600"
        plan.append((uuid, before, [m, m]))
    store.save_original(original)
    store.save_mix_applied({"kind": "gaming", "gaming_prev": {uuid: before for uuid, before, _ in plan}})
    done = []
    try:
        for uuid, before, target in plan:
            rs_net._modify(uuid, target)
            done.append((uuid, before))
            run(["nmcli", "connection", "up", "uuid", uuid])
    except Exception:
        for uuid, before in done:
            try:
                rs_net._modify(uuid, before)
            except Exception:
                pass
        store.save_mix_applied({})
        raise
    return {"applied": True, "message": "Fastest: %s (%.0f ms), others backup" % (best, ok[best])}
