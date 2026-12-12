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
# The window list agent as tests/acceptance/display-acceptance.sh installs it (the user's session, after a login), and the
# one in the login window's session that snapshots before a login.
AQUA = (["--aqua"], "org.beringia.windowlist")
LOGINWINDOW = (["--session", "LoginWindow", "--interval", "2"], "org.beringia.windowlist-lw")


def argv(agent, program=PROGRAM, mount=MOUNT):
    flags, label = agent
    return flags + [label, str(program), str(mount)]


def job(args):
    return pd.make_plist(pd.parse_args(args))


def install(args):
    """install() into a scratch image as a user: chown does nothing, the summary line is dropped."""
    with mock.patch("os.chown"), contextlib.redirect_stdout(io.StringIO()):
        return pathlib.Path(pd.install(pd.parse_args(args)))


class ProbeDaemonTest(unittest.TestCase):
    def image(self):
        """A scratch mount that passes install()'s check, and a program to install into it."""
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        mount = pathlib.Path(tmp.name)
        (mount / "System/Library").mkdir(parents=True)
        program = mount / "windowlist"
        program.write_bytes(b"\0")
        return mount, program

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
        mount, program = self.image()
        paths = [install(argv(a, program, mount)) for a in (AQUA, LOGINWINDOW)]
        aqua, lw = (plistlib.loads(p.read_bytes()) for p in paths)
        logs = [mount / ("private" + j["StandardOutPath"]) for j in (aqua, lw)]
        self.assertTrue(all(log.is_file() and os.stat(log).st_mode & 0o777 == 0o666 for log in logs), logs)
        self.assertNotEqual(paths[0], paths[1])
        self.assertNotEqual(aqua["Label"], lw["Label"])
        self.assertTrue(lw["Label"].endswith("-lw"), lw["Label"])
        self.assertEqual(aqua["LimitLoadToSessionType"], ["Aqua"])
        self.assertEqual(lw["LimitLoadToSessionType"], ["LoginWindow"])
        self.assertNotEqual(aqua["StandardOutPath"], lw["StandardOutPath"])
        self.assertNotEqual(aqua["StandardErrorPath"], lw["StandardErrorPath"])

    def test_label_collision_is_refused(self):
        mount, program = self.image()
        label = AQUA[1]
        aqua = install(argv(AQUA, program, mount))
        before = aqua.read_bytes()
        # the same install again is fine (an image patch run twice)
        self.assertEqual(install(argv(AQUA, program, mount)), aqua)
        self.assertEqual(aqua.read_bytes(), before)
        # another session, both sessions, or a daemon under the Aqua agent's label would replace its plist or
        # write into its log
        for flags in (LOGINWINDOW[0], ["--agent"], []):
            with self.subTest(flags=flags):
                why = str(self.refusal(argv((flags, label), program, mount)))
                self.assertIn("%s is already an agent for Aqua" % label, why)
                self.assertEqual(label + "-lw" in why, flags == LOGINWINDOW[0], why)
        self.assertEqual(aqua.read_bytes(), before)
        self.assertEqual([p.name for p in (mount / "Library").rglob("*.plist")], [label + ".plist"])
        # and an agent under a daemon's label
        install(argv(([], "org.beringia.top"), program, mount))
        self.assertIn("org.beringia.top is already a daemon",
                      str(self.refusal(argv((["--aqua"], "org.beringia.top"), program, mount))))

    def refusal(self, args):
        with self.assertRaises(SystemExit) as refused:
            install(args)
        return refused.exception

    def test_session_and_interval_arguments(self):
        flags, label = AQUA
        self.assertEqual(job(argv((["--session", "Aqua"], label))), job(argv(AQUA)))
        for bad in (["--session", "Loginwindow"], ["--session"], ["--aqua", "--interval", "0"],
                    ["--aqua", "--interval", "2s"], ["--aqua", "--keepalive", "--interval", "2"],
                    ["--aqua", "--session", "LoginWindow"], ["--agent", "--aqua"]):
            with self.subTest(bad=bad):
                self.assertRaises(SystemExit, pd.parse_args, argv((bad, label)))


if __name__ == "__main__":
    unittest.main()
