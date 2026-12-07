#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The viewer's frame-rate overlay is drawn only with --fps; its frame dump samples a still screen too.

    python3 tests/tools/test_viewer_overlay.py -v

tools/viewer/beringia-viewer draws "FPS N" at the top left of the guest's picture only when --fps asks for it; by
default the window holds the framebuffer exactly. Its frame dump (BERINGIA_VIEWER_DUMP) records the window's picture
every BERINGIA_VIEWER_DUMP_MS whether or not a frame was committed, so a screen that stands still is still sampled
(tests/gpu/boot_ui_check.py measures black runs from the dump's times).

The viewer and fbgen are built from this tree into a temporary directory, the framebuffer is a plain file that
fbgen --mode still writes, and the compositor is weston --backend=headless on a private socket. The dumped PNGs are
read with tools/debug/shots.py. Needs cc, pkg-config, wayland-scanner, libwayland-dev, wayland-protocols, zlib1g-dev
and weston; the tests are skipped without weston.
"""
import importlib.util
import os
import pathlib
import re
import shutil
import signal
import subprocess
import tempfile
import time
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
VIEWER = REPO / "tools/viewer"
REMOTE = REPO / "gpu/remote"
W, H = 320, 240
SECONDS = 3
DUMP_MS = 250
# The badge, as tools/viewer/viewer.c's draw_overlay lays it out: a box at (8, 34), sized for "FPS 000" (5 pixels of
# padding, 7 cells of 6x7 font pixels at 3 screen pixels each, less the last cell's gap), colour 0x202020; the text
# white, a 5x7 glyph per cell.
BOX_X, BOX_Y, SCALE, PAD = 8, 34, 3, 5
CELL = 6 * SCALE
BOX_W, BOX_H = PAD * 2 + 7 * CELL - SCALE, PAD * 2 + 7 * SCALE
BOX_RGB, TEXT_RGB = b"\x20\x20\x20", b"\xff\xff\xff"
# The glyphs the badge's text can use, rows top-down, the high bit of five on the left.
GLYPHS = {
    (0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e): "0",
    (0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e): "1",
    (0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f): "2",
    (0x1f, 0x01, 0x01, 0x0f, 0x01, 0x01, 0x1f): "3",
    (0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02): "4",
    (0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e): "5",
    (0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e): "6",
    (0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08): "7",
    (0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e): "8",
    (0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c): "9",
    (0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10): "F",
    (0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10): "P",
    (0x1f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1f): "S",
    (0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00): "-",
    (0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00): " ",
}


def load(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(REPO, *path))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


shots = load("shots", "tools", "debug", "shots.py")


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    if r.returncode:
        raise AssertionError("%s: exit %d\n%s%s" % (" ".join(map(str, cmd)), r.returncode, r.stdout, r.stderr))
    return r.stdout


def pkg(*args):
    return run(["pkg-config"] + list(args)).split()


def build(out):
    """beringia-viewer and fbgen from this tree into out, as tools/viewer/Makefile builds them."""
    protocols = pkg("--variable=pkgdatadir", "wayland-protocols")[0]
    scanner = (pkg("--variable=wayland_scanner", "wayland-scanner") or ["wayland-scanner"])[0]
    xml = os.path.join(protocols, "stable", "xdg-shell", "xdg-shell.xml")
    run([scanner, "client-header", xml, out / "xdg-shell-client.h"])
    run([scanner, "private-code", xml, out / "xdg-shell.c"])
    flags = ["-std=gnu11", "-O2", "-Wall", "-Wextra", "-Wno-unused-parameter"]
    run(["cc"] + flags + ["-I", out, "-I", REMOTE] + pkg("--cflags", "wayland-client", "zlib") +
        ["-o", out / "beringia-viewer", VIEWER / "viewer.c", VIEWER / "viewer-dump.c", out / "xdg-shell.c",
         REMOTE / "viewer_link.c", REMOTE / "shots.c"] + pkg("--libs", "wayland-client", "zlib"))
    run(["cc"] + flags + ["-o", out / "fbgen", VIEWER / "fbgen.c"])


def badge_text(rgba):
    """The text the badge's cells hold, trailing blanks dropped; "?" for a cell that is no glyph."""
    text = ""
    for i in range(7):
        rows = []
        for r in range(7):
            bits = 0
            for c in range(5):
                x = BOX_X + PAD + i * CELL + c * SCALE + 1      # the middle of the font pixel's 3x3 square
                y = BOX_Y + PAD + r * SCALE + 1
                o = (y * W + x) * 4
                if rgba[o:o + 3] == TEXT_RGB:
                    bits |= 0x10 >> c
            rows.append(bits)
        text += GLYPHS.get(tuple(rows), "?")
    return text.rstrip()


def differing(rgba, fb, box):
    """The pixels where rgba is not the framebuffer: those inside box (x, y, w, h) and those outside it."""
    x0, y0, bw, bh = box
    inside = outside = 0
    for y in range(H):
        a, b = rgba[y * W * 4:(y + 1) * W * 4], fb[y * W * 4:(y + 1) * W * 4]
        if a == b:
            continue
        for x in range(W):
            if a[x * 4:x * 4 + 4] != b[x * 4:x * 4 + 4]:
                if x0 <= x < x0 + bw and y0 <= y < y0 + bh:
                    inside += 1
                else:
                    outside += 1
    return inside, outside


@unittest.skipUnless(shutil.which("weston"), "no weston (apt install weston) for a headless compositor")
class ViewerOverlay(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = pathlib.Path(tempfile.mkdtemp(prefix="viewer-overlay-"))
        cls.weston = None
        try:
            build(cls.tmp)
            cls.fb = cls.tmp / "fb"
            run([cls.tmp / "fbgen", "--size", "%dx%d" % (W, H), "--mode", "still", "--seconds", "1", cls.fb])
            with open(cls.fb, "rb") as f:
                cls.fb_rgba = shots.rgba_from_bgra(f.read(), W, H, W * 4)
            cls.runtime = cls.tmp / "runtime"
            cls.runtime.mkdir(mode=0o700)
            cls.socket = "beringia-viewer-test"
            env = dict(os.environ, XDG_RUNTIME_DIR=str(cls.runtime))
            env.pop("WAYLAND_DISPLAY", None)
            env.pop("DISPLAY", None)
            with open(cls.tmp / "weston.log", "w") as log:
                cls.weston = subprocess.Popen(["weston", "--backend=headless", "--no-config", "--idle-time=0",
                                               "--socket=" + cls.socket], env=env, stdout=log,
                                              stderr=subprocess.STDOUT, start_new_session=True)
            for _ in range(100):
                if (cls.runtime / cls.socket).exists() or cls.weston.poll() is not None:
                    break
                time.sleep(0.1)
            if not (cls.runtime / cls.socket).exists():
                with open(cls.tmp / "weston.log") as log:
                    raise AssertionError("weston made no socket:\n" + log.read())
            cls.plain = cls.view("plain")
            cls.fps = cls.view("fps", "--fps")
        except BaseException:
            cls.tearDownClass()
            raise

    @classmethod
    def tearDownClass(cls):
        if cls.weston and cls.weston.poll() is None:
            os.killpg(cls.weston.pid, signal.SIGTERM)
            cls.weston.wait(10)
        shutil.rmtree(cls.tmp, ignore_errors=True)

    @classmethod
    def view(cls, name, *args):
        """One viewer run of SECONDS on the still framebuffer: its exit status and output, its dump's frames.tsv
        rows (shots.read_frames) and the dump's directory."""
        dump = cls.tmp / name
        env = dict(os.environ, XDG_RUNTIME_DIR=str(cls.runtime), WAYLAND_DISPLAY=cls.socket,
                   BERINGIA_VIEWER_DUMP=str(dump), BERINGIA_VIEWER_DUMP_MS=str(DUMP_MS))
        for v in ("BERINGIA_INSTANCE", "BERINGIA_INPUT_DEV", "DISPLAY"):
            env.pop(v, None)
        r = subprocess.run([cls.tmp / "beringia-viewer", "--fb", cls.fb, "--size", "%dx%d" % (W, H), "--view-only",
                            "--no-link", "--seconds", str(SECONDS)] + list(args),
                           env=env, capture_output=True, text=True, timeout=SECONDS + 20)
        rows = shots.read_frames(dump)[1] if (dump / "frames.tsv").exists() else []
        return dict(args=args, rc=r.returncode, out=r.stdout + r.stderr, rows=rows, dump=dump)

    def pictures(self, v):
        """Each distinct picture a run's dump holds, decoded: {file: rgba}."""
        self.assertEqual(v["rc"], 0, "viewer %s: %s" % (" ".join(v["args"]), v["out"]))
        self.assertTrue(v["rows"], "viewer %s dumped nothing: %s" % (" ".join(v["args"]), v["out"]))
        out = {}
        for row in v["rows"]:
            if row.file not in out:
                w, h, rgba = shots.png_read(v["dump"] / row.file)
                self.assertEqual((w, h), (W, H), row)
                out[row.file] = rgba
        return out

    def test_without_fps_the_window_is_the_framebuffer(self):
        for name, rgba in self.pictures(self.plain).items():
            inside, outside = differing(rgba, self.fb_rgba, (BOX_X, BOX_Y, BOX_W, BOX_H))
            self.assertEqual((inside, outside), (0, 0),
                             "%s: pixels unlike the framebuffer (in the badge's box, elsewhere)" % name)

    def test_without_fps_a_still_screen_is_committed_once(self):
        # Nothing is drawn over the picture, so nothing needs redrawing once a second.
        self.assertEqual(self.plain["rc"], 0, self.plain["out"])
        m = re.search(r"beringia-viewer: (\d+) frames in", self.plain["out"])
        self.assertIsNotNone(m, self.plain["out"])
        self.assertEqual(int(m.group(1)), 1, self.plain["out"])

    def test_with_fps_the_badge_reads_fps_n(self):
        pics = self.pictures(self.fps)
        last = pics[self.fps["rows"][-1].file]
        o = (BOX_Y * W + BOX_X) * 4
        self.assertEqual(last[o:o + 3], BOX_RGB)
        self.assertRegex(badge_text(last), r"^FPS \d+$")
        for name, rgba in pics.items():
            self.assertRegex(badge_text(rgba), r"^FPS (\d+|--)$", name)
            inside, outside = differing(rgba, self.fb_rgba, (BOX_X, BOX_Y, BOX_W, BOX_H))
            self.assertGreater(inside, 0, name)
            self.assertEqual(outside, 0, "%s: the badge reached outside its box" % name)

    def test_the_dump_samples_a_still_screen_at_its_interval(self):
        for v in (self.plain, self.fps):
            label = " ".join(v["args"]) or "(no --fps)"
            self.assertEqual(v["rc"], 0, "%s: %s" % (label, v["out"]))
            times = [r.time for r in v["rows"]]
            gaps = [b - a for a, b in zip(times, times[1:])]
            # SECONDS at DUMP_MS make about 12 lines; a dump taken only at commits samples a still screen once (no
            # badge) or once a second (the badge's redraw).
            self.assertGreaterEqual(len(times), SECONDS * 1000 // DUMP_MS // 2, "%s: %s" % (label, times))
            self.assertLessEqual(max(gaps), 2 * DUMP_MS, "%s: gaps %s" % (label, gaps))
        self.assertTrue(all(r.repeat for r in self.plain["rows"][1:]), self.plain["rows"])


if __name__ == "__main__":
    unittest.main()
