// SPDX-License-Identifier: GPL-2.0-only
/*
 * viewer-dump.c: one committed viewer frame as a BMP for the boot UI oracle (tests/gpu/boot_ui_check.py).
 * The bytes are written as they sit in the wl_shm buffer (B, G, R, X), rows bottom-up, in the same
 * 32-bpp V3 layout the Windows-side capture produces, so the oracle reads both with one parser.
 */
#include <errno.h>
#include <stdio.h>
#include <string.h>

#include "viewer-dump.h"

static void le16(unsigned char *p, unsigned int v)
{
	p[0] = (unsigned char)v;
	p[1] = (unsigned char)(v >> 8);
}

static void le32(unsigned char *p, unsigned long v)
{
	p[0] = (unsigned char)v;
	p[1] = (unsigned char)(v >> 8);
	p[2] = (unsigned char)(v >> 16);
	p[3] = (unsigned char)(v >> 24);
}

int viewer_dump_frame(const char *dir, unsigned int w, unsigned int h,
                      const uint8_t *bgra, unsigned long long epoch_ms,
                      char *path, size_t path_len)
{
	unsigned char hdr[54];
	unsigned long row = (unsigned long)w * 4;
	unsigned long size = row * h;
	unsigned int y;
	FILE *f;
	int n, e;

	n = snprintf(path, path_len, "%s/cap-%llu.bmp", dir, epoch_ms);
	if (n < 0 || (size_t)n >= path_len)
		return ENAMETOOLONG;
	f = fopen(path, "wb");
	if (!f)
		return errno;
	memset(hdr, 0, sizeof hdr);
	hdr[0] = 'B';
	hdr[1] = 'M';
	le32(hdr + 2, 54 + size);	/* file size */
	le32(hdr + 10, 54);		/* pixel data offset */
	le32(hdr + 14, 40);		/* BITMAPINFOHEADER */
	le32(hdr + 18, w);
	le32(hdr + 22, h);
	le16(hdr + 26, 1);		/* planes */
	le16(hdr + 28, 32);		/* bpp */
	le32(hdr + 34, size);		/* image size, uncompressed */
	if (fwrite(hdr, 1, sizeof hdr, f) != sizeof hdr) {
		e = errno;
		fclose(f);
		return e ? e : EIO;
	}
	for (y = h; y-- > 0;) {		/* bottom-up */
		if (fwrite(bgra + (size_t)y * row, 1, row, f) != row) {
			e = errno;
			fclose(f);
			return e ? e : EIO;
		}
	}
	return fclose(f) ? errno : 0;
}
