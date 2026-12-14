#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The single build entrypoint: order, manifest removal, success-only manifest."""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from tools.build.artifacts import Artifact
from tools.build.manifest import check_manifest

REPO = pathlib.Path(__file__).resolve().parents[2]
ENTRY = REPO / "tools/build/build_artifacts.py"


class BuildArtifactsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = pathlib.Path(self.tmp.name)
        self.repo = base / "repo"
        self.work = base / "work"
        self.build = base / "build"
        self.repo.mkdir()
        self.work.mkdir()
        self.build.mkdir()
        (self.repo / "src").mkdir()
        (self.repo / "src/a.txt").write_text("one")
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.com")
        self.git("config", "user.name", "Test")
        self.git("add", "-A")
        self.git("commit", "-qm", "one")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *args):
        subprocess.run(["git", "-C", str(self.repo), *args], check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def registry(self, builder, manifest_dir=None):
        spec = {
            "t": {
                "builder": builder,
                "outputs": ["x"],
                "sources": ["src"],
                "manifest_dir": manifest_dir or str(self.repo / "out"),
                "deps": [],
            }
        }
        path = self.repo / "registry.json"
        path.write_text(json.dumps(spec))
        return path

    def run_entry(self, *args, cwd=None):
        env = dict(os.environ, BERINGIA_WORK=str(self.work), BERINGIA_BUILD=str(self.build))
        if cwd is None:     # the tree the build works in is this test's repository, not the one ENTRY is in
            args = ("--repo", str(self.repo), *args)
        return subprocess.run([sys.executable, "-I", str(ENTRY), *args],
                              cwd=str(cwd or self.repo), env=env,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def test_failed_builder_leaves_no_manifest(self):
        out = self.repo / "out"
        out.mkdir()
        (out / "manifest.json").write_text('{"schema": 1}\n')
        reg = self.registry(["bash", "-c", "mkdir -p out; echo half > out/x; exit 1"])
        completed = self.run_entry("--names", "t", "--registry", str(reg))
        self.assertEqual(completed.returncode, 2)
        self.assertIn("==> build t", completed.stdout)
        self.assertFalse((out / "manifest.json").exists())

    def test_success_writes_the_manifest(self):
        builder = ["bash", "-c", "mkdir -p out; echo x > out/x"]
        reg = self.registry(builder)
        completed = self.run_entry("--names", "t", "--registry", str(reg))
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertTrue((self.repo / "out/manifest.json").is_file())
        art = Artifact("t", tuple(builder), ("x",), ("src",), str(self.repo / "out"))
        self.assertEqual(check_manifest(self.repo, self.work, self.build, art), [])

    def test_missing_output_fails_and_writes_no_manifest(self):
        reg = self.registry(["true"])
        completed = self.run_entry("--names", "t", "--registry", str(reg))
        self.assertEqual(completed.returncode, 2)
        self.assertIn("missing output", completed.stderr)
        self.assertFalse((self.repo / "out/manifest.json").exists())

    def test_dry_run_prints_gate_order(self):
        completed = self.run_entry("--gate", "display-acceptance", "--dry-run", cwd=REPO)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertLess(completed.stdout.index("cpu-bundle"),
                        completed.stdout.index("remote-client"))
        self.assertFalse(any(self.work.iterdir()))
        self.assertFalse(any(self.build.iterdir()))

    def test_unknown_gate_exits_2(self):
        completed = self.run_entry("--gate", "__bogus__", "--dry-run", cwd=REPO)
        self.assertEqual(completed.returncode, 2)
        self.assertIn("unknown gate", completed.stderr)

    def test_shell_wrapper_dry_run(self):
        env = dict(os.environ)
        env.pop("BERINGIA_WORK", None)
        env.pop("BERINGIA_BUILD", None)
        completed = subprocess.run(
            ["bash", str(REPO / "scripts/build/artifacts.sh"), "--gate", "display-acceptance", "--dry-run"],
            cwd=REPO, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertLess(completed.stdout.index("cpu-bundle"),
                        completed.stdout.index("remote-client"))


if __name__ == "__main__":
    unittest.main()
