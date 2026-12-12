# SPDX-License-Identifier: GPL-2.0-only
"""A stackshot's waiting CPUs yield to the host (patches/xnu/hosted/0072): every hosted CPU spinning with interrupts
off froze a CPU in a disk host call, whose completion is a Linux interrupt, and the Linux watchdog panicked WSL
(2026-12-12 20:21 and 20:25: all CPUs in stackshot_aux_cpu_entry and mp_kdp_enter, one in host call 34)."""
import os
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PATCH = "hosted/0072-a-stackshot-s-waiting-cpus-yield-to-the-host.patch"


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


class TheKernel(unittest.TestCase):
    def setUp(self):
        self.patch = read("patches/xnu/" + PATCH)

    def test_the_patch_is_in_the_series(self):
        series = [l.strip() for l in read("patches/xnu/series").splitlines() if l.strip() and not l.startswith("#")]
        self.assertIn(PATCH, series)

    def test_one_helper_yields_every_1024_turns(self):
        self.assertIn("+beringia_spin_yield(unsigned int *spins)", self.patch)
        self.assertIn("+\tif (beringia_hosted() && (++*spins % 1024) == 0) {", self.patch)

    def test_the_debugger_entry_waits_yield_and_the_parked_cpus_still_do(self):
        self.assertEqual(self.patch.count("+\t\t\tberingia_spin_yield(&beringia_spins);\n")
                         + self.patch.count("+\t\t\t\tberingia_spin_yield(&beringia_spins);\n")
                         + self.patch.count("+\t\tberingia_spin_yield(&beringia_spins);\n"), 3)

    def test_the_stackshot_loop_wait_yields_on_x86(self):
        self.assertIn("+#define loop_wait_noguard() { __builtin_ia32_pause(); "
                      "beringia_spin_yield(&beringia_stackshot_spins[cpu_number()]); }", self.patch)


class TheEndToEndTest(unittest.TestCase):
    def test_it_takes_stackshots_during_raw_disk_reads(self):
        text = read("tests/e2e/chrome-desktop.sh")
        self.assertIn("res stackshot-survives PASS", text)
        self.assertIn("dd if=/dev/rdisk0", text)
        self.assertIn("/usr/sbin/spindump -notarget", text)


if __name__ == "__main__":
    unittest.main()
