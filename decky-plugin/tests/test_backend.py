import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "py_modules"))
import rs_bridge  # noqa: E402
import rs_net  # noqa: E402
import rs_split  # noqa: E402
from rs_store import Store  # noqa: E402


class Fake:
    def __init__(self, table):
        self.table, self.calls = table, []

    def __call__(self, argv):
        self.calls.append(argv)
        for prefix, res in self.table:
            if argv[:len(prefix)] == prefix:
                return res
        return 0, ""


class T(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.store = Store(self.tmp.name)
        self.orig = rs_net.RUN

    def tearDown(self):
        rs_net.RUN = self.orig
        self.tmp.cleanup()

    def vpn_fake(self):
        f = Fake([
            (["nmcli", "-t", "-f", "DEVICE"], (0, "wlan0:wifi:connected:home\nwg0:wireguard:connected:vpn\n")),
            (["ip", "-4", "route", "show"], (0, "default dev wg0 metric 50\ndefault via 192.168.1.1 dev wlan0 metric 600\n")),
        ])
        rs_net.RUN = f
        return f

    def test_parse_routes(self):
        r = rs_net.parse_default_routes("default via 1.1.1.1 dev eth0 metric 100\ndefault dev wg0 metric 5\n")
        self.assertEqual([x["dev"] for x in r], ["wg0", "eth0"])

    def test_status_vpn(self):
        self.vpn_fake()
        s = rs_net.status()
        self.assertTrue(s["vpn"]["active"])
        self.assertEqual(s["vpn"]["iface"], "wg0")
        self.assertEqual(s["physical"]["dev"], "wlan0")

    def test_status_no_nm(self):
        rs_net.RUN = Fake([(["nmcli"], (127, "x")), (["ip"], (0, ""))])
        s = rs_net.status()
        self.assertFalse(s["online"])
        self.assertFalse(s["nm_available"])

    def test_cidr_validation(self):
        self.assertEqual(rs_split.validate_cidr("203.0.113.5"), "203.0.113.5/32")
        for bad in ("", "abc", "0.0.0.0/0"):
            with self.assertRaises(ValueError):
                rs_split.validate_cidr(bad)

    def test_exclude_apply_and_clear(self):
        f = self.vpn_fake()
        split = {"mode": "exclude", "cidrs": ["203.0.113.0/24"], "apps": {}}
        r = rs_split.apply(split, self.store)
        self.assertTrue(r["applied"])
        self.assertIn(["ip", "-4", "route", "replace", "default", "via", "192.168.1.1", "dev", "wlan0",
                       "table", "5253", "proto", "253"], f.calls)
        self.assertIn(["ip", "-4", "rule", "add", "to", "203.0.113.0/24", "lookup", "5253", "priority", "5253"], f.calls)
        self.assertTrue(self.store.get_applied())
        self.assertEqual(rs_split.clear(self.store), [])
        self.assertEqual(self.store.get_applied(), {})
        self.assertIn(["ip", "-4", "route", "flush", "table", "5253"], f.calls)

    def test_include_uses_tunnel_routes(self):
        f = self.vpn_fake()
        rs_split.apply({"mode": "include", "cidrs": ["10.9.0.0/16"], "apps": {}}, self.store)
        self.assertIn(["ip", "-4", "route", "replace", "10.9.0.0/16", "dev", "wg0", "proto", "253"], f.calls)

    def test_apply_requires_vpn(self):
        rs_net.RUN = Fake([(["nmcli"], (0, "wlan0:wifi:connected:home\n")),
                           (["ip", "-4", "route", "show"], (0, "default via 1.1.1.1 dev wlan0\n"))])
        with self.assertRaises(RuntimeError):
            rs_split.apply({"mode": "exclude", "cidrs": ["1.2.3.0/24"], "apps": {}}, self.store)

    def test_apply_failure_rolls_back(self):
        f = self.vpn_fake()
        f.table.insert(0, (["ip", "-4", "rule", "add"], (2, "RTNETLINK boom")))
        with self.assertRaises(RuntimeError):
            rs_split.apply({"mode": "exclude", "cidrs": ["1.2.3.0/24"], "apps": {}}, self.store)
        self.assertEqual(self.store.get_applied(), {})

    def test_preference_backup_and_restore(self):
        f = Fake([
            (["nmcli", "-t", "-f", "UUID,TYPE"], (0, "u1:802-11-wireless\nu2:802-3-ethernet\nu3:vpn\n")),
            (["nmcli", "-g", "ipv4.route-metric"], (0, "-1\n")),
            (["nmcli", "-g", "ipv6.route-metric"], (0, "-1\n")),
        ])
        rs_net.RUN = f
        self.assertEqual(rs_net.apply_preference("ethernet", self.store), 2)
        self.assertIn(["nmcli", "connection", "modify", "uuid", "u2", "ipv4.route-metric", "100",
                       "ipv6.route-metric", "100"], f.calls)
        self.assertIn(["nmcli", "connection", "modify", "uuid", "u1", "ipv4.route-metric", "2000",
                       "ipv6.route-metric", "2000"], f.calls)
        self.assertEqual(self.store.get_original()["u1"], ["-1", "-1"])
        self.assertEqual(self.store.get_preference(), "ethernet")
        rs_net.apply_preference("system", self.store)
        self.assertEqual(self.store.get_original(), {})
        self.assertEqual(self.store.get_preference(), "system")

    def test_store_tolerates_bad_app_values(self):
        self.store.set_app_route("1", "vpn")
        self.store.set_app_route("2", "direct")
        import json
        p = os.path.join(self.store.config_dir, "apps.json")
        d = json.load(open(p))
        d["3"] = "garbage"
        json.dump(d, open(p, "w"))
        self.assertEqual(self.store.get_app_routes(), {"1": "vpn", "2": "direct"})
        with self.assertRaises(ValueError):
            self.store.set_app_route("4", "nope")

    def test_bridge_detection_and_import(self):
        rs_bridge._process_running = lambda: False
        rs_bridge.BINARIES = (".local/bin/route-switcher",)
        with tempfile.TemporaryDirectory() as home:
            self.assertFalse(rs_bridge.detect(home)["present"])
            self.store.save_split({"version": 1, "mode": "exclude", "apps": {}, "cidrs": ["1.2.3.0/24"]})
            os.makedirs(os.path.join(home, ".config", "route-switcher"))
            b = rs_bridge.detect(home)
            self.assertTrue(b["present"])
            linked = Store(self.tmp.name, b["config_dir"], b["state_dir"])
            self.assertTrue(linked.linked)
            self.assertEqual(linked.import_own_once(), ["split.json"])
            self.assertEqual(linked.get_split()["cidrs"], ["1.2.3.0/24"])
            # shared file now newest/equal: no re-copy
            self.assertEqual(linked.import_own_once(), [])


class RootTests(unittest.TestCase):
    def setUp(self):
        import rs_store
        self.s = rs_store
        self.tmp = tempfile.TemporaryDirectory()
        self.owner = os.stat(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_atomic_write_chowns_as_root(self):
        path = os.path.join(self.tmp.name, "new", "a.json")
        with mock.patch("os.geteuid", return_value=0), mock.patch("os.fchown") as ch:
            self.s.atomic_write(path, {"a": 1})
            self.assertEqual(self.s.read_json(path, None), {"a": 1})
        self.assertEqual(ch.call_count, 2)  # new directory and file
        for c in ch.call_args_list:
            self.assertEqual(c.args[1:], (self.owner.st_uid, self.owner.st_gid))

    def test_root_rejects_redirecting_symlinks(self):
        if self.owner.st_uid == 0:
            self.skipTest("needs a non-root user")
        link = os.path.join(self.tmp.name, "d")
        os.symlink("/etc", link)
        secret = os.path.join(self.tmp.name, "f.json")
        os.symlink("/etc/hostname", secret)
        with mock.patch("os.geteuid", return_value=0), mock.patch("os.fchown"):
            with self.assertRaises(PermissionError):
                self.s.atomic_write(os.path.join(link, "rs.json"), {})
            self.assertIsNone(self.s.read_json(secret, None))

    def test_root_follows_own_directory_symlink(self):
        if self.owner.st_uid == 0:
            self.skipTest("needs a non-root user")
        real = os.path.join(self.tmp.name, "real")
        os.mkdir(real)
        os.symlink(real, os.path.join(self.tmp.name, "l"))
        with mock.patch("os.geteuid", return_value=0), mock.patch("os.fchown"):
            self.s.atomic_write(os.path.join(self.tmp.name, "l", "a.json"), {"a": 1})
        self.assertEqual(self.s.read_json(os.path.join(real, "a.json"), None), {"a": 1})

    def test_clear_ignores_planted_records(self):
        import rs_mix
        store = Store(self.tmp.name)
        store.save_mix_applied({"sysctl_prev": {"kernel/core_pattern": "|/tmp/x",
                                                "net/ipv4/conf/../rp_filter": "1",
                                                "net/ipv4/conf/all/rp_filter": "x"}})
        f = Fake([(["ip", "-4", "rule", "del"], (2, "Cannot find"))])
        orig, rs_net.RUN = rs_net.RUN, f
        try:
            rs_mix.clear(store)
        finally:
            rs_net.RUN = orig
        self.assertFalse([c for c in f.calls if c[0] == "sysctl"])
        self.assertEqual(rs_split.clear_commands({"rule_cidrs": ["junk"], "routes": [["junk", "x"]]}), [])


class MixTests(unittest.TestCase):
    def setUp(self):
        import rs_mix
        self.m = rs_mix
        self.tmp = tempfile.TemporaryDirectory()
        self.store = Store(self.tmp.name)
        self.orig = rs_net.RUN
        self.mix = {"mode": "balance", "devs": {
            "wlan0": {"enabled": True, "weight": 2}, "eth0": {"enabled": True, "weight": 5}}}

    def tearDown(self):
        rs_net.RUN = self.orig
        self.tmp.cleanup()

    def table(self, extra=()):
        return list(extra) + [
            (["nmcli", "-t"], (0, "wlan0:wifi:connected:h\neth0:ethernet:connected:e\n")),
            (["ip", "-4", "route", "show"], (0, "default via 10.0.0.1 dev eth0 metric 100\ndefault via 192.168.1.1 dev wlan0 metric 600\n")),
            (["sysctl", "-n"], (0, "1\n")),
        ]

    def test_build_commands(self):
        c = self.m.build_commands([{"dev": "eth0", "via": "10.0.0.1"}, {"dev": "wlan0", "via": None}],
                                  {"eth0": 5, "wlan0": 2})
        self.assertEqual(c[0], ["ip", "-4", "route", "replace", "default", "table", "5254", "proto", "254",
                                "nexthop", "via", "10.0.0.1", "dev", "eth0", "weight", "5",
                                "nexthop", "dev", "wlan0", "weight", "2"])
        self.assertEqual(c[1], ["ip", "-4", "rule", "add", "priority", "5280", "lookup", "main", "suppress_prefixlength", "0"])
        self.assertEqual(c[2], ["ip", "-4", "rule", "add", "priority", "5281", "lookup", "5254"])

    def test_apply_records_before_commands(self):
        seen = []
        f = Fake(self.table())
        def run(argv):
            if argv[:2] == ["ip", "-4"] and "replace" in argv:
                seen.append(self.store.get_mix_applied())
            return f(argv)
        rs_net.RUN = run
        self.m.apply(self.mix, self.store)
        self.assertTrue(seen[0]["sysctl_prev"])
        self.assertEqual(seen[0]["table"], "5254")

    def test_failure_clears(self):
        f = Fake(self.table([(["ip", "-4", "rule", "add"], (1, "boom"))]))
        rs_net.RUN = f
        with self.assertRaises(RuntimeError):
            self.m.apply(self.mix, self.store)
        self.assertIn(["ip", "-4", "route", "flush", "table", "5254"], f.calls[-6:])
        self.assertEqual(self.store.get_mix_applied(), {})

    def test_clear_restores(self):
        self.store.save_mix_applied({"table": "5254", "sysctl_prev": {"net/ipv4/conf/all/rp_filter": "1"}})
        f = Fake([(["ip", "-4", "rule", "del"], (2, "Cannot find"))])
        rs_net.RUN = f
        self.assertEqual(self.m.clear(self.store), [])
        self.assertIn(["ip", "-4", "rule", "del", "priority", "5254"], f.calls)
        self.assertIn(["ip", "-4", "rule", "del", "priority", "5255"], f.calls)
        self.assertIn(["ip", "-4", "rule", "del", "priority", "5280"], f.calls)
        self.assertIn(["ip", "-4", "rule", "del", "priority", "5281"], f.calls)
        self.assertIn(["ip", "-4", "route", "flush", "table", "5254"], f.calls)
        self.assertIn(["sysctl", "-w", "net/ipv4/conf/all/rp_filter=1"], f.calls)
        self.assertEqual(self.store.get_mix_applied(), {})

    def test_clear_missing_table_ok(self):
        rs_net.RUN = Fake([(["ip", "-4", "route", "flush"], (2, "Error: ipv4: FIB table does not exist."))])
        self.assertEqual(self.m.clear(self.store), [])

    def test_apply_refuses_vpn(self):
        rs_net.RUN = Fake(self.table([(["ip", "-4", "route", "show"], (0, "default dev wg0 metric 5\ndefault via 10.0.0.1 dev eth0 metric 100\n"))]))
        with self.assertRaises(RuntimeError):
            self.m.apply(self.mix, self.store)

    def test_internet_tunnel(self):
        for text, want in (("default dev tailscale0 table 52\n", True),
                           ("0.0.0.0/1 dev tun0\n", True),
                           ("128.0.0.0/1 via 10.8.0.1 dev wg0 table 100\n", True),
                           ("default via 10.0.0.1 dev eth0\n100.64.0.1 dev tailscale0 table 52\n", False)):
            rs_net.RUN = Fake([(["ip", "-4", "route", "show", "table", "all"], (0, text))])
            self.assertEqual(rs_net.internet_tunnel(), want, text)

    def test_internet_tunnel_ip_failure(self):
        rs_net.RUN = Fake(self.table())
        self.m.apply(self.mix, self.store)
        record = self.store.get_mix_applied()
        rs_net.RUN = Fake(self.table([(["ip", "-4", "route", "show", "table", "all"], (1, "boom"))]))
        for call in (rs_net.internet_tunnel, lambda: self.m.apply(self.mix, self.store),
                     lambda: self.m.watch_step(self.store)):
            with self.assertRaises(RuntimeError):
                call()
        self.assertEqual(self.store.get_mix_applied(), record)

    def test_internet_tunnel_marked_device(self):
        rs_net.RUN = Fake([
            (["nmcli", "-t"], (0, "corp0:wireguard:connected:work\n")),
            (["ip", "-4", "route", "show", "table", "all"], (0, "default dev corp0 table 51820\n"))])
        self.assertTrue(rs_net.internet_tunnel())

    def test_internet_tunnel_nexthop_lines(self):
        for head, want in (("default metric 5", True), ("10.0.0.0/8 metric 5", False)):
            text = head + "\n\tnexthop via 10.0.0.1 dev eth0 weight 1\n\tnexthop dev wg0 weight 1\n"
            rs_net.RUN = Fake([(["ip", "-4", "route", "show", "table", "all"], (0, text))])
            self.assertEqual(rs_net.internet_tunnel(), want, text)

    def test_apply_allows_idle_tunnel(self):
        rs_net.RUN = Fake(self.table([(["nmcli", "-t"], (0, "wlan0:wifi:connected:h\neth0:ethernet:connected:e\ntailscale0:tun:connected:t\n"))]))
        self.assertTrue(self.m.apply(self.mix, self.store)["applied"])
        self.assertEqual(self.m.check(self.store), "ok")

    def test_apply_refuses_unreadable_sysctl(self):
        rs_net.RUN = Fake(self.table([(["sysctl", "-n"], (1, "err"))]))
        with self.assertRaises(RuntimeError):
            self.m.apply(self.mix, self.store)

    def test_apply_raises_on_clear_errors(self):
        self.store.save_mix_applied({"table": "5254"})
        rs_net.RUN = Fake(self.table([(["ip", "-4", "route", "flush"], (1, "weird failure"))]))
        with self.assertRaises(RuntimeError):
            self.m.apply(self.mix, self.store)

    def test_watch_check(self):
        rs_net.RUN = Fake(self.table())
        self.store.save_mix(self.mix)
        self.m.apply(self.mix, self.store)
        self.assertEqual(self.m.check(self.store), "ok")
        rs_net.RUN = Fake(self.table([(["ip", "-4", "route", "show"], (0, "default via 10.0.0.9 dev eth0 metric 100\ndefault via 192.168.1.1 dev wlan0 metric 600\n"))]))
        self.assertEqual(self.m.check(self.store), "reapply")
        rs_net.RUN = Fake(self.table([(["ip", "-4", "route", "show"], (0, "default via 10.0.0.1 dev eth0 metric 100\n"))]))
        self.assertEqual(self.m.check(self.store), "clear")

    def test_gaming_record_and_restore(self):
        rs_net.RUN = Fake(self.table([
            (["ping"], (0, "rtt min/avg/max/mdev = 1/5.0/9/1 ms")),
            (["nmcli", "-g", "GENERAL.CON-UUID"], (0, "u1\n")),
            (["nmcli", "-g", "ipv4.route-metric"], (0, "50\n")),
            (["nmcli", "-g", "ipv6.route-metric"], (0, "60\n"))]))
        self.m.gaming_preset(self.store)
        rec = self.store.get_mix_applied()
        self.assertEqual(rec["gaming_prev"]["u1"], ["50", "60"])
        f = Fake([])
        rs_net.RUN = f
        self.assertEqual(self.m.clear(self.store), [])
        self.assertIn(["nmcli", "connection", "modify", "uuid", "u1", "ipv4.route-metric", "50",
                       "ipv6.route-metric", "60"], f.calls)
        self.assertEqual(self.store.get_mix_applied(), {})

    def test_too_few(self):
        rs_net.RUN = Fake(self.table())
        self.mix["devs"]["eth0"]["enabled"] = False
        with self.assertRaises(RuntimeError):
            self.m.apply(self.mix, self.store)

    def test_rtt(self):
        self.assertEqual(self.m.parse_rtt("rtt min/avg/max/mdev = 9.1/12.5/20.0/1.0 ms"), 12.5)
        self.assertIsNone(self.m.parse_rtt("nothing"))

    def test_weight_clamp(self):
        self.store.save_mix({"mode": "balance", "devs": {"a": {"enabled": True, "weight": 99},
                                                          "b": {"enabled": True, "weight": -3}}})
        m = self.store.get_mix()
        self.assertEqual((m["devs"]["a"]["weight"], m["devs"]["b"]["weight"]), (10, 1))

    def test_check_uses_recorded_mix(self):
        rs_net.RUN = Fake(self.table())
        self.store.save_mix(self.mix)
        self.m.apply(self.mix, self.store)
        self.store.save_mix({"mode": "balance", "devs": {"wlan0": {"enabled": False, "weight": 1}}})
        self.assertEqual(self.m.check(self.store), "ok")

    def test_watch_step_reapplies_recorded_mix(self):
        rs_net.RUN = Fake(self.table())
        self.m.apply(self.mix, self.store)
        self.store.save_mix({"mode": "off", "devs": {}})
        rs_net.RUN = Fake(self.table([(["ip", "-4", "route", "show"], (0, "default via 10.0.0.9 dev eth0 metric 100\ndefault via 192.168.1.1 dev wlan0 metric 600\n"))]))
        self.assertEqual(self.m.watch_step(self.store), "reapply")
        self.assertEqual(self.store.get_mix_applied()["mix"], self.mix)

    def test_watch_step_clear_errors_raise(self):
        rs_net.RUN = Fake(self.table())
        self.m.apply(self.mix, self.store)
        rs_net.RUN = Fake(self.table([
            (["ip", "-4", "route", "flush"], (1, "weird failure")),
            (["ip", "-4", "route", "show"], (0, "default via 10.0.0.1 dev eth0 metric 100\n"))]))
        with self.assertRaises(RuntimeError):
            self.m.watch_step(self.store)
        self.assertTrue(self.store.get_mix_applied())

    def test_clear_unknown_connection_ok(self):
        self.store.save_mix_applied({"kind": "gaming", "gaming_prev": {"u1": ["1", "2"]}})
        def f(argv):
            if argv[:3] == ["nmcli", "connection", "modify"]:
                return (10, "Error: unknown connection 'u1'.")
            return (0, "")
        rs_net.RUN = f
        self.assertEqual(self.m.clear(self.store), [])


if __name__ == "__main__":
    unittest.main()
