# SPDX-License-Identifier: GPL-2.0-only
"""The guest's disk is read and written past Linux's page cache.

macOS keeps its own cache of what it reads. Until 2026-12-12 Linux kept two more copies of the same blocks: the loader
read the snapshot device through the page cache, and the snapshot's origin was a loop device that read the golden image
through the page cache again (7 to 14 GiB of the host's memory in one boot). Now the host module opens the disk with
O_DIRECT and moves the data through one buffer of its own, and both loop devices are set to direct I/O."""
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
#include <string.h>
typedef unsigned long long bh_u64;
struct bh_disk_seg { void *buf; bh_u64 len; };
#include "diskio.h"
int main(void)
{
	unsigned char a[5], b[1], c[7], back[13], buf[16];
	struct bh_disk_seg seg[] = { { a, 5 }, { NULL, 0 }, { b, 1 }, { c, 7 } };
	struct bh_disk_pos pos = { 0, 0 }, peek;
	unsigned long n, i;

	for (i = 0; i < 5; i++) a[i] = (unsigned char)i;
	b[0] = 5;
	for (i = 0; i < 7; i++) c[i] = (unsigned char)(6 + i);
	/* a write: gather looks ahead, skip moves on by what the disk took */
	peek = pos;
	n = bh_disk_walk(seg, 4, &peek, buf, 8, BH_DISK_GATHER);
	printf("gather %lu:", n); for (i = 0; i < n; i++) printf(" %u", buf[i]); printf("\n");
	n = bh_disk_walk(seg, 4, &pos, buf, 8, BH_DISK_SKIP);
	printf("skip %lu -> seg %u at %llu\n", n, pos.seg, pos.at);
	peek = pos;
	n = bh_disk_walk(seg, 4, &peek, buf, 16, BH_DISK_GATHER);
	printf("gather %lu:", n); for (i = 0; i < n; i++) printf(" %u", buf[i]); printf(" -> seg %u\n", peek.seg);
	/* a read: scatter in two pieces of odd sizes */
	for (i = 0; i < 13; i++) back[i] = (unsigned char)(100 + i);
	memset(a, 0, 5); b[0] = 0; memset(c, 0, 7);
	pos.seg = 0; pos.at = 0;
	n = bh_disk_walk(seg, 4, &pos, back, 3, BH_DISK_SCATTER);
	n += bh_disk_walk(seg, 4, &pos, back + 3, 10, BH_DISK_SCATTER);
	printf("scatter %lu: %u %u %u %u %u | %u | %u %u %u %u %u %u %u -> seg %u\n", n, a[0], a[1], a[2], a[3], a[4], b[0],
	    c[0], c[1], c[2], c[3], c[4], c[5], c[6], pos.seg);
	return 0;
}
"""


class TheWalkOverSegments(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cc"), "no cc")
    def test_gather_skip_and_scatter_cross_segment_ends(self):
        with tempfile.TemporaryDirectory() as d:
            src = os.path.join(d, "walk.c")
            with open(src, "w") as f:
                f.write(HARNESS)
            exe = os.path.join(d, "walk")
            subprocess.run(["cc", "-Wall", "-Werror", "-O1", "-I", os.path.join(ROOT, "native", "linux", "host"), "-o", exe, src], check=True)
            out = subprocess.run([exe], check=True, capture_output=True, text=True).stdout.splitlines()
        self.assertEqual(out, [
            "gather 8: 0 1 2 3 4 5 6 7",
            "skip 8 -> seg 3 at 2",
            "gather 5: 8 9 10 11 12 -> seg 4",
            "scatter 13: 100 101 102 103 104 | 105 | 106 107 108 109 110 111 112 -> seg 4",
        ])


class TheDiskGoesPastThePageCache(unittest.TestCase):
    def test_the_host_opens_the_disk_with_o_direct(self):
        opened = body(read("native/linux/host/main.c"), "void *bh_disk_open(")
        self.assertIn("O_DIRECT", opened)

    def test_the_loader_uses_the_disk_calls_for_the_guest_disk(self):
        for rel in ("native/linux/loader/hostcalls.c", "native/linux/loader/main.c"):
            text = read(rel)
            for line in text.splitlines():
                if "disk_file" in line and "bh_file_" in line:
                    self.fail(f"{rel}: the guest's disk through the page cache: {line.strip()}")
        self.assertIn("bh_disk_rw(ldr.disk_file", read("native/linux/loader/hostcalls.c"))
        self.assertIn("bh_disk_open(disk", read("native/linux/loader/main.c"))

    def test_both_loop_devices_of_a_snapshot_are_set_to_direct_io(self):
        text = read("scripts/run/disk-copy.sh")
        self.assertRegex(body(text, "loop_direct() {"), r"losetup --direct-io=on")
        self.assertIn('loop_direct "$l"', body(text, "golden_loop() {"))
        self.assertIn('loop_direct "$cl"', body(text, "snapshot_up() {"))

    def test_the_snapshot_target_comes_from_the_kernels_own_modules_first(self):
        have = body(read("scripts/run/disk-copy.sh"), "have_dm_snapshot() {")
        self.assertLess(have.index("modprobe -q dm_snapshot"), have.index("BERINGIA_DM_SNAPSHOT_KO"))


if __name__ == "__main__":
    unittest.main()
