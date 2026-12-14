#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/archive/logarchive_cas.py (mirror and refs; store and assemble are Rust's, crates/cli/src/run/logarchive.rs)."""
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
