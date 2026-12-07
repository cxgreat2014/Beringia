#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/debug/shots.py: screenshots as lossless PNG, and frames.tsv.

The module is the Python side of the format beringia-gpud (gpu/remote/shots.c through present_dump.c), the viewer
(tools/viewer/viewer-dump.c) and the Windows capture (tools/debug/shots.cs) write: an 8-bit RGBA PNG whose decoded
bytes are the source's B, G, R, A reordered and otherwise unchanged (the fourth byte too, 0 included), and a frames.tsv
line per frame, "=prev" in place of a file when the pixels and the size are the line before's. The decoder is checked
on every PNG filter type and on fbshot.py's RGB PNG, the encoder only through the decoder (any filter would do).
"""
import hashlib
import importlib.util
import os
import struct
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = load("shots", "tools", "debug", "shots.py")
fbshot = load("fbshot", "tools", "debug", "fbshot.py")


def pattern(w, h):
    """RGBA bytes, rows top-down, every byte value of a channel distinct enough to catch a swap, alpha 0 and 255 among
    the rest."""
    out = bytearray()
    for y in range(h):
        for x in range(w):
            out += bytes(((x * 37 + y) & 255, (y * 53 + 7) & 255, (x * y + 101) & 255, (0, 1, 128, 255, 77)[(x + y) % 5]))
    return bytes(out)


def chunks(data):
    assert data[:8] == b"\x89PNG\r\n\x1a\n", data[:8]
    i, out = 8, []
    while i < len(data):
        n, kind = struct.unpack(">I4s", data[i:i + 8])
        out.append((kind, data[i + 8:i + 8 + n]))
        i += 12 + n
    return out


def png_by_hand(w, h, raw_rows, colour=6, depth=8, interlace=0, filters=None, crc_ok=True):
    """A PNG of rows already filtered as filters[y] says; for the decoder's tests."""
    def chunk(kind, data, good=True):
        crc = zlib.crc32(kind + data) & 0xffffffff
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc if good else crc ^ 1)
    body = b"".join(bytes((filters[y] if filters else 0,)) + raw_rows[y] for y in range(h))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, depth, colour, 0, 0, interlace)) +
            chunk(b"IDAT", zlib.compress(body), crc_ok) + chunk(b"IEND", b""))


def paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    return a if pa <= pb and pa <= pc else (b if pb <= pc else c)


def filter_row(kind, row, prev, bpp=4):
    out = bytearray(len(row))
    for i in range(len(row)):
        a = row[i - bpp] if i >= bpp else 0
        b = prev[i]
        c = prev[i - bpp] if i >= bpp else 0
        pred = (0, a, b, (a + b) // 2, paeth(a, b, c))[kind]
        out[i] = (row[i] - pred) & 255
    return bytes(out)


def test_png_is_8bit_rgba_and_decodes_to_the_same_bytes():
    w, h = 7, 5
    rgba = pattern(w, h)
    data = shots.png_encode(w, h, rgba)
    c = chunks(data)
    assert c[0][0] == b"IHDR" and c[-1][0] == b"IEND", [k for k, _ in c]
    assert struct.unpack(">IIBBBBB", c[0][1]) == (w, h, 8, 6, 0, 0, 0), struct.unpack(">IIBBBBB", c[0][1])
    assert shots.png_decode(data) == (w, h, rgba)


def test_rgba_from_bgra_reorders_channels_keeps_alpha_and_drops_row_padding():
    # 3x2, bytes_per_row 16 (one pixel of padding a row), rows top-down as the producers hand them
    bgra = bytes((1, 2, 3, 0, 4, 5, 6, 255, 7, 8, 9, 128, 0xee, 0xee, 0xee, 0xee,
                  10, 11, 12, 1, 13, 14, 15, 0, 16, 17, 18, 77, 0xee, 0xee, 0xee, 0xee))
    rgba = shots.rgba_from_bgra(bgra, 3, 2, 16)
    assert rgba == bytes((3, 2, 1, 0, 6, 5, 4, 255, 9, 8, 7, 128,
                          12, 11, 10, 1, 15, 14, 13, 0, 18, 17, 16, 77)), rgba
    # bottom-up rows (a BMP's) come in with a negative bytes_per_row from the last row's offset
    flipped = bgra[16:32] + bgra[0:16]
    assert shots.rgba_from_bgra(flipped, 3, 2, -16, offset=16) == rgba


def test_decoder_undoes_every_filter_type():
    w, h = 6, 5
    rgba = pattern(w, h)
    rows = [rgba[y * w * 4:(y + 1) * w * 4] for y in range(h)]
    filters = [0, 1, 2, 3, 4]
    raw, prev = [], bytes(w * 4)
    for y in range(h):
        raw.append(filter_row(filters[y], rows[y], prev))
        prev = rows[y]
    assert shots.png_decode(png_by_hand(w, h, raw, filters=filters)) == (w, h, rgba)


def test_decoder_reads_fbshot_rgb_png_as_opaque_rgba():
    w, h, stride = 3, 2, 16
    raw = bytes((1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 0, 0, 0, 0,
                 10, 11, 12, 0, 13, 14, 15, 0, 16, 17, 18, 0, 0, 0, 0, 0))
    got = shots.png_decode(fbshot.png(w, h, stride, raw))
    assert got == (w, h, bytes((3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255,
                                12, 11, 10, 255, 15, 14, 13, 255, 18, 17, 16, 255))), got


def test_decoder_refuses_what_it_does_not_read():
    w, h = 2, 1
    row = [bytes(8)]
    for bad in (png_by_hand(w, h, row, crc_ok=False), png_by_hand(w, h, row, interlace=1),
                png_by_hand(w, h, [bytes(16)], depth=16), png_by_hand(w, h, [bytes(2)], colour=3),
                b"BM" + bytes(60)):
        try:
            shots.png_decode(bad)
        except ValueError:
            continue
        raise AssertionError("decoded a PNG it should refuse")


def test_pixel_sha256_is_of_the_decoded_rgba_bytes():
    rgba = pattern(4, 3)
    assert shots.pixel_sha256(rgba) == hashlib.sha256(rgba).hexdigest()


def read_tsv(d):
    with open(os.path.join(d, "frames.tsv")) as f:
        return [line.rstrip("\n").split("\t") for line in f]


def test_a_repeated_frame_is_a_line_not_a_file():
    d = tempfile.mkdtemp(prefix="shots-")
    a, b = pattern(4, 2), pattern(2, 4)
    same_bytes_other_size = a                    # 4x2's 32 bytes as a 2x4 picture: the same hash, another frame
    f = shots.Frames(d, "epoch_ms")
    assert f.add(1000, "cap-1000.png", 4, 2, a) == "cap-1000.png"
    assert f.add(1250, "cap-1250.png", 4, 2, a) == "=prev"
    assert f.add(1500, "cap-1500.png", 2, 4, same_bytes_other_size) == "cap-1500.png"
    assert f.add(1750, "cap-1750.png", 2, 4, b) == "cap-1750.png"
    assert f.add(2000, "cap-2000.png", 2, 4, b) == "=prev"
    assert sorted(n for n in os.listdir(d) if n.endswith(".png")) == ["cap-1000.png", "cap-1500.png", "cap-1750.png"]
    sa, sb = hashlib.sha256(a).hexdigest(), hashlib.sha256(b).hexdigest()
    assert read_tsv(d) == [["epoch_ms", "file", "sha256", "width", "height"],
                           ["1000", "cap-1000.png", sa, "4", "2"],
                           ["1250", "=prev", sa, "4", "2"],
                           ["1500", "cap-1500.png", sa, "2", "4"],
                           ["1750", "cap-1750.png", sb, "2", "4"],
                           ["2000", "=prev", sb, "2", "4"]], read_tsv(d)
    assert shots.png_read(os.path.join(d, "cap-1500.png")) == (2, 4, a)
    clock, rows = shots.read_frames(d)
    assert clock == "epoch_ms"
    assert [(r.time, r.file, r.repeat) for r in rows] == [
        (1000, "cap-1000.png", False), (1250, "cap-1000.png", True), (1500, "cap-1500.png", False),
        (1750, "cap-1750.png", False), (2000, "cap-1750.png", True)], rows
    assert [(r.sha256, r.width, r.height) for r in rows][1] == (sa, 4, 2)


def test_frames_reopened_appends_under_one_header_and_starts_with_a_file():
    d = tempfile.mkdtemp(prefix="shots-")
    a = pattern(3, 3)
    shots.Frames(d, "guest_ms").add(5, "present-a.png", 3, 3, a)
    # a second writer (a restarted producer) has no last frame: its first frame is a file, even an equal one
    assert shots.Frames(d, "guest_ms").add(9, "present-b.png", 3, 3, a) == "present-b.png"
    t = read_tsv(d)
    assert [r[0] for r in t] == ["guest_ms", "5", "9"], t


def test_read_frames_refuses_a_broken_list():
    for text in ("epoch_ms\tfile\tsha256\twidth\theight\n1\t=prev\t%s\t1\t1\n" % ("0" * 64),
                 "when\tfile\tsha256\twidth\theight\n",
                 "epoch_ms\tfile\tsha256\twidth\theight\n1\tcap-1.png\txyz\t1\t1\n",
                 "epoch_ms\tfile\tsha256\twidth\theight\n1\tcap-1.png\t%s\t1\t1\n2\t=prev\t%s\t1\t1\n" %
                 ("0" * 64, "1" * 64)):
        d = tempfile.mkdtemp(prefix="shots-")
        with open(os.path.join(d, "frames.tsv"), "w") as f:
            f.write(text)
        try:
            shots.read_frames(d)
        except ValueError:
            continue
        raise AssertionError("read a broken frames.tsv: %r" % text)


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all shots tests passed")
