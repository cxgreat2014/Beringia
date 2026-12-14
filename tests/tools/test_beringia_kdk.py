# SPDX-License-Identifier: GPL-2.0-only
"""tools/beringia/kdk.py: the KDK's package checked for Apple's signature before it is expanded."""
import hashlib
import os
import pathlib
import struct
import sys
import tempfile
import unittest
import zlib

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import kdk  # noqa: E402


def xar(path, signed_toc_extra=""):
    """A minimal xar: its TOC checksummed (SHA-1) in the heap, and no signature unless the TOC names one."""
    toc = (f'<?xml version="1.0"?><xar><toc><checksum style="sha1"><offset>0</offset><size>20</size></checksum>'
           f'{signed_toc_extra}</toc></xar>').encode()
    toc_c = zlib.compress(toc)
    head = struct.pack(">4sHHQQI", b"xar!", 28, 1, len(toc_c), len(toc), 1)
    pathlib.Path(path).write_bytes(head + toc_c + hashlib.sha1(toc_c).digest())


class VerifyPkg(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.TemporaryDirectory()
        self.t = pathlib.Path(self.d.name)

    def tearDown(self):
        self.d.cleanup()

    def test_a_file_that_is_not_a_package(self):
        p = self.t / "x.pkg"
        p.write_bytes(b"not a package at all, " * 4)
        self.assertEqual(kdk.verify_pkg(p), ["not a xar archive"])

    def test_an_unsigned_package_is_refused(self):
        p = self.t / "KernelDebugKit.pkg"
        xar(p)
        self.assertEqual(kdk.verify_pkg(p), ["not signed"])

    def test_import_refuses_an_unsigned_package_and_leaves_nothing(self):
        p = self.t / "KernelDebugKit.pkg"
        xar(p)
        dest = self.t / "kdk" / "25F80"
        with self.assertRaises(kdk.KdkError) as e:
            kdk.import_kdk(p, dest, "/bin/false", lambda m: None)
        self.assertIn("not signed", str(e.exception))
        self.assertFalse(dest.exists())
        self.assertFalse(dest.with_name("25F80.import").exists())

    def test_import_into_an_existing_directory_is_refused(self):
        dest = self.t / "kdk"
        dest.mkdir()
        with self.assertRaises(kdk.KdkError):
            kdk.import_kdk(self.t / "x.dmg", dest, "/bin/false", lambda m: None)

    @unittest.skipUnless(os.environ.get("BERINGIA_TEST_KDK_PKG"), "BERINGIA_TEST_KDK_PKG names a real KernelDebugKit.pkg")
    def test_apples_kdk_verifies(self):
        self.assertEqual(kdk.verify_pkg(os.environ["BERINGIA_TEST_KDK_PKG"]), [])


if __name__ == "__main__":
    unittest.main()
