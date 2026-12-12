# SPDX-License-Identifier: GPL-2.0-only
"""beringia-audiod plays /dev/beringia-audio on PulseAudio (tools/audio; docs/superpowers/plans/2026-12-12-sound.md).

The device is stood in for by a regular file (end of file: the run ended) or a FIFO; --null plays nothing and --tee
shows what would have been played."""
import os
import re
import shutil
import signal
import struct
import subprocess
import tempfile
import time
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FRAME = 8
RATE = 48000


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def body(text, head):
    start = text.index(head)
    return text[start:text.index("\n}\n", start)]


def frames(first, count):
    """count frames whose left sample is its number (first, first + 1, ...), as floats."""
    return b"".join(struct.pack("<ff", float(first + i), 0.5) for i in range(count))


def have_pulse_dev():
    return shutil.which("cc") and shutil.which("pkg-config") and subprocess.run(
        ["pkg-config", "--exists", "libpulse-simple"]).returncode == 0


@unittest.skipUnless(have_pulse_dev(), "no cc, pkg-config or libpulse-dev")
class ThePlayer(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.exe = os.path.join(cls.tmp.name, "beringia-audiod")
        flags = subprocess.run(["pkg-config", "--cflags", "--libs", "libpulse-simple"], check=True, capture_output=True,
                               text=True).stdout.split()
        subprocess.run(["cc", "-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror", "-I", os.path.join(ROOT, "xnu/include"),
                        "-o", cls.exe, os.path.join(ROOT, "tools/audio/beringia-audiod.c"), *flags], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_on(self, data, *args):
        d = tempfile.mkdtemp(dir=self.tmp.name)
        dev, tee = os.path.join(d, "dev"), os.path.join(d, "tee")
        with open(dev, "wb") as f:
            f.write(data)
        p = subprocess.run([self.exe, "--device", dev, "--null", "--tee", tee, *args], capture_output=True, text=True,
                           timeout=20)
        with open(tee, "rb") as f:
            return p, f.read()

    def test_what_comes_in_is_played_as_it_came(self):
        data = frames(0, 4800)                              # 100 ms: under the 120 ms it may hold
        p, out = self.run_on(data)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(out, data)
        self.assertIn("end of the run", p.stderr)

    def test_a_backlog_is_cut_to_the_newest_40_ms(self):
        data = frames(0, RATE)                              # one second at once
        p, out = self.run_on(data)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(len(out), 1920 * FRAME)            # 40 ms
        self.assertEqual(out, data[-len(out):])             # the newest, whole frames, channels in place
        self.assertIn("behind: dropped the oldest", p.stderr)

    def test_the_latency_is_an_option(self):
        p, out = self.run_on(frames(0, RATE), "--latency-ms", "100")
        self.assertEqual(len(out), 4800 * FRAME)

    def test_without_pulseaudio_it_waits_and_tries_again_and_stops_on_sigterm(self):
        d = tempfile.mkdtemp(dir=self.tmp.name)
        fifo = os.path.join(d, "dev")
        os.mkfifo(fifo)
        env = dict(os.environ, PULSE_SERVER="unix:" + os.path.join(d, "no-such-socket"))
        p = subprocess.Popen([self.exe, "--device", fifo], env=env, stderr=subprocess.PIPE, text=True)
        w = os.open(fifo, os.O_WRONLY)                      # a writer: the FIFO is no end of file
        try:
            os.write(w, frames(0, 480))
            time.sleep(2.5)
            self.assertIsNone(p.poll(), "it exited without PulseAudio")
            p.send_signal(signal.SIGTERM)
            _, err = p.communicate(timeout=10)
        finally:
            os.close(w)
        self.assertEqual(p.returncode, 0, err)
        self.assertRegex(err, r"PulseAudio: .*trying again every 2 s")
        self.assertIn("stopped", err)

    def test_a_device_that_cannot_be_opened_is_an_error(self):
        p = subprocess.run([self.exe, "--device", "/nonexistent/beringia-audio", "--null"], capture_output=True,
                           text=True, timeout=10)
        self.assertEqual(p.returncode, 1)


class TheRunStartsIt(unittest.TestCase):
    def test_the_display_side_starts_and_ends_the_player(self):
        text = read("scripts/lib/display.sh")
        self.assertIn("display_audiod=$BERINGIA_ROOT/tools/audio/beringia-audiod\n", text)
        start = body(text, "display_side_start() {")
        self.assertIn('"$display_audiod" --instance "$inst"', start)
        self.assertIn('"$BERINGIA_AUDIO_DEV"', start)
        self.assertIn("/mnt/wslg/PulseServer", start)
        self.assertIn("$display_audiod", body(text, "display_side_stop() {"))

    def test_the_format_comes_from_the_abi(self):
        src = read("tools/audio/beringia-audiod.c")
        self.assertIn('#include "beringia/abi.h"', src)
        self.assertNotRegex(src, r"\b48000\b")
        self.assertIn("PA_SAMPLE_FLOAT32LE", src)


if __name__ == "__main__":
    unittest.main()
