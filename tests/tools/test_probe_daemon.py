#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""probe-daemon.py: the launchd job of a probe, and a LoginWindow-session agent beside the Aqua one."""
import contextlib
import importlib.util
import io
import os
import pathlib
import plistlib
import tempfile
import unittest
from unittest import mock

repo = pathlib.Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("probe_daemon", repo / "tools/disk/probe-daemon.py")
pd = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pd)

PROGRAM = "/build/tools/macos/windowlist"
MOUNT = "/mnt/image"
# The window list agent as scripts/run/p1/run-p1.sh installs it (the user's session, after a login), and the
# one in the login window's session that snapshots before a login.
AQUA = (["--aqua"], "org.beringia.windowlist")
LOGINWINDOW = (["--session", "LoginWindow", "--interval", "2"], "org.beringia.windowlist-lw")


def argv(agent, program=PROGRAM, mount=MOUNT):
    flags, label = agent
    return flags + [label, program, mount]


def job(args):
    return pd.make_plist(pd.parse_args(args))


class ProbeDaemonTest(unittest.TestCase):
    def test_default_session_is_aqua(self):
        p = job(argv(AQUA))
        self.assertEqual(p["LimitLoadToSessionType"], ["Aqua"])
        self.assertNotIn("StartInterval", p)
        self.assertNotIn("ThrottleInterval", p)
        self.assertIs(p["RunAtLoad"], True)

    def test_loginwindow_session(self):
        p = job(argv(LOGINWINDOW))
        self.assertEqual(p["LimitLoadToSessionType"], ["LoginWindow"])
        self.assertEqual(p["StartInterval"], 2)
        self.assertIs(p["RunAtLoad"], True)
        # launchd spawns a job at most once every 10 s unless ThrottleInterval says otherwise (launchd.plist(5)),
        # which would stretch a 2 s interval to 10 s
        self.assertEqual(p["ThrottleInterval"], 2)
        self.assertNotIn("KeepAlive", p)
        self.assertEqual(p["ProgramArguments"], ["/usr/local/libexec/beringia/windowlist"])
        self.assertEqual(p["StandardOutPath"], "/var/tmp/org.beringia.windowlist-lw.log")

    def test_distinct_label_and_log(self):
        with tempfile.TemporaryDirectory() as tmp:
            mount = pathlib.Path(tmp)
            (mount / "System/Library").mkdir(parents=True)
            program = mount / "windowlist"
            program.write_bytes(b"\0")
            with mock.patch("os.chown"), contextlib.redirect_stdout(io.StringIO()):
                paths = [pd.install(pd.parse_args(argv(a, str(program), str(mount)))) for a in (AQUA, LOGINWINDOW)]
            aqua, lw = (plistlib.loads(pathlib.Path(p).read_bytes()) for p in paths)
            logs = [mount / ("private" + j["StandardOutPath"]) for j in (aqua, lw)]
            self.assertTrue(all(log.is_file() and os.stat(log).st_mode & 0o777 == 0o666 for log in logs), logs)
        self.assertNotEqual(paths[0], paths[1])
        self.assertNotEqual(aqua["Label"], lw["Label"])
        self.assertTrue(lw["Label"].endswith("-lw"), lw["Label"])
        self.assertEqual(aqua["LimitLoadToSessionType"], ["Aqua"])
        self.assertEqual(lw["LimitLoadToSessionType"], ["LoginWindow"])
        self.assertNotEqual(aqua["StandardOutPath"], lw["StandardOutPath"])
        self.assertNotEqual(aqua["StandardErrorPath"], lw["StandardErrorPath"])

    def test_session_and_interval_arguments(self):
        flags, label = AQUA
        self.assertEqual(job(argv((["--session", "Aqua"], label))), job(argv(AQUA)))
        for bad in (["--session", "Loginwindow"], ["--session"], ["--aqua", "--interval", "0"],
                    ["--aqua", "--interval", "2s"], ["--aqua", "--keepalive", "--interval", "2"]):
            with self.subTest(bad=bad), contextlib.redirect_stderr(io.StringIO()):
                self.assertRaises(SystemExit, pd.parse_args, argv((bad, label)))


if __name__ == "__main__":
    unittest.main()
