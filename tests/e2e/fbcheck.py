#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Framebuffer checks for the end-to-end tests: grab /dev/beringia-fb, count colours in a region, compare two frames.
# Regions are fractions of the screen (x y w h, 0..1), so the checks do not depend on the resolution. The framebuffer is
# instance $BERINGIA_INSTANCE's (/dev/beringia-fbN for N >= 1; docs/adr/0009-two-instances.md), as in fbshot.py.
#
#   fbcheck.py grab OUT              OUT.png, lossless (tools/debug/shots.py: the X bytes kept as alpha, no row padding)
#   fbcheck.py colours OUT [X Y W H] distinct colours in OUT.png's region (every second pixel), printed as a number
#   fbcheck.py changed A B X Y W H   fraction of pixels in the region whose colour differs between A.png and B.png
#
# Standard library only (the grab from tools/debug/fbshot.py, the PNG from tools/debug/shots.py). Run it as root with
# python3 -I.
import importlib.util
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(here, "..", "..", "tools", "debug", name + ".py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


fbshot = _load("fbshot")
shots = _load("shots")


def grab(base):
    """The framebuffer as base.png; its (width, height)."""
    w, h, stride, raw = fbshot.grab()
    shots.png_write(base + ".png", w, h, shots.rgba_from_bgra(raw, w, h, stride))
    return w, h


def load(base):
    return shots.png_read(base + ".png")


def region(w, h, args):
    x, y, rw, rh = (float(a) for a in args) if args else (0.0, 0.0, 1.0, 1.0)
    x0, y0 = int(x * w), int(y * h)
    x1, y1 = min(w, int((x + rw) * w)), min(h, int((y + rh) * h))
    if x1 <= x0 or y1 <= y0:
        raise SystemExit("empty region")
    return x0, y0, x1, y1


def pixels(w, rgba, box, step):
    """R, G, B of the box's pixels, every step-th of every step-th row (the alpha, the framebuffer's X, left out)."""
    x0, y0, x1, y1 = box
    for y in range(y0, y1, step):
        row = rgba[(y * w + x0) * 4:(y * w + x1) * 4]
        for i in range(0, len(row), 4 * step):
            yield row[i:i + 3]


def colours(base, args):
    w, h, rgba = load(base)
    return len(set(pixels(w, rgba, region(w, h, args), 2)))


def changed(a, b, args):
    wa, ha, pa = load(a)
    wb, hb, pb = load(b)
    if (wa, ha) != (wb, hb):
        raise SystemExit("the frames differ in size: %dx%d and %dx%d" % (wa, ha, wb, hb))
    box = region(wa, ha, args)
    n = diff = 0
    for ca, cb in zip(pixels(wa, pa, box, 1), pixels(wb, pb, box, 1)):
        n += 1
        diff += ca != cb
    return diff / n if n else 0.0


def main():
    if len(sys.argv) < 3:
        raise SystemExit("usage: fbcheck.py grab OUT | colours OUT [X Y W H] | changed A B X Y W H")
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "grab":
        print("%dx%d" % grab(args[0]))
    elif cmd == "colours":
        print(colours(args[0], args[1:5]))
    elif cmd == "changed":
        print("%.3f" % changed(args[0], args[1], args[2:6]))
    else:
        raise SystemExit("unknown command %s" % cmd)


if __name__ == "__main__":
    main()
