/* SPDX-License-Identifier: GPL-2.0-only */
#ifndef VIEWER_DUMP_H
#define VIEWER_DUMP_H

#include <stddef.h>
#include <stdint.h>

struct viewer_dump;	/* a dump directory's frames.tsv (gpu/remote/shots.h) */

/* DIR/frames.tsv, clock epoch_ms; DIR must exist. NULL with errno set when it cannot be made or opened. */
struct viewer_dump *viewer_dump_open(const char *dir);
void viewer_dump_close(struct viewer_dump *d);

/*
 * One frame the window shows at epoch_ms: <dir>/cap-<epoch_ms>.png (8-bit RGBA, the bytes reordered, the X byte kept)
 * and its line in frames.tsv, or the line alone ("=prev") when its pixels and size are the last frame's. bgra: w * 4
 * bytes per row, rows top-down, bytes in memory as B, G, R, X (the wl_shm buffers' order). path gets the frame's file
 * path. 1: the file written; 2: the line alone; a negative errno: nothing recorded.
 */
int viewer_dump_frame(struct viewer_dump *d, unsigned int w, unsigned int h, const uint8_t *bgra,
                      unsigned long long epoch_ms, char *path, size_t path_len);

#endif
