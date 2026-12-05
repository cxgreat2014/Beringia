#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The cleanup planner: old experiment directories and run retention."""
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from tools.worktree.clean import apply, plan

NOW = datetime(2026, 12, 5, 12, 0, tzinfo=timezone.utc)


class CleanTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = pathlib.Path(self.tmp.name)
        self.work = base / "work"
        self.runs = base / "runs"
        self.work.mkdir()
        self.runs.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def make(self, path, age=0):
        path.mkdir(parents=True)
        stamp = (NOW - timedelta(days=age)).timestamp()
        os.utime(path, (stamp, stamp))

    def test_plan_moves_only_old_experiment_dirs(self):
        self.make(self.work / "build144-old", 30)
        self.make(self.work / "assets", 30)
        self.make(self.work / "wt", 30)
        (self.work / "secrets").mkdir()
        (self.work / "build144-link").symlink_to(self.work / "assets")
        self.make(self.work / "build144-new", 0)
        actions = plan(self.work, self.runs, keep=3, days=7, now=NOW)
        self.assertEqual({action.path.name for action in actions}, {"build144-old"})
        archive = self.work / "archive" / "2026-12-05"
        apply(actions, archive)
        self.assertTrue((archive / "build144-old").exists())
        self.assertTrue((self.work / "assets").exists())
        self.assertTrue((self.work / "build144-link").is_symlink())

    def test_runs_keep_newest(self):
        for name in ("20261201-000000", "20261202-000000",
                     "20261203-000000", "20261204-000000"):
            self.make(self.runs / name)
        actions = plan(self.work, self.runs, keep=3, days=7, now=NOW)
        self.assertEqual({action.path.name for action in actions}, {"20261201-000000"})
        archive = self.work / "archive" / "2026-12-05"
        apply(actions, archive)
        self.assertTrue((self.runs / "20261201-000000").exists())
        apply(actions, archive, delete_runs=True)
        self.assertFalse((self.runs / "20261201-000000").exists())

    def test_cli_dry_run_is_accepted(self):
        completed = subprocess.run(
            [sys.executable, "-I",
             str(pathlib.Path(__file__).resolve().parents[2] / "tools/worktree/clean.py"),
             "--work", str(self.work), "--runs", str(self.runs), "--dry-run"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertIn("dry-run:", completed.stdout)


if __name__ == "__main__":
    unittest.main()
