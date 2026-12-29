"""Destination split tunnel using ip rule/route. Tags everything it creates
(table 5253, priority 5253, route proto 253) so clear() can remove it all."""
import ipaddress

from rs_net import run, status

TABLE = "5253"
PRIO = "5253"
PROTO = "253"


def validate_cidr(text):
    """Return canonical CIDR string or raise ValueError with a user-facing message."""
    text = (text or "").strip()
    if not text:
        raise ValueError("Enter an IP address or CIDR such as 203.0.113.0/24")
    try:
        net = ipaddress.ip_network(text, strict=False)
    except ValueError:
        raise ValueError("Not a valid IP or CIDR: %s" % text)
    if net.prefixlen == 0:
        raise ValueError("0.0.0.0/0 would route everything; use mode switching instead")
    return str(net)


def _v(cidr):
    return "-6" if ":" in cidr else "-4"


def _valid(cidr):
    try:
        return validate_cidr(str(cidr)) is not None
    except ValueError:
        return False


def clear_commands(applied):
    """Commands to undo a recorded apply."""
    cmds = []
    for cidr in applied.get("rule_cidrs", []):
        if _valid(cidr):
            cmds.append(["ip", _v(cidr), "rule", "del", "to", cidr, "lookup", TABLE, "priority", PRIO])
    for cidr, dev in applied.get("routes", []):
        if _valid(cidr):
            cmds.append(["ip", _v(cidr), "route", "del", cidr, "dev", dev, "proto", PROTO])
    if applied.get("table"):
        cmds.append(["ip", "-4", "route", "flush", "table", TABLE])
    return cmds


def clear(store):
    applied = store.get_applied()
    errors = []
    for cmd in clear_commands(applied):
        rc, txt = run(cmd)
        # Missing objects are fine (already gone).
        if rc != 0 and "No such" not in txt and "Cannot find" not in txt and "No route" not in txt:
            errors.append(txt.strip())
    if not errors:
        store.save_applied({})
    return errors


def apply(split, store):
    """Apply a split config. Returns dict(applied=bool, message=str)."""
    errors = clear(store)  # always start clean
    if errors:
        raise RuntimeError("Could not clear previous rules: " + "; ".join(errors))
    mode = split["mode"]
    cidrs = [validate_cidr(c) for c in split["cidrs"]]
    if mode == "off" or not cidrs:
        return {"applied": False, "message": "Split tunnel is off" if mode == "off"
                else "Add at least one destination first"}
    st = status()
    if not st["vpn"]["active"] or not st["vpn"]["iface"]:
        raise RuntimeError("No VPN detected. Connect your VPN first.")
    record = {"mode": mode, "rule_cidrs": [], "routes": [], "table": False}
    cmds = []
    if mode == "exclude":
        phys = st["physical"]
        if not phys:
            raise RuntimeError("No physical default route found to bypass the VPN.")
        record["table"] = True
        route = ["ip", "-4", "route", "replace", "default"]
        if phys["via"]:
            route += ["via", phys["via"]]
        route += ["dev", phys["dev"], "table", TABLE, "proto", PROTO]
        cmds.append(route)
        for c in cidrs:
            cmds.append(["ip", _v(c), "rule", "add", "to", c, "lookup", TABLE, "priority", PRIO])
            record["rule_cidrs"].append(c)
    elif mode == "include":
        tun = st["vpn"]["iface"]
        for c in cidrs:
            cmds.append(["ip", _v(c), "route", "replace", c, "dev", tun, "proto", PROTO])
            record["routes"].append([c, tun])
    else:
        raise ValueError("Invalid mode")
    store.save_applied(record)  # record before touching, so a crash can be recovered
    for cmd in cmds:
        rc, txt = run(cmd)
        if rc != 0:
            clear(store)
            raise RuntimeError(txt.strip() or "Command failed: " + " ".join(cmd))
    return {"applied": True, "message": "Split tunnel applied (%d destinations)" % len(cidrs)}
