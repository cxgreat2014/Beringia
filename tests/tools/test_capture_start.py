#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The capture-start retry state machine, built with the system cc and run on Linux."""
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]


class CaptureStartTest(unittest.TestCase):
    def test_retries_timeouts_only(self):
        with tempfile.TemporaryDirectory() as d:
            tmp = pathlib.Path(d)
            exe = tmp / "capture_start_test"
            subprocess.run(
                ["cc", "-std=c99", "-Wall", "-Wextra", "-Werror",
                 "-I", str(REPO / "tools/macos"),
                 str(REPO / "tools/macos/capture-start.c"),
                 str(REPO / "tests/tools/capture_start_test.c"),
                 "-o", str(exe)],
                check=True)
            p = subprocess.run([str(exe)], text=True, capture_output=True)
            self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
            self.assertIn("ok 1 timeout", p.stdout)
            self.assertIn("ok 2 timeout", p.stdout)
            self.assertIn("ok 3 error", p.stdout)
            self.assertIn("ok 4 zero", p.stdout)


if __name__ == "__main__":
    unittest.main()
