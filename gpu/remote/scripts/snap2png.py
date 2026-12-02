#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""PNGs of beringia-gpud's texture snapshots (gputrace.c, BERINGIA_GPUD_SNAP).

    snap2png.py SNAPDIR [OUTDIR]

Each cC-tT-WxH-fF-ROLE.raw becomes cC-tT-WxH-fF-ROLE.png (its red, green and blue, alpha left out, so that a
premultiplied texel shows what it adds) and, where alpha is not 1 everywhere, ...-alpha.png (alpha as grey). Formats
(Metal's numbers): 1 A8Unorm, 10 R8Unorm, 25 R16Float, 30 RG8Unorm, 55 R32Float, 65 RG16Float, 70/71 RGBA8Unorm(_sRGB),
80/81 BGRA8Unorm(_sRGB), 90 RGB10A2Unorm, 94 BGR10A2Unorm, 115 RGBA16Float, 125 RGBA32Float, 552 BGRA10_XR,
554 BGR10_XR (extended range shown clamped to [0, 1]). Others are skipped. Values are the stored codes: an sRGB format's
bytes are shown as they are, a float format's values clamped.
"""
import os
import re
import struct
import sys
import zlib

NAME = re.compile(r"c(\d+)-t(\d+)-(\d+)x(\d+)-f(\d+)-(\w)\.raw$")


def png(path, w, h, rows, channels):
    """rows: a list of h bytes objects of w * channels bytes (1 grey, 3 RGB)."""
    kind = {1: 0, 3: 2}[channels]
    raw = b"".join(b"\0" + r for r in rows)

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, kind, 0, 0, 0)))
        f.write(chunk(b"IDAT", zlib.compress(raw, 6)))
        f.write(chunk(b"IEND", b""))


def u8(x):
    return 0 if x != x or x <= 0 else 255 if x >= 1 else int(x * 255 + 0.5)


def half(v):
    return struct.unpack("<e", struct.pack("<H", v))[0]


def texels(fmt, data, n):
    """(r, g, b, a) floats in [0, 1] for each of the n texels."""
    if fmt in (70, 71, 80, 81):
        for i in range(n):
            p = data[4 * i:4 * i + 4]
            r, g, b, a = (p[0], p[1], p[2], p[3]) if fmt in (70, 71) else (p[2], p[1], p[0], p[3])
            yield r / 255, g / 255, b / 255, a / 255
    elif fmt in (90, 94, 554):
        for (v,) in struct.iter_unpack("<I", data[:4 * n]):
            lo, mid, hi = v & 1023, (v >> 10) & 1023, (v >> 20) & 1023
            r, b = (lo, hi) if fmt == 90 else (hi, lo)
            if fmt == 554:
                yield (r - 384) / 510, (mid - 384) / 510, (b - 384) / 510, 1.0
            else:
                yield r / 1023, mid / 1023, b / 1023, (v >> 30) / 3
    elif fmt == 552:
        for q in struct.iter_unpack("<4H", data[:8 * n]):
            b, g, r, a = ((c >> 6) for c in q)
            yield (r - 384) / 510, (g - 384) / 510, (b - 384) / 510, (a - 384) / 510
    elif fmt == 115:
        for q in struct.iter_unpack("<4H", data[:8 * n]):
            yield tuple(half(c) for c in q)
    elif fmt == 125:
        for q in struct.iter_unpack("<4f", data[:16 * n]):
            yield q
    elif fmt in (25, 65):
        k = 1 if fmt == 25 else 2
        for q in struct.iter_unpack("<%dH" % k, data[:2 * k * n]):
            c = [half(x) for x in q] + [0.0]
            yield c[0], c[1], 0.0, 1.0
    elif fmt == 55:
        for (x,) in struct.iter_unpack("<f", data[:4 * n]):
            yield x, x, x, 1.0
    elif fmt in (1, 10):
        for i in range(n):
            x = data[i] / 255
            yield (0.0, 0.0, 0.0, x) if fmt == 1 else (x, x, x, 1.0)
    elif fmt == 30:
        for i in range(n):
            yield data[2 * i] / 255, data[2 * i + 1] / 255, 0.0, 1.0
    else:
        raise ValueError("format %d" % fmt)


def convert(src, dst_dir):
    m = NAME.search(os.path.basename(src))
    if not m:
        return None
    w, h, fmt = int(m.group(3)), int(m.group(4)), int(m.group(5))
    with open(src, "rb") as f:
        data = f.read()
    try:
        px = list(texels(fmt, data, w * h))
    except ValueError:
        return None
    if len(px) < w * h:
        return None
    stem = os.path.join(dst_dir, os.path.basename(src)[:-4])
    rgb = [bytes(v for t in px[y * w:(y + 1) * w] for v in (u8(t[0]), u8(t[1]), u8(t[2]))) for y in range(h)]
    png(stem + ".png", w, h, rgb, 3)
    alphas = [u8(t[3]) for t in px]
    if fmt == 1 or any(a != 255 for a in alphas):
        png(stem + "-alpha.png", w, h, [bytes(alphas[y * w:(y + 1) * w]) for y in range(h)], 1)
    return stem + ".png"


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    src = sys.argv[1]
    dst = sys.argv[2] if len(sys.argv) > 2 else src
    os.makedirs(dst, exist_ok=True)
    done = 0
    for name in sorted(os.listdir(src)):
        if name.endswith(".raw") and convert(os.path.join(src, name), dst):
            done += 1
    print("%d PNGs in %s" % (done, dst))


if __name__ == "__main__":
    main()
