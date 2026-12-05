#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
from tools.debug.vail_probe import extract

class VailProbeTest(unittest.TestCase):
    def test_extract(self):
        self.assertEqual(extract("dxgkrnl: vail_supported=0 va_backed=1\n"), 0)
        self.assertEqual(extract("vail_supported=1\n"), 1)
        self.assertIsNone(extract("whatever\n"))

if __name__ == "__main__":
    unittest.main()
