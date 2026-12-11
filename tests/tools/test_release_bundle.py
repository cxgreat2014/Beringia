#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for Task 4: scripts/release/bundle.sh and Apple-material compliance scanner."""
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
BUNDLE_SH = REPO / "scripts" / "release" / "bundle.sh"


class TestReleaseBundle(unittest.TestCase):
    def test_bundle_script_exists_and_valid_bash(self):
        self.assertTrue(BUNDLE_SH.is_file(), f"missing {BUNDLE_SH}")
        r = subprocess.run(["bash", "-n", str(BUNDLE_SH)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_bundle_creates_archive_sha256_and_licenses(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            staging = root / "staging"
            staging.mkdir()
            (staging / "beringia_host.ko").write_bytes(b"FAKEKO")
            (staging / "beringia-gpud").write_bytes(b"FAKEGPUD")
            out_dir = root / "out"

            r = subprocess.run(
                [
                    "bash", str(BUNDLE_SH),
                    "--version", "0.1.0-test",
                    "--kernel", "6.18.58.1-microsoft-standard-WSL2",
                    "--staging", str(staging),
                    "--out", str(out_dir),
                ],
                capture_output=True, text=True,
            )
            self.assertEqual(r.returncode, 0, f"stdout={r.stdout} stderr={r.stderr}")
            archive = out_dir / "beringia-runtime-0.1.0-test-wsl6.18.58.1-microsoft-standard-WSL2.tar.zst"
            if not archive.exists():
                archive = out_dir / "beringia-runtime-0.1.0-test-wsl6.18.58.1-microsoft-standard-WSL2.tar.gz"
            self.assertTrue(archive.is_file(), f"archive missing in {list(out_dir.iterdir())}")
            self.assertTrue((out_dir / "SHA256SUMS").is_file())
            self.assertIn(archive.name, (out_dir / "SHA256SUMS").read_text(encoding="utf-8"))
            self.assertTrue((out_dir / "THIRD-PARTY-NOTICES.txt").is_file())

    def test_bundle_rejects_apple_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            for forbidden in [
                "AppleSMC.kext",
                "kernel.development",
                "BootKernelExtensions.kc",
                "KernelDebugKit.pkg",
                "system.warm.img",
                "dsmos.osk",
            ]:
                staging = root / f"bad-{forbidden}"
                staging.mkdir()
                (staging / forbidden).write_bytes(b"APPLE")
                out_dir = root / f"out-{forbidden}"
                r = subprocess.run(
                    [
                        "bash", str(BUNDLE_SH),
                        "--version", "0.1.0-test",
                        "--kernel", "6.18.58.1",
                        "--staging", str(staging),
                        "--out", str(out_dir),
                    ],
                    capture_output=True, text=True,
                )
                self.assertNotEqual(r.returncode, 0, f"bundle.sh should reject forbidden file {forbidden}")

    def test_release_workflow_and_docs_exist(self):
        self.assertTrue((REPO / ".github" / "workflows" / "release.yml").is_file())
        self.assertTrue((REPO / "docs" / "release.md").is_file())
        self.assertTrue((REPO / "docs" / "adr" / "0014-distribution.md").is_file())


if __name__ == "__main__":
    unittest.main()
