/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * shots.h: screenshots as lossless PNGs, and a directory's frames.tsv, in which a frame with the pixels and the size of
 * the one before it is a line and not a file. beringia-gpud's present dump (present_dump.c) and the viewer's frame dump
 * (tools/viewer/viewer-dump.c) write through it, the Windows capture through tools/debug/shots.cs by the same rules;
 * tools/debug/shots.py describes the format in full and reads it.
 *
 * The PNG: 8-bit RGBA, not interlaced, filter 0 on every row. The source is 32-bpp B, G, R, A (or X) bytes, rows top-down
 * bytes_per_row apart; the PNG holds R, G, B, A, each byte as it was (the fourth too, 0 included), and no row padding.
 *
 * frames.tsv: the header "CLOCK\tfile\tsha256\twidth\theight", CLOCK naming the time column's clock (guest_ms or
 * epoch_ms, whole milliseconds), then a line "TIME\tFILE\tSHA256\tWIDTH\tHEIGHT" per frame. FILE is the PNG's name in the
 * directory, or "=prev" when the pixels and the size are the line before's (no file: the picture is the nearest earlier
 * line's file). SHA256 is lower-case hex of the pixels' R, G, B, A bytes, rows top-down, nothing between rows: the PNG's
 * decoded bytes.
 *
 * One writer per directory, and not thread-safe: each producer has one display loop.
 */
#ifndef BERINGIA_SHOTS_H
#define BERINGIA_SHOTS_H

#include <stddef.h>
#include <stdint.h>

#define SHOTS_TSV "frames.tsv"
#define SHOTS_PREV "=prev"
#define SHOTS_NAME_MAX 255	/* a file name's bytes at most */

struct shots;				/* opaque: a directory's frames.tsv and the last frame recorded in it */

/*
 * DIR/frames.tsv opened for appending, made with the header when it is missing or empty; dir must exist. clock is
 * "guest_ms" or "epoch_ms". NULL with errno set when it cannot be. The first frame after an open is always a file.
 */
struct shots *shots_open(const char *dir, const char *clock);
void shots_close(struct shots *s);

/*
 * The frame at time (the clock's ms): when its size and pixels are the last frame's that s recorded, a "=prev" line
 * alone (SHOTS_REPEAT); otherwise DIR/name written as a PNG (whole, through name.tmp and a rename), then its line
 * (SHOTS_FILE). name is a bare file name. A negative errno when the frame could not be recorded: no line, no file;
 * -EEXIST when DIR/name exists, which is never written over (an earlier line may name it).
 */
enum { SHOTS_FILE = 1, SHOTS_REPEAT = 2 };
int shots_frame(struct shots *s, unsigned long long time, const char *name, const void *bgra, uint32_t width,
		uint32_t height, uint32_t bytes_per_row);

/* path as a PNG (path.tmp, then renamed), and nothing else: 0 or an errno. */
int shots_png_write(const char *path, const void *bgra, uint32_t width, uint32_t height, uint32_t bytes_per_row);

/* SHA-256 of the frame's pixels in frames.tsv's order (R, G, B, A, rows top-down), and of any bytes. */
void shots_pixel_sha256(const void *bgra, uint32_t width, uint32_t height, uint32_t bytes_per_row, uint8_t sha[32]);
void shots_sha256(const void *data, size_t len, uint8_t sha[32]);

#endif
