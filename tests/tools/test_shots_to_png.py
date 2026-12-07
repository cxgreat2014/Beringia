#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/archive/shots_to_png.py: BMP series become deduplicated lossless PNGs."""
import importlib.util
import struct
import tempfile
import unittest
import zlib
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


shots = load("shots", REPO / "tools" / "debug" / "shots.py")


def tool():
    return load("shots_to_png", REPO / "tools" / "archive" / "shots_to_png.py")


def write_bmp(path, rows, top_down=False):
    """rows: top-down [(r,g,b,a), ...]; 32-bpp BI_RGB, bottom-up unless top_down."""
    h, w = len(rows), len(rows[0])
    body = bytearray()
    for row in (rows if top_down else reversed(rows)):
        for r, g, b, a in row:
            body += bytes((b, g, r, a))
    header = struct.pack("<2sIHHI", b"BM", 54 + len(body), 0, 0, 54)
    info = struct.pack("<IiiHHIIiiII", 40, w, -h if top_down else h, 1, 32, 0,
                       len(body), 2835, 2835, 0, 0)
    path.write_bytes(header + info + bytes(body))


def rgba(rows):
    return b"".join(bytes((r, g, b, a)) for row in rows for r, g, b, a in row)


def write_raw(path, rows):
    h, w = len(rows), len(rows[0])
    stride = w * 4
    body = bytearray()
    for row in rows:
        for r, g, b, a in row:
            body += bytes((b, g, r, a))
    path.with_suffix(".geom").write_text(f"{w} {h} {stride}\n")
    path.write_bytes(bytes(body))


def write_rgb_png(path, rows):
    """An 8-bit RGB PNG (colour type 2), as old fbshot.py wrote."""
    h, w = len(rows), len(rows[0])
    raw = b"".join(b"\0" + bytes(c for px in row for c in px) for row in rows)

    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    path.write_bytes(b"\x89PNG\r\n\x1a\n" +
                     chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) +
                     chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def frame_lines(path):
    return path.read_text().splitlines()


class ShotsToPngTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.t = tool()
        self.a = [[(10, 20, 30, 0), (40, 50, 60, 255)],
                  [(70, 80, 90, 128), (1, 2, 3, 255)]]
        self.b = [[(5, 6, 7, 255), (8, 9, 10, 0)],
                  [(11, 12, 13, 64), (14, 15, 16, 255)]]

    def tearDown(self):
        self.tmp.cleanup()

    def test_bmp_is_lossless_png_and_bmp_deleted(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        summary = self.t.migrate_bmp_dir(self.dir, True)
        self.assertEqual(summary.files, 1)
        self.assertEqual(summary.distinct, 1)
        self.assertFalse((self.dir / "cap-1000.bmp").exists())
        w, h, got = shots.png_read(self.dir / "cap-1000.png")
        self.assertEqual((w, h, got), (2, 2, rgba(self.a)))
        self.assertEqual(frame_lines(self.dir / "frames.tsv")[0],
                         "epoch_ms\tfile\tsha256\twidth\theight")

    def test_dry_run_writes_nothing(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        summary = self.t.migrate_bmp_dir(self.dir, False)
        self.assertTrue((self.dir / "cap-1000.bmp").exists())
        self.assertFalse((self.dir / "frames.tsv").exists())
        self.assertFalse((self.dir / "cap-1000.png").exists())
        self.assertEqual(summary.distinct, 1)
        self.assertGreater(summary.png_estimate_bytes, 0)

    def test_dry_run_duplicate_does_not_require_a_planned_png(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        write_bmp(self.dir / "cap-1001.bmp", self.a)
        summary = self.t.migrate_bmp_dir(self.dir, False)
        self.assertEqual(summary.failures, [])
        self.assertEqual(summary.distinct, 1)

    def test_adjacent_duplicate_is_prev(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        write_bmp(self.dir / "cap-1001.bmp", self.a)
        self.t.migrate_bmp_dir(self.dir, True)
        clock, rows = shots.read_frames(self.dir)
        self.assertEqual(clock, "epoch_ms")
        self.assertEqual(len(rows), 2)
        self.assertTrue(rows[1].repeat)
        self.assertEqual(rows[1].file, "cap-1000.png")
        self.assertEqual(sorted(p.name for p in self.dir.glob("*.png")), ["cap-1000.png"])

    def test_non_adjacent_duplicate_names_the_first_file(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        write_bmp(self.dir / "cap-1001.bmp", self.b)
        write_bmp(self.dir / "cap-1002.bmp", self.a)
        self.t.migrate_bmp_dir(self.dir, True)
        _clock, rows = shots.read_frames(self.dir)
        self.assertEqual(rows[2].file, "cap-1000.png")
        self.assertFalse(rows[2].repeat)
        self.assertEqual(sorted(p.name for p in self.dir.glob("*.png")),
                         ["cap-1000.png", "cap-1001.png"])

    def test_existing_frames_tsv_is_resumed(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        self.t.migrate_bmp_dir(self.dir, True)
        write_bmp(self.dir / "cap-1001.bmp", self.b)
        self.t.migrate_bmp_dir(self.dir, True)
        _clock, rows = shots.read_frames(self.dir)
        self.assertEqual([r.time for r in rows], [1000, 1001])
        self.assertEqual(rows[1].file, "cap-1001.png")

    def test_empty_or_half_frames_tsv_recovered(self):
        with self.subTest("empty"):
            d = self.dir / "empty"
            d.mkdir()
            write_bmp(d / "cap-1000.bmp", self.a)
            (d / "frames.tsv").write_bytes(b"")
            self.t.migrate_bmp_dir(d, True)
            self.assertEqual(len(shots.read_frames(d)[1]), 1)
        with self.subTest("half line"):
            d = self.dir / "half"
            d.mkdir()
            write_bmp(d / "cap-1000.bmp", self.a)
            (d / "frames.tsv").write_bytes(b"epoch_ms\tfile\tsha256\twidth\theight\n1000\tcap-1000.png\tdead")
            self.t.migrate_bmp_dir(d, True)
            self.assertEqual(len(shots.read_frames(d)[1]), 1)

    def test_bad_bmp_is_kept_and_reported(self):
        (self.dir / "cap-1000.bmp").write_bytes(b"nope")
        summary = self.t.migrate_bmp_dir(self.dir, True)
        self.assertEqual(len(summary.failures), 1)
        self.assertTrue((self.dir / "cap-1000.bmp").exists())

    def test_existing_png_with_other_pixels_keeps_the_bmp(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        shots.png_write(str(self.dir / "cap-1000.png"), 2, 2, rgba(self.b))
        summary = self.t.migrate_bmp_dir(self.dir, True)
        self.assertEqual(len(summary.failures), 1)
        self.assertTrue((self.dir / "cap-1000.bmp").exists())
        self.assertEqual(shots.png_read(self.dir / "cap-1000.png")[2], rgba(self.b))

    def test_mixed_clocks_refused(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        write_bmp(self.dir / "present-g2000-x.bmp", self.b)
        with self.assertRaises(ValueError):
            self.t.migrate_bmp_dir(self.dir, True)
        self.assertTrue((self.dir / "cap-1000.bmp").exists())
        self.assertTrue((self.dir / "present-g2000-x.bmp").exists())

    def test_tree_walks_nested_directories(self):
        viewer = self.dir / "viewer"
        viewer.mkdir()
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        write_bmp(viewer / "cap-2000.bmp", self.b)
        summary = self.t.migrate_bmp_tree(self.dir, True)
        self.assertEqual(summary.files, 2)
        self.assertTrue((self.dir / "frames.tsv").exists())
        self.assertTrue((viewer / "frames.tsv").exists())
        self.assertTrue((self.dir / "cap-1000.png").exists())
        self.assertTrue((viewer / "cap-2000.png").exists())

    def test_frames_tsv_is_lf_only(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        self.t.migrate_bmp_dir(self.dir, True)
        self.assertNotIn(b"\r", (self.dir / "frames.tsv").read_bytes())

    def test_manifest_round_trip(self):
        write_bmp(self.dir / "cap-1000.bmp", self.a)
        manifest = self.dir / "manifest.tsv"
        self.t.migrate_bmp_tree(self.dir, True, manifest)
        self.assertEqual(self.t.verify_bmp_manifest(self.dir, manifest), [])
        shots.png_write(str(self.dir / "cap-1000.png"), 2, 2, rgba(self.b))
        self.assertEqual(len(self.t.verify_bmp_manifest(self.dir, manifest)), 1)


    def test_raw_matching_rgba_png_deletes_raw(self):
        write_raw(self.dir / "desktop.raw", self.a)
        shots.png_write(str(self.dir / "desktop.png"), 2, 2, rgba(self.a))
        summary = self.t.migrate_raw_dir(self.dir, True)
        self.assertEqual(summary.files, 1)
        self.assertFalse((self.dir / "desktop.raw").exists())
        self.assertEqual(shots.png_read(self.dir / "desktop.png")[2], rgba(self.a))

    def test_raw_opaque_rewrites_png_with_wrong_alpha(self):
        rows = [[(1, 2, 3, 255), (4, 5, 6, 255)], [(7, 8, 9, 255), (10, 11, 12, 255)]]
        bad = [[(1, 2, 3, 7), (4, 5, 6, 7)], [(7, 8, 9, 7), (10, 11, 12, 7)]]
        write_raw(self.dir / "desktop.raw", rows)
        shots.png_write(str(self.dir / "desktop.png"), 2, 2, rgba(bad))
        self.t.migrate_raw_dir(self.dir, True)
        self.assertFalse((self.dir / "desktop.raw").exists())
        self.assertEqual(shots.png_read(self.dir / "desktop.png")[2], rgba(rows))

    def test_raw_alpha_not_255_rewrites_rgba_png(self):
        rows = [[(1, 2, 3, 7), (4, 5, 6, 7)], [(7, 8, 9, 7), (10, 11, 12, 7)]]
        opaque = [[(1, 2, 3, 255), (4, 5, 6, 255)], [(7, 8, 9, 255), (10, 11, 12, 255)]]
        write_raw(self.dir / "desktop.raw", rows)
        shots.png_write(str(self.dir / "desktop.png"), 2, 2, rgba(opaque))
        self.t.migrate_raw_dir(self.dir, True)
        self.assertFalse((self.dir / "desktop.raw").exists())
        self.assertEqual(shots.png_read(self.dir / "desktop.png")[2], rgba(rows))

    def test_raw_without_png_writes_png(self):
        write_raw(self.dir / "desktop.raw", self.a)
        self.t.migrate_raw_dir(self.dir, True)
        self.assertFalse((self.dir / "desktop.raw").exists())
        self.assertEqual(shots.png_read(self.dir / "desktop.png")[2], rgba(self.a))

    def test_raw_png_rgb_mismatch_keeps_raw(self):
        write_raw(self.dir / "desktop.raw", self.a)
        shots.png_write(str(self.dir / "desktop.png"), 2, 2, rgba(self.b))
        summary = self.t.migrate_raw_dir(self.dir, True)
        self.assertEqual(len(summary.failures), 1)
        self.assertTrue((self.dir / "desktop.raw").exists())

    def test_bad_geom_keeps_raw(self):
        write_raw(self.dir / "desktop.raw", self.a)
        (self.dir / "desktop.geom").write_text("2 2 4\n")
        summary = self.t.migrate_raw_dir(self.dir, True)
        self.assertEqual(len(summary.failures), 1)
        self.assertTrue((self.dir / "desktop.raw").exists())
        (self.dir / "texture.raw").write_bytes(b"no geom")
        summary = self.t.migrate_raw_dir(self.dir, True)
        self.assertEqual(len(summary.failures), 1)
        self.assertTrue((self.dir / "texture.raw").exists())

    def test_raw_dry_run_writes_nothing(self):
        write_raw(self.dir / "desktop.raw", self.a)
        shots.png_write(str(self.dir / "desktop.png"), 2, 2, rgba(self.a))
        summary = self.t.migrate_raw_dir(self.dir, False)
        self.assertTrue((self.dir / "desktop.raw").exists())
        self.assertGreater(summary.png_bytes, 0)

    def test_stop_after_two_io_errors(self):
        from unittest import mock
        for i in range(3):
            write_raw(self.dir / f"shot{i}.raw", self.a)
            shots.png_write(str(self.dir / f"shot{i}.png"), 2, 2, rgba(self.a))
        with mock.patch("os.unlink", side_effect=OSError("io")):
            summary = self.t.migrate_raw_dir(self.dir, True, stop_after_io_errors=2)
        self.assertEqual(summary.files, 2)
        self.assertEqual(len(summary.failures), 2)
        self.assertTrue((self.dir / "shot2.raw").exists())

    def test_tree_walks_nested_raw(self):
        d = self.dir / "runs" / "id" / "e2e"
        d.mkdir(parents=True)
        write_raw(d / "desktop.raw", self.a)
        summary = self.t.migrate_raw_tree(self.dir, True)
        self.assertEqual(summary.files, 1)
        self.assertTrue((d / "desktop.png").exists())
        self.assertFalse((d / "desktop.raw").exists())

    def test_rgb_png_branch_is_exercised(self):
        write_raw(self.dir / "desktop.raw", self.a)
        write_rgb_png(self.dir / "desktop.png", [[(r, g, b) for r, g, b, _a in row] for row in self.a])
        self.t.migrate_raw_dir(self.dir, True)
        self.assertFalse((self.dir / "desktop.raw").exists())
        self.assertEqual(shots.png_read(self.dir / "desktop.png")[2], rgba(self.a))


if __name__ == "__main__":
    unittest.main()
