#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tests/stress/desktop-30min.sh's screen sample (screen_sample), without a framebuffer.

The function is taken out of the script as it is and run in bash with the real `beringia check fbcheck` behind `fb`,
on a fake framebuffer: files under a machine root of the test's (BERINGIA_TEST_SYSROOT: /dev/beringia-fb and its
geometry; no device file: the grab fails). This is what the monitor does every minute, so a sampler that looks for
files fbcheck does not write (the .raw and .geom it wrote before ff42829) shows here as every sample "first".
STRESS_SCRIPT names another copy of the script to test; BERINGIA_CLI the beringia program (default this tree's, as
cargo xtask build links it).
"""
import os
import re
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
SCRIPT = os.environ.get("STRESS_SCRIPT") or os.path.join(REPO, "tests", "stress", "desktop-30min.sh")
SUMMARY = os.path.join(REPO, "tests", "stress", "summary.py")
W, H, STRIDE = 8, 4, 36           # a pixel of row padding



def beringia():
    """The beringia program: $BERINGIA_CLI, else this tree's."""
    if os.environ.get("BERINGIA_CLI"):
        return os.environ["BERINGIA_CLI"]
    for p in ("target/beringia", "target/release/beringia", "target/debug/beringia"):
        if os.path.exists(os.path.join(REPO, p)):
            return os.path.join(REPO, p)
    raise RuntimeError("no beringia program in %s/target: cargo xtask build --release" % REPO)


def frame(colour, x_byte=0):
    """XRGB8888 (B, G, R, X), STRIDE apart; every pixel colour (r, g, b), the X byte x_byte."""
    raw = bytearray(b"\xee" * STRIDE * H)
    r, g, b = colour
    for y in range(H):
        for x in range(W):
            raw[y * STRIDE + 4 * x:y * STRIDE + 4 * x + 4] = bytes((b, g, r, x_byte))
    return bytes(raw)


def script_functions():
    text = open(SCRIPT).read()
    gt = re.search(r"^gt\(\) \{.*$", text, re.M)
    sample = re.search(r"^screen_sample\(\) \{.*?^\}$", text, re.M | re.S)
    assert gt and sample, "%s: no gt() or screen_sample()" % SCRIPT
    return gt.group(0) + "\n" + sample.group(0) + "\n"


class ScreenSampleTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="stress-screen-")
        self.frames = os.path.join(self.tmp, "frames")
        os.mkdir(self.frames)

    def sample(self, steps):
        """steps: (t, frame bytes or None for a failed grab); the $fbres of each, in order."""
        lines = ["set -u", 'fb() { "$BERINGIA_CLI" check fbcheck "$@"; }', script_functions(), "lpng=-1000 fbres="]
        for i, (t, raw) in enumerate(steps):
            root = os.path.join(self.tmp, "root%d" % i)
            os.makedirs(os.path.join(root, "sys", "class", "misc", "beringia-fb"))
            os.mkdir(os.path.join(root, "dev"))
            with open(os.path.join(root, "sys", "class", "misc", "beringia-fb", "geometry"), "w") as f:
                f.write("%d %d %d xrgb8888\n" % (W, H, STRIDE))
            if raw is not None:
                with open(os.path.join(root, "dev", "beringia-fb"), "wb") as f:
                    f.write(raw)
            lines.append('BERINGIA_TEST_SYSROOT=%s screen_sample "$DIR" %d; echo "$fbres"' % (root, t))
        env = dict(os.environ, BERINGIA_CLI=beringia(), DIR=self.frames)
        env.pop("BERINGIA_INSTANCE", None)
        r = subprocess.run(["bash", "-c", "\n".join(lines)], env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.split(), r.stderr

    def test_samples_against_fbchecks_png(self):
        grey, white = frame((90, 90, 90)), frame((255, 255, 255))
        got, err = self.sample([(0, grey), (60, grey), (120, white), (320, frame((255, 255, 255), x_byte=7)),
                                (380, None)])
        self.assertEqual(got[0], "first")
        self.assertEqual(got[1], "same", "the same screen twice")
        self.assertTrue(got[2].startswith("changed:") and float(got[2].split(":")[1]) == 1.0, got[2])
        self.assertEqual(got[3], "same", "only the unused fourth byte differs")
        self.assertEqual(got[4], "no-grab")
        self.assertEqual(err, "", "the sampler moves or reads files fbcheck did not write")
        # the last sample kept for the next one, a copy at 0 and at 320 (five minutes apart), nothing else
        self.assertEqual(sorted(os.listdir(self.frames)), ["prev.png", "t0000.png", "t0320.png"])

    def test_summary_takes_them(self):
        got, _ = self.sample([(0, frame((1, 2, 3))), (60, frame((4, 5, 6))), (120, frame((7, 8, 9)))])
        out = os.path.join(self.tmp, "stress")
        os.mkdir(out)
        with open(os.path.join(out, "steps.tsv"), "w") as f:
            f.write("round\tstep\tstatus\tseconds\tsummary\n1\tsample\tok\t1.0\tx\n")
        with open(os.path.join(out, "monitor.log"), "w") as f:
            for i, fb in enumerate(got):
                f.write("t=%d state=running panic=0 fb=%s armed=yes incidents=0\n" % (60 * i, fb))
        r = subprocess.run([sys.executable, "-I", SUMMARY, "checks", out], capture_output=True, text=True)
        line = [l for l in r.stdout.splitlines() if l.startswith("screen-kept-changing ")]
        self.assertTrue(line and line[0].split()[1] == "PASS", r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
