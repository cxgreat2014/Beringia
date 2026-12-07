#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Migrate legacy screenshot series to deduplicated lossless PNGs.

    shots_to_png.py bmp DIR... [--apply] [--manifest FILE]
    shots_to_png.py verify-bmp-manifest ROOT MANIFEST

A directory's `*.bmp` are read as tools/debug/shots.py reads old BMPs (32-bpp BI_RGB, bottom-up or
top-down), converted to 8-bit RGBA PNG with the fourth byte preserved, and recorded in the directory's
`frames.tsv`.  A picture already present in the directory is not written again: its line names the first
file, or `=prev` when it repeats the line immediately before.  Nothing is deleted until the PNG has been
read back and compared with the BMP.  Without --apply nothing is written or deleted.
"""
import argparse
import importlib.util
import os
import sys
from dataclasses import dataclass, field
from pathlib import Path


def _load_shots():
    here = Path(__file__).resolve()
    candidates = [here.parents[2] / "tools" / "debug" / "shots.py", here.parent / "shots.py"]
    for path in candidates:
        if path.exists():
            spec = importlib.util.spec_from_file_location("shots", path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            return module
    raise FileNotFoundError("tools/debug/shots.py")


shots = _load_shots()

HEADER = "%s\tfile\tsha256\twidth\theight\n"


@dataclass
class BmpSummary:
    files: int = 0
    bmp_bytes: int = 0
    distinct: int = 0
    png_bytes: int = 0
    png_estimate_bytes: int = 0
    deleted_bytes: int = 0
    failures: list[str] = field(default_factory=list)


def _clock_of(name):
    for clock, pattern in shots.LEGACY.items():
        match = pattern.match(name)
        if match:
            return clock, int(match.group(1))
    return None, None


def _read_rows(directory, apply):
    """(clock, rows, need_header).  Empty and half-written lists are recovered; a broken one raises."""
    path = directory / "frames.tsv"
    if not path.exists() or path.stat().st_size == 0:
        return None, [], True
    data = path.read_bytes()
    if not data.endswith(b"\n"):
        cut = data.rfind(b"\n")
        data = data[:cut + 1] if cut >= 0 else b""
        if apply:
            path.write_bytes(data)
        else:
            import tempfile
            with tempfile.TemporaryDirectory() as tmp:
                copy = Path(tmp) / "frames.tsv"
                copy.write_bytes(data)
                if not data:
                    return None, [], True
                return shots.read_frames(Path(tmp)) + (False,)
    if not data:
        return None, [], True
    return shots.read_frames(directory) + (False,)


def _png_ok(path, sha, width, height):
    try:
        w, h, rgba = shots.png_read(path)
    except (OSError, ValueError):
        return False
    return (w, h, shots.pixel_sha256(rgba)) == (width, height, sha)


def migrate_bmp_dir(directory, apply, manifest=None):
    """Migrate one directory; manifest is an optional callback (bmp_path, sha, width, height)."""
    directory = Path(directory)
    summary = BmpSummary()
    bmps = []
    clocks = set()
    for path in sorted(directory.glob("*.bmp")):
        clock, time = _clock_of(path.name)
        if clock is None:
            summary.failures.append("%s: not a screenshot name" % path)
            continue
        clocks.add(clock)
        bmps.append((time, path))
    if len(clocks) > 1:
        raise ValueError("%s: BMPs on different clocks: %s" % (directory, ", ".join(sorted(clocks))))
    if not bmps:
        return summary

    clock, rows, need_header = _read_rows(directory, apply)
    if clock is None and rows:
        raise ValueError("%s: frames.tsv has no clock" % directory)
    if clock is not None and clock not in clocks:
        raise ValueError("%s: frames.tsv is %s, BMPs are %s" % (directory, clock, ", ".join(sorted(clocks))))
    clock = clock or next(iter(clocks))

    listed = {row.time: row for row in rows}
    by_sha = {(row.sha256, row.width, row.height): row.file for row in rows
              if row.sha256 is not None and row.file is not None}
    for row in rows:
        path = directory / row.file
        if not path.exists() or not _png_ok(path, row.sha256, row.width, row.height):
            summary.failures.append("%s: frames.tsv names a missing or different PNG" % path)
            return summary

    need_header = need_header and apply
    if need_header:
        with open(directory / "frames.tsv", "w", newline="\n") as f:
            f.write(HEADER % clock)

    counted = set()
    last_key = (rows[-1].sha256, rows[-1].width, rows[-1].height) if rows else None
    for time, path in sorted(bmps):
        size = path.stat().st_size
        summary.files += 1
        summary.bmp_bytes += size
        if time in listed:
            row = listed[time]
            if not _png_ok(directory / row.file, row.sha256, row.width, row.height):
                summary.failures.append("%s: the listed PNG differs" % path)
                continue
            if manifest is not None:
                manifest(path, row.sha256, row.width, row.height)
            if apply:
                try:
                    path.unlink()
                    summary.deleted_bytes += size
                except OSError as e:
                    summary.failures.append("%s: %s" % (path, e))
            continue
        try:
            width, height, rgba = shots.bmp_decode(path.read_bytes())
        except (OSError, ValueError) as e:
            summary.failures.append("%s: %s" % (path, e))
            continue
        sha = shots.pixel_sha256(rgba)
        key = (sha, width, height)
        if key in by_sha:
            file = by_sha[key]
            png = directory / file
            if png.exists():
                if not _png_ok(png, sha, width, height):
                    summary.failures.append("%s: the shared PNG differs" % path)
                    continue
            elif apply:
                summary.failures.append("%s: the shared PNG is missing" % path)
                continue
        else:
            file = path.stem + ".png"
            png = directory / file
            if png.exists():
                if not _png_ok(png, sha, width, height):
                    summary.failures.append("%s: %s exists with other pixels" % (path, png))
                    continue
            else:
                summary.png_estimate_bytes += len(shots.png_encode(width, height, rgba))
                if apply:
                    shots.png_write(str(png), width, height, rgba)
                    if not _png_ok(png, sha, width, height):
                        summary.failures.append("%s: the written PNG differs" % png)
                        try:
                            png.unlink()
                        except OSError:
                            pass
                        continue
            by_sha[key] = file
            summary.distinct += 1
            if png.exists() and file not in counted:
                counted.add(file)
                summary.png_bytes += png.stat().st_size
        column = "=prev" if last_key == key and rows else file
        if manifest is not None:
            manifest(path, sha, width, height)
        if apply:
            with open(directory / "frames.tsv", "a", newline="\n") as f:
                f.write("%d\t%s\t%s\t%d\t%d\n" % (time, column, sha, width, height))
            if not _png_ok(directory / file, sha, width, height):
                summary.failures.append("%s: the recorded PNG differs" % path)
                continue
            try:
                path.unlink()
                summary.deleted_bytes += size
            except OSError as e:
                summary.failures.append("%s: %s" % (path, e))
        rows.append(shots.Frame(time, file, column == "=prev", sha, width, height))
        last_key = key
    return summary


def migrate_bmp_tree(root, apply, manifest_path=None):
    """Migrate every directory under root that holds *.bmp; aggregate the summaries."""
    root = Path(root)
    total = BmpSummary()
    manifest_file = None
    try:
        if manifest_path is not None:
            manifest_file = open(manifest_path, "w", newline="\n")

        def writer(path, sha, width, height):
            manifest_file.write("%s\t%s\t%d\t%d\n" % (Path(path).relative_to(root).as_posix(), sha, width, height))
            manifest_file.flush()

        for dirpath, _dirnames, filenames in os.walk(root):
            if any(name.lower().endswith(".bmp") for name in filenames):
                summary = migrate_bmp_dir(Path(dirpath), apply, writer if manifest_file else None)
                total.files += summary.files
                total.bmp_bytes += summary.bmp_bytes
                total.distinct += summary.distinct
                total.png_bytes += summary.png_bytes
                total.png_estimate_bytes += summary.png_estimate_bytes
                total.deleted_bytes += summary.deleted_bytes
                total.failures.extend(summary.failures)
    finally:
        if manifest_file is not None:
            manifest_file.close()
    return total


@dataclass
class RawSummary:
    files: int = 0
    raw_bytes: int = 0
    png_bytes: int = 0
    rewritten: int = 0
    deleted_bytes: int = 0
    io_errors: int = 0
    failures: list[str] = field(default_factory=list)


def _logical_rgba(raw, width, height, stride):
    return shots.rgba_from_bgra(raw, width, height, stride)


def _rgb_equal(a, b):
    return a[0::4] == b[0::4] and a[1::4] == b[1::4] and a[2::4] == b[2::4]


def migrate_raw_dir(directory, apply, stop_after_io_errors=None):
    """Check legacy raw screenshots against their PNGs and delete the raw only when lossless."""
    directory = Path(directory)
    summary = RawSummary()
    consecutive = 0
    counted = set()
    for path in sorted(directory.glob("*.raw")):
        geom = path.with_suffix(".geom")
        if not geom.exists():
            continue
        summary.files += 1
        size = path.stat().st_size
        summary.raw_bytes += size
        try:
            width, height, stride = (int(x) for x in geom.read_text().split())
            data = path.read_bytes()
            if len(data) != stride * height:
                raise ValueError("raw is %d bytes, geometry wants %d" % (len(data), stride * height))
            rgba = _logical_rgba(data, width, height, stride)
        except (OSError, ValueError) as e:
            summary.failures.append("%s: %s" % (path, e))
            continue
        png = path.with_suffix(".png")
        rewritten = False
        try:
            if png.exists():
                pw, ph, current = shots.image_read(png)
                if (pw, ph) != (width, height):
                    raise ValueError("%s is %dx%d, raw is %dx%d" % (png, pw, ph, width, height))
                if current == rgba:
                    pass
                elif _rgb_equal(current, rgba):
                    if apply:
                        shots.png_write(str(png), width, height, rgba)
                    rewritten = True
                    summary.rewritten += 1
                else:
                    raise ValueError("%s has different RGB pixels" % png)
            else:
                if apply:
                    shots.png_write(str(png), width, height, rgba)
                rewritten = True
                summary.rewritten += 1
            if rewritten and apply:
                if not _png_ok(png, shots.pixel_sha256(rgba), width, height):
                    raise ValueError("%s did not keep the raw's pixels" % png)
            if png.exists() and png not in counted:
                counted.add(png)
                summary.png_bytes += png.stat().st_size
            if apply:
                os.unlink(path)
                summary.deleted_bytes += size
            consecutive = 0
        except OSError as e:
            summary.io_errors += 1
            consecutive += 1
            summary.failures.append("%s: %s" % (path, e))
            if stop_after_io_errors is not None and consecutive >= stop_after_io_errors:
                break
        except ValueError as e:
            summary.failures.append("%s: %s" % (path, e))
    return summary


def migrate_raw_tree(root, apply, stop_after_io_errors=None):
    """Migrate every directory under root that holds *.raw; aggregate the summaries."""
    root = Path(root)
    total = RawSummary()
    stopped = False
    for dirpath, _dirnames, filenames in os.walk(root):
        if stopped or not any(name.lower().endswith(".raw") for name in filenames):
            continue
        summary = migrate_raw_dir(Path(dirpath), apply, stop_after_io_errors)
        total.files += summary.files
        total.raw_bytes += summary.raw_bytes
        total.png_bytes += summary.png_bytes
        total.rewritten += summary.rewritten
        total.deleted_bytes += summary.deleted_bytes
        total.io_errors += summary.io_errors
        total.failures.extend(summary.failures)
        if stop_after_io_errors is not None and summary.io_errors >= stop_after_io_errors:
            stopped = True
    return total


def verify_bmp_manifest(root, manifest_path):
    """Failures for a manifest whose PNGs no longer hold the recorded pixels."""
    root = Path(root)
    failures = []
    for line in Path(manifest_path).read_text().splitlines():
        fields = line.split("\t")
        if len(fields) != 4:
            failures.append("bad manifest line: %r" % line)
            continue
        rel, sha, width, height = fields[0], fields[1], int(fields[2]), int(fields[3])
        bmp = root / rel
        _clock, time = _clock_of(bmp.name)
        directory = bmp.parent
        try:
            rows = {row.time: row for row in shots.read_frames(directory)[1]}
        except (OSError, ValueError) as e:
            failures.append("%s: %s" % (directory / "frames.tsv", e))
            continue
        row = rows.get(time)
        if row is None or row.sha256 != sha or (row.width, row.height) != (width, height):
            failures.append("%s: no matching frames.tsv line" % rel)
            continue
        if not _png_ok(directory / row.file, sha, width, height):
            failures.append("%s: %s differs" % (rel, row.file))
    return failures


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="command", required=True)
    bmp = sub.add_parser("bmp", help="migrate a directory tree's BMP series")
    bmp.add_argument("dirs", nargs="+")
    bmp.add_argument("--apply", action="store_true")
    bmp.add_argument("--manifest", metavar="FILE")
    verify = sub.add_parser("verify-bmp-manifest", help="check a migration manifest against the PNGs")
    verify.add_argument("root")
    verify.add_argument("manifest")
    raw = sub.add_parser("raw", help="check legacy raw screenshots and delete the raw only when lossless")
    raw.add_argument("dirs", nargs="+")
    raw.add_argument("--apply", action="store_true")
    raw.add_argument("--stop-after-io-errors", type=int, metavar="N")
    args = ap.parse_args(argv)
    if args.command == "raw":
        failed = 0
        for root in args.dirs:
            summary = migrate_raw_tree(root, args.apply, args.stop_after_io_errors)
            print("%s: files=%d raw_bytes=%d png_bytes=%d rewritten=%d deleted=%d io_errors=%d failures=%d"
                  % (root, summary.files, summary.raw_bytes, summary.png_bytes, summary.rewritten,
                     summary.deleted_bytes, summary.io_errors, len(summary.failures)))
            for failure in summary.failures:
                print("  FAIL %s" % failure, file=sys.stderr)
            failed += len(summary.failures)
        return 1 if failed else 0
    if args.command == "bmp":
        failed = 0
        for root in args.dirs:
            summary = migrate_bmp_tree(root, args.apply, Path(args.manifest) if args.manifest else None)
            print("%s: files=%d bmp_bytes=%d distinct=%d png_bytes=%d png_estimate=%d deleted=%d failures=%d"
                  % (root, summary.files, summary.bmp_bytes, summary.distinct, summary.png_bytes,
                     summary.png_estimate_bytes, summary.deleted_bytes, len(summary.failures)))
            for failure in summary.failures:
                print("  FAIL %s" % failure, file=sys.stderr)
            failed += len(summary.failures)
        return 1 if failed else 0
    failures = verify_bmp_manifest(args.root, args.manifest)
    for failure in failures:
        print("FAIL %s" % failure)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
