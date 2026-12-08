#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Content-addressed storage for a run's log archive.

    logarchive_cas.py store LOGARCHIVE --store DIR [--apply] [--stop-after-io-errors N]
    logarchive_cas.py assemble LOGARCHIVE OUT --store DIR
    logarchive_cas.py migrate RUNS_ROOT [--apply] [--stop-after-io-errors N]
    logarchive_cas.py mirror RUN_DIR --src-store DIR --dst-store DIR
    logarchive_cas.py refs-missing RUN_DIR --src-store DIR --dst-store DIR

The store is `<runs>/../shared/uuidtext/<sha256>`.  A run's `logarchive/refs.tsv` maps each relative
path to its hash.  `assemble` rebuilds a complete archive in OUT with symlinks, for the decoder.  Without
--apply nothing is written or deleted.
"""
import argparse
import hashlib
import os
import re
import shutil
import sys
from dataclasses import dataclass, field
from pathlib import Path

REFS = "refs.tsv"
HEADER = "path\tsha256\n"
SHA_RE = re.compile(r"[0-9a-f]{64}")


@dataclass
class CasSummary:
    files: int = 0
    total_bytes: int = 0
    stored_new_bytes: int = 0
    deleted_bytes: int = 0
    io_errors: int = 0
    failures: list[str] = field(default_factory=list)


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


def _write_refs(logarchive, refs):
    path = Path(logarchive) / REFS
    tmp = path.with_name(path.name + ".tmp")
    text = HEADER + "".join("%s\t%s\n" % (rel, sha) for rel, sha in sorted(refs.items()))
    tmp.write_text(text, newline="\n")
    os.replace(tmp, path)


def store_logarchive(logarchive, store, apply, stop_after_io_errors=None, only_prefix=None,
                     exclude_prefix=None, verify_refs=True):
    """Put files under logarchive into store and leave refs; delete only after the store hash is checked.

    only_prefix/exclude_prefix limit the files moved to the store; the others stay in the run and assemble links
    them in place. verify_refs=False is for a later phase that trusts refs verified by an earlier phase.
    """
    logarchive = Path(logarchive)
    store = Path(store)
    summary = CasSummary()
    refs = read_refs(logarchive)
    if verify_refs:
        for rel, sha in refs.items():
            path = store / sha
            if not path.exists():
                raise FileNotFoundError("%s: %s is missing from the store" % (logarchive, rel))
            if sha256_file(path) != sha:
                raise ValueError("%s: the store copy of %s is corrupt" % (logarchive, rel))
    for path in sorted(p for p in logarchive.rglob("*") if p.is_file() and p != logarchive / REFS):
        rel = _safe_rel(path.relative_to(logarchive).as_posix())
        if only_prefix is not None and not rel.startswith(only_prefix):
            continue
        if exclude_prefix is not None and rel.startswith(exclude_prefix):
            continue
        size = path.stat().st_size
        sha = sha256_file(path)
        summary.files += 1
        summary.total_bytes += size
        target = store / sha
        if target.exists():
            if sha256_file(target) != sha:
                summary.failures.append("%s: the store copy is corrupt" % target)
                continue
        elif apply:
            store.mkdir(parents=True, exist_ok=True)
            tmp = store / (sha + ".tmp")
            shutil.copyfile(path, tmp)
            if sha256_file(tmp) != sha:
                tmp.unlink()
                summary.failures.append("%s: the copy did not verify" % path)
                continue
            os.replace(tmp, target)
            summary.stored_new_bytes += size
        refs[rel] = sha
    if apply:
        _write_refs(logarchive, refs)
        consecutive = 0
        for rel, sha in sorted(refs.items()):
            path = logarchive / rel
            if not path.exists():
                continue
            try:
                size = path.stat().st_size
                os.unlink(path)
                summary.deleted_bytes += size
                consecutive = 0
            except OSError as e:
                summary.io_errors += 1
                consecutive += 1
                summary.failures.append("%s: %s" % (path, e))
                if stop_after_io_errors is not None and consecutive >= stop_after_io_errors:
                    break
    return summary


def assemble(logarchive, out, store):
    """Rebuild logarchive in out with symlinks: refs point into store, unmigrated real files to themselves."""
    logarchive = Path(logarchive)
    out = Path(out)
    store = Path(store)
    refs = read_refs(logarchive)
    out.mkdir(parents=True, exist_ok=True)
    count = 0
    for rel, sha in refs.items():
        target = store / sha
        if not target.exists():
            raise FileNotFoundError("%s: %s is missing from the store" % (logarchive, rel))
        dest = out / rel
        if dest.exists() or dest.is_symlink():
            raise ValueError("%s: both a ref and a real file" % dest)
        dest.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(str(target), str(dest))
        count += 1
    for path in sorted(p for p in logarchive.rglob("*") if p.is_file() and p != logarchive / REFS):
        rel = _safe_rel(path.relative_to(logarchive).as_posix())
        if rel in refs:
            raise ValueError("%s: both a ref and a real file" % path)
        dest = out / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(str(path.resolve()), str(dest))
        count += 1
    return count


def migrate_runs(runs_root, apply, stop_after_io_errors=None):
    """Store every run's logarchive under runs_root; aggregate the summaries."""
    runs_root = Path(runs_root)
    store = store_for_runs_root(runs_root)
    total = CasSummary()
    for run in sorted(p for p in runs_root.iterdir() if p.is_dir()):
        logarchive = run / "macos-logs" / "logarchive"
        if not logarchive.is_dir():
            continue
        summary = store_logarchive(logarchive, store, apply, stop_after_io_errors)
        total.files += summary.files
        total.total_bytes += summary.total_bytes
        total.stored_new_bytes += summary.stored_new_bytes
        total.deleted_bytes += summary.deleted_bytes
        total.io_errors += summary.io_errors
        total.failures.extend(summary.failures)
        if stop_after_io_errors is not None and total.io_errors >= stop_after_io_errors:
            break
    return total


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
    store = sub.add_parser("store")
    store.add_argument("logarchive")
    store.add_argument("--store", required=True)
    store.add_argument("--apply", action="store_true")
    store.add_argument("--stop-after-io-errors", type=int, metavar="N")
    store.add_argument("--only-prefix", metavar="PREFIX", help="move only paths starting with PREFIX")
    store.add_argument("--exclude-prefix", metavar="PREFIX", help="leave paths starting with PREFIX in the run")
    store.add_argument("--skip-ref-verify", action="store_true",
                       help="do not re-hash refs written by an earlier phase")
    assemble_p = sub.add_parser("assemble")
    assemble_p.add_argument("logarchive")
    assemble_p.add_argument("out")
    assemble_p.add_argument("--store", required=True)
    migrate = sub.add_parser("migrate")
    migrate.add_argument("runs_root")
    migrate.add_argument("--apply", action="store_true")
    migrate.add_argument("--stop-after-io-errors", type=int, metavar="N")
    mirror = sub.add_parser("mirror")
    mirror.add_argument("run_dir")
    mirror.add_argument("--src-store", required=True)
    mirror.add_argument("--dst-store", required=True)
    missing = sub.add_parser("refs-missing")
    missing.add_argument("run_dir")
    missing.add_argument("--src-store", required=True)
    missing.add_argument("--dst-store", required=True)
    args = ap.parse_args(argv)
    if args.command == "store":
        summary = store_logarchive(args.logarchive, args.store, args.apply, args.stop_after_io_errors,
                                   args.only_prefix, args.exclude_prefix, not args.skip_ref_verify)
        print("files=%d total=%d stored_new=%d deleted=%d io_errors=%d failures=%d"
              % (summary.files, summary.total_bytes, summary.stored_new_bytes, summary.deleted_bytes,
                 summary.io_errors, len(summary.failures)))
        for failure in summary.failures:
            print("FAIL %s" % failure, file=sys.stderr)
        return 1 if summary.failures else 0
    if args.command == "assemble":
        count = assemble(args.logarchive, args.out, args.store)
        print("assembled %d files" % count)
        return 0
    if args.command == "migrate":
        summary = migrate_runs(args.runs_root, args.apply, args.stop_after_io_errors)
        print("files=%d total=%d stored_new=%d deleted=%d io_errors=%d failures=%d"
              % (summary.files, summary.total_bytes, summary.stored_new_bytes, summary.deleted_bytes,
                 summary.io_errors, len(summary.failures)))
        for failure in summary.failures:
            print("FAIL %s" % failure, file=sys.stderr)
        return 1 if summary.failures else 0
    if args.command == "mirror":
        copied = mirror_refs(args.run_dir, args.src_store, args.dst_store)
        print("copied %d bytes" % copied)
        return 0
    copied = refs_missing_bytes(args.run_dir, args.src_store, args.dst_store)
    print("missing %d bytes" % copied)
    return 0


if __name__ == "__main__":
    sys.exit(main())
