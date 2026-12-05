/* SPDX-License-Identifier: GPL-2.0-only */
#ifndef VIEWER_DUMP_H
#define VIEWER_DUMP_H

#include <stddef.h>
#include <stdint.h>

/*
 * Writes one committed frame as a 32-bpp bottom-up BMP named <dir>/cap-<epoch_ms>.bmp — the layout
 * tests/gpu/boot_ui_check.py reads (the same as the Windows-side capture). bgra: width * 4 bytes per row,
 * rows top-down, bytes in memory as B, G, R, X (the wl_shm buffers' order). Returns 0 and fills path, or
 * an errno and the path it tried.
 */
int viewer_dump_frame(const char *dir, unsigned int w, unsigned int h,
                      const uint8_t *bgra, unsigned long long epoch_ms,
                      char *path, size_t path_len);

#endif
