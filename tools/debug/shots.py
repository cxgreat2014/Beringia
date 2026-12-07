#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Screenshots as lossless PNGs, and a directory's frames.tsv. Standard library only.

The format every screenshot series of Beringia's is written in: beringia-gpud's present dump
(gpu/remote/present_dump.c), the viewer's frame dump (tools/viewer/viewer-dump.c), both through gpu/remote/shots.c,
and the Windows capture (tools/debug/boot-visual.ps1 through tools/debug/shots.cs). This module reads it and writes it
by the same rules, for the tools that read the frames (tests/e2e/fbcheck.py) or convert older ones.

The PNG: 8-bit RGBA (colour type 6), not interlaced, one zlib stream in IDAT. A pixel's four bytes are the source's B,
G, R and A (or X) bytes reordered to R, G, B, A and otherwise unchanged: the fourth byte is kept as it was, also where
the source calls it X and it is 0 (an image viewer then shows the pixel transparent; the bytes are what was captured).
Writers may use any PNG row filter; readers undo all five.

frames.tsv, next to the PNGs: a header line, then a line per frame, fields separated by a tab, lines by LF:

    CLOCK   file    sha256  width   height

- CLOCK names the first column's clock, whole milliseconds: guest_ms (beringia-gpud: the PRESENT's guest_ns // 10^6,
  the guest's mach_absolute_time since early boot) or epoch_ms (the viewer and the Windows capture: Unix time).
- file: the PNG's name in the directory, or =prev when the frame's pixels and size are those of the line before. Such
  a frame has no file: its picture is the nearest earlier line's file. A writer's first line is always a file.
- sha256: lower-case hex SHA-256 of the pixels as the PNG decodes: R, G, B, A of each pixel, left to right, rows top to
  bottom, nothing between rows (what png_decode returns).
- width, height: the frame's, in pixels.
"""
import collections
import hashlib
import os
import struct
import zlib

TSV = "frames.tsv"
PREV = "=prev"
CLOCKS = ("guest_ms", "epoch_ms")
FIELDS = ("file", "sha256", "width", "height")
SIGNATURE = b"\x89PNG\r\n\x1a\n"


def rgba_from_bgra(buf, width, height, bytes_per_row, offset=0):
    """R, G, B, A bytes, rows top-down and unpadded, from 32-bpp B, G, R, A rows: the top row at offset, the next
    bytes_per_row after it (negative for bottom-up rows, as a BMP's: offset is then the last row's in the file)."""
    out = bytearray(width * height * 4)
    n = width * 4
    for y in range(height):
        o = offset + y * bytes_per_row
        row = buf[o:o + n]
        if len(row) != n:
            raise ValueError("row %d is short" % y)
        line = out[y * n:(y + 1) * n]
        line[0::4] = row[2::4]
        line[1::4] = row[1::4]
        line[2::4] = row[0::4]
        line[3::4] = row[3::4]
        out[y * n:(y + 1) * n] = line
    return bytes(out)


def _chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)


def png_encode(width, height, rgba, level=6):
    """The PNG of width x height RGBA bytes (rows top-down): 8-bit RGBA, not interlaced, filter 0 on every row."""
    n = width * 4
    if width < 1 or height < 1 or len(rgba) != n * height:
        raise ValueError("%dx%d does not match %d bytes" % (width, height, len(rgba)))
    rows = b"".join(b"\0" + rgba[y * n:(y + 1) * n] for y in range(height))
    return (SIGNATURE + _chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)) +
            _chunk(b"IDAT", zlib.compress(rows, level)) + _chunk(b"IEND", b""))


def _unfilter(kind, line, prev, bpp):
    if kind == 0:
        return line
    if kind == 2:
        return bytes((a + b) & 255 for a, b in zip(line, prev))
    out = bytearray(line)
    for i in range(len(out)):
        a = out[i - bpp] if i >= bpp else 0
        if kind == 1:
            out[i] = (out[i] + a) & 255
        elif kind == 3:
            out[i] = (out[i] + ((a + prev[i]) >> 1)) & 255
        elif kind == 4:
            b, c = prev[i], prev[i - bpp] if i >= bpp else 0
            p = a + b - c
            pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
            out[i] = (out[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        else:
            raise ValueError("unknown PNG filter type %d" % kind)
    return bytes(out)


def png_decode(data):
    """(width, height, rgba) of a PNG: 8-bit RGBA or 8-bit RGB (tools/debug/fbshot.py's, given alpha 255), not
    interlaced; rgba as png_encode takes it. ValueError for anything else, a bad CRC or a short image."""
    if data[:8] != SIGNATURE:
        raise ValueError("not a PNG")
    i, ihdr, idat = 8, None, []
    while True:
        if i + 12 > len(data):
            raise ValueError("truncated PNG")
        n, kind = struct.unpack(">I4s", data[i:i + 8])
        body = data[i + 8:i + 8 + n]
        if len(body) != n or i + 12 + n > len(data):
            raise ValueError("truncated %r chunk" % kind)
        if struct.unpack(">I", data[i + 8 + n:i + 12 + n])[0] != zlib.crc32(kind + body) & 0xffffffff:
            raise ValueError("bad CRC in %r" % kind)
        i += 12 + n
        if kind == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat.append(body)
        elif kind == b"IEND":
            break
    if ihdr is None:
        raise ValueError("no IHDR")
    width, height, depth, colour, compression, filtering, interlace = ihdr
    if depth != 8 or colour not in (2, 6) or compression or filtering or interlace:
        raise ValueError("PNG of depth %d, colour type %d, interlace %d: only 8-bit RGB or RGBA, not interlaced" %
                         (depth, colour, interlace))
    bpp = 4 if colour == 6 else 3
    n = width * bpp
    raw = zlib.decompress(b"".join(idat))
    if len(raw) != (n + 1) * height:
        raise ValueError("image data of %d bytes, want %d" % (len(raw), (n + 1) * height))
    rows, prev = [], bytes(n)
    for y in range(height):
        o = y * (n + 1)
        prev = _unfilter(raw[o], raw[o + 1:o + 1 + n], prev, bpp)
        rows.append(prev)
    pixels = b"".join(rows)
    if colour == 2:
        out = bytearray(b"\xff" * (width * height * 4))
        out[0::4], out[1::4], out[2::4] = pixels[0::3], pixels[1::3], pixels[2::3]
        pixels = bytes(out)
    return width, height, pixels


def png_read(path):
    with open(path, "rb") as f:
        return png_decode(f.read())


def png_write(path, width, height, rgba):
    """path, whole or not at all: written as path.tmp, then renamed."""
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(png_encode(width, height, rgba))
    os.replace(tmp, path)


def pixel_sha256(rgba):
    return hashlib.sha256(rgba).hexdigest()


class Frames:
    """A directory's frames.tsv, for writing as the producers do: a frame with the size and pixels of the last one
    this writer recorded is a =prev line, any other a PNG and then its line."""

    def __init__(self, directory, clock):
        if clock not in CLOCKS:
            raise ValueError("clock %r, want one of %s" % (clock, ", ".join(CLOCKS)))
        self.dir = directory
        self.path = os.path.join(directory, TSV)
        self.last = None
        if not os.path.exists(self.path) or os.path.getsize(self.path) == 0:
            with open(self.path, "a", newline="\n") as f:
                f.write("\t".join((clock,) + FIELDS) + "\n")

    def add(self, time, name, width, height, rgba):
        """Records the frame at time; returns the file column written: name, or PREV."""
        if not name or name == PREV or any(c in name for c in "/\\\t\n"):
            raise ValueError("bad file name %r" % name)
        sha = pixel_sha256(rgba)
        key = (sha, width, height)
        column = PREV if key == self.last else name
        if column != PREV:
            png_write(os.path.join(self.dir, name), width, height, rgba)
        with open(self.path, "a", newline="\n") as f:
            f.write("%d\t%s\t%s\t%d\t%d\n" % (time, column, sha, width, height))
        self.last = key
        return column


Frame = collections.namedtuple("Frame", "time file repeat sha256 width height")


def read_frames(directory):
    """(clock, [Frame]) from directory's frames.tsv: file is the PNG holding the frame's picture (for a =prev line, the
    nearest earlier line's), repeat whether the line was =prev. ValueError for a broken list."""
    with open(os.path.join(directory, TSV), newline="\n") as f:
        lines = f.read().split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    if not lines:
        raise ValueError("%s: empty" % TSV)
    head = lines[0].split("\t")
    if len(head) != 5 or head[0] not in CLOCKS or tuple(head[1:]) != FIELDS:
        raise ValueError("%s: header %r" % (TSV, lines[0]))
    rows, last = [], None
    for n, line in enumerate(lines[1:], 2):
        f = line.split("\t")
        if len(f) != 5 or not f[0].isdigit() or not f[3].isdigit() or not f[4].isdigit() or len(f[2]) != 64 or \
                f[2].strip("0123456789abcdef"):
            raise ValueError("%s:%d: %r" % (TSV, n, line))
        repeat = f[1] == PREV
        if repeat and last is None:
            raise ValueError("%s:%d: =prev with no file before it" % (TSV, n))
        if repeat and (f[2], int(f[3]), int(f[4])) != rows[-1][3:]:
            raise ValueError("%s:%d: =prev, but not the line before's pixels or size" % (TSV, n))
        if not repeat:
            last = f[1]
        rows.append(Frame(int(f[0]), last, repeat, f[2], int(f[3]), int(f[4])))
    return head[0], rows
