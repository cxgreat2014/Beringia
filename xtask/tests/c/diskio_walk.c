// SPDX-License-Identifier: GPL-2.0-only
/* bh_disk_walk (native/linux/host/diskio.h) over segments of odd sizes, printed for xtask/tests/native.rs. */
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
