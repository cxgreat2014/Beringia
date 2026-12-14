#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/beringia/logs.py: the lines of a run's console.log the window's log card shows."""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import logs  # noqa: E402

CONSOLE = """[ 8239.40] beringia: xnu0: host timer fire 9 cpu 0
[ 8239.41] beringia: xnu0: forwarded 5 irqs (vec 237; cpu 0 was at kernel 0xffffff802054e608)
[ 8239.42] systemd-journald[43]: /dev/kmsg buffer overrun, some messages lost.
[ 8239.44] beringia: xnu0: IONVRAM.cpp:start:1447 - ...
[ 8239.45] beringia: xnu0: panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed
"""


class Lines(unittest.TestCase):
    def test_keeps_macos_lines_without_the_prefix_and_drops_noise(self):
        out = [l for l in (logs.clean(x) for x in CONSOLE.splitlines()) if l]
        self.assertEqual(out, ["IONVRAM.cpp:start:1447 - ...",
                               "panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed"])

    def test_last_prints_the_newest_runs_tail_as_json(self):
        with tempfile.TemporaryDirectory() as d:
            for run, text in (("20261214-030000", "[1] beringia: xnu0: old\n"), ("20261214-040000", CONSOLE)):
                os.makedirs(os.path.join(d, run))
                with open(os.path.join(d, run, "console.log"), "w") as f:
                    f.write(text)
            r = subprocess.run([sys.executable, "-I", str(REPO / "tools/beringia/logs.py"), "--runs", d, "--last", "-n", "1"],
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            lines = [json.loads(l) for l in r.stdout.splitlines()]
            self.assertEqual(lines, [{"run_id": "20261214-040000",
                                      "line": "panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed"}])


if __name__ == "__main__":
    unittest.main()
