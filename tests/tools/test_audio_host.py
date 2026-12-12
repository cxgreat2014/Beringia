# SPDX-License-Identifier: GPL-2.0-only
"""The sound macOS plays reaches Linux: host call 48 and /dev/beringia-audio (docs/superpowers/plans/2026-12-12-sound.md).

The foreign kernel's end is a host call that never sleeps: with nobody reading, or a reader that fell behind, the
bytes are dropped and counted, and macOS goes on playing. The ring's logic is a header that compiles in user space."""
import os
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def body(text, head):
    """The body of the C or shell function whose first line starts with `head`."""
    start = text.index(head)
    return text[start:text.index("\n}\n", start)]


HARNESS = r"""
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "audioring.h"
int main(void)
{
	struct bh_audio_ring r = { 0 };
	static unsigned char in[4096], out[8192], want[4000];
	unsigned long long total = 0, drained = 0;
	unsigned int i, n;
	int same = 1;

	r.buf = malloc(BH_AUDIO_RING);
	for (i = 0; i < sizeof(in); i++) in[i] = (unsigned char)(i * 7 + 1);
	memcpy(want, in, sizeof(want));
	printf("ring %u frame %u\n", BH_AUDIO_RING, BH_AUDIO_FRAME);
	n = bh_audio_put(&r, in, 4096); printf("put %u used %u\n", n, bh_audio_used(&r));
	n = bh_audio_get(&r, out, 100); printf("get %u same %d used %u\n", n, !memcmp(in, out, n), bh_audio_used(&r));
	n = bh_audio_get(&r, out, 8192); printf("get %u same %d used %u\n", n, !memcmp(in + 96, out, n), bh_audio_used(&r));
	/* 65 pieces of 4000 bytes fit and the last of them wraps; a page more does not fit, and is refused whole */
	for (i = 0; i < 65; i++) total += bh_audio_put(&r, in, 4000);
	n = bh_audio_put(&r, in, 4096);
	printf("filled %llu then put %u dropped %llu used %u\n", total, n, r.dropped, bh_audio_used(&r));
	while ((n = bh_audio_get(&r, out, 4000)) != 0) { same &= n == 4000 && !memcmp(out, want, 4000); drained += n; }
	printf("drained %llu same %d\n", drained, same);
	bh_audio_put(&r, in, 800);
	bh_audio_reset(&r);
	printf("reset used %u resets %llu get %u\n", bh_audio_used(&r), r.resets, bh_audio_get(&r, out, 4096));
	printf("bytes %llu\n", r.bytes);
	return 0;
}
"""


class TheRing(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cc"), "no cc")
    def test_bytes_come_out_as_they_went_in_and_a_full_ring_drops_whole_pieces(self):
        with tempfile.TemporaryDirectory() as d:
            src = os.path.join(d, "ring.c")
            with open(src, "w") as f:
                f.write(HARNESS)
            exe = os.path.join(d, "ring")
            subprocess.run(["cc", "-Wall", "-Werror", "-O1", "-I", os.path.join(ROOT, "native", "linux", "host"), "-o", exe, src], check=True)
            out = subprocess.run([exe], check=True, capture_output=True, text=True).stdout.splitlines()
        self.assertEqual(out, [
            "ring 262144 frame 8",
            "put 4096 used 4096",
            "get 96 same 1 used 4000",          # whole frames only
            "get 4000 same 1 used 0",
            "filled 260000 then put 0 dropped 4096 used 260000",
            "drained 260000 same 1",
            "reset used 0 resets 1 get 0",
            "bytes 264896",
        ])


class TheHostCall(unittest.TestCase):
    def test_the_abi_has_the_call_and_one_format(self):
        abi = read("native/include/beringia/abi.h")
        self.assertRegex(abi, r"BERINGIA_CALL_AUDIO_WRITE\s*=\s*48,")
        self.assertEqual(len(re.findall(r"=\s*48,", abi)), 1)
        for name, value in (("RATE", "48000"), ("CHANNELS", "2"), ("FRAME_BYTES", "8")):
            self.assertRegex(abi, r"#define BERINGIA_AUDIO_%s\s+%s\b" % (name, value))
        # the ring's frame is the ABI's
        self.assertRegex(read("native/linux/host/audioring.h"), r"#define BH_AUDIO_FRAME\s+8\b")

    def test_the_loader_passes_whole_frames_within_one_page(self):
        text = read("native/linux/loader/hostcalls.c")
        self.assertIn("case BERINGIA_CALL_AUDIO_WRITE:", text)
        call = body(text, "static long ldr_audio(")
        self.assertIn("bh_audio_write(NULL, 0)", call)                 # (0, 0): the stream restarts
        self.assertIn("% BERINGIA_AUDIO_FRAME_BYTES", call)
        self.assertIn("(a1 & 4095) + a2 > 4096", call)

    def test_the_host_call_never_sleeps(self):
        write = body(read("native/linux/host/audio.c"), "long bh_audio_write(")
        for sleeper in ("mutex_lock", "msleep", "wait_event", "kernel_write", "schedule(", "kmalloc", "copy_to_user"):
            self.assertNotIn(sleeper, write)
        self.assertIn("bh_audio_put(", write)
        self.assertIn("spin_lock_irqsave", write)

    def test_with_nobody_reading_the_bytes_are_taken_and_counted_as_dropped(self):
        write = body(read("native/linux/host/audio.c"), "long bh_audio_write(")
        self.assertRegex(write, r"if \(!a->open\) \{\s*a->ring\.dropped \+= len;\s*ret = len;")


class TheDevice(unittest.TestCase):
    def test_the_module_has_the_device_for_each_instance(self):
        self.assertRegex(read("native/linux/host/Kbuild"), r"bh-c := .*\baudio\b")
        self.assertIn('BH_DEV_NAME("beringia-audio")', read("native/linux/host/audio.c"))
        main = read("native/linux/host/main.c")
        self.assertIn("bh_audio_init()", main)
        self.assertIn("bh_audio_exit()", main)

    def test_a_new_reader_starts_with_new_sound(self):
        opened = body(read("native/linux/host/audio.c"), "static int audio_open(")
        self.assertIn("-EBUSY", opened)
        self.assertIn("bh_audio_reset(&a->ring)", opened)

    def test_the_run_gives_the_device_to_the_trees_owner_and_ends_its_reader(self):
        self.assertRegex(read("scripts/run/boot.sh"), r"for dev in [^;]*\bberingia-audio\b")
        self.assertIn("bh_audio_hangup();", read("native/linux/loader/main.c"))


if __name__ == "__main__":
    unittest.main()
