#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""A run's log archive by content: what tools/docs/archive_runs.py needs to move runs with their store.

    logarchive_cas.py mirror RUN_DIR --src-store DIR --dst-store DIR
    logarchive_cas.py refs-missing RUN_DIR --src-store DIR --dst-store DIR

The store is `<runs>/../shared/uuidtext/<sha256>`.  A run's `logarchive/refs.tsv` maps each relative path to its
hash.  Storing a run's archive and assembling it for the decoder are `beringia debug logarchive store|assemble`
(crates/cli/src/run/logarchive.rs, migration step 6); the one-time move of the old runs (migrate, --known-map,
--delete-trees; docs/superpowers/plans/2026-12-08-artifact-dedupe-completion.md, done) is removed.
"""
import argparse
import hashlib
import os
import re
import shutil
import sys
from pathlib import Path

REFS = "refs.tsv"
HEADER = "path\tsha256\n"
SHA_RE = re.compile(r"[0-9a-f]{64}")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def store_for_runs_root(runs_root):
    return Path(runs_root).parent / "shared" / "uuidtext"


def _safe_rel(rel):
    if not rel or rel.startswith("/") or "\\" in rel:
        raise ValueError("bad relative path %r" % rel)
    if any(part in ("", ".", "..") for part in rel.split("/")):
        raise ValueError("bad relative path %r" % rel)
    return rel


def read_refs(logarchive):
    """{relative path: sha256} from logarchive/refs.tsv; {} when the file is absent."""
    path = Path(logarchive) / REFS
    if not path.exists():
        return {}
    text = path.read_text()
    if not text:
        return {}
    lines = text.splitlines()
    if lines[0] != HEADER.rstrip("\n"):
        raise ValueError("%s: header %r" % (path, lines[0]))
    refs = {}
    for line in lines[1:]:
        fields = line.split("\t")
        if len(fields) != 2:
            raise ValueError("%s: %r" % (path, line))
        rel = _safe_rel(fields[0])
        if not SHA_RE.fullmatch(fields[1]):
            raise ValueError("%s: bad sha256 %r" % (path, fields[1]))
        if rel in refs:
            raise ValueError("%s: duplicate %s" % (path, rel))
        refs[rel] = fields[1]
    return refs


def mirror_refs(run_dir, src_store, dst_store):
    """Copy every hash a run's refs need from src_store to dst_store; return the copied bytes."""
    run_dir = Path(run_dir)
    src_store = Path(src_store)
    dst_store = Path(dst_store)
    refs = read_refs(run_dir / "macos-logs" / "logarchive")
    if not refs:
        return 0
    dst_store.mkdir(parents=True, exist_ok=True)
    copied = 0
    for rel, sha in sorted(refs.items()):
        dst = dst_store / sha
        if dst.exists():
            if sha256_file(dst) != sha:
                raise ValueError("%s: the destination copy of %s is corrupt" % (dst_store, rel))
            continue
        src = src_store / sha
        if not src.exists() or sha256_file(src) != sha:
            raise FileNotFoundError("%s: %s is missing from the source store" % (src_store, rel))
        tmp = dst_store / (sha + ".tmp")
        shutil.copyfile(src, tmp)
        if sha256_file(tmp) != sha:
            tmp.unlink()
            raise ValueError("%s: the copy did not verify" % dst)
        os.replace(tmp, dst)
        copied += src.stat().st_size
    return copied


def refs_missing_bytes(run_dir, src_store, dst_store):
    """Bytes mirror_refs would copy, without copying anything."""
    run_dir = Path(run_dir)
    src_store = Path(src_store)
    dst_store = Path(dst_store)
    refs = read_refs(run_dir / "macos-logs" / "logarchive")
    if not refs:
        return 0
    missing = 0
    for rel, sha in sorted(refs.items()):
        dst = dst_store / sha
        if dst.exists():
            if sha256_file(dst) != sha:
                raise ValueError("%s: the destination copy of %s is corrupt" % (dst_store, rel))
            continue
        src = src_store / sha
        if not src.exists() or sha256_file(src) != sha:
            raise FileNotFoundError("%s: %s is missing from the source store" % (src_store, rel))
        missing += src.stat().st_size
    return missing


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="command", required=True)
    for name in ("mirror", "refs-missing"):
        p = sub.add_parser(name)
        p.add_argument("run_dir")
        p.add_argument("--src-store", required=True)
        p.add_argument("--dst-store", required=True)
    args = ap.parse_args(argv)
    if args.command == "mirror":
        copied = mirror_refs(args.run_dir, args.src_store, args.dst_store)
        print("copied %d bytes" % copied)
        return 0
    missing = refs_missing_bytes(args.run_dir, args.src_store, args.dst_store)
    print("missing %d bytes" % missing)
    return 0


if __name__ == "__main__":
    sys.exit(main())
