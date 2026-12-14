#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""A run whose XNU panicked is not a clean halt: beringia_panicked (scripts/lib/env.sh) finds this instance's
"XNU PANIC" line after this run's begin marker, and stop.sh and every clean-halt check ask it. A panic leaves the
loader's state "halted" as XNU's own halt does, so "halted" alone once passed run 20261207-124923, which panicked at
boot (tests/e2e/chrome-desktop.sh read stop.sh's "shut down and halted (launchd's path)").

    python3 tests/tools/test_halt_report.py -v
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from scripts_lib_copy import copy_scripts_lib  # noqa: E402

# Kernel log lines as the loader and boot.sh write them (native/linux/loader/hostcalls.c console_line, scripts/run/boot.sh's marker).
BEGIN = "[  900.000001] {p} run 20261207-000000 begins"
BOOTED = "[  931.748536] {p} xnu0: apfs_vfsop_mount: BeringiaSystem mounted"
PANIC_MSG = "[  932.157188] {p} xnu1: panic(cpu 1 caller 0xffffff8000000000):  initproc failed to start"
PANIC = "[  932.170806] {p} XNU PANIC on cpu 1: panic"
HALT = "[  990.000000] {p} xnu: halt (0): the run ended itself"


def log(*lines, prefix="beringia:", crlf=False):
    end = "\r\n" if crlf else "\n"
    return end.join(l.format(p=prefix) for l in lines) + end


def panicked(text, instance=None):
    """beringia_panicked on a log file with TEXT, from a copy of scripts/lib without this machine's local.env."""
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        copy_scripts_lib(root)
        f = root / "kernel.log"
        f.write_bytes(text.encode())
        env = [f"HOME={os.environ.get('HOME', tmp)}", f"BERINGIA_ROOT={root}"]
        if instance is not None:
            env.append(f"BERINGIA_INSTANCE={instance}")
        r = subprocess.run(["env", "-i", *env, shutil.which("bash") or "/bin/bash", "-c",
                            f'. "$BERINGIA_ROOT/scripts/lib/env.sh"; beringia_panicked "{f}"; echo $?'],
                           capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        raise AssertionError(f"bash rc={r.returncode}: {r.stderr}")
    return r.stdout.strip() == "0"


class PanickedTest(unittest.TestCase):
    def test_a_panic_in_this_run(self):
        self.assertTrue(panicked(log(BEGIN, BOOTED, PANIC_MSG, PANIC)))

    def test_a_clean_run(self):
        self.assertFalse(panicked(log(BEGIN, BOOTED, HALT)))

    def test_xnus_own_panic_text_is_not_the_loaders_line(self):
        # XNU's console says panic( before the loader's line; only the loader's line means the run ended in a panic
        self.assertFalse(panicked(log(BEGIN, PANIC_MSG, HALT)))

    def test_a_console_copy_with_cr_line_ends(self):
        self.assertTrue(panicked(log(BEGIN, PANIC_MSG, PANIC, crlf=True)))
        self.assertFalse(panicked(log(BEGIN, PANIC, BEGIN, HALT, crlf=True)))

    def test_an_earlier_run_of_this_instance_does_not_count(self):
        # the kernel log is kept when another instance runs: the last begin marker starts this run
        self.assertFalse(panicked(log(BEGIN, PANIC, BEGIN, BOOTED, HALT)))
        self.assertTrue(panicked(log(BEGIN, HALT, BEGIN, PANIC)))

    def test_no_marker_counts_the_whole_log(self):
        self.assertTrue(panicked(log(BOOTED, PANIC)))

    def test_the_other_instance_panic_is_its_own(self):
        other = log(BEGIN, PANIC_MSG, PANIC, prefix="beringia1:")
        mine = log(BEGIN, BOOTED, HALT)
        self.assertFalse(panicked(mine + other))
        self.assertTrue(panicked(mine + other, instance=1))
        self.assertFalse(panicked(log(BEGIN, BOOTED, HALT, prefix="beringia1:") + log(BEGIN, PANIC), instance=1))

    def test_no_log(self):
        self.assertFalse(panicked(""))


class CleanHaltChecksTest(unittest.TestCase):
    """Every clean-halt check and stop.sh's own report ask beringia_panicked; none trusts "halted" alone."""

    def test_every_clean_halt_check_asks(self):
        out = subprocess.run(["git", "-C", str(REPO), "grep", "-l", "-E", "res clean-halt PASS", "--", "tests", "gpu",
                              "scripts"], capture_output=True, text=True).stdout.split()
        self.assertTrue(out, "no clean-halt check found")
        for f in out:
            text = (REPO / f).read_text()
            self.assertIn("beringia_panicked", text, f"{f}: its clean-halt check does not look for a panic")

    def test_stop_reports_a_panic(self):
        text = (REPO / "scripts/run/stop.sh").read_text()
        self.assertIn("beringia_panicked", text)
        self.assertLess(text.index("if beringia_panicked"), text.index('echo "XNU shut down and halted'),
                        "stop.sh says 'shut down and halted' before it has looked for a panic")


if __name__ == "__main__":
    unittest.main()
