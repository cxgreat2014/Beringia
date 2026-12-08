#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/archive/logarchive_cas.py."""
import hashlib
import importlib.util
import os
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def tool():
    return load("logarchive_cas", REPO / "tools" / "archive" / "logarchive_cas.py")


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def make_logarchive(run, files):
    root = Path(run) / "macos-logs" / "logarchive"
    root.mkdir(parents=True, exist_ok=True)
    for rel, data in files.items():
        write(root / rel, data)
    return root


def make_run(root, run_id, files):
    return make_logarchive(Path(root) / run_id, files)


class LogarchiveCasTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.t = tool()

    def tearDown(self):
        self.tmp.cleanup()

    def test_store_for_runs_root_c_and_e(self):
        self.assertEqual(self.t.store_for_runs_root(Path("/mnt/c/Users/solar/xnu-work/runs")),
                         Path("/mnt/c/Users/solar/xnu-work/shared/uuidtext"))
        self.assertEqual(self.t.store_for_runs_root(Path("/mnt/e/beringia-archive/runs")),
                         Path("/mnt/e/beringia-archive/shared/uuidtext"))

    def test_store_writes_one_copy_for_identical_files(self):
        data = b"same"
        logarchive = make_logarchive(self.dir, {"dsc/a": data, "00/b": data})
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True)
        self.assertEqual(summary.files, 2)
        self.assertEqual([p.name for p in store.iterdir()], [sha(data)])
        refs = self.t.read_refs(logarchive)
        self.assertEqual(refs, {"dsc/a": sha(data), "00/b": sha(data)})
        self.assertFalse((logarchive / "dsc/a").exists())
        self.assertFalse((logarchive / "00/b").exists())
        self.assertTrue((logarchive / "refs.tsv").exists())

    def test_dry_run_writes_nothing(self):
        logarchive = make_logarchive(self.dir, {"dsc/a": b"a"})
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, False)
        self.assertEqual(summary.files, 1)
        self.assertFalse(store.exists())
        self.assertTrue((logarchive / "dsc/a").exists())
        self.assertFalse((logarchive / "refs.tsv").exists())

    def test_store_merges_existing_refs(self):
        logarchive = make_logarchive(self.dir, {"dsc/a": b"a"})
        store = self.dir / "store"
        self.t.store_logarchive(logarchive, store, True)
        write(logarchive / "00/b", b"b")
        self.t.store_logarchive(logarchive, store, True)
        refs = self.t.read_refs(logarchive)
        self.assertEqual(refs, {"dsc/a": sha(b"a"), "00/b": sha(b"b")})
        self.assertTrue((store / sha(b"a")).exists())
        self.assertTrue((store / sha(b"b")).exists())

    def test_store_only_prefix_leaves_other_files(self):
        logarchive = make_logarchive(self.dir, {"dsc/a": b"a", "00/b": b"b"})
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True, only_prefix="dsc/")
        self.assertEqual(summary.files, 1)
        self.assertEqual(self.t.read_refs(logarchive), {"dsc/a": sha(b"a")})
        self.assertFalse((logarchive / "dsc/a").exists())
        self.assertTrue((logarchive / "00/b").exists())
        out = self.dir / "out"
        self.t.assemble(logarchive, out, store)
        self.assertEqual((out / "dsc/a").read_bytes(), b"a")
        self.assertEqual((out / "00/b").read_bytes(), b"b")

    def test_store_exclude_prefix_leaves_dsc(self):
        logarchive = make_logarchive(self.dir, {"dsc/a": b"a", "00/b": b"b"})
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True, exclude_prefix="dsc/")
        self.assertEqual(summary.files, 1)
        self.assertEqual(self.t.read_refs(logarchive), {"00/b": sha(b"b")})
        self.assertTrue((logarchive / "dsc/a").exists())
        self.assertFalse((logarchive / "00/b").exists())
        out = self.dir / "out"
        self.t.assemble(logarchive, out, store)
        self.assertEqual((out / "dsc/a").read_bytes(), b"a")
        self.assertEqual((out / "00/b").read_bytes(), b"b")

    def test_store_skip_ref_verify(self):
        logarchive = make_logarchive(self.dir, {})
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % sha(b"missing"))
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, False, verify_refs=False)
        self.assertEqual(summary.files, 0)
        self.assertEqual(self.t.read_refs(logarchive), {"dsc/a": sha(b"missing")})

    def test_known_map_skips_content(self):
        logarchive = make_logarchive(self.dir, {"00/a": b"other!"})
        known = b"known!"
        known_sha = sha(known)
        src = self.dir / "src"
        write(src / known_sha, known)
        known_map = self.dir / "known.tsv"
        known_map.write_text("%s\t%s\t%d\n" % ("00/a", known_sha, len(known)))
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True, known_map=known_map, known_source=src,
                                          exclude_prefix="dsc/", verify_refs=False)
        self.assertEqual(summary.files, 1)
        self.assertEqual(summary.known_files, 1)
        self.assertEqual(self.t.read_refs(logarchive), {"00/a": known_sha})
        self.assertFalse((logarchive / "00/a").exists())
        self.assertEqual((store / known_sha).read_bytes(), known)

    def test_known_map_new_file_is_hashed(self):
        logarchive = make_logarchive(self.dir, {"00/b": b"new"})
        known_map = self.dir / "known.tsv"
        known_map.write_text("")
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True, known_map=known_map,
                                          exclude_prefix="dsc/", verify_refs=False)
        self.assertEqual(summary.files, 1)
        self.assertEqual(summary.known_files, 0)
        self.assertEqual(self.t.read_refs(logarchive), {"00/b": sha(b"new")})
        self.assertEqual((store / sha(b"new")).read_bytes(), b"new")

    def test_known_map_missing_source_hashes_the_file(self):
        logarchive = make_logarchive(self.dir, {"00/a": b"x"})
        known_map = self.dir / "known.tsv"
        known_map.write_text("00/a\t%s\t1\n" % sha(b"y"))
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True, known_map=known_map,
                                          exclude_prefix="dsc/", verify_refs=False)
        self.assertEqual(summary.known_files, 0)
        self.assertEqual(self.t.read_refs(logarchive), {"00/a": sha(b"x")})
        self.assertEqual((store / sha(b"x")).read_bytes(), b"x")

    def test_delete_trees_removes_covered_directories(self):
        logarchive = make_logarchive(self.dir, {"00/a": b"a", "00/c": b"c", "dsc/d": b"d"})
        known_map = self.dir / "known.tsv"
        known_map.write_text("")
        store = self.dir / "store"
        summary = self.t.store_logarchive(logarchive, store, True, known_map=known_map,
                                          exclude_prefix="dsc/", verify_refs=False, delete_trees=True)
        self.assertEqual(summary.files, 2)
        self.assertEqual(summary.trees_removed, 1)
        self.assertFalse((logarchive / "00").exists())
        self.assertTrue((logarchive / "dsc/d").exists())
        self.assertEqual(self.t.read_refs(logarchive), {"00/a": sha(b"a"), "00/c": sha(b"c")})
        self.assertEqual(summary.deleted_bytes, 2)

    def test_assemble_uses_given_store(self):
        logarchive = make_logarchive(self.dir, {"00/real": b"real"})
        store = self.dir / "store"
        write(store / sha(b"dsc"), b"dsc")
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % sha(b"dsc"))
        out = self.dir / "out"
        count = self.t.assemble(logarchive, out, store)
        self.assertEqual(count, 2)
        self.assertTrue((out / "dsc/a").is_symlink())
        self.assertEqual((out / "dsc/a").read_bytes(), b"dsc")
        self.assertTrue((out / "00/real").is_symlink())
        self.assertEqual((out / "00/real").read_bytes(), b"real")
        with self.assertRaises(FileNotFoundError):
            self.t.assemble(logarchive, self.dir / "out2", self.dir / "wrong")

    def test_assemble_missing_hash_raises(self):
        logarchive = make_logarchive(self.dir, {})
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % sha(b"missing"))
        with self.assertRaises(FileNotFoundError):
            self.t.assemble(logarchive, self.dir / "out", self.dir / "store")

    def test_refs_path_traversal_rejected(self):
        logarchive = make_logarchive(self.dir, {})
        (logarchive / "refs.tsv").write_text("path\tsha256\n../x\t%s\n" % sha(b"x"))
        with self.assertRaises(ValueError):
            self.t.read_refs(logarchive)

    def test_refs_sha_format_rejected(self):
        for bad in ("../../x", "/abs", "", "abc"):
            with self.subTest(bad=bad):
                logarchive = make_logarchive(self.dir / bad.replace("/", "_"), {})
                (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % bad)
                with self.assertRaises(ValueError):
                    self.t.read_refs(logarchive)

    def test_migrate_two_runs_shares_identical_files(self):
        runs = self.dir / "runs"
        one = make_run(runs, "one", {"dsc/a": b"dsc", "00/u": b"u"})
        two = make_run(runs, "two", {"dsc/a": b"dsc", "00/u": b"u"})
        summary = self.t.migrate_runs(runs, True)
        self.assertEqual(summary.files, 4)
        store = self.t.store_for_runs_root(runs)
        self.assertEqual(sorted(p.name for p in store.iterdir()), sorted([sha(b"dsc"), sha(b"u")]))
        self.assertEqual(self.t.read_refs(one), {"dsc/a": sha(b"dsc"), "00/u": sha(b"u")})
        self.assertEqual(self.t.read_refs(two), {"dsc/a": sha(b"dsc"), "00/u": sha(b"u")})

    def test_migrate_resumes(self):
        runs = self.dir / "runs"
        logarchive = make_run(runs, "one", {"dsc/a": b"a"})
        self.t.migrate_runs(runs, True)
        first = self.t.read_refs(logarchive)
        self.t.migrate_runs(runs, True)
        self.assertEqual(self.t.read_refs(logarchive), first)
        self.assertEqual(len(list(self.t.store_for_runs_root(runs).iterdir())), 1)

    def test_store_stops_within_run_after_two_io_errors(self):
        from unittest import mock
        logarchive = make_logarchive(self.dir, {"dsc/a": b"a", "00/b": b"b", "00/c": b"c"})
        store = self.dir / "store"
        with mock.patch("os.unlink", side_effect=OSError("io")) as m:
            summary = self.t.store_logarchive(logarchive, store, True, stop_after_io_errors=2)
        self.assertEqual(summary.io_errors, 2)
        self.assertEqual(m.call_count, 2)
        self.assertEqual(len(self.t.read_refs(logarchive)), 3)
        self.assertTrue((logarchive / "dsc/a").exists())
        self.assertTrue((logarchive / "00/b").exists())
        self.assertTrue((logarchive / "00/c").exists())

    def test_migrate_stops_after_two_io_errors(self):
        from unittest import mock
        runs = self.dir / "runs"
        a = make_run(runs, "a", {"dsc/a": b"a"})
        b = make_run(runs, "b", {"dsc/a": b"a"})
        c = make_run(runs, "c", {"dsc/a": b"a"})
        with mock.patch("os.unlink", side_effect=OSError("io")):
            summary = self.t.migrate_runs(runs, True, stop_after_io_errors=2)
        self.assertEqual(summary.io_errors, 2)
        self.assertTrue((a / "dsc/a").exists())
        self.assertTrue((b / "dsc/a").exists())
        self.assertTrue((c / "dsc/a").exists())
        self.assertFalse((c / "refs.tsv").exists())

    def test_mirror_refs_copies_missing_hashes(self):
        run = self.dir / "runs" / "one"
        logarchive = make_run(self.dir / "runs", "one", {"dsc/a": b"a"})
        write(self.dir / "src" / sha(b"a"), b"a")
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % sha(b"a"))
        copied = self.t.mirror_refs(run, self.dir / "src", self.dir / "dst")
        self.assertEqual(copied, 1)
        self.assertEqual((self.dir / "dst" / sha(b"a")).read_bytes(), b"a")

    def test_mirror_refs_verifies_existing_destination(self):
        run = self.dir / "runs" / "one"
        logarchive = make_run(self.dir / "runs", "one", {"dsc/a": b"a"})
        write(self.dir / "src" / sha(b"a"), b"a")
        write(self.dir / "dst" / sha(b"a"), b"corrupt")
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % sha(b"a"))
        with self.assertRaises(ValueError):
            self.t.mirror_refs(run, self.dir / "src", self.dir / "dst")


if __name__ == "__main__":
    unittest.main()
