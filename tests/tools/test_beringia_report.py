#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for Task 8: tools/beringia/report.py (`beringia report`)."""
import json
import os
import pathlib
import subprocess
import sys
import tarfile
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
BERINGIA_CLI = REPO / "tools" / "beringia" / "beringia"
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import report as breport  # noqa: E402


class TestBeringiaReport(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_report_archive_contains_diagnostics_and_excludes_secrets_and_apple_binaries(self):
        secret = "TOPSECRET_OSK_0123456789ABCDEF_0123456789ABCDEF_0123456789ABCDEF"
        osk = self.root / "osk.txt"
        osk.write_text(secret + chr(10), encoding="utf-8")

        home_unrelated = self.root / "home_private.txt"
        home_unrelated.write_text("PRIVATE_USER_FILE_CONTENT", encoding="utf-8")

        runs_dir = self.root / "runs"
        latest = runs_dir / "20261211-120000"
        latest.mkdir(parents=True)
        (latest / "meta.txt").write_text("beringia_rev=abc123" + chr(10), encoding="utf-8")
        (latest / "summary.txt").write_text("desktop ok" + chr(10), encoding="utf-8")
        (latest / "trace.txt").write_text("cpu 0 started" + chr(10) + f"leaked osk={secret}" + chr(10), encoding="utf-8")
        # Plant a fake Apple binary / Mach-O inside run dir to ensure it is NOT archived
        (latest / "AppleSMC.kext").write_bytes(b"APPLEBIN")
        (latest / "kernel.development").write_bytes(b"MACHOBIN")
        (latest / "system.img").write_bytes(b"DISKIMG")

        cfg_path = self.root / "config.toml"
        cfg_path.write_text(
            f'cpus = 4{chr(10)}[paths]{chr(10)}osk_file = "{osk}"{chr(10)}',
            encoding="utf-8",
        )
        out_archive = self.root / "diag.tar.gz"

        env = dict(
            os.environ,
            BERINGIA_CONFIG=str(cfg_path),
            BERINGIA_RUNS_DIR=str(runs_dir),
        )
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "report", "--out", str(out_archive), "--json"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, f"stdout={r.stdout} stderr={r.stderr}")
        meta = json.loads(r.stdout)
        self.assertEqual(meta["archive"], str(out_archive))
        self.assertTrue(out_archive.is_file())

        with tarfile.open(out_archive, "r:gz") as tf:
            names = tf.getnames()
            self.assertIn("doctor.json", names)
            self.assertIn("config.json", names)
            self.assertIn("version.json", names)
            self.assertTrue(any(n.endswith("meta.txt") for n in names))
            self.assertTrue(any(n.endswith("summary.txt") for n in names))
            # Forbidden artifacts and unrelated files must NOT be present
            for forbidden in ("AppleSMC.kext", "kernel.development", "system.img", "home_private.txt", "osk.txt"):
                self.assertFalse(any(forbidden in n for n in names), f"forbidden {forbidden} found in {names}")
            # Verify no member contains the OSK secret
            for m in tf.getmembers():
                if m.isfile():
                    raw = tf.extractfile(m).read().decode("utf-8", errors="replace")
                    self.assertNotIn(secret, raw, f"OSK secret leaked in {m.name}")
                    self.assertNotIn("PRIVATE_USER_FILE_CONTENT", raw)


if __name__ == "__main__":
    unittest.main()
