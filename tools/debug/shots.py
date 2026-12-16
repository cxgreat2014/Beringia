#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Screenshots as lossless PNGs, and a directory's frames.tsv. Standard library only.

The format every screenshot series of Beringia's is written in: beringia-gpud's present dump
(crates/gpud/src/present_dump.rs through crates/shots), the desktop window's frame dump (crates/windows/src/dump.rs through
crates/shots; the WSLg viewer's before 2026-12-13),
the Windows capture (tools/debug/boot-visual.ps1 through tools/debug/shots.cs) and the framebuffer's
(tools/debug/fbshot.py through this module). This module reads it and writes it by the same rules, for the tools that
read the frames (crates/cli/src/run/summary.rs; beringia check boot-ui-check and fbcheck read them through crates/shots)
or convert older ones.
Directories from before the PNGs hold BMPs (cap-<epoch_ms>.bmp, present-g<guest_ms>-....bmp); series() and
image_read() read those as well.

The PNG: 8-bit RGBA (colour type 6), not interlaced, one zlib stream in IDAT. A pixel's four bytes are the source's B,
G, R and A (or X) bytes reordered to R, G, B, A and otherwise unchanged: the fourth byte is kept as it was, also where
the source calls it X and it is 0 (an image viewer then shows the pixel transparent; the bytes are what was captured).
Writers may use any PNG row filter; readers undo all five.

frames.tsv, next to the PNGs: a header line, then a line per frame, fields separated by a tab, lines by LF:

    CLOCK   file    sha256  width   height

- CLOCK names the first column's clock, whole milliseconds: guest_ms (beringia-gpud: the PRESENT's guest_ns // 10^6,
  the guest's mach_absolute_time since early boot) or epoch_ms (the viewer and the Windows capture: Unix time).
- file: the PNG's name in the directory, or =prev when the frame's pixels and size are those of the line before. Such
  a frame has no file: its picture is the nearest earlier line's file. A writer's first line is always a file. A line
  may also name a PNG an earlier line names, with that line's pixels and size (a migration keeps each distinct picture
  once): readers take the picture from the file a line names, never from the line before. A file is never written
  over: a writer refuses a frame whose name exists.
- sha256: lower-case hex SHA-256 of the pixels as the PNG decodes: R, G, B, A of each pixel, left to right, rows top to
  bottom, nothing between rows (what png_decode returns).
- width, height: the frame's, in pixels.
"""
import collections
import errno
import hashlib
import os
import re
import struct
import zlib

TSV = "frames.tsv"
PREV = "=prev"
CLOCKS = ("guest_ms", "epoch_ms")
FIELDS = ("file", "sha256", "width", "height")
SIGNATURE = b"\x89PNG\r\n\x1a\n"
# the names older producers gave their BMPs, by the clock in the name: the Windows capture and the viewer's dump
# (cap-<epoch_ms>.bmp), beringia-gpud's present dump (present-g<guest_ms>-sid<S>-seed<X>-<W>x<H>.bmp)
LEGACY = {"epoch_ms": re.compile(r"^cap-(\d+)\.bmp$"), "guest_ms": re.compile(r"^present-g(\d+)-[^/]*\.bmp$")}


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
    """(width, height, rgba) of a PNG: 8-bit RGBA or 8-bit RGB (tools/debug/fbshot.py's until it wrote these, given
    alpha 255), not interlaced; rgba as png_encode takes it. ValueError for anything else, a bad CRC, a short or
    corrupt image."""
    try:
        return _png_decode(data)
    except (struct.error, zlib.error) as e:
        raise ValueError("corrupt PNG: %s" % e) from e


def _png_decode(data):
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
    if not width or not height:
        raise ValueError("PNG of %dx%d" % (width, height))
    if not idat:
        raise ValueError("no IDAT")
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


def bmp_decode(data):
    """(width, height, rgba) of a BMP as the producers wrote them before the PNGs (32 bpp, BI_RGB, rows bottom-up;
    also top-down, any info header of 40 bytes or more, and 24 bpp, given alpha 255). The fourth byte is kept as it
    was (the viewer's dump wrote 0, gpud 255, GDI+ whatever alpha the scaled capture had). ValueError for anything
    else or a short file."""
    try:
        if data[:2] != b"BM":
            raise ValueError("not a BMP")
        off = struct.unpack_from("<I", data, 10)[0]
        size, width, height, _planes, bpp, compression = struct.unpack_from("<IiiHHI", data, 14)
    except struct.error as e:
        raise ValueError("truncated BMP header: %s" % e) from e
    if size < 40 or compression != 0 or bpp not in (24, 32) or width < 1 or height in (0, -2 ** 31):
        raise ValueError("BMP of %dx%d, %d bpp, compression %d, info header %d: only 24 or 32 bpp BI_RGB" %
                         (width, height, bpp, compression, size))
    h = abs(height)
    stride = (width * bpp // 8 + 3) // 4 * 4
    if off + stride * (h - 1) + width * bpp // 8 > len(data):
        raise ValueError("BMP of %dx%d: pixel data short" % (width, h))
    # the top row: the file's first row when height < 0, its last otherwise
    first, step = (off, stride) if height < 0 else (off + stride * (h - 1), -stride)
    if bpp == 32:
        return width, h, rgba_from_bgra(data, width, h, step, first)
    out = bytearray(b"\xff" * (width * h * 4))
    n = width * 4
    for y in range(h):
        row = data[first + y * step:first + y * step + width * 3]
        line = out[y * n:(y + 1) * n]
        line[0::4], line[1::4], line[2::4] = row[2::3], row[1::3], row[0::3]
        out[y * n:(y + 1) * n] = line
    return width, h, bytes(out)


def bmp_read(path):
    with open(path, "rb") as f:
        return bmp_decode(f.read())


def image_read(path):
    """(width, height, rgba) of a screenshot file, a PNG (any of today's, or fbshot.py's RGB) or an older BMP."""
    with open(path, "rb") as f:
        data = f.read()
    return bmp_decode(data) if data[:2] == b"BM" else png_decode(data)


def png_write(path, width, height, rgba):
    """path, whole or not at all: written as path.tmp, then renamed (over path, if it exists). Nothing is left of a
    write that fails, the temporary file included."""
    data = png_encode(width, height, rgba)
    tmp = path + ".tmp"
    try:
        with open(tmp, "wb") as f:
            f.write(data)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def pixel_sha256(rgba):
    return hashlib.sha256(rgba).hexdigest()


class Frames:
    """A directory's frames.tsv, for writing as the producers do: a frame with the size and pixels of the last one
    this writer recorded is a =prev line, any other a PNG and then its line. With resume, the last one recorded is the
    series' last line, whoever wrote it (a series written one frame per process, as experiment.sh's screenshots);
    otherwise the first frame is always a file, as the C and C# writers do. A frames.tsv that exists must be a series on
    the same clock and end with a whole line: ValueError otherwise, before anything is written."""

    def __init__(self, directory, clock, resume=False):
        if clock not in CLOCKS:
            raise ValueError("clock %r, want one of %s" % (clock, ", ".join(CLOCKS)))
        self.dir = directory
        self.path = os.path.join(directory, TSV)
        self.last = None
        if os.path.exists(self.path) and os.path.getsize(self.path) > 0:
            with open(self.path, "rb") as f:
                head = f.readline().decode("ascii", "replace").rstrip("\n").split("\t")[0]
                f.seek(-1, os.SEEK_END)
                whole = f.read(1) == b"\n"
            if head != clock:
                raise ValueError("%s: a %s series, not %s" % (self.path, head, clock))
            if not whole:
                raise ValueError("%s: the last line is cut short" % self.path)
            if resume:
                rows = read_frames(directory)[1]
                if rows:
                    self.last = (rows[-1].sha256, rows[-1].width, rows[-1].height)
        else:
            with open(self.path, "a", newline="\n") as f:
                f.write("\t".join((clock,) + FIELDS) + "\n")

    def add(self, time, name, width, height, rgba):
        """Records the frame at time; returns the file column written: name, or PREV. FileExistsError when name exists
        in the directory (an earlier line may name it: it is not written over); OSError when the frame cannot be
        written. A frame not recorded leaves no line and no file."""
        if not name or name == PREV or any(c in name for c in "/\\\t\n\r"):
            raise ValueError("bad file name %r" % name)
        sha = pixel_sha256(rgba)
        key = (sha, width, height)
        column = PREV if key == self.last else name
        path = os.path.join(self.dir, name)
        if column != PREV and os.path.lexists(path):
            raise FileExistsError(errno.EEXIST, "a frame's file is never written over (an earlier line may name it)",
                                  path)
        try:
            if column != PREV:
                png_write(path, width, height, rgba)
            with open(self.path, "a", newline="\n") as f:
                f.write("%d\t%s\t%s\t%d\t%d\n" % (time, column, sha, width, height))
        except BaseException:
            if column != PREV:
                try:
                    os.unlink(path)
                except OSError:
                    pass
            raise
        self.last = key
        return column


Frame = collections.namedtuple("Frame", "time file repeat sha256 width height")


def read_frames(directory):
    """(clock, [Frame]) from directory's frames.tsv: file is the PNG holding the frame's picture (the file the line
    names, or for a =prev line the nearest earlier line's), repeat whether the line was =prev. ValueError for a broken
    list: a bad header or field, a file name that is not a bare name, a leading =prev, a =prev that is not the line
    before's pixels and size, or one file named with two pictures."""
    with open(os.path.join(directory, TSV), newline="\n") as f:
        lines = f.read().split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    if not lines:
        raise ValueError("%s: empty" % TSV)
    head = lines[0].split("\t")
    if len(head) != 5 or head[0] not in CLOCKS or tuple(head[1:]) != FIELDS:
        raise ValueError("%s: header %r" % (TSV, lines[0]))
    rows, last, named = [], None, {}
    for n, line in enumerate(lines[1:], 2):
        f = line.split("\t")
        if len(f) != 5 or not f[0].isdigit() or not f[3].isdigit() or not f[4].isdigit() or len(f[2]) != 64 or \
                f[2].strip("0123456789abcdef"):
            raise ValueError("%s:%d: %r" % (TSV, n, line))
        repeat = f[1] == PREV
        picture = (f[2], int(f[3]), int(f[4]))
        if repeat and last is None:
            raise ValueError("%s:%d: =prev with no file before it" % (TSV, n))
        if repeat and picture != rows[-1][3:]:
            raise ValueError("%s:%d: =prev, but not the line before's pixels or size" % (TSV, n))
        if not repeat:
            if not f[1] or f[1] in (".", "..") or any(c in f[1] for c in "/\\\r"):
                raise ValueError("%s:%d: file %r is not a name in the directory" % (TSV, n, f[1]))
            if named.setdefault(f[1], picture) != picture:
                raise ValueError("%s:%d: %s, named before with other pixels or size" % (TSV, n, f[1]))
            last = f[1]
        rows.append(Frame(int(f[0]), last, repeat, *picture))
    return head[0], rows


def series(directory):
    """(clock, [Frame]) of a screenshot directory of any age, in time order: frames.tsv's lines (read_frames), and each
    BMP of an older producer (LEGACY: its time from its name, on frames.tsv's clock) whose time frames.tsv does not list:
    all of a directory from before the PNGs, the rest of one a migration has not finished, or a BMP that failed a
    migration's check and stayed. A BMP's Frame has file set to its name, repeat False and no sha256, width or height.
    (None, []) when there is nothing to read; ValueError for a broken frames.tsv or BMPs of two clocks."""
    clock, rows = (read_frames(directory) if os.path.exists(os.path.join(directory, TSV)) else (None, []))
    bmps = {}
    for name in os.listdir(directory):
        for c, pattern in LEGACY.items():
            m = pattern.match(name)
            if m:
                bmps.setdefault(c, []).append((int(m.group(1)), name))
    if len(bmps) > 1 or (clock and bmps and clock not in bmps):
        raise ValueError("%s: BMPs %s on another clock than %s" % (directory, sorted(bmps), clock or "each other's"))
    if bmps:
        clock = clock or next(iter(bmps))
        listed = {r.time for r in rows}
        rows = rows + [Frame(t, name, False, None, None, None) for t, name in sorted(bmps[clock]) if t not in listed]
        rows = [r for _, _, r in sorted((r.time, i, r) for i, r in enumerate(rows))]
    return clock, rows
