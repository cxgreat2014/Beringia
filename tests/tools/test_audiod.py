# SPDX-License-Identifier: GPL-2.0-only
"""beringia-audiod plays /dev/beringia-audio on PulseAudio (tools/audio; docs/superpowers/plans/2026-12-12-sound.md).

The device is stood in for by a regular file (end of file: the run ended) or a FIFO; --null plays nothing and --tee
shows what would have been played."""
import os
import re
import shutil
import signal
import socket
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
        subprocess.run(["cc", "-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror", "-I", os.path.join(ROOT, "native/include"),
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

    def start_on_socket(self):
        """audiod on a FIFO device and a Unix socket for the player: (process, FIFO writer fd, socket path)."""
        d = tempfile.mkdtemp(dir=self.tmp.name)
        fifo, sock = os.path.join(d, "dev"), os.path.join(d, "player")
        os.mkfifo(fifo)
        p = subprocess.Popen([self.exe, "--device", fifo, "--listen-unix", sock], stderr=subprocess.PIPE, text=True)
        w = os.open(fifo, os.O_WRONLY)
        for _ in range(100):
            if os.path.exists(sock):
                break
            time.sleep(0.05)
        self.addCleanup(lambda: (p.poll() is None and p.kill(), p.wait(), p.stderr.close()))
        self.addCleanup(os.close, w)
        return p, w, sock

    def player(self, path, rcvbuf=None):
        c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        if rcvbuf:
            c.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, rcvbuf)
        c.connect(path)
        c.settimeout(5)
        self.addCleanup(c.close)
        return c

    def recv_exactly(self, c, n):
        out = b""
        while len(out) < n:
            b = c.recv(n - len(out))
            if not b:
                break
            out += b
        return out

    def test_a_player_on_a_socket_gets_the_format_then_the_frames_as_they_came(self):
        p, w, sock = self.start_on_socket()
        c = self.player(sock)
        hello = self.recv_exactly(c, 16)
        self.assertEqual(struct.unpack("<4sHHII", hello), (b"BRAU", 1, 2, RATE, FRAME))
        data = frames(0, 4800)                              # 100 ms
        os.write(w, data)
        self.assertEqual(self.recv_exactly(c, len(data)), data)
        p.send_signal(signal.SIGTERM)
        self.assertEqual(p.wait(timeout=10), 0)

    def test_a_new_player_replaces_the_old_one(self):
        p, w, sock = self.start_on_socket()
        a = self.player(sock)
        self.assertEqual(len(self.recv_exactly(a, 16)), 16)
        b = self.player(sock)
        self.assertEqual(len(self.recv_exactly(b, 16)), 16)
        data = frames(0, 480)
        os.write(w, data)
        self.assertEqual(self.recv_exactly(b, len(data)), data)
        self.assertEqual(a.recv(16), b"")                   # the old one was closed

    def test_a_player_that_does_not_keep_up_gets_whole_frames_in_order(self):
        p, w, sock = self.start_on_socket()
        c = self.player(sock, rcvbuf=4096)
        self.recv_exactly(c, 16)
        for i in range(50):                                 # one second, in pieces, while the player reads nothing
            os.write(w, frames(i * 960, 960))
            time.sleep(0.002)
        time.sleep(0.3)
        os.write(w, frames(50 * 960, 960))
        c.settimeout(1)
        got = b""
        try:
            while True:
                b = c.recv(65536)
                if not b:
                    break
                got += b
        except socket.timeout:
            pass
        self.assertEqual(len(got) % FRAME, 0)
        left = [struct.unpack_from("<ff", got, i)[0] for i in range(0, len(got), FRAME)]
        right = {struct.unpack_from("<ff", got, i)[1] for i in range(0, len(got), FRAME)}
        self.assertEqual(right, {0.5})                      # never a frame shifted by part of one
        self.assertEqual(left, sorted(left))                # in order: the oldest dropped, never reordered
        self.assertEqual(left[-1], 51 * 960 - 1)            # the newest arrived
        self.assertLess(len(left), 51 * 960)                # and some of the backlog was dropped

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

    def test_the_sound_goes_to_the_windows_player_and_falls_back_to_pulseaudio(self):
        text = read("scripts/lib/display.sh")
        self.assertIn("display_sound_exe=$BERINGIA_BUILD/tools/audio/beringia-sound.exe\n", text)
        start = body(text, "display_side_start() {")
        self.assertIn('run_audiod --listen-vsock "$port" &', start)
        self.assertIn('port=$((47851 + inst))', start)
        self.assertIn('"$win" --vm "$(wslinfo --vm-id -n)" --port "$port"', start)
        self.assertIn("[ -n \"$win\" ] || { run_audiod; exit; }", start)    # no Windows player: PulseAudio
        self.assertIn("/proc/sys/fs/binfmt_misc/WSLInterop", start)
        self.assertIn('"^$display_audiod --instance ${BERINGIA_INSTANCE:-0}( |$)"', body(text, "display_side_stop() {"))

    def test_the_windows_player_is_built_into_the_build_root(self):
        text = read("tools/audio/build-windows.sh")
        self.assertIn("cargo xtask build", text)
        self.assertIn("-p beringia-sound", text)
        self.assertIn("--target x86_64-pc-windows-gnu", text)
        self.assertIn('install -m 0755 "$BERINGIA_BUILD/target/x86_64-pc-windows-gnu/release/beringia-sound.exe" '
                      '"$out/beringia-sound.exe"', text)
        self.assertIn('"beringia-sound"', read("crates/sound/Cargo.toml"))

    def test_the_format_comes_from_the_abi(self):
        src = read("tools/audio/beringia-audiod.c")
        self.assertIn('#include "beringia/abi.h"', src)
        self.assertNotRegex(src, r"\b48000\b")
        self.assertIn("PA_SAMPLE_FLOAT32LE", src)


if __name__ == "__main__":
    unittest.main()
