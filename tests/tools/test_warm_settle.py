#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/warm_settle.py: when a booted macOS counts as settled, from the loader's per-CPU lines."""
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TOOL = os.path.join(ROOT, "tools", "disk", "warm_settle.py")
spec = importlib.util.spec_from_file_location("warm_settle", TOOL)
ws = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ws)


def lines(*wins, prefix="xnu: "):
    out = []
    for w in wins:
        for cpu, idle in enumerate(w):
            out.append("%scpu %d: 30.0 s, idle %.1f%% (412/s), timer 1150/s, ipi 38/s, irq 152/s, yield 0/s, other 9/s"
                       % (prefix, cpu, idle))
    return out


class Windows(unittest.TestCase):
    def test_groups_by_repeat_of_a_cpu(self):
        w = ws.windows(lines([10, 20, 30, 40], [90, 91, 92, 93]))
        self.assertEqual(w, [{0: 10.0, 1: 20.0, 2: 30.0, 3: 40.0}, {0: 90.0, 1: 91.0, 2: 92.0, 3: 93.0}])

    def test_other_lines_and_kernel_log_prefix_are_fine(self):
        text = ["[14073.1] beringia: " + s for s in lines([88, 89])] + ["xnu: handling, all CPUs, 30.0 s: timer 1 calls"]
        self.assertEqual(ws.windows(text), [{0: 88.0, 1: 89.0}])

    def test_real_line_of_a_run(self):
        # run 20261208-021740, trace.txt
        s = "xnu: cpu 0: 30.0 s, idle 23.8% (348/s), timer 1641/s (later 1/s), ipi 1003/s, irq 1366/s, yield 0/s, other 1328/s"
        self.assertEqual(ws.windows([s]), [{0: 23.8}])


class Settled(unittest.TestCase):
    def test_two_quiet_windows(self):
        self.assertTrue(ws.settled(ws.windows(lines([0, 0, 0, 0], [90, 91, 92, 93], [86, 95, 97, 85])), 85, 2))

    def test_one_busy_cpu_in_the_last_window(self):
        self.assertFalse(ws.settled(ws.windows(lines([90, 91, 92, 93], [86, 95, 97, 84.9])), 85, 2))

    def test_quiet_then_busy_then_quiet_needs_two_in_a_row(self):
        self.assertFalse(ws.settled(ws.windows(lines([90, 90], [10, 90], [90, 90])), 85, 2))

    def test_too_few_windows(self):
        self.assertFalse(ws.settled(ws.windows(lines([99, 99, 99, 99])), 85, 2))
        self.assertFalse(ws.settled([], 85, 2))

    def test_a_window_cut_short_is_not_judged(self):
        # the log read mid-interval: the last window has two of four CPUs
        text = lines([90, 90, 90, 90], [91, 91, 91, 91]) + lines([0, 0])
        self.assertTrue(ws.settled(ws.windows(text), 85, 2))
        text = lines([90, 90, 90, 90], [10, 91, 91, 91]) + lines([99, 99])
        self.assertFalse(ws.settled(ws.windows(text), 85, 2))

    def test_the_first_boot_of_the_record_is_not_settled(self):
        # docs/research/2026-12-08-first-login-black-screen.md section 6, run 20261208-032948, CPU 0-3 per window
        cold = [[23.9, 30.4, 32.9, 32.0], [11.0, 12.3, 14.4, 16.7], [0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0],
                [0.2, 0.3, 0.3, 0.3], [0, 0, 0, 0], [21.1, 23.9, 24.1, 26.3], [29.8, 33.1, 39.4, 42.7],
                [43.4, 46.8, 49.9, 50.0], [32.5, 35.6, 38.9, 41.5], [48.5, 51.7, 53.1, 55.4], [41.4, 45.4, 46.2, 43.3]]
        self.assertFalse(ws.settled(ws.windows(lines(*cold)), 85, 2))


class Cli(unittest.TestCase):
    def run_tool(self, text, *args):
        with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as f:
            f.write("\n".join(text) + "\n")
        try:
            return subprocess.run([sys.executable, "-I", TOOL, *args, f.name], capture_output=True, text=True)
        finally:
            os.unlink(f.name)

    def test_exit_status_and_report(self):
        r = self.run_tool(lines([90, 91], [92, 93]))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("window 2: 2 CPUs, idle 92.0-93.0%", r.stdout)
        self.assertIn("settled", r.stdout)
        r = self.run_tool(lines([90, 91], [92, 3]))
        self.assertEqual(r.returncode, 1)
        self.assertIn("not settled", r.stdout)

    def test_threshold_and_count_options(self):
        r = self.run_tool(lines([50, 60], [55, 65], [52, 70]), "--min-idle", "50", "--windows", "3")
        self.assertEqual(r.returncode, 0, r.stdout)
        r = self.run_tool(lines([50, 60], [55, 65], [49, 70]), "--min-idle", "50", "--windows", "3")
        self.assertEqual(r.returncode, 1)

    def test_no_lines(self):
        self.assertEqual(self.run_tool(["nothing here"]).returncode, 1)

    def test_a_missing_file_is_a_message_not_a_traceback(self):
        r = subprocess.run([sys.executable, "-I", TOOL, "/nonexistent/trace.txt"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        self.assertIn("/nonexistent/trace.txt", r.stderr)
        self.assertNotIn("Traceback", r.stderr)


if __name__ == "__main__":
    unittest.main()
