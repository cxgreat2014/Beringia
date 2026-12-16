// SPDX-License-Identifier: GPL-2.0-only
/* The sound card's arithmetic (tools/audio/hal/halcore.h), printed for xtask/tests/native.rs. */
#include <stdio.h>
#include "halcore.h"
int main(void)
{
	float in[4] = { 1.0f, -0.5f, 0.25f, 1.0f }, out[4];
	double s, prev = -1; uint64_t h, prevh = 0; int ok = 1;
	printf("gain %.4f %.4f %.4f %.4f\n", hal_gain(0.0, 0), hal_gain(0.5, 0), hal_gain(1.0, 0), hal_gain(1.0, 1));
	printf("db %.1f %.1f %.1f scalar %.3f %.3f\n", hal_scalar_to_db(0.0), hal_scalar_to_db(0.5), hal_scalar_to_db(1.0),
	    hal_db_to_scalar(-32.0), hal_db_to_scalar(-100.0));
	hal_apply_gain(out, in, 4, hal_gain(1.0, 1));
	printf("muted %g %g %g %g\n", out[0], out[1], out[2], out[3]);
	hal_apply_gain(out, in, 4, hal_gain(1.0, 0));
	printf("full %g %g %g %g\n", out[0], out[1], out[2], out[3]);
	/* 41.6667 ticks a frame (1 GHz host clock); a zero time stamp every 16384 frames */
	for (uint64_t now = 1000; now < 1000 + 5000000000ull; now += 7777777) {
		hal_zero_time(1000, 1e9 / 48000.0, now, &s, &h);
		if (s < prev || h < prevh || h > now || ((uint64_t)s % 16384) != 0) ok = 0;
		if (s != prev && prev >= 0 && s - prev != 16384) ok = 0;
		prev = s; prevh = h;
	}
	hal_zero_time(1000, 1e9 / 48000.0, 1000 + 1000000000ull, &s, &h);
	printf("clock ok %d; after 1 s: sample %.0f host %llu\n", ok, s, (unsigned long long)h);
	return 0;
}
