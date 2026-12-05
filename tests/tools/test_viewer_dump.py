#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/viewer/viewer-dump.c: the viewer's per-frame BMP dump.

The viewer writes each dumped committed frame as a 32-bpp bottom-up BMP named cap-<epoch_ms>.bmp —
the layout tests/gpu/boot_ui_check.py reads (the same as the Windows-side capture), so the boot UI
oracle can run on the viewer's own pixels.
"""
import importlib.util
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
SRC = os.path.join(REPO, "tools", "viewer", "viewer-dump.c")
CHECKER = os.path.join(REPO, "tests", "gpu", "boot_ui_check.py")

MAIN = r"""
#include <stdio.h>
#include "viewer-dump.h"

int main(int argc, char **argv)
{
    unsigned char px[4 * 3 * 4];  /* 4x3 BGRA, rows top-down */
    char path[4096];
    unsigned y, x;
    int rc;

    (void)argc;
    for (y = 0; y < 3; y++)
        for (x = 0; x < 4; x++) {
            unsigned char *p = px + (y * 4 + x) * 4;
            p[0] = (unsigned char)(10 + y);   /* B */
            p[1] = (unsigned char)(20 + x);   /* G */
            p[2] = (unsigned char)(30 + y);   /* R */
            p[3] = 0;
        }
    rc = viewer_dump_frame(argv[1], 4, 3, px, 1234567890123ULL, path, sizeof path);
    if (rc)
        return rc;
    printf("%s\n", path);
    return 0;
}
"""


def compile_harness(tmp):
    main_c = os.path.join(tmp, "main.c")
    with open(main_c, "w") as f:
        f.write(MAIN)
    exe = os.path.join(tmp, "dump-harness")
    r = subprocess.run(["cc", "-std=gnu11", "-Wall", "-Wextra",
                        "-I", os.path.join(REPO, "tools", "viewer"),
                        "-o", exe, main_c, SRC], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return exe


def load_checker():
    spec = importlib.util.spec_from_file_location("boot_ui_check", CHECKER)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def test_dump_writes_the_oracle_bmp():
    tmp = tempfile.mkdtemp(prefix="viewer-dump-")
    exe = compile_harness(tmp)
    out = os.path.join(tmp, "frames")
    os.mkdir(out)
    r = subprocess.run([exe, out], capture_output=True, text=True)
    assert r.returncode == 0, r.stdout + r.stderr
    path = r.stdout.strip()
    assert os.path.basename(path) == "cap-1234567890123.bmp", path
    b = load_checker()
    w, h, bpp, px = b.read_bmp(path)
    assert (w, h, bpp) == (4, 3, 4), (w, h, bpp)
    # read_bmp returns top-down rows; the file is bottom-up (the image's top row is written last).
    assert px[0][0:3] == bytes((10, 20, 30)), px[0][0:4]
    assert px[2][0:3] == bytes((12, 20, 32)), px[2][0:4]


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print("ok", name)
    print("all viewer_dump tests passed")
