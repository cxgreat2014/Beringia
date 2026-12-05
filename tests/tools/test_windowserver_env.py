#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""WindowServer environment: find its launchd job and set EnvironmentVariables in a mounted image."""
import importlib.util
import pathlib
import plistlib
import sys
import tempfile
import unittest

repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
spec = importlib.util.spec_from_file_location("windowserver_env", repo / "tools/disk/windowserver-env.py")
we = importlib.util.module_from_spec(spec)
spec.loader.exec_module(we)


class WindowServerEnvTest(unittest.TestCase):
    def make_mount(self, binary=False):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        mount = pathlib.Path(tmp.name)
        d = mount / "System/Library/LaunchDaemons"
        d.mkdir(parents=True)
        p = d / "com.apple.WindowServer.plist"
        data = {"Label": "com.apple.WindowServer",
                "Program": "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer",
                "EnvironmentVariables": {"EXISTING": "1"}}
        p.write_bytes(plistlib.dumps(data, fmt=plistlib.FMT_BINARY if binary else plistlib.FMT_XML))
        return mount, p

    def test_adds_and_merges_environment(self):
        mount, p = self.make_mount()
        self.assertTrue(we.set_env(p, {"XNU_CPU_METAL_PERF": "1"}))
        data = plistlib.loads(p.read_bytes())
        self.assertEqual(data["EnvironmentVariables"]["XNU_CPU_METAL_PERF"], "1")
        self.assertEqual(data["EnvironmentVariables"]["EXISTING"], "1")
        self.assertFalse(we.set_env(p, {"XNU_CPU_METAL_PERF": "1"}))

    def test_binary_plist_stays_binary(self):
        mount, p = self.make_mount(binary=True)
        we.set_env(p, {"XNU_CPU_METAL_PERF": "1"})
        self.assertTrue(p.read_bytes().startswith(b"bplist00"))

    def test_find_by_label_and_missing(self):
        mount, p = self.make_mount()
        self.assertEqual(we.find_windowserver_plist(mount), p)
        empty = pathlib.Path(tempfile.mkdtemp())
        with self.assertRaises(SystemExit):
            we.find_windowserver_plist(empty)


if __name__ == "__main__":
    unittest.main()
