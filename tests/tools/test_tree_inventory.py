#!/usr/bin/env python3
"""Tests for tools/repo/tree_inventory.py, run against real git repos in temp dirs."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools" / "repo"))
from tree_inventory import inventory  # noqa: E402


def git(cwd, *args):
    subprocess.run(
        ["git", "-c", "safe.directory=*", "-c", "user.name=t", "-c", "user.email=t@t",
         "-c", "commit.gpgsign=false", "-C", str(cwd), *args],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


class InventoryTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        root = Path(self._tmp.name)
        self.canonical = root / "canonical"
        self.clone = root / "clone"
        self.canonical.mkdir()
        git(self.canonical, "init", "-q", "-b", "main")
        (self.canonical / ".gitignore").write_text("build/\n")
        (self.canonical / "a.txt").write_text("one\n")
        git(self.canonical, "add", ".")
        git(self.canonical, "commit", "-q", "-m", "base")
        git(root, "clone", "-q", str(self.canonical), str(self.clone))

    def dirty(self):
        c = self.clone
        (c / "a.txt").write_text("stashed\n")
        git(c, "stash")
        (c / "b.txt").write_text("new commit\n")
        git(c, "add", "b.txt")
        git(c, "commit", "-q", "-m", "clone commit")
        (c / "a.txt").write_text("modified\n")
        (c / "u.txt").write_text("untracked\n")
        (c / "build").mkdir()
        (c / "build" / "x.o").write_text("junk\n")

    def kinds(self, items):
        return sorted(i["kind"] for i in items)

    def test_finds_each_kind(self):
        self.dirty()
        items = inventory(self.clone, self.canonical)
        self.assertEqual(self.kinds(items), ["commit", "stash", "uncommitted", "untracked"])
        by = {i["kind"]: i for i in items}
        self.assertEqual(by["uncommitted"]["ref"], "a.txt")
        self.assertEqual(by["untracked"]["ref"], "u.txt")
        self.assertEqual(by["stash"]["ref"], "stash@{0}")
        self.assertEqual(by["commit"]["detail"], "clone commit")

    def test_clean_clone_is_zero(self):
        self.assertEqual(inventory(self.clone, self.canonical), [])

    def test_ignored_files_are_not_unique(self):
        (self.clone / "build").mkdir()
        (self.clone / "build" / "x.o").write_text("junk\n")
        self.assertEqual(inventory(self.clone, self.canonical), [])

    def test_preserved_content_not_reported(self):
        self.dirty()
        git(self.canonical, "fetch", "-q", str(self.clone), "HEAD:refs/heads/rescue")
        git(self.canonical, "checkout", "-q", "-b", "rescue2")
        (self.canonical / "a.txt").write_text("modified\n")
        (self.canonical / "u.txt").write_text("untracked\n")
        git(self.canonical, "add", ".")
        git(self.canonical, "commit", "-q", "-m", "preserve")
        # the clone's branch name may be main; fetch whatever HEAD is
        items = inventory(self.clone, self.canonical)
        self.assertEqual(self.kinds(items), ["stash"])


if __name__ == "__main__":
    unittest.main()
