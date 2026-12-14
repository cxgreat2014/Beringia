# SPDX-License-Identifier: GPL-2.0-only
"""The golden image's digest is computed once per image, not at every boot (tools/build/golden_digest.py): reading the
40 GiB image took 29 of the 33 s before a boot."""
import hashlib
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.build import golden_digest  # noqa: E402


class GoldenDigest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.img = pathlib.Path(self.tmp.name) / "system.warm.img"
        self.img.write_bytes(b"image\n" * 1000)

    def test_it_is_the_files_sha256_and_kept_beside_it(self):
        self.assertEqual(golden_digest.digest(self.img), hashlib.sha256(self.img.read_bytes()).hexdigest())
        self.assertTrue((self.img.parent / "system.warm.img.sha256").is_file())

    def test_the_same_file_is_not_read_again(self):
        first = golden_digest.digest(self.img)
        with mock.patch.object(golden_digest, "sha256_of", side_effect=AssertionError("read again")):
            self.assertEqual(golden_digest.digest(self.img), first)

    def test_a_changed_file_is_read_again(self):
        golden_digest.digest(self.img)
        self.img.write_bytes(b"another image\n")
        self.assertEqual(golden_digest.digest(self.img), hashlib.sha256(b"another image\n").hexdigest())

    def test_a_new_file_in_its_place_is_read_again(self):
        golden_digest.digest(self.img)
        new = self.img.with_name("new.img")
        new.write_bytes(b"image\n" * 1000)          # the same bytes, another file: its identity differs
        os.replace(new, self.img)
        with mock.patch.object(golden_digest, "sha256_of", wraps=golden_digest.sha256_of) as read:
            golden_digest.digest(self.img)
        self.assertEqual(read.call_count, 1)

    def test_the_preflight_and_the_sealing_use_it(self):
        self.assertIn("golden_digest", (ROOT / "tests/gates/preflight.py").read_text())
        self.assertNotIn("sha256_file(golden_path)", (ROOT / "tests/gates/preflight.py").read_text())
        self.assertIn("tools/build/golden_digest.py keeps the same file", (ROOT / "crates/cli/src/install/warm.rs").read_text())


if __name__ == "__main__":
    unittest.main()
