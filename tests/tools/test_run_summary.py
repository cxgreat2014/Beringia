#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/debug/run-summary.py's screenshots: the share of lit pixels and the colours of each.

A run directory holds either today's series (experiment.sh's fb-<T>s.png through fbshot.py --series: lossless RGBA PNGs
and frames.tsv, a repeated shot a "=prev" line and no file) or, from older runs, fb-<T>s.png alone (fbshot.py's 8-bit
RGB PNGs). Both must be summarized, every line of frames.tsv a screenshot, and the alpha byte (the framebuffer's X)
must not count.
"""
import importlib.util
import json
import os
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
SUMMARY = os.path.join(REPO, "tools", "debug", "run-summary.py")


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = load("shots", "tools", "debug", "shots.py")
W = H = 8                           # sampled every 4th row and column: 4 samples


def picture(lit_samples, alpha=0):
    """RGBA bytes whose 4 sampled pixels are: lit_samples of them bright (each another colour), the rest black."""
    px = bytearray(bytes((0, 0, 0, alpha)) * (W * H))
    for i, (x, y) in enumerate(((0, 0), (4, 0), (0, 4), (4, 4))[:lit_samples]):
        o = (y * W + x) * 4
        px[o:o + 3] = bytes((200, 10 * i, 50))
    return bytes(px)


def old_fbshot_png(rgba):
    """fbshot.py's PNG before the series: 8-bit RGB, filter 0."""
    rows = b"".join(b"\0" + bytes(b for i, b in enumerate(rgba[y * W * 4:(y + 1) * W * 4]) if i % 4 != 3)
                    for y in range(H))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", W, H, 8, 2, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def summarize(d):
    r = subprocess.run([sys.executable, "-I", SUMMARY, d], capture_output=True, text=True)
    assert r.returncode == 0, r.stdout + r.stderr
    with open(os.path.join(d, "summary.json")) as f:
        return json.load(f)["screenshots"], r.stdout


def test_old_run_rgb_pngs():
    d = tempfile.mkdtemp(prefix="run-")
    for t, lit in ((120, 1), (60, 0), (180, 4)):
        with open(os.path.join(d, "fb-%ds.png" % t), "wb") as f:
            f.write(old_fbshot_png(picture(lit)))
    got, _ = summarize(d)
    assert got == [{"file": "fb-60s.png", "lit": 0, "colours": 1}, {"file": "fb-120s.png", "lit": 0.25, "colours": 2},
                   {"file": "fb-180s.png", "lit": 1.0, "colours": 4}], got


def test_series_every_line_a_screenshot():
    d = tempfile.mkdtemp(prefix="run-")
    for t, lit in ((60, 1), (120, 1), (180, 4)):
        shots.Frames(d, "epoch_ms", resume=True).add(1000 * t, "fb-%ds.png" % t, W, H, picture(lit))
    got, out = summarize(d)
    assert got == [{"file": "fb-60s.png", "lit": 0.25, "colours": 2},
                   {"file": "=prev", "picture": "fb-60s.png", "lit": 0.25, "colours": 2},
                   {"file": "fb-180s.png", "lit": 1.0, "colours": 4}], got
    assert "=prev (fb-60s.png) lit=0.25" in out, out


def test_alpha_does_not_count():
    d = tempfile.mkdtemp(prefix="run-")
    shots.Frames(d, "epoch_ms").add(1, "fb-60s.png", W, H, picture(2, alpha=255))
    e = tempfile.mkdtemp(prefix="run-")
    shots.Frames(e, "epoch_ms").add(1, "fb-60s.png", W, H, picture(2, alpha=0))
    assert summarize(d)[0] == summarize(e)[0] == [{"file": "fb-60s.png", "lit": 0.5, "colours": 3}]


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all run-summary tests passed")
