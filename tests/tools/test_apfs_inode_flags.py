#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/apfs-inode-flags.py --from: BSD flags for many inodes in one pass over the catalog (the native system
volume's flags, which `beringia image extract --flags` lists), on a container tools/disk/build-apfsprogs.sh's mkapfs
makes (skipped without that build)."""
import contextlib
import importlib.util
import io
import os
import pathlib
import struct
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
TOOL = REPO / "tools" / "disk" / "apfs-inode-flags.py"
WORK = pathlib.Path(os.environ.get("BERINGIA_WORK", pathlib.Path.home() / "beringia-work"))
APFSPROGS = pathlib.Path(os.environ.get("BERINGIA_APFSPROGS", WORK / "deps/apfsprogs"))


def tool():
    spec = importlib.util.spec_from_file_location("apfs_inode_flags", TOOL)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


@unittest.skipUnless((APFSPROGS / "mkapfs/mkapfs").is_file(), "no mkapfs (tools/disk/build-apfsprogs.sh)")
class FromFileTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        d = pathlib.Path(self.tmp.name)
        self.img, self.list = d / "c.img", d / "flags.txt"
        with open(self.img, "wb") as f:
            f.truncate(64 << 20)
        subprocess.run([str(APFSPROGS / "mkapfs/mkapfs"), str(self.img)], check=True, capture_output=True)

    def flags_of(self, ino):
        m = tool()
        with open(self.img, "rb") as f:
            c = m.av.Container(f)
            v = c.block(c.volumes()[0]["block"])
            omap = c.block(struct.unpack_from("<Q", v, 128)[0])
            tree = struct.unpack_from("<Q", omap, 48)[0]
            root = c.lookup(tree, struct.unpack_from("<Q", v, 136)[0])
            addr, voff = m.find_inode(c, tree, root, ino)
            return struct.unpack_from("<I", c.block(addr), voff + 68)[0]

    def run_tool(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            try:
                tool().main(list(args))
                rc = 0
            except SystemExit as e:
                rc = e.code
        return rc, out.getvalue()

    def test_each_inode_gets_its_own_flags_in_one_pass(self):
        self.list.write_text("2 0x00080000\n3 0x00100000\n")
        rc, out = self.run_tool("--from", str(self.list), str(self.img), "0")
        self.assertEqual(rc, 0, out)
        self.assertIn("volume 0: bsd_flags set on 2 of 2 inodes", out)
        self.assertEqual(self.flags_of(2), 0x80000)
        self.assertEqual(self.flags_of(3), 0x100000)
        apfsck = APFSPROGS / "apfsck/apfsck"
        if apfsck.is_file():
            r = subprocess.run([str(apfsck), str(self.img)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_an_inode_not_in_the_volume_is_an_error_and_nothing_is_written(self):
        before = self.img.read_bytes()
        self.list.write_text("2 0x00080000\n999999 0x1\n")
        rc, _ = self.run_tool("--from", str(self.list), str(self.img), "0")
        self.assertNotEqual(rc, 0)
        self.assertIn("999999", str(rc))
        self.assertEqual(self.img.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
