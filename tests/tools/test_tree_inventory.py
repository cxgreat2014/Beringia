#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/repo/tree_inventory.py, run against real git repos in temp dirs."""
import os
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


    # --- fix round 1: content the first version silently dropped ---

    def by_ref(self, items, kind):
        return {i["ref"]: i for i in items if i["kind"] == kind}

    def test_untracked_nested_repo_reported(self):
        nested = self.clone / "nested"
        nested.mkdir()
        git(nested, "init", "-q")
        (nested / "f").write_text("x\n")
        git(nested, "add", "f")
        git(nested, "commit", "-q", "-m", "n")
        items = inventory(self.clone, self.canonical)
        self.assertEqual(self.kinds(items), ["untracked"])
        self.assertEqual(items[0]["detail"], "unhashable")

    def test_newline_named_file_reported(self):
        (self.clone / "nl\nname.txt").write_text("hello\n")
        items = inventory(self.clone, self.canonical)
        self.assertEqual([i["ref"] for i in items], ["nl\nname.txt"])
        self.assertEqual(items[0]["detail"], "6")

    def test_non_utf8_name_reported(self):
        raw = os.path.join(os.fsencode(self.clone), b"\xff.txt")
        with open(raw, "w") as f:
            f.write("data\n")
        items = inventory(self.clone, self.canonical)
        self.assertEqual(len(items), 1)
        self.assertEqual(os.fsencode(items[0]["ref"]), b"\xff.txt")

    def test_modified_gitlink_reported(self):
        sub = self.clone / "sub"
        sub.mkdir()
        git(sub, "init", "-q", "-b", "main")
        (sub / "f").write_text("1\n")
        git(sub, "add", "f")
        git(sub, "commit", "-q", "-m", "s1")
        git(self.clone, "add", "sub")
        git(self.clone, "commit", "-q", "-m", "add sub")
        (sub / "f").write_text("2\n")
        git(sub, "commit", "-q", "-am", "s2")
        items = inventory(self.clone, self.canonical)
        self.assertEqual(self.by_ref(items, "uncommitted")["sub"]["detail"], "unhashable")

    def test_symlink_reported(self):
        os.symlink("a.txt", self.clone / "link")
        items = inventory(self.clone, self.canonical)
        self.assertEqual([(i["kind"], i["ref"]) for i in items], [("untracked", "link")])

    def test_deleted_tracked_file_not_reported(self):
        (self.clone / "a.txt").unlink()
        self.assertEqual(inventory(self.clone, self.canonical), [])

    def test_staged_add_reported(self):
        (self.clone / "s.txt").write_text("staged\n")
        git(self.clone, "add", "s.txt")
        items = inventory(self.clone, self.canonical)
        self.assertEqual([(i["kind"], i["ref"], i["detail"]) for i in items], [("uncommitted", "s.txt", "A")])

    def test_detached_head(self):
        git(self.clone, "checkout", "-q", "--detach")
        self.assertEqual(inventory(self.clone, self.canonical), [])
        (self.clone / "d.txt").write_text("d\n")
        git(self.clone, "add", "d.txt")
        git(self.clone, "commit", "-q", "-m", "detached commit")
        items = inventory(self.clone, self.canonical)
        self.assertEqual([i["detail"] for i in items], ["detached commit"])

    def test_unborn_tree_with_staged_file(self):
        fresh = Path(self._tmp.name) / "fresh"
        fresh.mkdir()
        git(fresh, "init", "-q", "-b", "main")
        (fresh / "n.txt").write_text("new\n")
        git(fresh, "add", "n.txt")
        items = inventory(fresh, self.canonical)
        self.assertEqual([(i["kind"], i["ref"]) for i in items], [("uncommitted", "n.txt")])

    def test_broken_head_raises(self):
        (self.clone / ".git" / "HEAD").write_text("0123456789abcdef0123456789abcdef01234567\n")
        with self.assertRaises(RuntimeError):
            inventory(self.clone, self.canonical)


if __name__ == "__main__":
    unittest.main()
