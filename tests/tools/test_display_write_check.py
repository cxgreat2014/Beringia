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
VIEWER = "beringia-viewer: 2375 frames in 322.9 s: 7.4 fps; per look 0.14 ms\n"

def write_evidence(root, ring=RING_OK, viewer=VIEWER, markers=()):
    root.mkdir(parents=True, exist_ok=True)
    (root / "gpud.log").write_text(ring)
    (root / "viewer.log").write_text(viewer)
    for name in markers:
        (root / name).write_text("recorded\n")
    return root

class DisplayWriteCheckTest(unittest.TestCase):
    def test_clean_evidence_passes(self):
        with tempfile.TemporaryDirectory() as d:
            ev = write_evidence(pathlib.Path(d) / "ev")
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PASS", reasons)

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
                                viewer="beringia-viewer: 100 frames in 20.0 s: 5.0 fps\n")
            verdict, reasons = check(ev)
            self.assertEqual(verdict, "PENDING")
            self.assertTrue(any("viewer" in r for r in reasons))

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

if __name__ == "__main__":
    unittest.main()
