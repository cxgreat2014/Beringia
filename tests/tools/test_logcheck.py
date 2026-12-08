#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tests/e2e/logcheck.py: what counts as a service's crash in launchd's log, and what does not."""
import gzip
import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TOOL = os.path.join(ROOT, "tests", "e2e", "logcheck.py")


def entry(subsystem, message):
    return json.dumps({"timestamp": "2026-12-08T23:16:12.607000000Z", "process": "/sbin/launchd",
                       "subsystem": subsystem, "message": message})


class LogCheck(unittest.TestCase):
    def run_tool(self, lines, *watched):
        with tempfile.NamedTemporaryFile(suffix=".jsonl.gz", delete=False) as f:
            path = f.name
        self.addCleanup(os.unlink, path)
        with gzip.open(path, "wt") as f:
            f.write("\n".join(lines) + "\n")
        return subprocess.run([sys.executable, "-I", TOOL, path, *watched], capture_output=True, text=True)

    def test_a_crash_counts(self):
        r = self.run_tool([entry("gui/501/com.apple.Dock.agent [356]", "exited due to SIGSEGV | sent by exc handler[356], ran for 5000ms")],
                          "com.apple.dock")
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("watched com.apple.dock crashes 1 throttled 0", r.stdout)

    def test_launchd_ending_a_service_at_shutdown_is_not_a_crash(self):
        # run 20261209-080428: the log reached the shutdown, where launchd ended 408 services with SIGKILL, Dock among them
        lines = [entry("gui/501/com.apple.Dock.agent [356]", "Successfully spawned Dock[356] because non-ipc demand"),
                 entry("gui/501/com.apple.Dock.agent [356]",
                       "exited due to SIGKILL | sent by launchd[1] during system shutdown, ran for 672561ms"),
                 entry("gui/501/com.apple.Finder [363]", "exited due to SIGTERM | sent by launchd[1] during system shutdown, ran for 673000ms")]
        r = self.run_tool(lines, "com.apple.dock", "com.apple.finder")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("watched com.apple.dock crashes 0 throttled 0", r.stdout)
        self.assertIn("watched com.apple.finder crashes 0 throttled 0", r.stdout)
        self.assertNotIn("crashes com.apple.Dock.agent", r.stdout)

    def test_a_crash_before_the_shutdown_still_counts_beside_it(self):
        lines = [entry("gui/501/com.apple.Dock.agent [356]", "exited due to SIGABRT | sent by Dock[356], ran for 900ms"),
                 entry("gui/501/com.apple.Dock.agent [401]",
                       "exited due to SIGKILL | sent by launchd[1] during system shutdown, ran for 672561ms")]
        r = self.run_tool(lines, "com.apple.dock")
        self.assertEqual(r.returncode, 1)
        self.assertIn("watched com.apple.dock crashes 1 throttled 0", r.stdout)

    def test_a_kill_by_launchd_outside_a_shutdown_counts(self):
        r = self.run_tool([entry("gui/501/com.apple.Dock.agent [356]", "exited due to SIGKILL | sent by launchd[1], ran for 100ms")],
                          "com.apple.dock")
        self.assertEqual(r.returncode, 1)


if __name__ == "__main__":
    unittest.main()
