#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Manifest writing and checking: sources, outputs, commit and dependencies."""
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from tools.build.artifacts import Artifact
from tools.build.manifest import check_manifest, git_info, write_manifest


class ManifestTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = pathlib.Path(self.tmp.name)
        (self.repo / "src").mkdir()
        (self.repo / "src/a.txt").write_text("one")
        (self.repo / "src2").mkdir()
        (self.repo / "src2/b.txt").write_text("two")
        (self.repo / "out/dep").mkdir(parents=True)
        (self.repo / "out/dep/x").write_text("x")
        (self.repo / "out/top").mkdir()
        (self.repo / "out/top/y").write_text("y")
        (self.repo / "out/x").write_text("x")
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

    def artifact(self):
        return Artifact("t", ("true",), (str(self.repo / "out/x"),), ("src",), str(self.repo / "out"))

    def write(self, artifact, registry=None):
        return write_manifest(self.repo, self.repo, self.repo, artifact, registry=registry)

    def check(self, artifact, registry=None):
        return check_manifest(self.repo, self.repo, self.repo, artifact, registry=registry)

    def test_write_then_detect_source_change_and_new_file(self):
        art = self.artifact()
        self.write(art)
        self.assertEqual(self.check(art), [])
        (self.repo / "src/a.txt").write_text("changed")
        self.assertTrue(any("source changed" in e for e in self.check(art)))
        (self.repo / "src/new.txt").write_text("new")
        self.assertTrue(any("new source" in e for e in self.check(art)))

    def test_partial_output_fails(self):
        art = self.artifact()
        self.write(art)
        (self.repo / "out/x").unlink()
        self.assertTrue(any("missing output" in e for e in self.check(art)))

    def test_a_commit_that_changes_no_source_leaves_it_current(self):
        # a documentation commit, or a git pull of one: the artifact is what it was (docs/current-issues.md,
        # "The customer entry refuses to start after a commit that changes only documentation")
        art = self.artifact()
        self.write(art)
        self.git("commit", "--allow-empty", "-m", "next")

        self.assertEqual(self.check(art), [])

    def test_dependency_rebuild_makes_dependent_stale(self):
        dep = Artifact("dep", ("true",), ("x",), ("src",), str(self.repo / "out/dep"))
        top = Artifact("top", ("true",), ("y",), ("src2",), str(self.repo / "out/top"),
                       deps=("dep",))
        registry = {"dep": dep, "top": top}
        self.write(dep, registry)
        self.write(top, registry)
        self.assertEqual(self.check(top, registry), [])
        (self.repo / "out/dep/x").write_text("v2")
        self.write(dep, registry)
        self.assertTrue(any("dependency changed: dep" in e for e in self.check(top, registry)))

    def test_output_outside_manifest_dir(self):
        elsewhere = self.repo / "elsewhere"
        elsewhere.write_text("x")
        art = Artifact("t", ("true",), (str(elsewhere),), ("src",), str(self.repo / "out"))
        with self.assertRaises(ValueError):
            self.write(art)

    def test_git_reads_pass_safe_directory(self):
        calls = []

        def fake_run(argv, **kwargs):
            calls.append(argv)
            return subprocess.CompletedProcess(argv, 0, stdout="deadbeef\n", stderr="")

        with mock.patch("tools.build.manifest.subprocess.run", side_effect=fake_run):
            info = git_info(self.repo)
        self.assertEqual(info["commit"], "deadbeef")
        self.assertTrue(calls)
        for argv in calls:
            self.assertIn(f"safe.directory={self.repo}", argv)

    def test_registry_builder_change_is_stale(self):
        art = self.artifact()
        self.write(art)
        changed = Artifact("t", ("false",), art.outputs, art.sources, art.manifest_dir)
        self.assertTrue(any("builder changed:" in error for error in self.check(changed)))

    def test_registry_new_output_is_stale(self):
        art = self.artifact()
        self.write(art)
        (self.repo / "out/y").write_text("y")
        changed = Artifact("t", art.builder,
                           (str(self.repo / "out/x"), str(self.repo / "out/y")),
                           art.sources, art.manifest_dir)
        self.assertTrue(any("new output:" in error for error in self.check(changed)))

    def test_registry_artifact_name_change_is_stale(self):
        art = self.artifact()
        self.write(art)
        changed = Artifact("other", art.builder, art.outputs, art.sources, art.manifest_dir)
        self.assertTrue(any("manifest: artifact" in error for error in self.check(changed)))


if __name__ == "__main__":
    unittest.main()


class TheRegistry(unittest.TestCase):
    """Staleness follows the sources alone, so every file a builder sources is one of its artifact's sources."""

    def test_every_file_a_builder_sources_is_a_source(self):
        import re
        from tools.build.artifacts import ARTIFACTS
        repo = pathlib.Path(__file__).resolve().parents[2]
        pattern = re.compile(r'^\s*(?:\.|source) "\$\(dirname "\$0"\)/([^"]+)"', re.M)

        def covered(rel, sources):
            return any(rel == s or rel.startswith(s.rstrip("/") + "/") for s in sources)

        for name, art in ARTIFACTS.items():
            scripts = [a for a in art.builder if a.endswith(".sh")]
            seen = set()
            while scripts:
                script = scripts.pop()
                if script in seen:
                    continue
                seen.add(script)
                text = (repo / script).read_text(encoding="utf-8")
                for rel in pattern.findall(text):
                    target = (repo / script).parent.joinpath(rel).resolve().relative_to(repo).as_posix()
                    self.assertTrue(covered(target, art.sources), f"{name}: {script} sources {target}, not a source")
                    scripts.append(target)

