#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
sys.path.insert(0, str(repo / "tests/gpu"))
from display_write_check import check

RING_OK = ("[1] ring 1 (display): 2105 sent, 2105 answers, 2105 shown, 0 unknown, 0 dropped, 0 bad, "
           "0 seq_gaps, 0 seq_gap_events, 0 seq_repeats, 0 seq_out_of_order, seed_eq 0, seed_lt 0, "
           "seed_none 0, pending_held 0, pending_shown 5, pending_dropped 0\n")
# The serving process prints a FRAME line every second from the first present; its pending counters
# start at 0, so the ring line's cumulative value is not the first match in a real gpud.log.
FRAME_ZERO = ("[1] FRAME ring=1 seq=1 sid=1 seed=0x1 guest_ns=1 recv_ns=2 done_ns=3 "
              "sent=1 answers=1 shown=0 unknown=0 dropped=0 bad=0 pending_held=0 pending_shown=0 pending_dropped=0\n")
# the window's log: its per-second lines (--fps), then its last line (crates/windows/src/fps.rs)
VIEWER = "beringia-windows: 40.0 fps\nberingia-windows: 3875 frames in 322.9 s: 12.0 fps\n"
BASELINE_VIEWER = "beringia-windows: 40.0 fps\nberingia-windows: 2375 frames in 322.9 s: 7.4 fps\n"

def write_evidence(root, ring=RING_OK, viewer=VIEWER, markers=()):
    root.mkdir(parents=True, exist_ok=True)
    (root / "gpud-acceptance.log").write_text(ring)
    (root / "windows-acceptance.log").write_text(viewer)
    for name in markers:
        (root / name).write_text("recorded\n")
    return root

class DisplayWriteCheckTest(unittest.TestCase):
    def test_clean_evidence_passes(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev")
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PASS", reasons)

    def test_pending_shown_uses_the_last_sample(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", ring=FRAME_ZERO + RING_OK)
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PASS", reasons)

    def test_baseline_viewer_rate_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", viewer=BASELINE_VIEWER)
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("window" in r for r in reasons))

    def test_unknown_surface_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", ring=RING_OK.replace("0 unknown", "1 unknown"))
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("unknown" in r for r in reasons))

    def test_no_pending_shown_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", ring=RING_OK.replace("pending_shown 5", "pending_shown 0"))
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("pending_shown" in r for r in reasons))

    def test_slow_viewer_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev",
                                viewer="beringia-windows: 100 frames in 20.0 s: 5.0 fps\n")
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("window" in r for r in reasons))

    def test_noise_marker_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", markers=("noise.txt",))
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("noise" in r for r in reasons))

    def test_missing_ring_line_is_pending(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", ring="nothing here\n")
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("display ring" in r for r in reasons))

    def test_injected_drop_passes_with_the_injected_flag(self):
        ring = (RING_OK.replace("0 dropped", "1 dropped")
                .replace("pending_shown 5", "pending_shown 0"))
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", ring=ring, viewer=BASELINE_VIEWER)
            verdict, reasons = check(ev, injected=True)
            self.assertEqual(verdict, "PASS", reasons)

    def test_injected_evidence_fails_the_normal_gate(self):
        ring = (RING_OK.replace("0 dropped", "1 dropped")
                .replace("pending_shown 5", "pending_shown 0"))
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev", ring=ring, viewer=BASELINE_VIEWER)
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")

if __name__ == "__main__":
    unittest.main()
