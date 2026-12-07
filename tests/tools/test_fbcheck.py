#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tests/e2e/fbcheck.py: the end-to-end tests' framebuffer grabs and checks, without a framebuffer.

A grab is OUT.png alone (tools/debug/shots.py's 8-bit RGBA: the framebuffer's B, G, R, X reordered, X kept, the row
padding dropped); there is no OUT.raw or OUT.geom any more, and colours and changed read the PNG. fbshot.grab is
replaced by a fake framebuffer.
"""
import importlib.util
import os
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


fbcheck = load("fbcheck", "tests", "e2e", "fbcheck.py")
shots = load("shots", "tools", "debug", "shots.py")

W, H, STRIDE = 4, 4, 20           # a pixel of padding a row


def framebuffer(colour_at, x_byte=0):
    """XRGB8888 bytes (B, G, R, X), STRIDE apart, padding 0xee; colour_at(x, y) -> (r, g, b)."""
    raw = bytearray(b"\xee" * STRIDE * H)
    for y in range(H):
        for x in range(W):
            r, g, b = colour_at(x, y)
            raw[y * STRIDE + 4 * x:y * STRIDE + 4 * x + 4] = bytes((b, g, r, (x_byte + x + y) & 255))
    return bytes(raw)


def base_colours(x, y):
    # every second pixel of every second row: (0,0) red, (2,0) green, (0,2) blue, (2,2) red again: 3 colours
    return {(0, 0): (255, 0, 0), (2, 0): (0, 255, 0), (0, 2): (0, 0, 255), (2, 2): (255, 0, 0)}.get((x, y), (9, 9, 9))


def grab_fake(base, raw):
    fbcheck.fbshot.grab = lambda: (W, H, STRIDE, raw)
    return fbcheck.grab(base)


def test_grab_writes_only_a_lossless_png():
    d = tempfile.mkdtemp(prefix="fbcheck-")
    raw = framebuffer(base_colours, x_byte=0)
    assert grab_fake(os.path.join(d, "desktop"), raw) == (W, H)
    assert sorted(os.listdir(d)) == ["desktop.png"], os.listdir(d)
    want = bytearray()
    for y in range(H):
        for x in range(W):
            b, g, r, xb = raw[y * STRIDE + 4 * x:y * STRIDE + 4 * x + 4]
            want += bytes((r, g, b, xb))
    assert shots.png_read(os.path.join(d, "desktop.png")) == (W, H, bytes(want))


def test_colours_and_changed_read_the_png():
    d = tempfile.mkdtemp(prefix="fbcheck-")
    a, b, c = (os.path.join(d, n) for n in ("a", "b", "c"))
    grab_fake(a, framebuffer(base_colours, x_byte=0))
    grab_fake(b, framebuffer(base_colours, x_byte=100))            # only the X bytes differ
    grab_fake(c, framebuffer(lambda x, y: (1, 2, 3) if (x, y) == (3, 3) else base_colours(x, y)))
    assert fbcheck.colours(a, []) == 3
    assert fbcheck.colours(a, ["0", "0", "0.5", "0.5"]) == 1       # the top-left 2x2: (0,0) only
    assert fbcheck.changed(a, b, ["0", "0", "1", "1"]) == 0.0
    assert fbcheck.changed(a, c, ["0", "0", "1", "1"]) == 1 / 16
    assert fbcheck.changed(a, c, ["0", "0", "0.5", "0.5"]) == 0.0


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all fbcheck tests passed")
