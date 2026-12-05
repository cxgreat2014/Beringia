#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Present-rate trace: the guest pipe's presents and the display ring's frame timing."""
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
from tools.debug.present_trace import parse_kext, parse_frames

KEXT = """[67419.175610] beringia: xnu1: BeringiaDisplayPipe: 10252 ms: 27 presents (2.6/s), 0 copied, 27 sent, 27 surface changes; 971 in all; display ring open: 972 sent, 0 not sent (full), 971 answers: 971 shown, 0 unknown surfaces, 0 dropped
[67429.238299] beringia: xnu2: BeringiaDisplayPipe: 10062 ms: 114 presents (11.3/s), 0 copied, 114 sent, 114 surface changes; 1085 in all; display ring open: 1086 sent, 0 not sent (full), 1085 answers: 1085 shown, 0 unknown surfaces, 0 dropped
"""

FRAMES = """[683467] FRAME ring=1 seq=1 sid=8 seed=0x2 guest_ns=1000000000 recv_ns=2000000000 done_ns=2001000000 sent=1 answers=1 shown=1 unknown=0 dropped=0
[683467] FRAME ring=1 seq=2 sid=8 seed=0x2 guest_ns=1180000000 recv_ns=2180000000 done_ns=2181000000 sent=2 answers=2 shown=2 unknown=0 dropped=0
"""

FRAMES_SIDS = """[683467] FRAME ring=1 seq=1 sid=2 seed=0x2 guest_ns=14754285852 recv_ns=6350072538248 done_ns=6350073921886 sent=1 answers=1 shown=1 unknown=0 dropped=0
[683467] FRAME ring=1 seq=9 sid=3 seed=0x4 guest_ns=16532699405 recv_ns=6351785643436 done_ns=6351786269918 sent=9 answers=9 shown=9 unknown=0 dropped=0
[683467] FRAME ring=1 seq=10 sid=5 seed=0x6 guest_ns=18734159834 recv_ns=6353907496312 done_ns=6353908275267 sent=10 answers=10 shown=10 unknown=0 dropped=0
"""


class PresentTraceTest(unittest.TestCase):
    def test_kext_windows_and_rates(self):
        p = parse_kext(KEXT)
        self.assertEqual(len(p["windows"]), 2)
        self.assertAlmostEqual(p["windows"][1]["rate"], 11.3)
        self.assertEqual(p["windows"][1]["shown"], 1085)
        self.assertAlmostEqual(p["median_rate"], 6.95, places=2)
        self.assertAlmostEqual(p["max_rate"], 11.3)

    def test_frame_intervals_and_host_latency(self):
        p = parse_frames(FRAMES)
        self.assertEqual(len(p["frames"]), 2)
        self.assertAlmostEqual(p["guest_interval_ms"]["max"], 180.0, places=1)
        self.assertAlmostEqual(p["host_latency_ms"]["max"], 1.0, places=1)

    def test_no_lines_is_none_not_error(self):
        p = parse_kext("nothing here\n")
        self.assertEqual(p["windows"], [])
        self.assertIsNone(p["median_rate"])

    def test_frames_carry_the_surface_and_the_transition_timeline(self):
        p = parse_frames(FRAMES_SIDS)
        self.assertEqual([f["sid"] for f in p["frames"]], [2, 3, 5])
        self.assertEqual(p["surfaces"]["2"]["n"], 1)
        self.assertEqual(p["surfaces"]["5"]["first_guest_ns"], 18734159834)
        self.assertEqual([t["sid"] for t in p["transitions"]], [2, 3, 5])
        self.assertEqual(p["transitions"][2]["recv_ns"], 6353907496312)


if __name__ == "__main__":
    unittest.main()
