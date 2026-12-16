/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * The walk over a disk request's segments, apart from the I/O itself so that it can be run in user space
 * (xtask/tests/native.rs, disk_io). Included by native/linux/host/main.c after struct bh_disk_seg and memcpy are declared.
 */
#ifndef BERINGIA_HOST_DISKIO_H
#define BERINGIA_HOST_DISKIO_H

struct bh_disk_pos {
	unsigned int seg;		/* the segment the next byte is in */
	unsigned long long at;		/* and where in it */
};

enum { BH_DISK_SKIP, BH_DISK_GATHER, BH_DISK_SCATTER };

/*
 * Go on n bytes from *pos through the segments: copy them into buf (gather), out of buf (scatter), or only move on.
 * Returns the bytes covered, less than n only where the segments end. A segment may be empty.
 */
static inline unsigned long bh_disk_walk(const struct bh_disk_seg *seg, unsigned int nseg, struct bh_disk_pos *pos,
    unsigned char *buf, unsigned long n, int how)
{
	unsigned long done = 0;

	while (done < n && pos->seg < nseg) {
		unsigned long long left = seg[pos->seg].len - pos->at;
		unsigned long take = left < n - done ? (unsigned long)left : n - done;
		unsigned char *at = (unsigned char *)seg[pos->seg].buf + pos->at;

		if (take && how == BH_DISK_GATHER)
			memcpy(buf + done, at, take);
		else if (take && how == BH_DISK_SCATTER)
			memcpy(at, buf + done, take);
		done += take;
		pos->at += take;
		if (pos->at == seg[pos->seg].len) {
			pos->seg++;
			pos->at = 0;
		}
	}
	return done;
}

#endif
