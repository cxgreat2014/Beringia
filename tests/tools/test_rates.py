#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from tools.debug.rates import parse_probe, parse_gpud, parse_window, rates

PROBE_B = """capture-probe: pid=2346 user=501 exe=/usr/local/libexec/beringia/capture-probe seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=39 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=b4d58dcc94e7f85e dirty=1 lock=0
capture-probe: t=1755000001s fps=13.4 frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404
capture-probe: SUMMARY frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404 no_surface=0 lock_failed=0 avg_fps=13.4 best_fps=18.2 last_dirty=2 stoppedWithError=0
"""

PROBE_TIMEOUT = """capture-probe: pid=485 user=501 exe=/usr/local/libexec/beringia/capture-probe seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=30 owner='redwindow' title='' 640x400
capture-probe: startCapture timed out
"""

# Phase B hid the window: capture-probe prints last_dirty=-1 when it never saw a dirty sample.
PROBE_HIDDEN = """capture-probe: SUMMARY frames=725 complete=458 idle=267 blank=0 started=0 stopped=0 other=0 seed_changes=258 no_surface=267 lock_failed=0 avg_fps=12.0 best_fps=109.7 last_dirty=-1 stoppedWithError=0
"""

GPUD = """[683467] ring 1 (display): 5523 sent, 5523 answers, 5523 shown, 0 unknown, 0 dropped, 0 bad
[683467] BUDGET display_process n=11 mean=1.275 ms p50<=0.750 ms p95<=6.944 ms p99<=6.944 ms max=6.820 ms
"""

GPUD_READBACK = ("[1] BUDGET display_process n=7 mean=0.935 ms p50<=0.750 ms\n"
                 "[1] BUDGET readback n=120 mean=8.734 ms p50<=6.944 ms p95<=33.333 ms max=42.1 ms bins=0,0,0,0,0,0,1,2,3,4,5,6,7,8,9,10\n")

GPUD_READBACK_MULTI = ("[100] BUDGET readback n=10 mean=9.0 ms p50<=1 ms\n"
                       "[100] BUDGET readback n=10 mean=9.2 ms p50<=1 ms\n"
                       "[200] BUDGET readback n=1 mean=2.0 ms p50<=1 ms\n")

VIEWER = "beringia-viewer: 6492 frames in 1009.2 s: 6.4 fps; per look 0.09 ms (0.4% of the tiles changed)\n"
# crates/windows/src/fps.rs's end line, after its per-second lines (--fps)
WINDOW = ("beringia-windows: section WSL\\x\\wslg\\beringia-vail2, instance 0, view only\n"
          "beringia-windows: 41.0 fps\nberingia-windows: 2531 frames in 66.0 s: 38.3 fps\n"
          "beringia-windows: summary created=0 rebuilt=0 evicted=0 rejected=0 closed=0 acks=2531\n")

class RatesTest(unittest.TestCase):
    def test_probe_summary_and_derived_rate(self):
        p = parse_probe(PROBE_B)
        self.assertEqual(p["seconds"], 60)
        self.assertEqual(p["summary"]["frames"], 807)
        self.assertEqual(p["summary"]["seed_changes"], 404)
        self.assertAlmostEqual(p["summary"]["avg_fps"], 13.4)
        self.assertEqual(p["fps_series"], [13.4])
        self.assertIsNone(p["start_error"])

    def test_probe_timeout_is_an_error_not_a_summary(self):
        p = parse_probe(PROBE_TIMEOUT)
        self.assertIsNone(p["summary"])
        self.assertEqual(p["start_error"], "startCapture timed out")

    def test_probe_summary_accepts_negative_last_dirty(self):
        p = parse_probe(PROBE_HIDDEN)
        self.assertIsNotNone(p["summary"])
        self.assertEqual(p["summary"]["frames"], 725)
        self.assertEqual(p["summary"]["last_dirty"], -1)

    def test_gpud_and_viewer(self):
        g = parse_gpud(GPUD)
        self.assertEqual(g["display_presents"], 5523)
        self.assertAlmostEqual(g["display_process_ms"], 1.275)
        v = parse_window(VIEWER)
        self.assertEqual(v["frames"], 6492)
        self.assertAlmostEqual(v["seconds"], 1009.2)
        self.assertAlmostEqual(v["fps"], 6.4)

    def test_frame_count_line_parses(self):
        w = parse_window(WINDOW)
        self.assertEqual((w["frames"], w["seconds"], w["fps"]), (2531, 66.0, 38.3))

    def test_the_window_log_and_gpud_tag_log_are_read(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            (p / "gpud-acceptance.log").write_text(GPUD)
            (p / "windows-acceptance.log").write_text(WINDOW)
            r = rates(p)
            self.assertEqual(r["window"]["frames"], 2531)
            self.assertEqual(r["derived"]["presents_basis"], "window")
            self.assertAlmostEqual(r["derived"]["display_presents_per_s"], 5523 / 66.0, places=3)

    def test_gpud_parses_readback_budget(self):
        g = parse_gpud(GPUD_READBACK)
        self.assertAlmostEqual(g["readback_ms"], 8.734)

    def test_readback_uses_the_dominant_serving_pid(self):
        g = parse_gpud(GPUD_READBACK_MULTI)
        self.assertAlmostEqual(g["readback_ms"], 9.1)

    def test_rates_degrades_when_files_are_missing(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            (p / "probe2.log").write_text(PROBE_B)
            r = rates(p)
            self.assertEqual(r["probe_b"]["summary"]["frames"], 807)
            self.assertIsNone(r["probe_a"])
            self.assertIsNone(r["gpud"]["display_presents"])
            self.assertIsNone(r["window"])
            self.assertAlmostEqual(r["derived"]["probe_b_rate"], 13.4, places=1)

    def test_presents_rate_uses_an_older_runs_viewer_seconds(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            (p / "gpud.log").write_text(GPUD)
            (p / "viewer.log").write_text(VIEWER)
            r = rates(p)
            self.assertEqual(r["derived"]["presents_basis"], "window")
            self.assertAlmostEqual(r["derived"]["display_presents_per_s"],
                                   5523 / 1009.2, places=3)

    def test_presents_rate_uses_probe_b_elapsed_without_viewer(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            (p / "gpud.log").write_text(GPUD)
            (p / "probe2.log").write_text(PROBE_B)
            r = rates(p)
            self.assertEqual(r["derived"]["presents_basis"], "probe_b")
            self.assertAlmostEqual(r["derived"]["display_presents_per_s"],
                                   5523 / (807 / 13.4), places=2)

if __name__ == "__main__":
    unittest.main()
