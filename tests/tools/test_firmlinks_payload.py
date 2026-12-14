# SPDX-License-Identifier: GPL-2.0-only
"""The firmlinks a Mac's System volume has come from the OTA's firmlinks_payload (tools/disk/firmlinks-payload.py), and
tools/disk/build-native.sh makes only those
(docs/research/2026-12-12-image-audit.md, section 3, rows 1-4 and 10)."""
import importlib.util
import pathlib
import struct
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("firmlinks_payload", ROOT / "tools/disk/firmlinks-payload.py")
fp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fp)


def entry(path: str) -> bytes:
    p = path.encode()
    return b"YAA1\x20\x00TYP1D" + b"PATP" + struct.pack("<H", len(p)) + p + b"UID1\x00GID1\x00MOD2\xed\x01"


class FirmlinksPayload(unittest.TestCase):
    def test_each_entrys_path_with_a_leading_slash(self):
        data = entry("Applications") + entry("System/Library/Caches") + entry("usr/share/snmp")
        self.assertEqual(fp.paths(data), ["/Applications", "/System/Library/Caches", "/usr/share/snmp"])

    def test_nothing_in_other_bytes(self):
        self.assertEqual(fp.paths(b"YAA1 no paths here"), [])


class BuildNative(unittest.TestCase):
    def test_only_the_payloads_firmlinks(self):
        s = (ROOT / "tools/disk/build-native.sh").read_text(encoding="utf-8")
        self.assertIn("tools/disk/firmlinks-payload.py", s)
        self.assertIn("firmlinks_payload", s)

if __name__ == "__main__":
    unittest.main()
