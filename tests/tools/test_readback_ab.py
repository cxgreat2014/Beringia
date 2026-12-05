#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
from tools.debug.readback_ab import compare

SUMMARY = ("capture-probe: SUMMARY frames=%d complete=%d idle=0 blank=0 started=0 stopped=0 other=0 "
           "seed_changes=300 no_surface=0 lock_failed=0 avg_fps=%.1f best_fps=12.0 last_dirty=2 stoppedWithError=0\n")
XCM = ("2026-12-05 10:00:43.123456-0800 0x1 Error 0x0 139 0 WindowServer: (XnuCpuMetal) XCM PERF get_bytes "
       "n=%d mean=%.3f ms p50<private> p95<private> p99<private> max=30.000 ms "
       "bins=0,0,0,0,0,0,1,2,3,4,5,6,7,8,9,10\n")

def make_evidence(root, rate, get_bytes, readback):
    root.mkdir(parents=True, exist_ok=True)
    frames = int(rate * 60)          # idle=0, so rate == avg_fps
    (root / "probe2.log").write_text("capture-probe: pid=1 user=501 exe=x seconds=60 fps=120\n"
                                     + SUMMARY % (frames, frames, rate))
    (root / "xcm-perf.log").write_text(XCM % (100, get_bytes))
    (root / "gpud.log").write_text("[1] BUDGET readback n=10 mean=%.3f ms\n" % readback)
    return root

class ReadbackABTest(unittest.TestCase):
    def test_compare_reports_both_sides(self):
        with tempfile.TemporaryDirectory() as d:
            off = make_evidence(pathlib.Path(d) / "off", 9.0, 10.0, 9.5)
            on = make_evidence(pathlib.Path(d) / "on", 10.5, 8.0, 7.5)
            r = compare(off, on)
            self.assertAlmostEqual(r["off_rate"], 9.0)
            self.assertAlmostEqual(r["on_rate"], 10.5)
            self.assertAlmostEqual(r["off_get_bytes_ms"], 10.0)
            self.assertAlmostEqual(r["on_get_bytes_ms"], 8.0)
            self.assertAlmostEqual(r["off_readback_ms"], 9.5)
            self.assertAlmostEqual(r["on_readback_ms"], 7.5)

    def test_compare_reads_the_switch_state(self):
        with tempfile.TemporaryDirectory() as d:
            off = make_evidence(pathlib.Path(d) / "off", 9.0, 10.0, 9.5)
            on = make_evidence(pathlib.Path(d) / "on", 10.5, 8.0, 7.5)
            (off / "summary.txt").write_text("read_whole=0\n")
            (on / "summary.txt").write_text("read_whole=1\n")
            r = compare(off, on)
            self.assertEqual(r["off_read_whole"], 0)
            self.assertEqual(r["on_read_whole"], 1)

    def test_missing_files_degrade_to_none(self):
        with tempfile.TemporaryDirectory() as d:
            off = pathlib.Path(d) / "off"
            on = pathlib.Path(d) / "on"
            off.mkdir(); on.mkdir()
            r = compare(off, on)
            self.assertIsNone(r["off_rate"])
            self.assertIsNone(r["on_get_bytes_ms"])

if __name__ == "__main__":
    unittest.main()
