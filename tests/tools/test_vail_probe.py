#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
import contextlib, io, pathlib, sys, tempfile, unittest
repo = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(repo))
from tools.debug.vail_probe import decode, extract, main

# A captured line as tools/debug/vail-probe.bt prints it. w0=00000c03 is an arbitrary
# fixture value, not evidence.
CAP = "vail_probe: ret=0 size=%d w0=00000c03 w1=00000000 w2=00000000 w3=%s vail_supported=%d va_backed=%d async_msg=%d hw_sch=%d\n"


class VailProbeTest(unittest.TestCase):
    def test_extract(self):
        self.assertEqual(extract("dxgkrnl: vail_supported=0 va_backed=1\n"), 0)
        self.assertEqual(extract("vail_supported=1\n"), 1)
        self.assertIsNone(extract("whatever\n"))

    def test_decode_from_raw_word(self):       # w3=0x64: bits 2,5,6
        d = decode("vail_probe: armed\n" + CAP % (1028, "00000064", 1, 1, 1, 0) + "vail_probe: done=1\n")
        self.assertEqual((d["status"], d["vail_supported"], d["w3"]), ("captured", 1, 0x64))

    def test_zero_bit(self):                    # w3=0x68: bits 3,5,6
        d = decode(CAP % (1028, "00000068", 0, 1, 1, 1))
        self.assertEqual((d["status"], d["vail_supported"]), ("captured", 0))

    def test_mismatch_flagged(self):            # printed bit disagrees with w3
        self.assertEqual(decode(CAP % (1028, "00000060", 1, 1, 1, 0))["status"], "mismatch")

    def test_failed_call(self):
        d = decode(CAP.replace("ret=0", "ret=-22") % (1028, "00000064", 1, 1, 1, 0))
        self.assertEqual((d["status"], d["vail_supported"]), ("failed", None))

    def test_short_result(self):
        self.assertEqual(decode(CAP % (12, "00000064", 1, 1, 1, 0))["status"], "short")

    def test_not_captured(self):
        d = decode("vail_probe: armed\nvail_probe: done=0\n")
        self.assertEqual((d["status"], d["vail_supported"]), ("not-captured", None))

    def test_legacy_line_is_not_evidence(self): # the b4 doc's line, no raw words
        d = decode("vail_probe: vail_supported=0 va_backed=1 async_msg=1 hw_sch=1\n")
        self.assertEqual((d["status"], d["vail_supported"]), ("no-raw", None))

    def test_cli_exit_codes(self):              # via main(["--log", tmpfile]): 0 / 2 / 1
        cases = (
            (CAP % (1028, "00000064", 1, 1, 1, 0), 0,    # captured
             "VAIL_SUPPORTED=1\nVAIL_STATUS=captured\nVAIL_W3=0x00000064\n"),
            (CAP % (1028, "00000060", 1, 1, 1, 0), 2,    # mismatch
             "VAIL_SUPPORTED=unknown\nVAIL_STATUS=mismatch\nVAIL_W3=0x00000060\n"),
            ("vail_probe: armed\nvail_probe: done=0\n", 1,  # not-captured
             "VAIL_SUPPORTED=unknown\nVAIL_STATUS=not-captured\nVAIL_W3=none\n"),
        )
        with tempfile.TemporaryDirectory() as tmp:
            for i, (text, want, printed) in enumerate(cases):
                log = pathlib.Path(tmp) / ("log%d.txt" % i)
                log.write_text(text)
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(main(["--log", str(log)]), want, text)
                self.assertEqual(out.getvalue(), printed)


if __name__ == "__main__":
    unittest.main()
