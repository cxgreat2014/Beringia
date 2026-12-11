#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/perf/spinsum.py: where the samples of a spindump report (heavy format) were taken.

A frame's line is its count, then the symbol; children are indented under it; kernel frames have a * before the
count. A sample belongs to the deepest frame it reached: a frame's own samples are its count less its children's.
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(os.path.dirname(HERE)), "tools", "perf", "spinsum.py")

REPORT = """Date/Time:        2026-12-11 12:00:21.471 -0800
Steps:            10 (1ms sampling interval (on-cpu only))

Process:          sleep [12]
Path:             /bin/sleep
Num samples:      10

  Thread 0x1    2 I/Os (1 MB)
  10  start + 1 (dyld + 100) [0x1000]
    6  dyld4::bind() + 2 (dyld + 200) [0x1100]
     *2  ??? (<85AA67AB> + 5) [0xffffff8000200010]
       *2  ??? (<85AA67AB> + 6) [0xffffff8000300010]
    4  main + 3 (sleep + 10) [0x2000]

  Binary Images:
           0x1000 -            0x1fff  dyld (1.0) <AAAA>  /usr/lib/dyld

Process:          launchd [1]
Num samples:      3

  Thread 0x2
  3  loop + 1 (launchd + 100) [0x5000]
   *3  ??? (<85AA67AB> + 5) [0xffffff8000200010]
"""


class Spinsum(unittest.TestCase):
    def run_tool(self, *args):
        with tempfile.NamedTemporaryFile("w", suffix=".txt") as f:
            f.write(REPORT)
            f.flush()
            r = subprocess.run([sys.executable, "-I", TOOL, f.name, *args], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout

    def test_a_sample_is_counted_where_it_was_taken(self):
        out = self.run_tool()
        self.assertIn("samples 13 (1 per ms on a CPU): kernel 5 (38.5%), user 8", out)
        self.assertRegex(out, r"10 +76\.9% +kernel +20% +sleep")
        self.assertRegex(out, r"3 +23\.1% +kernel 100% +launchd")
        # the kernel's own time is at the deepest kernel frame; the way in names the frames above it
        self.assertRegex(out, r"3 +60\.0% +0xffffff8000200010\n")
        self.assertRegex(out, r"2 +40\.0% +0xffffff8000300010\n")
        self.assertRegex(out, r"2 +40\.0% +0xffffff8000200010 > 0xffffff8000300010")
        # user time by binary and by function: start has none of its own
        self.assertRegex(out, r"4 +50\.0% +dyld\n")
        self.assertRegex(out, r"4 +50\.0% +sleep\n")
        self.assertRegex(out, r"4 +50\.0% +dyld +dyld4::bind\(\)")
        self.assertNotRegex(out, r"dyld +start")

    def test_one_process(self):
        out = self.run_tool("--proc", "launchd")
        self.assertIn("samples 3 (1 per ms on a CPU): kernel 3 (100.0%), user 0", out)
        self.assertNotIn("sleep", out)


if __name__ == "__main__":
    unittest.main()
