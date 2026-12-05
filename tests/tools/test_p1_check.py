#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
sys.path.insert(0, str(repo / "tests/gpu"))
from p1_check import check_evidence

PASS_A = """capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=31 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=aa dirty=1 lock=0
capture-probe: SUMMARY frames=3333 complete=3311 idle=22 blank=0 started=0 stopped=0 other=0 seed_changes=2442 no_surface=22 lock_failed=0 avg_fps=55.4 best_fps=111.9 last_dirty=1 stoppedWithError=0
"""

TIMEOUT_A = """capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=30 owner='redwindow' title='' 640x400
capture-probe: startCapture failed: timed out after 2 attempts
"""

SLOW_B = """capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=39 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=bb dirty=1 lock=0
capture-probe: SUMMARY frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404 no_surface=0 lock_failed=0 avg_fps=13.4 best_fps=18.2 last_dirty=2 stoppedWithError=0
"""

EVENTS = "redwindow: resized to 800x500 at 45s;redwindow: shown (ordered front) at 60s;redwindow: closed at 85s;\n"

def write_evidence(root, a, b):
    root.mkdir(parents=True, exist_ok=True)
    (root / "probe1.log").write_text(a)
    (root / "probe2.log").write_text(b)
    (root / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\n")

class P1CheckTest(unittest.TestCase):
    def test_both_phases_pass(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PASS", reasons)

    def test_phase_a_timeout_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, TIMEOUT_A, PASS_A)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("phase A" in r and "timed out" in r for r in reasons))

    def test_low_rate_is_pending_with_the_measured_number(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, SLOW_B)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("13.4" in r or "13.3" in r for r in reasons))

    def test_missing_log_is_pending_not_a_traceback(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            ev.mkdir()
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("probe1.log" in r for r in reasons))

if __name__ == "__main__":
    unittest.main()
