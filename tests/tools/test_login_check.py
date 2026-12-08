#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/debug/login_check.py on made-up unified logs shaped like the cold and warm runs of the record
(docs/research/2026-12-08-first-login-black-screen.md)."""
import gzip
import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TOOL = os.path.join(ROOT, "tools", "debug", "login_check.py")
T0 = 1796631495.0


def line(boot, t, process, message):
    import datetime
    ts = datetime.datetime.utcfromtimestamp(T0 + t).strftime("%Y-%m-%dT%H:%M:%S.%f") + "000Z"
    return json.dumps({"timestamp": ts, "boot_uuid": boot, "process": process, "message": message})


def boot_lines(boot, session=None, dock=None, new_user=False, filler=1200):
    out = [line(boot, 0.0, "/sbin/launchd", "hello, launchd")]
    out += [line(boot, 1 + i * 0.001, "/usr/libexec/trustd", "SecKeyVerifySignature") for i in range(filler)]
    if session is not None:
        out.append(line(boot, session, "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow",
                        "SASetSessionState: enter"))
        out.append(line(boot, session + 30, "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow",
                        "SASetSessionState: enter"))	# the second one of a login (signalSessionReady) is not the start
    if new_user:
        out.append(line(boot, (session or 0) + 1.3, "/System/Library/CoreServices/UserAccountUpdater",
                        "Previous OS Build: nil, was newUser: true"))
    if dock is not None:
        out.append(line(boot, dock, "/sbin/launchd", "Successfully spawned Dock[359] because non-ipc demand"))
    return out


class LoginCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def run_tool(self, lines, *args, as_run_dir=False):
        d = os.path.join(self.tmp.name, "run")
        os.makedirs(os.path.join(d, "macos-logs"), exist_ok=True)
        path = os.path.join(d, "macos-logs", "unifiedlog.jsonl.gz")
        with gzip.open(path, "wt") as f:
            f.write("\n".join(lines) + "\n")
        return subprocess.run([sys.executable, "-I", TOOL, *args, d if as_run_dir else path], capture_output=True, text=True)

    def test_a_run_on_the_warm_image_passes(self):
        # run 20261209-074641: session 18.32, Dock 22.08
        r = self.run_tool(boot_lines("WARM", session=18.32, dock=22.08), as_run_dir=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertRegex(r.stdout, r"(?m)^one-boot +ok: 1 boot")
        self.assertRegex(r.stdout, r"(?m)^not-new +ok")
        self.assertRegex(r.stdout, r"(?m)^dock +ok: Dock 3\.76 s after the session began")

    def test_a_first_login_fails_twice(self):
        # run 20261208-032948: session 28.30, UserAccountUpdater for a new user, Dock 57.11
        r = self.run_tool(boot_lines("COLD", session=28.30, dock=57.11, new_user=True))
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^not-new +FAIL: UserAccountUpdater says")
        self.assertRegex(r.stdout, r"(?m)^dock +FAIL: Dock 28\.81 s after the session began \(limit 10 s\)")
        self.assertRegex(r.stdout, r"(?m)^one-boot +ok")

    def test_the_golden_images_own_boot_left_in_the_log_fails(self):
        lines = boot_lines("WARMUP", session=28.0, dock=57.0, new_user=True) + boot_lines("RUN", session=18.0, dock=19.0)
        r = self.run_tool(lines)
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^one-boot +FAIL: 2 boot\(s\) in the log")
        # judged on the last boot, the run's own
        self.assertRegex(r.stdout, r"(?m)^not-new +ok")
        self.assertRegex(r.stdout, r"(?m)^dock +ok: Dock 1\.00 s")

    def test_a_few_stray_lines_of_another_boot_are_not_a_boot(self):
        lines = [line("STRAY", 0, "/sbin/launchd", "x")] * 5 + boot_lines("RUN", session=18.0, dock=19.0)
        self.assertEqual(self.run_tool(lines).returncode, 0)

    def test_dock_never_spawned(self):
        r = self.run_tool(boot_lines("RUN", session=18.0))
        self.assertEqual(r.returncode, 1)
        self.assertRegex(r.stdout, r"(?m)^dock +FAIL: launchd never spawned Dock")

    def test_the_limit_is_an_option(self):
        lines = boot_lines("RUN", session=18.0, dock=24.0)
        self.assertEqual(self.run_tool(lines).returncode, 0)
        r = self.run_tool(lines, "--max-dock", "5")
        self.assertEqual(r.returncode, 1)
        self.assertIn("(limit 5 s)", r.stdout)

    def test_no_login_at_all_is_not_a_verdict(self):
        r = self.run_tool(boot_lines("RUN"))
        self.assertEqual(r.returncode, 2)
        self.assertIn("no login", r.stderr)

    def test_a_missing_log(self):
        r = subprocess.run([sys.executable, "-I", TOOL, os.path.join(self.tmp.name, "nowhere")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        self.assertNotIn("Traceback", r.stderr)


if __name__ == "__main__":
    unittest.main()
