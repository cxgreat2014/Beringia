// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The C side's definitions for crates/gpud's tests (src/cref.rs), not used by the daemon: the guest's ring
 * (native/include/beringia/ring.h, which the kext and the macOS client compile) behind plain symbols, so that the Rust
 * host is checked against the C guest; and what the C compiler makes of the macros bindgen cannot evaluate (the
 * ioctl numbers of native/include/beringia/gpu_dev.h and tests/gpu/kmod/gputest.h).
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <linux/ioctl.h>
#include "beringia/ring.h"
#include "beringia/gpu_dev.h"
#include "gputest.h"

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

unsigned long bgr_c_ioc(int which)
{
	switch (which) {
	case 0: return BERINGIA_GPU_IOC_KICK;
	case 1: return BERINGIA_GPU_IOC_CLOSED;
	case 2: return BERINGIA_GPU_IOC_EVENTFD;
	case 3: return GPUTEST_IOC_OPEN;
	case 4: return GPUTEST_IOC_KICK;
	}
	return 0;
}

size_t bgr_c_sizeof_gputest_open(void) { return sizeof(struct gputest_open); }
