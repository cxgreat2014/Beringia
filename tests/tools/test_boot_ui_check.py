#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tests/gpu/boot_ui_check.py: the boot UI continuity oracle.

The checker reads a boot's viewer capture (cap-<epoch-ms>.bmp and captures.log, the Windows-side
boot-visual series) and fails when the viewer shows nothing (black) for longer than --gap-max seconds
between the first boot-progress frame and the first desktop frame. The fixtures here are synthetic
BMPs in the same 32bpp layout the .NET capture writes, so the checker's own BMP reader is exercised.
"""
import os
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
CHECKER = os.path.join(REPO, "tests", "gpu", "boot_ui_check.py")


def write_bmp(path, w, h, rows):
    """rows: top-down list of rows, each a list of (b, g, r) tuples; 32bpp BMP, bottom-up."""
    row_bytes = w * 4
    pad = (-row_bytes) % 4
    data = bytearray()
    for y in range(h - 1, -1, -1):
        line = bytearray()
        for b, g, r in rows[y]:
            line += bytes((b, g, r, 0))
        line += b"\x00" * pad
        data += line
    info = struct.pack("<IiiHHIIiiII", 40, w, h, 1, 32, 0, len(data), 2835, 2835, 0, 0)
    header = b"BM" + struct.pack("<IHHI", 14 + 40 + len(data), 0, 0, 14 + 40)
    with open(path, "wb") as f:
        f.write(header + info + bytes(data))


def gray_frame(w, h):
    """The light-grey Apple-logo boot screen with a progress bar."""
    rows = [[(212, 212, 212)] * w for _ in range(h)]
    for y in range(int(h * 0.45), int(h * 0.55)):
        for x in range(int(w * 0.45), int(w * 0.55)):
            rows[y][x] = (90, 90, 90)
    y0 = int(h * 0.89)
    for x in range(int(w * 0.2), int(w * 0.8)):
        rows[y0][x] = (190, 190, 190)
    for x in range(int(w * 0.2), int(w * 0.2) + max(2, w // 60)):
        rows[y0][x] = (60, 60, 60)
    return rows


def desktop_frame(w, h):
    """Dark desktop with a bright alert window and a red test window (content well above 3%)."""
    rows = [[(40, 40, 40)] * w for _ in range(h)]
    for y in range(int(h * 0.25), int(h * 0.7)):
        for x in range(int(w * 0.3), int(w * 0.7)):
            rows[y][x] = (30, 30, 210)  # BGR red -> max channel 210
    return rows


def blank_frame(w, h):
    return [[(0, 0, 0)] * w for _ in range(h)]


def make_dir(frames):
    d = tempfile.mkdtemp(prefix="bootui-")
    for ms, rows, w, h in frames:
        write_bmp(os.path.join(d, "cap-%d.bmp" % ms), w, h, rows)
    return d


def run(d, *extra):
    return subprocess.run([sys.executable, "-I", CHECKER, d] + list(extra),
                          capture_output=True, text=True)


def test_pass_boot_then_desktop():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, desktop_frame(w, h), w, h) for i in range(10)]
    r = run(make_dir(frames))
    assert r.returncode == 0, r.stdout + r.stderr
    assert "PASS" in r.stdout


def test_fail_black_gap():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(20)]
    frames += [(24000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 1, r.stdout + r.stderr
    assert "blank" in (r.stdout + r.stderr).lower()


def test_pass_short_gap():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(3)]
    frames += [(7000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 0, r.stdout + r.stderr


def test_fail_six_second_gap():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(6)]
    frames += [(10000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 1, r.stdout + r.stderr


def test_missing_desktop():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(30)]
    r = run(make_dir(frames))
    assert r.returncode == 1, r.stdout + r.stderr
    assert "desktop" in (r.stdout + r.stderr).lower()


def test_another_geometry():
    w, h = 800, 600
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(2)]
    frames += [(3000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 0, r.stdout + r.stderr


def test_no_boot_frame():
    w, h = 160, 100
    frames = [(1000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 2, r.stdout + r.stderr


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all boot_ui_check tests passed")
