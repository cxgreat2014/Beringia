#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/debug/shots.py: screenshots as lossless PNG, and frames.tsv.

The module is the Python side of the format beringia-gpud (crates/gpud/src/shots.rs through present_dump.rs), the viewer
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


def test_decoder_reads_old_fbshot_rgb_png_as_opaque_rgba():
    # fbshot.py wrote 8-bit RGB with filter 0 rows until it wrote this module's PNGs; old runs keep those (fb-*.png)
    w, h = 3, 2
    rgb = [bytes((3, 2, 1, 6, 5, 4, 9, 8, 7)), bytes((12, 11, 10, 15, 14, 13, 18, 17, 16))]
    got = shots.png_decode(png_by_hand(w, h, rgb, colour=2))
    assert got == (w, h, bytes((3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255,
                                12, 11, 10, 255, 15, 14, 13, 255, 18, 17, 16, 255))), got


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)


def test_decoder_errors_are_value_errors():
    # A corrupt file must come out as the documented ValueError (a migration's check counts it and goes on), never as
    # struct.error or zlib.error.
    sig = b"\x89PNG\r\n\x1a\n"
    ihdr = chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 6, 0, 0, 0))
    row = zlib.compress(bytes(9))
    cases = {
        "an IHDR of 12 bytes": sig + chunk(b"IHDR", bytes(12)) + chunk(b"IDAT", row) + chunk(b"IEND", b""),
        "no IDAT": sig + ihdr + chunk(b"IEND", b""),
        "IDAT not zlib": sig + ihdr + chunk(b"IDAT", b"not a zlib stream") + chunk(b"IEND", b""),
        "IDAT cut short": sig + ihdr + chunk(b"IDAT", row[:-6]) + chunk(b"IEND", b""),
        "no IEND": sig + ihdr + chunk(b"IDAT", row),
        "width 0": sig + chunk(b"IHDR", struct.pack(">IIBBBBB", 0, 1, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"\0")) +
                   chunk(b"IEND", b""),
        "filter type 5": png_by_hand(2, 1, [bytes(8)], filters=[5]),
        "nothing": b"",
    }
    for what, data in cases.items():
        try:
            shots.png_decode(data)
        except ValueError:
            continue
        except Exception as e:
            raise AssertionError("%s: %s (%s), want ValueError" % (what, type(e).__name__, e))
        raise AssertionError("%s: decoded" % what)


def bmp_by_hand(w, h, rgba, bpp=32, top_down=False, info=40, compression=0):
    """A BMP as the producers wrote them before the PNGs (boot-visual.ps1 through GDI+, the viewer's dump and
    beringia-gpud's: BITMAPINFOHEADER, BI_RGB, 32 bpp, rows bottom-up), or a variant of it. rgba: rows top-down."""
    stride = (w * bpp // 8 + 3) // 4 * 4
    rows = []
    for y in range(h):
        px = rgba[y * w * 4:(y + 1) * w * 4]
        line = bytearray()
        for x in range(w):
            r, g, b, a = px[4 * x:4 * x + 4]
            line += bytes((b, g, r, a)) if bpp == 32 else bytes((b, g, r))
        rows.append(bytes(line) + b"\xee" * (stride - len(line)))      # padding: nonzero, must not leak in
    data = b"".join(rows if top_down else rows[::-1])
    head = struct.pack("<IiiHHIIiiII", info, w, -h if top_down else h, 1, bpp, compression, len(data), 2835, 2835, 0, 0)
    head += bytes(info - 40)
    return b"BM" + struct.pack("<IHHI", 14 + info + len(data), 0, 0, 14 + info) + head + data


def test_bmp_decoder_keeps_every_byte_in_the_png_order():
    # the old frames: 32 bpp bottom-up, alpha 0 (the viewer's), 255 (gpud's) or anything (GDI+'s scaled edges);
    # a width of 3 gives 24 bpp rows padding
    w, h = 3, 4
    rgba = pattern(w, h)
    for variant in ({}, {"top_down": True}, {"info": 124}, {"info": 108, "top_down": True}):
        got = shots.bmp_decode(bmp_by_hand(w, h, rgba, **variant))
        assert got == (w, h, rgba), (variant, got)
    opaque = bytearray(rgba)
    opaque[3::4] = b"\xff" * (w * h)
    assert shots.bmp_decode(bmp_by_hand(w, h, rgba, bpp=24)) == (w, h, bytes(opaque))


def test_bmp_decoder_refuses_what_it_does_not_read():
    w, h = 2, 2
    rgba = pattern(w, h)
    good = bmp_by_hand(w, h, rgba)
    cases = {
        "RLE": bmp_by_hand(w, h, rgba, compression=1),
        "16 bpp": bmp_by_hand(w, h, rgba, bpp=16),
        "pixels cut short": good[:-3],
        "header cut short": good[:30],
        "not BM": b"XX" + good[2:],
        "width 0": good[:18] + struct.pack("<i", 0) + good[22:],
        "nothing": b"",
    }
    for what, data in cases.items():
        try:
            shots.bmp_decode(data)
        except ValueError:
            continue
        except Exception as e:
            raise AssertionError("%s: %s (%s), want ValueError" % (what, type(e).__name__, e))
        raise AssertionError("%s: decoded" % what)


def test_image_read_takes_a_png_or_a_bmp():
    d = tempfile.mkdtemp(prefix="shots-")
    w, h = 5, 3
    rgba = pattern(w, h)
    shots.png_write(os.path.join(d, "a.png"), w, h, rgba)
    with open(os.path.join(d, "a.bmp"), "wb") as f:
        f.write(bmp_by_hand(w, h, rgba))
    assert shots.image_read(os.path.join(d, "a.png")) == (w, h, rgba)
    assert shots.image_read(os.path.join(d, "a.bmp")) == (w, h, rgba)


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


def write_tsv(d, clock, lines):
    with open(os.path.join(d, "frames.tsv"), "w", newline="\n") as f:
        f.write("\t".join((clock, "file", "sha256", "width", "height")) + "\n")
        for line in lines:
            f.write("\t".join(str(x) for x in line) + "\n")


def test_read_frames_resolves_each_line_by_its_file_name():
    # A line may name any earlier PNG of the directory, not only through =prev (ruling AD-3: a migration keeps each
    # distinct picture once, so A, B, A names A's file twice).
    d = tempfile.mkdtemp(prefix="shots-")
    a, b = pattern(3, 2), pattern(2, 3)
    sa, sb = shots.pixel_sha256(a), shots.pixel_sha256(b)
    shots.png_write(os.path.join(d, "cap-1000.png"), 3, 2, a)
    shots.png_write(os.path.join(d, "cap-2000.png"), 2, 3, b)
    write_tsv(d, "epoch_ms", [(1000, "cap-1000.png", sa, 3, 2), (2000, "cap-2000.png", sb, 2, 3),
                              (3000, "cap-1000.png", sa, 3, 2), (4000, "=prev", sa, 3, 2)])
    clock, rows = shots.read_frames(d)
    assert clock == "epoch_ms"
    assert [(r.time, r.file, r.repeat) for r in rows] == [
        (1000, "cap-1000.png", False), (2000, "cap-2000.png", False), (3000, "cap-1000.png", False),
        (4000, "cap-1000.png", True)], rows
    for r in rows:
        w, h, px = shots.png_read(os.path.join(d, r.file))
        assert (shots.pixel_sha256(px), w, h) == (r.sha256, r.width, r.height), r


def test_read_frames_refuses_a_name_with_two_pictures_or_a_path():
    for lines in ([(1, "a.png", "0" * 64, 1, 1), (2, "a.png", "1" * 64, 1, 1)],     # one file, two pictures
                  [(1, "a.png", "0" * 64, 1, 1), (2, "a.png", "0" * 64, 2, 1)],
                  [(1, "../a.png", "0" * 64, 1, 1)], [(1, "sub/a.png", "0" * 64, 1, 1)], [(1, "", "0" * 64, 1, 1)]):
        d = tempfile.mkdtemp(prefix="shots-")
        write_tsv(d, "epoch_ms", lines)
        try:
            shots.read_frames(d)
        except ValueError:
            continue
        raise AssertionError("read %r" % lines)


def test_frames_never_replace_a_file_and_leave_no_temporary():
    # A directory reused (a second boot of beringia-gpud, g starting again) must not lose the picture an earlier line
    # names: the frame is refused, and nothing of it is left.
    d = tempfile.mkdtemp(prefix="shots-")
    a, b = pattern(3, 3), pattern(3, 3)[::-1]
    shots.Frames(d, "guest_ms").add(5, "present-g5.png", 3, 3, a)
    again = shots.Frames(d, "guest_ms")
    try:
        again.add(5, "present-g5.png", 3, 3, b)
    except FileExistsError:
        pass
    else:
        raise AssertionError("wrote over present-g5.png")
    assert shots.png_read(os.path.join(d, "present-g5.png")) == (3, 3, a)
    assert again.add(9, "present-g9.png", 3, 3, b) == "present-g9.png"
    assert [(r.time, r.file) for r in shots.read_frames(d)[1]] == [(5, "present-g5.png"), (9, "present-g9.png")]
    assert sorted(os.listdir(d)) == ["frames.tsv", "present-g5.png", "present-g9.png"], os.listdir(d)


def test_a_failed_png_write_leaves_no_temporary():
    d = tempfile.mkdtemp(prefix="shots-")
    os.mkdir(os.path.join(d, "x.png"))                  # the rename onto it fails after the file is written
    try:
        shots.png_write(os.path.join(d, "x.png"), 2, 2, pattern(2, 2))
    except OSError:
        pass
    else:
        raise AssertionError("renamed onto a directory")
    assert sorted(os.listdir(d)) == ["x.png"], os.listdir(d)


def test_a_failed_line_leaves_no_file():
    d = tempfile.mkdtemp(prefix="shots-")
    f = shots.Frames(d, "epoch_ms")
    os.remove(f.path)
    os.mkdir(f.path)                                    # frames.tsv cannot be appended to any more
    try:
        f.add(1, "cap-1.png", 2, 2, pattern(2, 2))
    except OSError:
        pass
    else:
        raise AssertionError("recorded a frame with no line")
    assert sorted(os.listdir(d)) == ["frames.tsv"], os.listdir(d)


def test_frames_reopened_on_another_clock_or_a_torn_line_refuse():
    d = tempfile.mkdtemp(prefix="shots-")
    shots.Frames(d, "epoch_ms").add(1, "cap-1.png", 2, 2, pattern(2, 2))
    try:
        shots.Frames(d, "guest_ms")
    except ValueError:
        pass
    else:
        raise AssertionError("appended guest_ms lines to an epoch_ms series")
    with open(os.path.join(d, "frames.tsv"), "a") as f:
        f.write("2\tcap-2.p")                          # a line cut short: the next one would be glued to it
    try:
        shots.Frames(d, "epoch_ms")
    except ValueError:
        pass
    else:
        raise AssertionError("appended to a torn line")


def test_frames_resume_takes_the_series_last_line():
    # One frame per process (experiment.sh's screenshots): with resume, a frame equal to the series' last line is
    # =prev, so a repeated shot is a line even across processes.
    d = tempfile.mkdtemp(prefix="shots-")
    a, b = pattern(2, 2), pattern(2, 3)
    assert shots.Frames(d, "epoch_ms", resume=True).add(1, "fb-60s.png", 2, 2, a) == "fb-60s.png"
    assert shots.Frames(d, "epoch_ms", resume=True).add(2, "fb-120s.png", 2, 2, a) == "=prev"
    assert shots.Frames(d, "epoch_ms", resume=True).add(3, "fb-180s.png", 2, 3, b) == "fb-180s.png"
    assert shots.Frames(d, "epoch_ms", resume=True).add(4, "fb-240s.png", 2, 3, b) == "=prev"
    assert sorted(os.listdir(d)) == ["fb-180s.png", "fb-60s.png", "frames.tsv"], os.listdir(d)
    assert [(r.time, r.file, r.repeat) for r in shots.read_frames(d)[1]] == [
        (1, "fb-60s.png", False), (2, "fb-60s.png", True), (3, "fb-180s.png", False), (4, "fb-180s.png", True)]


def test_series_reads_frames_tsv_old_bmps_and_a_mix():
    a, b, c = pattern(2, 2), pattern(3, 1), pattern(1, 3)
    sa = shots.pixel_sha256(a)
    # frames.tsv alone
    d = tempfile.mkdtemp(prefix="shots-")
    f = shots.Frames(d, "epoch_ms")
    f.add(1000, "cap-1000.png", 2, 2, a)
    f.add(2000, "cap-2000.png", 2, 2, a)
    assert shots.series(d) == ("epoch_ms", [shots.Frame(1000, "cap-1000.png", False, sa, 2, 2),
                                            shots.Frame(2000, "cap-1000.png", True, sa, 2, 2)]), shots.series(d)
    # a directory from before the PNGs: the BMPs by their names' clock, in time order
    d = tempfile.mkdtemp(prefix="shots-")
    for ms, px, w, h in ((20, b, 3, 1), (3, a, 2, 2), (100, c, 1, 3)):
        with open(os.path.join(d, "cap-%d.bmp" % ms), "wb") as out:
            out.write(bmp_by_hand(w, h, px))
    with open(os.path.join(d, "captures.log"), "w") as out:
        out.write("3\t\tBeringia\n")
    clock, rows = shots.series(d)
    assert clock == "epoch_ms" and [(r.time, r.file, r.repeat) for r in rows] == [
        (3, "cap-3.bmp", False), (20, "cap-20.bmp", False), (100, "cap-100.bmp", False)], rows
    assert shots.image_read(os.path.join(d, rows[1].file)) == (3, 1, b)
    d = tempfile.mkdtemp(prefix="shots-")
    with open(os.path.join(d, "present-g00027740-sid3-seed0000000f-2x2.bmp"), "wb") as out:
        out.write(bmp_by_hand(2, 2, a))
    assert shots.series(d) == ("guest_ms", [shots.Frame(27740, "present-g00027740-sid3-seed0000000f-2x2.bmp", False,
                                                        None, None, None)]), shots.series(d)
    # a migration not finished (or a BMP that failed its check and stays): the BMPs frames.tsv does not list at their
    # time are frames too; one it lists is its line's
    d = tempfile.mkdtemp(prefix="shots-")
    f = shots.Frames(d, "epoch_ms")
    f.add(1000, "cap-1000.png", 2, 2, a)
    f.add(2000, "cap-2000.png", 2, 2, a)
    for ms, px, w, h in ((1000, a, 2, 2), (1500, b, 3, 1), (3000, c, 1, 3)):
        with open(os.path.join(d, "cap-%d.bmp" % ms), "wb") as out:
            out.write(bmp_by_hand(w, h, px))
    clock, rows = shots.series(d)
    assert [(r.time, r.file, r.repeat) for r in rows] == [
        (1000, "cap-1000.png", False), (1500, "cap-1500.bmp", False), (2000, "cap-1000.png", True),
        (3000, "cap-3000.bmp", False)], rows
    # nothing to read
    assert shots.series(tempfile.mkdtemp(prefix="shots-")) == (None, [])


def test_series_refuses_two_clocks():
    a = pattern(2, 2)
    d = tempfile.mkdtemp(prefix="shots-")
    for name in ("cap-5.bmp", "present-g00000005-sid1-seed00000001-2x2.bmp"):
        with open(os.path.join(d, name), "wb") as out:
            out.write(bmp_by_hand(2, 2, a))
    e = tempfile.mkdtemp(prefix="shots-")
    shots.Frames(e, "guest_ms").add(5, "present-a.png", 2, 2, a)
    with open(os.path.join(e, "cap-9.bmp"), "wb") as out:
        out.write(bmp_by_hand(2, 2, a))
    for x in (d, e):
        try:
            shots.series(x)
        except ValueError:
            continue
        raise AssertionError("read %s: %s" % (x, os.listdir(x)))


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all shots tests passed")
