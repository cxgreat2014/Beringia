/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * present_dump.h: beringia-gpud's dump of the images PRESENTs show, as lossless PNGs named by the guest's clock and a
 * frames.tsv (shots.h) in which a repeated image is a line (BERINGIA_GPUD_PRESENT_DUMP, gpu/remote/README.md). Not
 * thread-safe: the supervisor's display loop is its one user.
 */
#ifndef BERINGIA_PRESENT_DUMP_H
#define BERINGIA_PRESENT_DUMP_H

#include <stdint.h>

struct present_dump;                                    /* opaque */

/*
 * NULL unless BERINGIA_GPUD_PRESENT_DUMP=DIR is set (and not empty); NULL as well, with a line on stderr, when one of
 * the other variables cannot be parsed, or DIR or DIR/frames.tsv cannot be made. The others:
 *   BERINGIA_GPUD_PRESENT_DUMP_WINDOW=FROM_MS-TO_MS   guest milliseconds, [FROM, TO); default 0-120000
 *   BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS=N             at least N guest ms after the last frame recorded; default 250
 *   BERINGIA_GPUD_PRESENT_DUMP_MAX=N                  at most N files (a repeated frame's line is none); default 240
 * The guest's clock is the PRESENT's guest_ns: mach_absolute_time() in ns, zero at XNU's rtclock_early_init (see
 * present_dump.c). frames.tsv's time column is guest_ms, that clock in whole ms.
 */
struct present_dump *present_dump_from_env(void);       /* NULL unless BERINGIA_GPUD_PRESENT_DUMP is set */

/*
 * One presented image, 32-bpp BGRA (B, G, R, A/X bytes; the caller passes only 'BGRA' surfaces), rows top-down
 * bytes_per_row apart, written as DIR/present-g%08llu-sid%u-seed%08x-%ux%u.png (guest ms, surface id, seed, width,
 * height) with a line in DIR/frames.tsv, and logged as "present-dump: g=... sid=... seed=... file=..."; when its pixels
 * and size are the last recorded frame's (whatever its surface), the line alone ("=prev"), logged with "file==prev".
 * d may be NULL (off): 0.
 */
/* 1: a file written; 2: a repeated frame, its line only; 0: skipped (outside the window, too soon, cap reached, not
 * BGRA8); -1: not recorded, an I/O error or a file of that name in DIR (an earlier boot's: never written over) */
int present_dump_maybe(struct present_dump *d, uint64_t guest_ns, uint32_t sid, uint32_t seed,
                       const void *pixels, uint32_t width, uint32_t height, uint32_t bytes_per_row);

#endif
