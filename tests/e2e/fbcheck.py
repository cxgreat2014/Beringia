#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
# Framebuffer checks for the end-to-end tests: grab /dev/beringia-fb, count colours in a region, compare two frames.
# Regions are fractions of the screen (x y w h, 0..1), so the checks do not depend on the resolution. The framebuffer is
# instance $BERINGIA_INSTANCE's (/dev/beringia-fbN for N >= 1; docs/adr/0009-two-instances.md), as in fbshot.py.
#
#   fbcheck.py grab OUT              OUT.raw (XRGB8888, with OUT.geom) and OUT.png
#   fbcheck.py colours OUT [X Y W H] distinct colours in the region (every second pixel), printed as a number
#   fbcheck.py changed A B X Y W H   fraction of pixels in the region that differ between A.raw and B.raw
#
# Standard library only (PNG writing comes from tools/debug/fbshot.py). Run it as root with python3 -I.
import importlib.util
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("fbshot", os.path.join(here, "..", "..", "tools", "debug", "fbshot.py"))
fbshot = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fbshot)


def load(base):
    with open(base + ".geom") as f:
        w, h, stride = (int(v) for v in f.read().split())
    with open(base + ".raw", "rb") as f:
        return w, h, stride, f.read()


def region(w, h, args):
    x, y, rw, rh = (float(a) for a in args) if args else (0.0, 0.0, 1.0, 1.0)
    x0, y0 = int(x * w), int(y * h)
    x1, y1 = min(w, int((x + rw) * w)), min(h, int((y + rh) * h))
    if x1 <= x0 or y1 <= y0:
        raise SystemExit("empty region")
    return x0, y0, x1, y1


def pixels(w, h, stride, raw, box, step):
    x0, y0, x1, y1 = box
    for y in range(y0, y1, step):
        row = raw[y * stride + x0 * 4:y * stride + x1 * 4]
        for i in range(0, len(row), 4 * step):
            yield row[i:i + 3]


def main():
    if len(sys.argv) < 3:
        raise SystemExit(__doc__ if __doc__ else "usage: see the header")
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "grab":
        w, h, stride, raw = fbshot.grab()
        with open(args[0] + ".raw", "wb") as f:
            f.write(raw)
        with open(args[0] + ".geom", "w") as f:
            f.write("%d %d %d\n" % (w, h, stride))
        with open(args[0] + ".png", "wb") as f:
            f.write(fbshot.png(w, h, stride, raw))
        print("%dx%d" % (w, h))
    elif cmd == "colours":
        w, h, stride, raw = load(args[0])
        print(len(set(pixels(w, h, stride, raw, region(w, h, args[1:5]), 2))))
    elif cmd == "changed":
        wa, ha, sa, a = load(args[0])
        wb, hb, sb, b = load(args[1])
        if (wa, ha) != (wb, hb):
            raise SystemExit("the frames differ in size: %dx%d and %dx%d" % (wa, ha, wb, hb))
        box = region(wa, ha, args[2:6])
        n = diff = 0
        for pa, pb in zip(pixels(wa, ha, sa, a, box, 1), pixels(wb, hb, sb, b, box, 1)):
            n += 1
            diff += pa != pb
        print("%.3f" % (diff / n if n else 0.0))
    else:
        raise SystemExit("unknown command %s" % cmd)


if __name__ == "__main__":
    main()
