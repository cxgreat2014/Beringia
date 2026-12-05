#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
from tools.debug.flush_trace import summary

class FlushTraceTest(unittest.TestCase):
    def test_summary_groups_by_sid_and_cb(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "c.log"
            p.write_text("XCM FLUSH cb=0x1 sid=0x2a bytes=4096000\n"
                         "XCM FLUSH cb=0x2 sid=0x2a bytes=4096000\n"
                         "XCM FLUSH cb=0x3 sid=0x2b bytes=4096000\n")
            s = summary(p)
            self.assertEqual(s["flushes"], 3)
            self.assertEqual(s["bytes"], 3 * 4096000)
            self.assertEqual(s["by_sid"][0x2a], 2)
            self.assertEqual(s["by_sid"][0x2b], 1)
            self.assertEqual(s["per_cb"][0x2], 1)

    def test_summary_parses_a_log_show_line(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "c.log"
            p.write_text("2026-12-05 10:00:43.123456-0800 0x1 Error 0x0 139 0 WindowServer: "
                         "(XnuCpuMetal) XCM FLUSH cb=0x7f1a sid=0x2a bytes=4096000\n")
            s = summary(p)
            self.assertEqual(s["flushes"], 1)
            self.assertEqual(s["by_sid"][0x2a], 1)

    def test_empty_or_other_lines_are_ignored(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "c.log"
            p.write_text("something else\n")
            s = summary(p)
            self.assertEqual(s["flushes"], 0)
            self.assertEqual(s["by_sid"], {})

if __name__ == "__main__":
    unittest.main()
