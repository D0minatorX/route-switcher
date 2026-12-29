import hashlib
import io
import json
import os
import ssl
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "py_modules"))
import rs_update as U  # noqa: E402


def mkzip(files):
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w") as z:
        for n, d in files.items():
            z.writestr(n, d)
    return b.getvalue()


class T(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.TemporaryDirectory()
        self.pd = os.path.join(self.t.name, "Route Switcher")
        os.makedirs(self.pd)
        json.dump({"version": "0.0.1"}, open(os.path.join(self.pd, "package.json"), "w"))
        self.sd = os.path.join(self.t.name, "settings")
        os.makedirs(self.sd)

    def fetcher(self, zdata, ver="0.0.2", sha=None):
        name = "route-switcher-decky-%s.zip" % ver
        url = U.ALLOWED_PREFIX + "v%s/%s" % (ver, name)
        sha = sha or hashlib.sha256(zdata).hexdigest()
        rel = {"assets": [
            {"name": name, "browser_download_url": url},
            {"name": "SHA256SUMS", "browser_download_url": U.ALLOWED_PREFIX + "v/SHA256SUMS"}]}

        def f(u, timeout=0, limit=None):
            if u == U.API:
                return json.dumps(rel).encode()
            if u.endswith("SHA256SUMS"):
                return ("%s  %s\n" % (sha, name)).encode()
            return zdata
        return f

    def good(self):
        return mkzip({"Route Switcher/plugin.json": "{}", "Route Switcher/package.json": '{"version":"0.0.2"}'})

    def test_ssl_context_uses_existing_bundle(self):
        real = U.CA_BUNDLES
        found = [p for p in real if os.path.isfile(p)]
        if not found:
            self.skipTest("no system CA bundle")
        U.CA_BUNDLES = ("/nonexistent", found[0])
        try:
            with mock.patch.object(U.ssl, "create_default_context",
                                   wraps=ssl.create_default_context) as c:
                ctx = U._ssl_context()
        finally:
            U.CA_BUNDLES = real
        c.assert_called_once_with(cafile=found[0])
        self.assertEqual(ctx.verify_mode, ssl.CERT_REQUIRED)

    def test_get_passes_context(self):
        ctx = object()
        with mock.patch.object(U, "_ssl_context", return_value=ctx), \
                mock.patch.object(U.urllib.request, "urlopen") as o:
            U._get("https://example.invalid/")
        self.assertIs(o.call_args.kwargs["context"], ctx)

    def test_plugin_runs_as_root(self):
        with open(os.path.join(os.path.dirname(__file__), "..", "plugin.json")) as fh:
            self.assertIn("root", json.load(fh)["flags"])

    def test_compare(self):
        self.assertEqual(U.compare("0.0.10", "0.0.9"), 1)
        self.assertEqual(U.compare("v1.0.0", "1.0.0"), 0)

    def test_check_available_and_same_hash(self):
        z = self.good()
        self.assertTrue(U.check(self.pd, self.sd, self.fetcher(z))["available"])
        json.dump({"version": "0.0.2"}, open(os.path.join(self.pd, "package.json"), "w"))
        self.assertFalse(U.check(self.pd, self.sd, self.fetcher(z))["available"])
        open(os.path.join(self.sd, U.HASH_FILE), "w").write("deadbeef")
        self.assertTrue(U.check(self.pd, self.sd, self.fetcher(z))["available"])

    def test_offline(self):
        def f(*a, **k):
            raise OSError("down")
        r = U.check(self.pd, self.sd, f)
        self.assertFalse(r["ok"])

    def test_apply_ok(self):
        U.apply(self.pd, self.sd, self.fetcher(self.good()), restart=lambda: None)
        self.assertEqual(U.installed_version(self.pd), "0.0.2")
        self.assertTrue(os.path.exists(os.path.join(self.sd, U.HASH_FILE)))
        self.assertFalse(os.path.exists(self.pd + ".bak"))
        self.assertFalse(os.path.exists(os.path.join(self.sd, ".update-backup")))
        self.assertEqual(os.listdir(self.t.name).count("Route Switcher.bak"), 0)

    def test_checksum_mismatch(self):
        with self.assertRaises(RuntimeError):
            U.apply(self.pd, self.sd, self.fetcher(self.good(), sha="0" * 64), restart=lambda: None)
        self.assertEqual(U.installed_version(self.pd), "0.0.1")

    def test_traversal(self):
        z = mkzip({"Route Switcher/plugin.json": "{}", "Route Switcher/../evil": "x"})
        with self.assertRaises(ValueError):
            U.apply(self.pd, self.sd, self.fetcher(z), restart=lambda: None)
        self.assertEqual(U.installed_version(self.pd), "0.0.1")

    def test_rollback(self):
        real = U.shutil.move
        calls = []

        def bad(a, b):
            calls.append(a)
            if len(calls) == 2:
                raise OSError("boom")
            return real(a, b)
        U.shutil.move = bad
        try:
            with self.assertRaises(OSError):
                U.apply(self.pd, self.sd, self.fetcher(self.good()), restart=lambda: None)
        finally:
            U.shutil.move = real
        self.assertEqual(U.installed_version(self.pd), "0.0.1")

    def test_leftovers_removed(self):
        os.makedirs(os.path.join(self.sd, ".update-backup"))
        os.makedirs(os.path.join(self.sd, ".update-stage"))
        U.apply(self.pd, self.sd, self.fetcher(self.good()), restart=lambda: None)
        self.assertFalse(os.path.exists(os.path.join(self.sd, ".update-backup")))
        self.assertFalse(os.path.exists(os.path.join(self.sd, ".update-stage")))


if __name__ == "__main__":
    unittest.main()
