#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/warm-check.py on made-up image trees: what a warm golden image must hold, and must not."""
import os
import plistlib
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TOOL = os.path.join(ROOT, "tools", "disk", "warm-check.py")


def put(root, rel, data=b"x"):
    p = os.path.join(root, rel)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "wb") as f:
        f.write(data)
    return p


def warm_tree(root, user="beringia"):
    """What the warm-up leaves: the account, automatic login, a login keychain, empty log directories."""
    put(root, "private/var/db/dslocal/nodes/Default/users/%s.plist" % user, plistlib.dumps({"name": [user], "uid": ["501"]}))
    put(root, "Library/Preferences/com.apple.loginwindow.plist", plistlib.dumps({"autoLoginUser": user}))
    put(root, "private/etc/kcpassword", b"\x7d\x89")
    put(root, "Users/%s/Library/Keychains/login.keychain-db" % user, b"SQLite")
    os.makedirs(os.path.join(root, "private/var/db/diagnostics/Persist"))
    os.makedirs(os.path.join(root, "private/var/db/uuidtext/AB"))
    put(root, "private/var/db/uuidtext/AB/CDEF", b"uuidtext stays: it describes binaries, not a boot")
    os.makedirs(os.path.join(root, "Library/Logs/DiagnosticReports"))


class WarmCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        warm_tree(self.root)

    def tearDown(self):
        self.tmp.cleanup()

    def check(self, *args):
        return subprocess.run([sys.executable, "-I", TOOL, *args, self.root], capture_output=True, text=True)

    def test_a_warm_image_passes(self):
        r = self.check()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        for name in ("account", "autologin", "logged-in", "logs-cleared"):
            self.assertRegex(r.stdout, r"(?m)^%s +ok$" % name)

    def test_a_cold_image_has_no_account(self):
        os.unlink(os.path.join(self.root, "private/var/db/dslocal/nodes/Default/users/beringia.plist"))
        r = self.check()
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^account +FAIL: no user record")

    def test_an_image_never_logged_in_to(self):
        os.unlink(os.path.join(self.root, "Users/beringia/Library/Keychains/login.keychain-db"))
        r = self.check()
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^logged-in +FAIL: no login keychain")
        self.assertRegex(r.stdout, r"(?m)^account +ok$")

    def test_autologin_for_another_user_or_without_kcpassword(self):
        put(self.root, "Library/Preferences/com.apple.loginwindow.plist", plistlib.dumps({"autoLoginUser": "other"}))
        r = self.check()
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^autologin +FAIL: autoLoginUser is 'other'")
        put(self.root, "Library/Preferences/com.apple.loginwindow.plist", plistlib.dumps({"autoLoginUser": "beringia"}))
        os.unlink(os.path.join(self.root, "private/etc/kcpassword"))
        self.assertRegex(self.check().stdout, r"(?m)^autologin +FAIL: no .*kcpassword")

    def test_each_kind_of_leftover_log_fails(self):
        for rel in ("private/var/db/diagnostics/Persist/0000000000000001.tracev3",
                    "private/var/db/diagnostics/timesync/0000000000000001.timesync",
                    "private/var/log/com.apple.xpc.launchd/launchd.log",
                    "private/var/log/com.apple.xpc.launchd/launchd.log.1",
                    "Library/Logs/DiagnosticReports/WindowServer-2026-12-07-082913.ips",
                    # not only crash reports: the first warm-up left these two (run 20261209-074641's harvest)
                    "Library/Logs/DiagnosticReports/Analytics-Census-2026-12-08-143426.core_analytics",
                    "Library/Logs/DiagnosticReports/STExtractionService.privileged_2026-12-08-143959_Mac.diag",
                    "Library/Logs/DiagnosticReports/Retired/old.ips",
                    "Users/beringia/Library/Logs/DiagnosticReports/Finder-2026-12-07-082913.ips"):
            with self.subTest(rel=rel):
                p = put(self.root, rel)
                r = self.check()
                self.assertEqual(r.returncode, 1, rel)
                self.assertRegex(r.stdout, r"(?m)^logs-cleared +FAIL: 1 log file")
                os.unlink(p)
        self.assertEqual(self.check().returncode, 0)

    def test_another_user_name(self):
        other = tempfile.TemporaryDirectory()
        self.addCleanup(other.cleanup)
        warm_tree(other.name, "alice")
        r = subprocess.run([sys.executable, "-I", TOOL, "--user", "alice", other.name], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        r = subprocess.run([sys.executable, "-I", TOOL, other.name], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)

    def test_a_corrupt_user_record_fails_and_does_not_crash(self):
        put(self.root, "private/var/db/dslocal/nodes/Default/users/beringia.plist", b"not a plist")
        r = self.check()
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^account +FAIL: unreadable user record")
        self.assertNotIn("Traceback", r.stderr)


if __name__ == "__main__":
    unittest.main()
