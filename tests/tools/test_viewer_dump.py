#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/viewer/viewer-dump.c: the viewer's frame dump.

The viewer writes each dumped frame (a commit, or the shown picture a look found unchanged) as cap-<epoch_ms>.png
(gpu/remote/shots.c: 8-bit RGBA, the wl_shm buffer's B, G, R, X reordered, the X byte kept) and a line in the
directory's frames.tsv; a frame with the pixels of the one before is the line alone ("=prev"), not a file. The PNGs are
decoded with tools/debug/shots.py, the hashes checked with hashlib: both independent of the C under test.
"""
import hashlib
import importlib.util
import os
import subprocess
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
SRC = [os.path.join(REPO, "tools", "viewer", "viewer-dump.c"), os.path.join(REPO, "gpu", "remote", "shots.c")]

MAIN = r"""
#include <stdio.h>
#include "viewer-dump.h"

/* 4x3, rows top-down, B G R X as in the wl_shm buffer; the X byte varies and is 0 in places */
static void fill(unsigned char *px, int changed)
{
    unsigned y, x;

    for (y = 0; y < 3; y++)
        for (x = 0; x < 4; x++) {
            unsigned char *p = px + (y * 4 + x) * 4;
            p[0] = (unsigned char)(10 + y);   /* B */
            p[1] = (unsigned char)(20 + x);   /* G */
            p[2] = (unsigned char)(30 + y);   /* R */
            p[3] = (unsigned char)((x + y) % 3 ? 40 * x + y : 0);
        }
    if (changed)
        px[(2 * 4 + 3) * 4 + 2] = 200;        /* the bottom-right pixel's R */
}

int main(int argc, char **argv)
{
    static const unsigned long long ms[] = { 1234567890123ULL, 1234567890373ULL, 1234567890623ULL };
    unsigned char a[4 * 3 * 4], b[4 * 3 * 4];
    struct viewer_dump *d;
    char path[4096];

    (void)argc;
    fill(a, 0);
    fill(b, 1);
    d = viewer_dump_open(argv[1]);
    if (!d)
        return 100;
    for (int i = 0; i < 3; i++) {
        int r = viewer_dump_frame(d, 4, 3, i < 2 ? a : b, ms[i], path, sizeof path);

        printf("%d %s\n", r, path);
    }
    viewer_dump_close(d);
    return 0;
}
"""


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def expected_rgba(changed):
    out = bytearray()
    for y in range(3):
        for x in range(4):
            r = 30 + y
            if changed and (x, y) == (3, 2):
                r = 200
            out += bytes((r, 20 + x, 10 + y, (40 * x + y) if (x + y) % 3 else 0))
    return bytes(out)


def compile_harness(tmp):
    main_c = os.path.join(tmp, "main.c")
    with open(main_c, "w") as f:
        f.write(MAIN)
    exe = os.path.join(tmp, "dump-harness")
    r = subprocess.run(["cc", "-std=gnu11", "-Wall", "-Wextra", "-Werror",
                        "-I", os.path.join(REPO, "tools", "viewer"), "-I", os.path.join(REPO, "gpu", "remote"),
                        "-o", exe, main_c] + SRC + ["-lz"], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return exe


def test_dump_writes_png_and_a_repeated_frame_only_as_a_line():
    shots = load("shots", "tools", "debug", "shots.py")
    tmp = tempfile.mkdtemp(prefix="viewer-dump-")
    exe = compile_harness(tmp)
    out = os.path.join(tmp, "frames")
    os.mkdir(out)
    r = subprocess.run([exe, out], capture_output=True, text=True)
    assert r.returncode == 0, r.stdout + r.stderr
    got = [line.split(" ", 1) for line in r.stdout.splitlines()]
    assert [g[0] for g in got] == ["1", "2", "1"], r.stdout                 # file, line only, file
    assert os.path.basename(got[0][1]) == "cap-1234567890123.png", got
    assert sorted(os.listdir(out)) == ["cap-1234567890123.png", "cap-1234567890623.png", "frames.tsv"], \
        os.listdir(out)
    a, b = expected_rgba(False), expected_rgba(True)
    assert shots.png_read(os.path.join(out, "cap-1234567890123.png")) == (4, 3, a)
    assert shots.png_read(os.path.join(out, "cap-1234567890623.png")) == (4, 3, b)
    with open(os.path.join(out, "frames.tsv")) as f:
        lines = f.read().splitlines()
    sa, sb = hashlib.sha256(a).hexdigest(), hashlib.sha256(b).hexdigest()
    assert lines == ["epoch_ms\tfile\tsha256\twidth\theight",
                     "1234567890123\tcap-1234567890123.png\t%s\t4\t3" % sa,
                     "1234567890373\t=prev\t%s\t4\t3" % sa,
                     "1234567890623\tcap-1234567890623.png\t%s\t4\t3" % sb], lines


def test_dump_is_off_when_frames_tsv_cannot_be_written():
    tmp = tempfile.mkdtemp(prefix="viewer-dump-")
    exe = compile_harness(tmp)
    out = os.path.join(tmp, "frames")
    os.makedirs(os.path.join(out, "frames.tsv"))        # a directory in its place: even root cannot write it
    r = subprocess.run([exe, out], capture_output=True, text=True)
    assert r.returncode == 100, r.stdout + r.stderr
    assert os.listdir(out) == ["frames.tsv"], os.listdir(out)


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all viewer_dump tests passed")
