#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tests/gpu/boot_ui_check.py: the boot UI continuity oracle.

The checker reads a boot's capture directory and fails when the viewer shows nothing (black) for longer than --gap-max
seconds between the first boot-progress frame and the first desktop frame. A directory is either today's (lossless
PNGs and frames.tsv, a repeated frame a "=prev" line and no file: tools/debug/shots.py) or one from before them
(cap-<epoch-ms>.bmp, 32 bpp, rows bottom-up, as the .NET capture and the viewer's dump wrote them), which must stay
readable until it is migrated. Every case runs on both, from the same pictures: the verdict, the printed timeline and
the JSON summary (the frame count included) must be the same.
"""
import importlib.util
import json
import os
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
CHECKER = os.path.join(REPO, "tests", "gpu", "boot_ui_check.py")


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = load("shots", "tools", "debug", "shots.py")


def write_bmp(path, w, h, rows, alpha=0, bpp=32):
    """rows: top-down list of rows, each a list of (b, g, r) tuples; a BMP with rows bottom-up (32 bpp: alpha as the
    fourth byte, 0 as the viewer's dump wrote it)."""
    row_bytes = w * bpp // 8
    pad = (-row_bytes) % 4
    data = bytearray()
    for y in range(h - 1, -1, -1):
        line = bytearray()
        for b, g, r in rows[y]:
            line += bytes((b, g, r, alpha)) if bpp == 32 else bytes((b, g, r))
        line += b"\x00" * pad
        data += line
    info = struct.pack("<IiiHHIIiiII", 40, w, h, 1, bpp, 0, len(data), 2835, 2835, 0, 0)
    header = b"BM" + struct.pack("<IHHI", 14 + 40 + len(data), 0, 0, 14 + 40)
    with open(path, "wb") as f:
        f.write(header + info + bytes(data))


def rgba(rows, alpha=255):
    """The PNG's bytes of rows of (b, g, r) tuples: R, G, B, A, rows top-down."""
    out = bytearray()
    for row in rows:
        for b, g, r in row:
            out += bytes((r, g, b, alpha))
    return bytes(out)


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
    r = check(frames)
    assert r.returncode == 0, r.stdout + r.stderr
    assert "PASS" in r.stdout


def test_dark_progress_screen_is_boot():
    w, h = 160, 100
    frames = [(1000 + i * 1000, dark_boot_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = check(frames)
    assert r.returncode == 0, r.stdout + r.stderr
    assert "PASS" in r.stdout


def blank_frame(w, h):
    return [[(0, 0, 0)] * w for _ in range(h)]


def bmp_dir(frames, **kw):
    """The frames as a directory from before the PNGs: cap-<ms>.bmp each."""
    d = tempfile.mkdtemp(prefix="bootui-bmp-")
    for ms, rows, w, h in frames:
        write_bmp(os.path.join(d, "cap-%d.bmp" % ms), w, h, rows, **kw)
    return d


def png_dir(frames, alpha=255):
    """The frames as boot-visual.ps1 and the viewer write them now: cap-<ms>.png and frames.tsv, a frame equal to the
    one before a =prev line."""
    d = tempfile.mkdtemp(prefix="bootui-png-")
    f = shots.Frames(d, "epoch_ms")
    for ms, rows, w, h in frames:
        f.add(ms, "cap-%d.png" % ms, w, h, rgba(rows, alpha))
    return d


def run(d, *extra):
    return subprocess.run([sys.executable, "-I", CHECKER, d] + list(extra),
                          capture_output=True, text=True)


def run_json(d, *extra):
    """(result, summary without its dir)"""
    out = os.path.join(tempfile.mkdtemp(prefix="bootui-json-"), "s.json")
    r = run(d, "--json", out, *extra)
    summary = None
    if os.path.exists(out):
        with open(out) as f:
            summary = json.load(f)
        summary.pop("dir")
    return r, summary


def same(da, db, *extra):
    """The checker's verdict, timeline and summary on directory da and on db, which hold the same pictures; they must be
    the same. The result on db."""
    ra, sa = run_json(da, *extra)
    rb, sb = run_json(db, *extra)
    assert (ra.returncode, ra.stdout, sa) == (rb.returncode, rb.stdout, sb), \
        "%s:\n%s%s%s\n%s:\n%s%s%s" % (da, ra.stdout, ra.stderr, sa, db, rb.stdout, rb.stderr, sb)
    return rb


def check(frames, *extra):
    """The checker on frames as an old BMP directory and as PNGs with frames.tsv: the same, or the test fails."""
    return same(bmp_dir(frames), png_dir(frames), *extra)


def test_pass_boot_then_desktop():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, desktop_frame(w, h), w, h) for i in range(10)]
    r = check(frames)
    assert r.returncode == 0, r.stdout + r.stderr
    assert "PASS" in r.stdout


def test_fail_black_gap():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(20)]
    frames += [(24000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = check(frames)
    assert r.returncode == 1, r.stdout + r.stderr
    assert "blank" in (r.stdout + r.stderr).lower()


def test_pass_short_gap():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(3)]
    frames += [(7000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = check(frames)
    assert r.returncode == 0, r.stdout + r.stderr


def test_fail_six_second_gap():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(6)]
    frames += [(10000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = check(frames)
    assert r.returncode == 1, r.stdout + r.stderr


def test_missing_desktop():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(30)]
    r = check(frames)
    assert r.returncode == 1, r.stdout + r.stderr
    assert "desktop" in (r.stdout + r.stderr).lower()


def test_another_geometry():
    w, h = 800, 600
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(2)]
    frames += [(3000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = check(frames)
    assert r.returncode == 0, r.stdout + r.stderr


def test_no_boot_frame():
    w, h = 160, 100
    frames = [(1000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = check(frames)
    assert r.returncode == 2, r.stdout + r.stderr


def test_boot_window_pass():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(31)]
    r = check(frames, "--boot-window", "30")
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
    r = check(frames, "--boot-window", "30")
    assert r.returncode == 0, r.stdout + r.stderr


def test_boot_window_fails_when_the_ui_goes_blank():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(10)]
    frames += [(11000 + i * 1000, blank_frame(w, h), w, h) for i in range(21)]
    r = check(frames, "--boot-window", "30")
    assert r.returncode == 1, r.stdout + r.stderr
    assert "boot window" in (r.stdout + r.stderr)


def test_boot_window_needs_the_capture_to_reach_it():
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(10)]
    r = check(frames, "--boot-window", "30")
    assert r.returncode == 1, r.stdout + r.stderr
    assert "window" in (r.stdout + r.stderr)


def test_png_directory_counts_repeats_as_frames():
    # 3 grey frames and 10 desktop frames are 2 files and 11 =prev lines; the oracle still sees 13 frames
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, desktop_frame(w, h), w, h) for i in range(10)]
    d = png_dir(frames)
    assert sorted(n for n in os.listdir(d) if n.endswith(".png")) == ["cap-1000.png", "cap-4000.png"], os.listdir(d)
    r, summary = run_json(d)
    assert r.returncode == 0, r.stdout + r.stderr
    assert summary["frames"] == 13 and summary["first_desktop_ms"] == 4000, summary


def test_a_line_may_name_an_earlier_png():
    # ruling AD-3: a migrated directory keeps each picture once, and a line names whichever earlier PNG has it
    w, h = 160, 100
    g, k, dk = gray_frame(w, h), blank_frame(w, h), desktop_frame(w, h)
    seq = [(1000, g), (2000, k), (3000, g), (4000, k), (5000, k), (6000, dk), (7000, g), (8000, dk)]
    frames = [(ms, rows, w, h) for ms, rows in seq]
    d = tempfile.mkdtemp(prefix="bootui-ad3-")
    first = {}
    lines = []
    for ms, rows in seq:
        px = rgba(rows)
        sha = shots.pixel_sha256(px)
        if sha not in first:
            first[sha] = "cap-%d.png" % ms
            shots.png_write(os.path.join(d, first[sha]), w, h, px)
            lines.append("%d\t%s\t%s\t%d\t%d" % (ms, first[sha], sha, w, h))
        elif lines[-1].split("\t")[2] == sha:
            lines.append("%d\t=prev\t%s\t%d\t%d" % (ms, sha, w, h))
        else:
            lines.append("%d\t%s\t%s\t%d\t%d" % (ms, first[sha], sha, w, h))
    with open(os.path.join(d, "frames.tsv"), "w", newline="\n") as f:
        f.write("epoch_ms\tfile\tsha256\twidth\theight\n" + "\n".join(lines) + "\n")
    assert len([n for n in os.listdir(d) if n.endswith(".png")]) == 3
    r = same(bmp_dir(frames), d)
    assert r.returncode == 0, r.stdout + r.stderr


def test_a_migration_not_finished_reads_as_the_whole():
    # frames.tsv for the frames converted so far, BMPs for the rest (and one converted but not yet deleted): the same as
    # the BMP directory. So is a BMP that failed the migration's check and stayed.
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(6)]
    frames += [(10000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    d = png_dir(frames[:7])
    for ms, rows, fw, fh in frames[6:]:
        write_bmp(os.path.join(d, "cap-%d.bmp" % ms), fw, fh, rows)
    r = same(bmp_dir(frames), d)
    assert r.returncode == 1, r.stdout + r.stderr


def test_alpha_is_not_looked_at():
    # the viewer's dump wrote alpha 0, gpud 255, GDI+ anything at the scaled edges; the classes depend on colour alone
    w, h = 160, 100
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, blank_frame(w, h), w, h) for i in range(3)]
    frames += [(7000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = same(bmp_dir(frames, alpha=0), png_dir(frames, alpha=0))
    assert r.returncode == 0, r.stdout + r.stderr
    same(bmp_dir(frames, alpha=200), png_dir(frames, alpha=255))


def test_24bpp_bmp_directory_still_reads():
    w, h = 161, 100                     # 483 bytes a row: padded
    frames = [(1000 + i * 1000, gray_frame(w, h), w, h) for i in range(3)]
    frames += [(4000 + i * 1000, desktop_frame(w, h), w, h) for i in range(5)]
    r = same(bmp_dir(frames, bpp=24), png_dir(frames))
    assert r.returncode == 0, r.stdout + r.stderr


def test_no_frames_or_a_broken_list_is_an_input_error():
    d = tempfile.mkdtemp(prefix="bootui-")
    r = run(d)
    assert r.returncode == 2, r.stdout + r.stderr
    with open(os.path.join(d, "frames.tsv"), "w") as f:
        f.write("epoch_ms\tfile\tsha256\twidth\theight\n1000\t=prev\t%s\t1\t1\n" % ("0" * 64))
    r = run(d)
    assert r.returncode == 2 and "frames.tsv" in r.stderr, r.stdout + r.stderr
    d = png_dir([(1000, gray_frame(8, 8), 8, 8)])
    os.remove(os.path.join(d, "cap-1000.png"))
    r = run(d)
    assert r.returncode == 2 and "cap-1000.png" in r.stderr, r.stdout + r.stderr


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all boot_ui_check tests passed")
