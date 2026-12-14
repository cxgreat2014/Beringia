#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""scripts/lib/env.sh's beringia_cmdline_carve: BERINGIA_CARVE from the kernel command line's memmap= reservations,
for a machine without local.env (beringia.exe writes them into .wslconfig)."""
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]


def carve(cmdline, env_carve=None):
    with tempfile.NamedTemporaryFile("w", suffix=".cmdline") as f:
        f.write(cmdline)
        f.flush()
        script = '. "$1/scripts/lib/env.sh" >/dev/null 2>&1; beringia_cmdline_carve "$2"'
        r = subprocess.run(["bash", "-c", script, "bash", str(ROOT), f.name], capture_output=True, text=True,
                           env={"PATH": "/usr/bin:/bin", "HOME": tempfile.gettempdir(), "BERINGIA_CONFIG": "/nonexistent"})
        return r.stdout.strip()


class CmdlineCarve(unittest.TestCase):
    def test_the_wslconfig_of_today(self):
        line = "initrd=\\initrd.img panic=-1 memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off"
        self.assertEqual(carve(line), "0x20000000:0xc0000000,0x200000000:0x140000000")

    def test_lists_units_and_other_kinds(self):
        line = "memmap=1G$0x20000000,512M$0x100000000 memmap=64K#0x1000 memmap=2G!0x300000000 memmap=4096$4096"
        self.assertEqual(carve(line), "0x20000000:0x40000000,0x100000000:0x20000000,0x1000:0x1000")

    def test_none(self):
        self.assertEqual(carve("console=hvc0 nopti"), "")


if __name__ == "__main__":
    unittest.main()
