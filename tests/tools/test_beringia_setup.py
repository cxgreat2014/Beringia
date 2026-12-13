#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for Task 6: tools/beringia/setup.py (`beringia setup --json [--only STEP]`)."""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
BERINGIA_CLI = REPO / "tools" / "beringia" / "beringia"
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import setup as bsetup  # noqa: E402


EXPECTED_STEPS = [
    "assets.fetch",
    "kdk.import",
    "key.check",
    "xnu.build",
    "kc.link",
    "image.build",
    "image.warm",
]


class TestBeringiaSetup(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.state_dir = self.root / "setup-state"
        self.assets = self.root / "assets"
        self.assets.mkdir()
        (self.assets / "final-root").mkdir()
        self.kdk = self.root / "kdk"
        (self.kdk / "System" / "Library" / "Extensions").mkdir(parents=True)
        (self.kdk / "Info.plist").write_text(
            f"<plist><dict><key>CFBundleVersion</key><string>{bsetup.REQUIRED_MACOS_BUILD}</string></dict></plist>",
            encoding="utf-8",
        )
        self.osk = self.root / "osk.key"
        self.secret = "B" * 64
        self.osk.write_text(self.secret + chr(10), encoding="utf-8")

        self.cfg = {
            "cpus": 4,
            "instance": 0,
            "memory": {"low_gib": 3, "high_gib": 4},
            "display": {"path": "gpu", "width": 1280, "height": 800},
            "network": {"enabled": True},
            "share": {"windows_dir": ""},
            "boot": {"verbose": False},
            "paths": {
                "assets": str(self.assets),
                "kdk": str(self.kdk),
                "osk_file": str(self.osk),
            },
        }

    def tearDown(self):
        self.tmp.cleanup()

    def test_step_order_includes_xnu_build_per_d2(self):
        self.assertEqual(list(bsetup.STEPS), EXPECTED_STEPS)

    def test_resume_skips_completed_steps_and_reruns_when_input_changes(self):
        calls = []

        def fake_exec(step, cfg, emit):
            calls.append(step)
            out = self.root / f"out-{step}.bin"
            out.write_text(f"done-{step}-{len(calls)}", encoding="utf-8")
            return out

        # Run 1: stop mid-way after kdk.import by raising RuntimeError on key.check? No, simulate interruption on xnu.build
        events1 = []

        def interrupt_on_xnu(step, cfg, emit):
            if step == "xnu.build":
                raise bsetup.SetupStepError("interrupted mid-build")
            return fake_exec(step, cfg, emit)

        rc1 = bsetup.run_setup(
            self.cfg,
            state_dir=self.state_dir,
            executor=interrupt_on_xnu,
            emit_fn=events1.append,
        )
        self.assertNotEqual(rc1, 0)
        self.assertEqual(calls, ["assets.fetch", "kdk.import", "key.check"])
        self.assertEqual(events1[-1]["step"], "xnu.build")
        self.assertEqual(events1[-1]["state"], "failed")

        # Run 2: resume — first 3 steps must be skipped, remaining 4 execute
        calls.clear()
        events2 = []
        rc2 = bsetup.run_setup(
            self.cfg,
            state_dir=self.state_dir,
            executor=fake_exec,
            emit_fn=events2.append,
        )
        self.assertEqual(rc2, 0)
        self.assertEqual(calls, ["xnu.build", "kc.link", "image.build", "image.warm"])
        skipped = [e["step"] for e in events2 if e["state"] == "skipped"]
        self.assertEqual(skipped, ["assets.fetch", "kdk.import", "key.check"])

        # Run 3: change OSK file content -> key.check input hash changes -> key.check reruns (not skipped)
        self.osk.write_text(("C" * 64) + chr(10), encoding="utf-8")
        calls.clear()
        events3 = []
        rc3 = bsetup.run_setup(
            self.cfg,
            state_dir=self.state_dir,
            executor=fake_exec,
            emit_fn=events3.append,
        )
        self.assertEqual(rc3, 0)
        self.assertIn("key.check", calls)
        self.assertNotIn("assets.fetch", calls)

    def test_invalid_kdk_and_osk_fail_with_clear_reason_and_no_secret_leak(self):
        # Wrong KDK build
        (self.kdk / "Info.plist").write_text(
            "<plist><dict><key>CFBundleVersion</key><string>24Z000</string></dict></plist>",
            encoding="utf-8",
        )
        events = []
        rc = bsetup.run_setup(self.cfg, only="kdk.import", state_dir=self.state_dir, emit_fn=events.append)
        self.assertNotEqual(rc, 0)
        self.assertEqual(events[-1]["step"], "kdk.import")
        self.assertEqual(events[-1]["state"], "failed")
        self.assertIn(bsetup.REQUIRED_MACOS_BUILD, events[-1]["message"])

        # Bad OSK key
        bad_secret = "BAD_SECRET_VALUE_SHOULD_NEVER_LEAK"
        self.osk.write_text(bad_secret + chr(10), encoding="utf-8")
        events2 = []
        rc2 = bsetup.run_setup(self.cfg, only="key.check", state_dir=self.state_dir, emit_fn=events2.append)
        self.assertNotEqual(rc2, 0)
        self.assertEqual(events2[-1]["step"], "key.check")
        self.assertEqual(events2[-1]["state"], "failed")
        self.assertNotIn(bad_secret, json.dumps(events2))

    def test_cli_setup_only_key_check_json(self):
        cfg_path = self.root / "cfg.toml"
        cfg_path.write_text(
            f'[paths]{chr(10)}assets = "{self.assets}"{chr(10)}kdk = "{self.kdk}"{chr(10)}osk_file = "{self.osk}"{chr(10)}',
            encoding="utf-8",
        )
        env = dict(os.environ, BERINGIA_CONFIG=str(cfg_path), BERINGIA_SETUP_STATE_DIR=str(self.state_dir))
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "setup", "--json", "--only", "key.check"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, f"stdout={r.stdout} stderr={r.stderr}")
        events = [json.loads(l) for l in r.stdout.strip().splitlines() if l.strip()]
        self.assertEqual(events[-1]["step"], "key.check")
        self.assertEqual(events[-1]["state"], "done")
        self.assertEqual(events[-1]["progress"], 1.0)
        self.assertNotIn(self.secret, r.stdout)


if __name__ == "__main__":
    unittest.main()
