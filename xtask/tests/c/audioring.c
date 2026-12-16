// SPDX-License-Identifier: GPL-2.0-only
/* The sound ring (native/linux/host/audioring.h), printed for xtask/tests/native.rs. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "audioring.h"
int main(void)
{
	struct bh_audio_ring r = { 0 };
	static unsigned char in[4096], out[8192], want[4000];
	unsigned long long total = 0, drained = 0;
	unsigned int i, n;
	int same = 1;

	r.buf = malloc(BH_AUDIO_RING);
	for (i = 0; i < sizeof(in); i++) in[i] = (unsigned char)(i * 7 + 1);
	memcpy(want, in, sizeof(want));
	printf("ring %u frame %u\n", BH_AUDIO_RING, BH_AUDIO_FRAME);
	n = bh_audio_put(&r, in, 4096); printf("put %u used %u\n", n, bh_audio_used(&r));
	n = bh_audio_get(&r, out, 100); printf("get %u same %d used %u\n", n, !memcmp(in, out, n), bh_audio_used(&r));
	n = bh_audio_get(&r, out, 8192); printf("get %u same %d used %u\n", n, !memcmp(in + 96, out, n), bh_audio_used(&r));
	/* 65 pieces of 4000 bytes fit and the last of them wraps; a page more does not fit, and is refused whole */
	for (i = 0; i < 65; i++) total += bh_audio_put(&r, in, 4000);
	n = bh_audio_put(&r, in, 4096);
	printf("filled %llu then put %u dropped %llu used %u\n", total, n, r.dropped, bh_audio_used(&r));
	while ((n = bh_audio_get(&r, out, 4000)) != 0) { same &= n == 4000 && !memcmp(out, want, 4000); drained += n; }
	printf("drained %llu same %d\n", drained, same);
	bh_audio_put(&r, in, 800);
	bh_audio_reset(&r);
	printf("reset used %u resets %llu get %u\n", bh_audio_used(&r), r.resets, bh_audio_get(&r, out, 4096));
	printf("bytes %llu\n", r.bytes);
	return 0;
}
