"""Network inspection and connection preference via nmcli / ip."""
import subprocess

TUNNEL_PREFIXES = ("tun", "wg", "tap", "ppp", "vpn", "proton", "tailscale", "nordlynx", "mullvad")


def _real_run(argv):
    try:
        p = subprocess.run(argv, capture_output=True, text=True, timeout=15)
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, str(e)
    return p.returncode, (p.stdout if p.returncode == 0 else (p.stderr or p.stdout))


# Replaceable in tests.
RUN = _real_run


def run(argv):
    return RUN(argv)


def is_tunnel(name):
    return name.lower().startswith(TUNNEL_PREFIXES)


def internet_tunnel():
    """True if any routing table sends internet traffic into a tunnel.
    Raises RuntimeError when the routes cannot be read."""
    rc, txt = run(["ip", "-4", "route", "show", "table", "all"])
    if rc != 0:
        raise RuntimeError("Could not read routes: %s" % txt.strip())
    marked = {d["name"] for d in status()["devices"] if d.get("tunnel")}
    default = False
    for line in txt.splitlines():
        t = line.split()
        if not t:
            continue
        if t[0] != "nexthop":  # continuation lines belong to the route above
            default = t[0] in ("default", "0.0.0.0/1", "128.0.0.0/1")
        if default and "dev" in t[:-1]:
            dev = t[t.index("dev") + 1]
            if is_tunnel(dev) or dev in marked:
                return True
    return False


def parse_default_routes(text):
    """Parse `ip -4 route show default` -> [{dev, via, metric}] sorted by metric."""
    routes = []
    for line in text.splitlines():
        t = line.split()
        if not t or t[0] != "default":
            continue
        r = {"dev": None, "via": None, "metric": 0}
        for i, w in enumerate(t[:-1]):
            if w == "dev":
                r["dev"] = t[i + 1]
            elif w == "via":
                r["via"] = t[i + 1]
            elif w == "metric":
                try:
                    r["metric"] = int(t[i + 1])
                except ValueError:
                    pass
        if r["dev"]:
            routes.append(r)
    return sorted(routes, key=lambda r: r["metric"])


def parse_devices(text):
    """Parse `nmcli -t -f DEVICE,TYPE,STATE,CONNECTION device`."""
    out = []
    for line in text.splitlines():
        parts = line.replace("\\:", "\0").split(":")
        if len(parts) < 3:
            continue
        dev, kind, state = (p.replace("\0", ":") for p in parts[:3])
        conn = parts[3].replace("\0", ":") if len(parts) > 3 else ""
        kind = {"wifi": "wifi", "ethernet": "ethernet"}.get(kind, kind)
        out.append({"name": dev, "type": kind, "state": state, "connection": conn})
    return out


def status():
    rc, devtxt = run(["nmcli", "-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"])
    devices = parse_devices(devtxt) if rc == 0 else []
    rc2, rtxt = run(["ip", "-4", "route", "show", "default"])
    routes = parse_default_routes(rtxt) if rc2 == 0 else []
    physical = [r for r in routes if not is_tunnel(r["dev"])]
    tunnels = [r for r in routes if is_tunnel(r["dev"])]
    for d in devices:
        if is_tunnel(d["name"]) or d["type"] in ("wireguard", "tun", "vpn"):
            d["tunnel"] = True
    tun_devs = [d["name"] for d in devices
                if d.get("tunnel") and d["state"].startswith("connected")]
    iface = tunnels[0]["dev"] if tunnels else (tun_devs[0] if tun_devs else None)
    effective = routes[0]["dev"] if routes else None
    return {
        "devices": [d for d in devices if d["type"] in ("wifi", "ethernet") or d.get("tunnel")],
        "default_routes": routes,
        "physical": physical[0] if physical else None,
        "vpn": {"active": iface is not None, "iface": iface, "effective": effective},
        "online": bool(routes),
        "nm_available": rc == 0,
    }


def _connections(kinds=("802-11-wireless", "802-3-ethernet")):
    rc, txt = run(["nmcli", "-t", "-f", "UUID,TYPE", "connection", "show"])
    if rc != 0:
        raise RuntimeError("nmcli unavailable: %s" % txt.strip())
    out = []
    for line in txt.splitlines():
        uuid, _, kind = line.partition(":")
        if kind in kinds:
            out.append((uuid, "wifi" if kind == "802-11-wireless" else "ethernet"))
    return out


def _get(uuid, key):
    rc, txt = run(["nmcli", "-g", key, "connection", "show", "uuid", uuid])
    if rc != 0:
        raise RuntimeError(txt.strip() or "nmcli failed")
    return txt.strip()


def apply_preference(mode, store):
    """Same semantics as the desktop backend: preferred kind metric 100, others 2000.
    mode in system|wifi|ethernet. Backup (uuid -> [v4, v6]) goes to original.json."""
    if mode not in ("system", "wifi", "ethernet"):
        raise ValueError("Invalid mode")
    original = store.get_original()
    conns = _connections()
    plan = []
    for uuid, kind in conns:
        if mode == "system" and uuid not in original:
            continue
        before = [_get(uuid, "ipv4.route-metric"), _get(uuid, "ipv6.route-metric")]
        if uuid not in original:
            original[uuid] = before
        if mode == "system":
            target = list(original[uuid])
        else:
            m = "100" if kind == mode else "2000"
            target = [m, m]
        plan.append((uuid, before, target))
    store.save_original(original)  # backup first, so either app can restore
    done = []
    try:
        for uuid, before, target in plan:
            _modify(uuid, target)
            done.append((uuid, before))
            rc, txt = run(["nmcli", "connection", "up", "uuid", uuid])
            # re-activating a down connection is best effort
    except Exception:
        for uuid, before in done:
            try:
                _modify(uuid, before)
            except Exception:
                pass
        raise
    if mode == "system":
        store.save_original({})
    store.save_preference(mode)
    return len(plan)


def _modify(uuid, metrics):
    rc, txt = run(["nmcli", "connection", "modify", "uuid", uuid,
                   "ipv4.route-metric", metrics[0], "ipv6.route-metric", metrics[1]])
    if rc != 0:
        raise RuntimeError(txt.strip() or "nmcli modify failed")
