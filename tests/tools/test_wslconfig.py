# SPDX-License-Identifier: GPL-2.0-only
"""scripts/host/wslconfig.sh places the reservation above 4 GiB inside the RAM the firmware's map shows."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
LOW = "[    0.000000] BIOS-e820: [mem 0x0000000000200000-0x00000000f7ffffff] usable\n"


def suggest(top, *args):
    with tempfile.NamedTemporaryFile("w", suffix=".e820") as f:
        f.write(LOW + "[    0.000000] BIOS-e820: [mem 0x0000000100000000-0x%016x] usable\n" % top)
        f.flush()
        return subprocess.run(["bash", str(REPO / "scripts/host/wslconfig.sh"), *args], capture_output=True, text=True,
                              env={"PATH": os.environ["PATH"], "WSLCONFIG_E820": f.name})


class TheHighRange(unittest.TestCase):
    def test_at_8_gib_with_16_gb_and_more(self):
        for top in (0x407ffffff, 0x607ffffff):   # memory=16GB, memory=24GB
            r = suggest(top)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("kernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off nmi_watchdog=0\n", r.stdout)
            self.assertIn("BERINGIA_CARVE=0x20000000:0xc0000000,0x200000000:0x140000000\n", r.stdout)

    def test_as_high_as_it_fits_with_less(self):
        r = suggest(0x307ffffff)   # memory=12GB
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("memmap=5G$0x1c0000000 ", r.stdout)
        r = suggest(0x307ffffff, "3", "4")
        self.assertIn("memmap=4G$0x200000000 ", r.stdout)

    def test_refused_when_it_does_not_fit(self):
        r = suggest(0x207ffffff)   # memory=8GB
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("do not fit above 4 GiB", r.stdout)
        self.assertNotIn("kernelCommandLine", r.stdout)


if __name__ == "__main__":
    unittest.main()
