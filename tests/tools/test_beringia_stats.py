#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/beringia/stats.py: macOS's iostat, vm_stat and sysctl lines into the JSON line a second that `beringia stats
--json` prints (beringia.exe's processor and memory cards). The sample lines have the formats of macOS's tools; they
are checked against 26.5.1's own output in a run (r0 plan 2026-12-14-gui-v1, K5)."""
import pathlib
import sys
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import stats  # noqa: E402

VM_HEADER = "Mach Virtual Memory Statistics: (page size of 4096 bytes)"
VM_COLS = ("    free   active   specul inactive throttle    wired  prgable   faults     copy    0fill reactive   purged "
           "file-backed anonymous cmprssed cmprssor  dcmprs   comprs  pageins  pageout  swapins swapouts")
VM_ROW = ("  100000   400000    20000   300000        0   230000    10000  9999999   111111  2222222      123      456 "
          "     500000    600000   200000   115000   12345   67890    11111       22        0        0")


class Paths(unittest.TestCase):
    def test_the_tools_are_where_macos_has_them(self):
        # 26.5.1 (run 20261214-044823): /usr/sbin/iostat; /usr/bin/iostat does not exist
        self.assertIn("/usr/sbin/iostat ", stats.GUEST)
        self.assertNotIn("/usr/bin/iostat", stats.GUEST)
        self.assertIn("/usr/bin/vm_stat ", stats.GUEST)
        self.assertIn("/usr/sbin/sysctl ", stats.GUEST)


class Parse(unittest.TestCase):
    def test_iostat_rows_by_header(self):
        s = stats.State()
        s.feed("I                 cpu    load average")
        s.feed("I    us sy id   1m   5m   15m")
        self.assertIsNone(s.feed("I    10  5 85  1.20 1.10 1.00"), "the first row is since boot: not a sample")
        out = s.feed("I    14  9 77  1.30 1.10 1.00")
        self.assertEqual((out["cpu_user"], out["cpu_system"]), (14.0, 9.0))

    def test_vm_stat_breakdown_like_activity_monitor(self):
        s = stats.State()
        for l in (VM_HEADER, VM_COLS, VM_ROW):
            s.feed("V " + l)
        m = s.memory()
        page = 4096
        self.assertEqual(m["mem_wired"], 230000 * page)
        self.assertEqual(m["mem_compressed"], 115000 * page)              # pages the compressor occupies
        self.assertEqual(m["mem_app"], (600000 - 10000) * page)           # anonymous less purgeable
        self.assertEqual(m["mem_cached"], (500000 + 10000) * page)        # file-backed and purgeable
        self.assertEqual(m["mem_used"], m["mem_app"] + m["mem_wired"] + m["mem_compressed"])

    def test_sysctl_pressure_and_swap(self):
        s = stats.State()
        s.feed("S kern.memorystatus_vm_pressure_level: 2")
        s.feed("S vm.swapusage: total = 1024.00M  used = 256.50M  free = 767.50M  (encrypted)")
        m = s.memory()
        self.assertEqual(m["pressure"], "warn")
        self.assertEqual(m["swap_used"], int(256.5 * 1024 * 1024))

    def test_a_sample_carries_the_latest_memory(self):
        s = stats.State()
        for l in ("I    us sy id   1m   5m   15m", "I    1 1 98 0 0 0"):
            s.feed(l)
        for l in (VM_HEADER, VM_COLS, VM_ROW):
            s.feed("V " + l)
        out = s.feed("I    20 10 70 0 0 0")
        self.assertEqual(out["mem_wired"], 230000 * 4096)
        self.assertEqual(out["cores"], [])
        self.assertIsNone(s.feed("garbage"))

    def test_unknown_values_are_absent_not_invented(self):
        s = stats.State()
        s.feed("I    us sy id")
        s.feed("I    1 1 98")
        out = s.feed("I    2 1 97")
        self.assertNotIn("mem_used", out)
        self.assertNotIn("pressure", out)



class Cores(unittest.TestCase):
    """Per-core load: each hosted CPU is a Linux thread on its own Linux CPU (beringia_host's linux_cpu= and ncpus=,
    native/linux/host/cpu.c:112-114) that sleeps while XNU idles (bh_idle, cpu.c:955; idle_poll_us 0, no poll):
    that Linux CPU's busy share is the core's load."""

    def setUp(self):
        import tempfile
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        params = self.root / "beringia_host" / "parameters"
        params.mkdir(parents=True)
        (params / "linux_cpu").write_text("1\n")
        (params / "ncpus").write_text("2\n")
        self.stat = self.root / "stat"

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, cpu1, cpu2):
        # user nice system idle iowait irq softirq steal guest guest_nice
        self.stat.write_text("cpu  9 9 9 9 9 9 9 9 0 0\ncpu0 5 0 5 90 0 0 0 0 0 0\n"
                             f"cpu1 {cpu1}\ncpu2 {cpu2}\ncpu3 1 0 1 98 0 0 0 0 0 0\nintr 1 2\n")

    def cores(self, instance=0):
        return stats.Cores(instance, stat=self.stat, modules=self.root)

    def test_the_hosted_cpus_busy_share_since_the_last_reading(self):
        c = self.cores()
        self.write("100 0 100 800 0 0 0 0 0 0", "0 0 0 1000 0 0 0 0 0 0")
        self.assertEqual(c.sample(), [], "the first reading has nothing to compare with")
        # cpu1: +30 user +10 system +60 idle; cpu2: +5 irq +95 idle +0 (iowait counts as idle)
        self.write("130 0 110 860 0 0 0 0 0 0", "0 0 0 1090 5 5 0 0 0 0")
        self.assertEqual(c.sample(), [40.0, 5.0])

    def test_no_run_no_cores(self):
        self.write("1 0 1 98 0 0 0 0 0 0", "1 0 1 98 0 0 0 0 0 0")
        c = self.cores(instance=1)          # beringia_host1 is not loaded
        self.assertEqual(c.sample(), [])
        self.assertEqual(c.sample(), [])


if __name__ == "__main__":
    unittest.main()
