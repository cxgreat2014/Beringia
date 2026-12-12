#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
sys.path.insert(0, str(repo / "tests/acceptance"))
from display_check import check_evidence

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

REDWINDOW_LOG = ("redwindow: resized to 800x500 at 45s\n"
                 "redwindow: hidden (ordered out) at 55s\n"
                 "redwindow: shown (ordered front) at 60s\n"
                 "redwindow: closed at 85s\n")

TCCD_FAILED = 'Password:Could not find service "com.apple.tccd" in domain for system\n'

def write_evidence(root, a, b, redwindow_log=REDWINDOW_LOG, tccd=""):
    root.mkdir(parents=True, exist_ok=True)
    (root / "probe1.log").write_text(a)
    (root / "probe2.log").write_text(b)
    (root / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\n")
    (root / "tccd-restart.log").write_text(tccd)
    if redwindow_log is not None:
        (root / "redwindow.log").write_text(redwindow_log)

class DisplayCheckTest(unittest.TestCase):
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

    def test_failed_tccd_restart_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A, tccd=TCCD_FAILED)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("tccd restart failed" in r and "Could not find service" in r
                                for r in reasons))

    def test_missing_tccd_restart_log_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A)
            (ev / "tccd-restart.log").unlink()
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("tccd-restart.log missing" in r for r in reasons))

    def test_redwindow_log_without_hidden_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            without_hidden = ("redwindow: resized to 800x500 at 45s\n"
                              "redwindow: shown (ordered front) at 60s\n"
                              "redwindow: closed at 85s\n")
            write_evidence(ev, PASS_A, PASS_A, redwindow_log=without_hidden)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("window events missing" in r for r in reasons))

    def test_summary_events_used_when_redwindow_log_is_absent(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A, redwindow_log=None)
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PASS", reasons)

    def test_marker_one_overrides_a_failed_log(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A)
            (ev / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\ntccd_restarted=1\n")
            (ev / "tccd-restart.log").write_text("Could not find service\n")
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PASS", reasons)

    def test_marker_zero_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A)
            (ev / "summary.txt").write_text("redwindow_events=" + EVENTS.strip() + "\ntccd_restarted=0\n")
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("tccd restart failed (marker)" in r for r in reasons))

    def test_unchanged_tccd_pid_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A, tccd="before=140308 after=140308\n")
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("tccd did not restart" in r and "140308" in r
                                for r in reasons))

    def test_changed_tccd_pid_passes_without_marker(self):
        with tempfile.TemporaryDirectory() as d:
            ev = pathlib.Path(d) / "ev"
            write_evidence(ev, PASS_A, PASS_A, tccd="before=140308 after=140999\n")
            verdict, reasons = check_evidence(ev)
            self.assertEqual(verdict, "PASS", reasons)

if __name__ == "__main__":
    unittest.main()
