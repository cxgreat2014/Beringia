# SPDX-License-Identifier: GPL-2.0-only
"""tools/beringia/phases.py: a phase is printed when its signal is seen, once, in order, and never otherwise."""
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
PHASES_PY = ROOT / "tools" / "beringia" / "phases.py"
BOTH = "beringia_host 1 0 - Live 0x0\nberingia_xnu 1 0 - Live 0x0\n"


class Phases(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = pathlib.Path(self.tmp.name)
        self.modules = self.dir / "modules"
        self.modules.write_text(BOTH)
        self.guest = self.dir / "guest.sh"
        self.set_stats("beringia-chan", "open 0 hung_up 0 resets_guest 0 dropped 0 guest_calls 1")

    def set_stats(self, dev, line):
        d = self.dir / "sys" / "class" / "misc" / dev
        d.mkdir(parents=True, exist_ok=True)
        (d / "stats").write_text(line + "\n")

    def run_phases(self, guest, timeout="20", instance=None):
        self.guest.write_text("#!/bin/sh\n" + guest)
        self.guest.chmod(0o755)
        env = {"PATH": os.environ["PATH"], "BERINGIA_PROC_MODULES": str(self.modules),
               "BERINGIA_SYSFS": str(self.dir / "sys"), "BERINGIA_PHASES_EXEC": str(self.guest), "D": str(self.dir)}
        argv = [sys.executable, "-I", str(PHASES_PY), "--timeout", timeout] + (["-i", instance] if instance else [])
        r = subprocess.run(argv, env=env, capture_output=True, text=True, timeout=60)
        lines = [line.split() for line in r.stdout.splitlines()]
        for line in lines:
            self.assertEqual(line[0], "BERINGIA_PHASE")
            float(line[3])
        return r.returncode, [(line[1], line[2]) for line in lines], r.stdout

    def test_every_phase_in_order_when_each_signal_comes(self):
        rc, got, _ = self.run_phases("for p in kernel windowserver login desktop; do echo $p; sleep 0.1; done\n")
        self.assertEqual(rc, 0)
        self.assertEqual(got, [(p, "done") for p in ("modules", "kernel", "windowserver", "login", "desktop")])

    def test_a_phase_without_its_signal_is_not_printed_and_fails_at_the_timeout(self):
        rc, got, out = self.run_phases("echo kernel; echo windowserver; sleep 30\n", timeout="1.5")
        self.assertEqual(rc, 1)
        self.assertEqual(got, [("modules", "done"), ("kernel", "done"), ("windowserver", "done"), ("login", "failed")])
        self.assertIn("not reached within 1.5 s", out)

    def test_no_modules_no_phase(self):
        self.modules.write_text("beringia_host 1 0 - Live 0x0\nnvme 1 0 - Live 0x0\n")
        rc, got, _ = self.run_phases("echo kernel; echo windowserver; echo login; echo desktop\n", timeout="1")
        self.assertEqual((rc, got), (1, [("modules", "failed")]))

    def test_a_channel_that_does_not_answer_yet_is_asked_again(self):
        rc, got, _ = self.run_phases(
            'n=$(cat "$D/n" 2> /dev/null || echo 0); echo $((n + 1)) > "$D/n"\n'
            '[ "$n" -ge 2 ] || exit 1\n'
            "echo kernel; echo windowserver; echo login; echo desktop\n")
        self.assertEqual(rc, 0)
        self.assertEqual([p for p, _ in got], ["modules", "kernel", "windowserver", "login", "desktop"])
        self.assertEqual((self.dir / "n").read_text().strip(), "3")

    def test_a_broken_channel_does_not_print_a_phase_twice(self):
        rc, got, _ = self.run_phases(
            'if [ ! -e "$D/once" ]; then touch "$D/once"; echo kernel; echo windowserver; exit 1; fi\n'
            "echo kernel; echo windowserver; echo login; echo desktop\n")
        self.assertEqual(rc, 0)
        self.assertEqual(got, [(p, "done") for p in ("modules", "kernel", "windowserver", "login", "desktop")])

    def test_only_the_next_phase_counts(self):
        rc, got, _ = self.run_phases("echo desktop; echo noise; echo kernel; echo login; sleep 30\n", timeout="1.5")
        self.assertEqual(rc, 1)
        self.assertEqual(got, [("modules", "done"), ("kernel", "done"), ("windowserver", "failed")])

    def test_the_run_ending_is_said(self):
        rc, got, out = self.run_phases('echo kernel; sleep 0.3; : > "$BERINGIA_PROC_MODULES"; sleep 30\n')
        self.assertEqual(rc, 2)
        self.assertEqual(got, [("modules", "done"), ("kernel", "done"), ("windowserver", "failed")])
        self.assertIn("the run ended", out)

    def test_a_halted_xnu_is_said(self):
        state = self.dir / "sys" / "module" / "beringia_xnu" / "parameters"
        state.mkdir(parents=True)
        (state / "state").write_text("halted\n")
        rc, got, out = self.run_phases("sleep 30\n")
        self.assertEqual((rc, got), (2, [("modules", "done"), ("kernel", "failed")]))
        self.assertIn("XNU halted", out)

    def test_the_kernel_is_seen_from_the_channels_driver_not_asked_of_macos(self):
        for line in ("open 0 hung_up 0 resets_guest 0 dropped 0 guest_calls 0", "open 0 hung_up 0 dropped 0", ""):
            self.set_stats("beringia-chan", line)
            rc, got, _ = self.run_phases('touch "$D/asked"; echo windowserver; echo login; echo desktop\n', timeout="1")
            self.assertEqual((rc, got), (1, [("modules", "done"), ("kernel", "failed")]), line)
            self.assertFalse((self.dir / "asked").exists(), "macOS was asked before its kernel was seen")

    def test_another_instance_has_its_own_modules_and_channel(self):
        rc, got, _ = self.run_phases("echo windowserver\n", timeout="1", instance="1")
        self.assertEqual((rc, got), (1, [("modules", "failed")]))
        self.modules.write_text("beringia_host1 1 0 - Live 0x0\nberingia_xnu1 1 0 - Live 0x0\n")
        rc, got, _ = self.run_phases("echo windowserver\n", timeout="1", instance="1")
        self.assertEqual((rc, got), (1, [("modules", "done"), ("kernel", "failed")]))
        self.set_stats("beringia-chan1", "open 0 guest_calls 3")
        rc, got, _ = self.run_phases("echo kernel; echo windowserver; echo login; echo desktop\n", instance="1")
        self.assertEqual(rc, 0)


if __name__ == "__main__":
    unittest.main()
