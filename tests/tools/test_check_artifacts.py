#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The staleness checker: gate sets, repo containment, dependency propagation."""
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from tools.build.artifacts import Artifact, GATES
from tools.build.check_artifacts import check

# beringia-gpud's directory follows the test's BERINGIA_WORK, never a shell's real one (tools/build/artifacts.py)
os.environ.pop("BERINGIA_GPUD_OUT", None)

REPO = pathlib.Path(__file__).resolve().parents[2]


class CheckTest(unittest.TestCase):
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

    def test_gate_display_acceptance_requires_bundle_and_gpud(self):
        errors = check(GATES["display-acceptance"], self.repo, self.work, self.build)
        self.assertTrue(any(artifact == "remote-client" for artifact, _ in errors))

    def test_output_inside_repo_is_an_error(self):
        art = Artifact("bad", ("true",), (str(self.repo / "out"),), ("src",),
                       str(self.repo / "out"))
        errors = check(["bad"], self.repo, self.work, self.build, registry={"bad": art})
        self.assertTrue(any("inside the repository" in error for _, error in errors))

    def test_unknown_gate_exits_2(self):
        env = dict(os.environ, BERINGIA_WORK=str(self.work), BERINGIA_BUILD=str(self.build))
        completed = subprocess.run(
            [sys.executable, "-I", str(REPO / "tools/build/check_artifacts.py"),
             "--gate", "__bogus__"],
            cwd=self.repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(completed.returncode, 2)
        self.assertIn("unknown gate", completed.stderr)


if __name__ == "__main__":
    unittest.main()
