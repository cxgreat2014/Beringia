// SPDX-License-Identifier: GPL-2.0-only
/*
 * viewer-dump.c: the viewer's dumped frames (a commit, or the shown picture a look found unchanged; viewer.c's frame
 * dump) as lossless PNGs, cap-<epoch_ms>.png, and the directory's frames.tsv (clock epoch_ms), in which a frame with
 * the pixels of the one before is a line and not a file (gpu/remote/shots.h; the format in full: tools/debug/shots.py).
 * The Windows-side capture writes the same (tools/debug/shots.cs), so one reader serves both.
 */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "shots.h"
#include "viewer-dump.h"

struct viewer_dump {
	struct shots *shots;
	char dir[];
};

struct viewer_dump *viewer_dump_open(const char *dir)
{
	size_t len = strlen(dir);
	struct viewer_dump *d = malloc(sizeof(*d) + len + 1);
	int e;

	if (!d) {
		errno = ENOMEM;
		return NULL;
	}
	d->shots = shots_open(dir, "epoch_ms");
	if (!d->shots) {
		e = errno;
		free(d);
		errno = e;
		return NULL;
	}
	memcpy(d->dir, dir, len + 1);
	return d;
}

void viewer_dump_close(struct viewer_dump *d)
{
	if (!d)
		return;
	shots_close(d->shots);
	free(d);
}

int viewer_dump_frame(struct viewer_dump *d, unsigned int w, unsigned int h, const uint8_t *bgra,
                      unsigned long long epoch_ms, char *path, size_t path_len)
{
	char name[32];	/* "cap-%llu.png": 28 bytes at most */

	snprintf(name, sizeof name, "cap-%llu.png", epoch_ms);
	snprintf(path, path_len, "%s/%s", d->dir, name);
	return shots_frame(d->shots, epoch_ms, name, bgra, w, h, (uint32_t)w * 4);
}
