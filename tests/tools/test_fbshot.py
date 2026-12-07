#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/debug/fbshot.py: screenshots of /dev/beringia-fb, without the device.

The framebuffer and its geometry are files here (fbshot.DEV, fbshot.GEOMETRY), and fbshot.time a stand-in clock. A
screenshot is tools/debug/shots.py's lossless PNG: the framebuffer's B, G, R, X bytes as R, G, B, A, the X byte kept,
no row padding. A series (--every for boot-visual.sh's fb/, --series for experiment.sh's one shot at a time) also
keeps frames.tsv (clock epoch_ms), and a shot with the pixels and size of the series' last line is that line alone,
"=prev", even when each shot is its own process.
"""
import importlib.util
import os
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


fbshot = load("fbshot", "tools", "debug", "fbshot.py")
shots = load("shots", "tools", "debug", "shots.py")

W, H, STRIDE = 3, 2, 16            # one pixel of padding a row


def frame(seed):
    """B, G, R, X rows with padding (0xee); the X bytes vary and include 0."""
    out = bytearray()
    for y in range(H):
        for x in range(W):
            out += bytes(((seed + x) & 255, (seed * 3 + y) & 255, (seed + 7 * x + y) & 255, (0, 255, 128)[(x + y) % 3]))
        out += b"\xee" * (STRIDE - 4 * W)
    return bytes(out)


class Clock:
    """fbshot.time's stand-in: time() moves on a second per sleep(); sleep() also runs the test's next step."""

    def __init__(self, steps=()):
        self.now = 1796536484.651
        self.steps = list(steps)

    def time(self):
        return self.now

    def localtime(self, t=None):
        import time
        return time.gmtime(self.now if t is None else t)

    def strftime(self, fmt, t=None):
        import time
        return time.strftime(fmt, self.localtime() if t is None else t)

    def sleep(self, s):
        self.now += s
        if not self.steps:
            raise KeyboardInterrupt
        self.steps.pop(0)()


def device(raw):
    d = tempfile.mkdtemp(prefix="fbshot-dev-")
    fbshot.GEOMETRY = os.path.join(d, "geometry")
    fbshot.DEV = os.path.join(d, "fb")
    with open(fbshot.GEOMETRY, "w") as f:
        f.write("%d %d %d xrgb8888\n" % (W, H, STRIDE))
    with open(fbshot.DEV, "wb") as f:
        f.write(raw)


def main(*argv, clock=None):
    fbshot.time = clock or Clock()
    sys.argv = ["fbshot.py"] + list(argv)
    fbshot.main()


def test_one_shot_is_a_lossless_png():
    raw = frame(1)
    device(raw)
    d = tempfile.mkdtemp(prefix="fbshot-")
    main(os.path.join(d, "shot.png"))
    assert sorted(os.listdir(d)) == ["shot.png"], os.listdir(d)
    assert shots.png_read(os.path.join(d, "shot.png")) == (W, H, shots.rgba_from_bgra(raw, W, H, STRIDE))


def test_series_one_shot_per_process_repeats_as_a_line():
    # experiment.sh: fbshot.py --series RUN_DIR fb-<T>s.png at each time
    d = tempfile.mkdtemp(prefix="fbshot-")
    clock = Clock()
    want = []
    for t, seed in ((60, 1), (120, 1), (180, 2), (240, 2), (300, 1)):
        device(frame(seed))
        clock.now += 60
        main("--series", d, "fb-%ds.png" % t, clock=clock)
        want.append((round(clock.now * 1000), "fb-%ds.png" % t if t in (60, 180, 300) else "=prev"))
    assert sorted(os.listdir(d)) == ["fb-180s.png", "fb-300s.png", "fb-60s.png", "frames.tsv"], os.listdir(d)
    with open(os.path.join(d, "frames.tsv")) as f:
        lines = [line.rstrip("\n").split("\t") for line in f]
    assert lines[0] == ["epoch_ms", "file", "sha256", "width", "height"], lines
    assert [(int(x[0]), x[1]) for x in lines[1:]] == want, lines
    clock_name, rows = shots.read_frames(d)
    assert [r.file for r in rows] == ["fb-60s.png", "fb-60s.png", "fb-180s.png", "fb-180s.png", "fb-300s.png"]
    for r in rows:
        w, h, px = shots.png_read(os.path.join(d, r.file))
        assert (shots.pixel_sha256(px), w, h) == (r.sha256, r.width, r.height)
    assert shots.png_read(os.path.join(d, "fb-180s.png"))[2] == shots.rgba_from_bgra(frame(2), W, H, STRIDE)


def test_every_keeps_a_series_until_interrupted():
    # boot-visual.sh: fbshot.py --every 1 OUT/fb, ended by timeout
    d = os.path.join(tempfile.mkdtemp(prefix="fbshot-"), "fb")
    device(frame(1))
    clock = Clock([lambda: None, lambda: device(frame(2)), lambda: None])
    main("--every", "1", d, clock=clock)
    clock_name, rows = shots.read_frames(d)
    assert clock_name == "epoch_ms"
    assert [(r.time, r.repeat) for r in rows] == [(1796536484651, False), (1796536485651, True),
                                                  (1796536486651, False), (1796536487651, True)], rows
    assert sorted(os.listdir(d)) == ["fb-20261206-055444.png", "fb-20261206-055446.png", "frames.tsv"], os.listdir(d)


def test_every_skips_a_name_taken_in_the_same_second():
    # names have whole seconds: below a second apart, a new picture can get the last file's name; it is skipped, not
    # written over, and the series goes on
    d = os.path.join(tempfile.mkdtemp(prefix="fbshot-"), "fb")
    device(frame(1))
    clock = Clock([lambda: device(frame(2)), lambda: None])
    main("--every", "0.2", d, clock=clock)
    rows = shots.read_frames(d)[1]
    assert [(r.time, r.file) for r in rows] == [(1796536484651, "fb-20261206-055444.png"),
                                                (1796536485051, "fb-20261206-055445.png")], rows
    assert shots.png_read(os.path.join(d, rows[0].file))[2] == shots.rgba_from_bgra(frame(1), W, H, STRIDE)


def test_series_does_not_write_over_a_file():
    d = tempfile.mkdtemp(prefix="fbshot-")
    device(frame(1))
    main("--series", d, "fb-60s.png")
    device(frame(2))
    try:
        main("--series", d, "fb-60s.png")
    except SystemExit as e:
        assert "fb-60s.png" in str(e.code), e.code
    else:
        raise AssertionError("wrote fb-60s.png twice")
    assert shots.png_read(os.path.join(d, "fb-60s.png"))[2] == shots.rgba_from_bgra(frame(1), W, H, STRIDE)
    assert len(shots.read_frames(d)[1]) == 1


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all fbshot tests passed")
