import os
import sys
import tempfile
import unittest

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


if __name__ == "__main__":
    unittest.main()
