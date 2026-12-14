#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for `beringia macos install`: what of Apple's package it unpacks, a stopped unpack going on, its steps."""
import os
import pathlib
import sys
import tempfile
import unittest
import zipfile

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import macos as bmacos  # noqa: E402


class Wanted(unittest.TestCase):
    def test_what_the_image_builder_reads(self):
        for n in ["AssetData/payloadv2/payload.000", "AssetData/payloadv2/payload.041", "AssetData/payloadv2/links.txt",
                  "AssetData/payloadv2/firmlinks_payload", "AssetData/payloadv2/image_patches/cryptex-system-x86_64",
                  "AssetData/payloadv2/image_patches/cryptex-app", "AssetData/boot/Firmware/094-56170-094.dmg.root_hash",
                  "AssetData/boot/Firmware/094-56170-094.dmg.trustcache",
                  "AssetData/boot/Firmware/094-56453-088.dmg.aea.x86.mtree",
                  "AssetData/boot/Firmware/Manifests/Boot/restore/cryptex1/apticket.x86legacyap.im4m"]:
            self.assertTrue(bmacos.wanted(n), n)

    def test_the_rest_and_unsafe_paths_are_left(self):
        for n in ["AssetData/payloadv2/data_payload", "AssetData/boot/Firmware/BaseSystem.dmg", "Info.plist",
                  "AssetData/payloadv2/../../etc/x.root_hash", "/AssetData/payloadv2/payload.000",
                  "AssetData/payloadv2/image_patches/"]:
            self.assertFalse(bmacos.wanted(n), n)


class Unpack(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.TemporaryDirectory()
        t = pathlib.Path(self.d.name)
        self.zip, self.ota = t / "update.zip", t / "ota"
        with zipfile.ZipFile(self.zip, "w") as z:
            z.writestr("AssetData/payloadv2/payload.000", b"p" * 3000000)
            z.writestr("AssetData/payloadv2/links.txt", b"links")
            z.writestr("AssetData/payloadv2/data_payload", b"not read")
            z.writestr("AssetData/boot/Firmware/1.dmg.root_hash", b"rh")

    def tearDown(self):
        self.d.cleanup()

    def test_only_the_wanted_members_with_progress(self):
        seen = []
        n = bmacos.unpack(self.zip, self.ota, lambda *e: seen.append(e))
        self.assertEqual(n, 3000000 + 5 + 2)
        self.assertEqual((self.ota / "AssetData/payloadv2/payload.000").stat().st_size, 3000000)
        self.assertFalse((self.ota / "AssetData/payloadv2/data_payload").exists())
        self.assertTrue(seen and seen[-1][2] == 1.0)

    def test_a_stopped_unpack_goes_on(self):
        bmacos.unpack(self.zip, self.ota, lambda *e: None)
        whole = self.ota / "AssetData/payloadv2/payload.000"
        before = whole.stat().st_mtime_ns
        (self.ota / "AssetData/payloadv2/links.txt").write_bytes(b"li")   # written in part
        n = bmacos.unpack(self.zip, self.ota, lambda *e: None)
        self.assertEqual(n, 5)
        self.assertEqual(whole.stat().st_mtime_ns, before)
        self.assertEqual((self.ota / "AssetData/payloadv2/links.txt").read_bytes(), b"links")

    def test_a_package_without_a_payload_is_refused(self):
        other = pathlib.Path(self.d.name) / "other.zip"
        with zipfile.ZipFile(other, "w") as z:
            z.writestr("AssetData/boot/Firmware/1.dmg.root_hash", b"rh")
        with self.assertRaises(bmacos.InstallError):
            bmacos.unpack(other, self.ota, lambda *e: None)


class Steps(unittest.TestCase):
    def test_the_restore_only_while_the_cryptexes_are_not_there(self):
        with tempfile.TemporaryDirectory() as d:
            a = pathlib.Path(d)
            s = bmacos.steps("25F80", "/dev/sde", a)
            self.assertEqual([x[0] for x in s], ["cryptexes", "system"])
            self.assertEqual(s[1][1][1:], ["--update", str(a / "ota/AssetData/payloadv2"), str(a / "cryptex1"),
                                           "/dev/sde"])
            (a / "cryptex1").mkdir()
            (a / "cryptex1/os.dmg").write_bytes(b"x")
            self.assertEqual([x[0] for x in bmacos.steps("25F80", "/dev/sde", a)], ["system"])


if __name__ == "__main__":
    unittest.main()
