// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The guest's ring (native/include/beringia/ring.h, which the kext and the macOS client compile) behind plain symbols,
 * for crates/gpud's tests (src/cring.rs): the Rust host is checked against the C guest. Not used by the daemon.
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include "beringia/ring.h"

void *bgr_c_attach(void *base, uint64_t size, int guest)
{
	struct bgr *r = calloc(1, sizeof(*r));

	if (!r || bgr_attach(r, base, size, guest)) {
		free(r);
		return 0;
	}
	return r;
}

size_t bgr_c_read(void *r, void *dst, size_t n) { return bgr_read(r, dst, n); }
int bgr_c_consumed(void *r) { return bgr_consumed(r); }
size_t bgr_c_write(void *r, const void *src, size_t n) { return bgr_write(r, src, n); }
int bgr_c_publish(void *r) { return bgr_publish(r); }
int bgr_c_pad_pending(void *r) { return bgr_pad_pending(r); }
void bgr_c_free(void *r) { free(r); }
