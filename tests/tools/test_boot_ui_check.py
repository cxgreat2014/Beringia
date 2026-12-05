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


def dock_desktop_frame(w, h):
    """A dark-mode desktop (mean < 80) with a Dock: a bar-shaped dark run in the checker's
    progress-bar band, plus a bright window over the band's middle. Content is still above 3%,
    so it must classify as desktop, not as the dark boot screen."""
    rows = [[(44, 44, 44)] * w for _ in range(h)]
    y0, y1 = int(h * 0.88), int(h * 0.95)  # the Dock bar
    for y in range(y0, y1):
        for x in range(int(w * 0.06), int(w * 0.94)):
            rows[y][x] = (10, 10, 10)
    for y in range(int(h * 0.60), h):  # a bright window covering the band's middle
        for x in range(int(w * 0.44), int(w * 0.56)):
            rows[y][x] = (210, 210, 210)
    return rows


def dark_boot_frame(w, h):
    """The early dark progress screen: mean < 80, no bright content, a thin bar (fill 2 px)."""
    rows = [[(48, 48, 48)] * w for _ in range(h)]
    y0 = int(h * 0.88)  # bar_fill samples every second row: keep the bar on a sampled row
    for y in range(y0, y0 + 2):
        for x in range(int(w * 0.45), int(w * 0.45) + 2):
            rows[y][x] = (16, 16, 16)  # below the row background (48) minus the 25 threshold
    return rows


def test_dark_desktop_with_dock_is_desktop():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(2)]
    frames += [(3000 + i * 1000, dock_desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 0, r.stdout + r.stderr
    assert "PASS" in r.stdout


def test_dark_progress_screen_is_boot():
    w, h = 160, 100
    frames = [(1000 + i * 1000, dark_boot_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = run(make_dir(frames))
    assert r.returncode == 0, r.stdout + r.stderr
    assert "PASS" in r.stdout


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


def test_boot_window_pass():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(31)]
    r = run(make_dir(frames), "--boot-window", "30")
    assert r.returncode == 0, r.stdout + r.stderr
    assert "window" in r.stdout


def partial_gray_frame(w, h):
    """The grey Apple screen fading in: dark with a large light-grey region (mean < 80, bootgray ~0.25,
    content ~0.25). It is boot UI, not a desktop."""
    rows = [[(10, 10, 10)] * w for _ in range(h)]
    for y in range(int(h * 0.3), int(h * 0.8)):
        for x in range(int(w * 0.3), int(w * 0.8)):
            rows[y][x] = (212, 212, 212)
    return rows


def test_boot_window_tolerates_the_grey_fading_in():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(5)]
    frames += [(6000, partial_gray_frame(w, h), w, h)]
    frames += [(7000 + i * 1000, gray_frame(w, h), w, h) for i in range(25)]
    r = run(make_dir(frames), "--boot-window", "30")
    assert r.returncode == 0, r.stdout + r.stderr


def test_boot_window_fails_when_the_ui_goes_blank():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(10)]
    frames += [(11000 + i * 1000, blank_frame(w, h), w, h) for i in range(21)]
    r = run(make_dir(frames), "--boot-window", "30")
    assert r.returncode == 1, r.stdout + r.stderr
    assert "boot window" in (r.stdout + r.stderr)


def test_boot_window_needs_the_capture_to_reach_it():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(10)]
    r = run(make_dir(frames), "--boot-window", "30")
    assert r.returncode == 1, r.stdout + r.stderr
    assert "window" in (r.stdout + r.stderr)


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all boot_ui_check tests passed")
