// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The stage 1 measurements (ADR 0008), through whichever libxnu_m2v it is linked with: the loopback ring
 * (crates/gpud-loopclient's libxnu_m2v_ring.a with XM2V_RING), TCP (the same library with XM2V_REMOTE only) or the bridge in this process.
 *
 *   bench LOADER ICD METALLIB [N] [IDLE_S]      N: commit+wait rounds (10000); IDLE_S: idle seconds (10)
 *
 * - ping: an answered call that does not reach the GPU (xm2v_device_name), 2000 times;
 * - empty: an empty command buffer made, committed, waited for and released, N times (ADR 0008's latency target);
 * - dispatch: t2.metallib's vecadd over 1024 floats (4 KB buffers) committed and waited for, 1000 times (metaltest's
 *   "dispatch committed and waited for");
 * - readback: a 1024x1024 BGRA8 texture (4 MB) cleared on the GPU to a new colour, then xm2v_texture_get_bytes, 20
 *   times (metaltest's "4 MB frame read back"); and a 4 MB buffer filled by a blit, committed and waited for (the
 *   wait brings the changed pages);
 * - upload: 4 MB into the texture with xm2v_texture_replace_region, then a ping, 20 times;
 * - idle: the device open and unused for IDLE_S seconds: this process's CPU time, and the ring's doorbells.
 * BENCH_WIDTH/BENCH_HEIGHT change the readback/fill/upload geometry (default 1024x1024); BENCH_IO_ROUNDS changes
 * those three loops (default 20), so a 1920x1080 budget run can get useful percentiles without changing the other tests.
 * Times are wall-clock per round: median, p95, p99, mean, min, max. One line per measurement starting with "bench:".
 */
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>
#include "xnu_m2v.h"

int xm2v_ring_stats(char *buf, size_t size) __attribute__((weak));

static double now(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static int cmp(const void *a, const void *b)
{
	double x = *(const double *)a, y = *(const double *)b;

	return x < y ? -1 : x > y;
}

// One line: the rounds' times in microseconds
static void report(const char *what, double *t, int n, double bytes)
{
	double sum = 0;

	for (int i = 0; i < n; i++)
		sum += t[i];
	qsort(t, (size_t)n, sizeof(*t), cmp);
	printf("bench: %-10s n %-6d median %9.1f us  p95 %9.1f us  p99 %9.1f us  mean %9.1f us  min %9.1f us  max %9.1f us", what, n,
	       t[n / 2] * 1e6, t[(int)(n * 0.95) < n ? (int)(n * 0.95) : n - 1] * 1e6,
	       t[(int)(n * 0.99) < n ? (int)(n * 0.99) : n - 1] * 1e6, sum / n * 1e6, t[0] * 1e6,
	       t[n - 1] * 1e6);
	if (bytes)
		printf("  %.0f MB/s at the median", bytes / t[n / 2] / 1e6);
	printf("\n");
	fflush(stdout);
}

static void ring_line(const char *when)
{
	char b[320];

	if (xm2v_ring_stats && xm2v_ring_stats(b, sizeof(b)) > 0)
		printf("bench: %s: %s\n", when, b);
}

static double cpu_s(void)
{
	struct rusage u;

	getrusage(RUSAGE_SELF, &u);
	return (double)u.ru_utime.tv_sec + (double)u.ru_stime.tv_sec + (double)(u.ru_utime.tv_usec + u.ru_stime.tv_usec) / 1e6;
}

#define CK(x) do { if (!(x)) { fprintf(stderr, "FAILED: %s: %s\n", #x, xm2v_last_error()); return 1; } } while (0)

int main(int argc, char **argv)
{
	int n = argc > 4 ? atoi(argv[4]) : 10000, idle = argc > 5 ? atoi(argv[5]) : 10, wrong = 0;
	int W = getenv("BENCH_WIDTH") ? atoi(getenv("BENCH_WIDTH")) : 1024;
	int H = getenv("BENCH_HEIGHT") ? atoi(getenv("BENCH_HEIGHT")) : 1024;
	int rounds = getenv("BENCH_IO_ROUNDS") ? atoi(getenv("BENCH_IO_ROUNDS")) : 20;
	double *t, t0, c0;
	char name[256];
	static unsigned char lib[1 << 20];

	if (argc < 4) {
		fprintf(stderr, "usage: %s LOADER ICD METALLIB [N] [IDLE_S]\n", argv[0]);
		return 2;
	}
	if (W <= 0 || H <= 0 || W > 8192 || H > 8192 || rounds <= 0 || rounds > 10000) {
		fprintf(stderr, "invalid BENCH_WIDTH/BENCH_HEIGHT/BENCH_IO_ROUNDS\n");
		return 2;
	}
	setvbuf(stdout, 0, _IOLBF, 0);	// test-loopback.sh watches for "before idle"
	t = calloc((size_t)(n > 2000 ? n : 2000), sizeof(*t));
	t0 = now();
	Xm2vDevice *dev = xm2v_device_open(argv[1], argv[2], "/tmp/m2v-cache");
	CK(dev);
	xm2v_device_name(dev, name, sizeof(name));
	printf("bench: device %s, opened in %.0f ms\n", name, (now() - t0) * 1e3);
	Xm2vQueue *q = xm2v_queue_new(dev);
	CK(q);

	// ping
	for (int i = 0; i < 2000; i++) {
		t0 = now();
		xm2v_device_name(dev, name, sizeof(name));
		t[i] = now() - t0;
	}
	report("ping", t, 2000, 0);

	// empty command buffers, with a warm-up
	for (int i = -200; i < n; i++) {
		t0 = now();
		Xm2vCommandBuffer *cb = xm2v_command_buffer_new(q);
		CK(cb && xm2v_command_buffer_commit(cb) && xm2v_command_buffer_wait_until_completed(cb, 0));
		if (xm2v_command_buffer_status(cb) != 4)
			wrong++;
		xm2v_command_buffer_release(cb);
		if (i >= 0)
			t[i] = now() - t0;
	}
	report("empty", t, n, 0);
	ring_line("after empty");

	// a small dispatch
	FILE *f = fopen(argv[3], "rb");
	CK(f);
	size_t ln = fread(lib, 1, sizeof(lib), f);
	fclose(f);
	Xm2vLibrary *l = xm2v_library_new_with_data(dev, lib, ln);
	CK(l);
	Xm2vFunction *fn = xm2v_library_new_function(l, "vecadd");
	CK(fn);
	Xm2vComputePipeline *cp = xm2v_compute_pipeline_new(dev, fn);
	CK(cp);
	Xm2vBuffer *a = xm2v_buffer_new(dev, 4096, 0, 0), *b = xm2v_buffer_new(dev, 4096, 0, 0);
	Xm2vBuffer *o = xm2v_buffer_new(dev, 4096, 0, 0);
	CK(a && b && o);
	float *pa = xm2v_buffer_contents(a), *pb = xm2v_buffer_contents(b), *po = xm2v_buffer_contents(o);
	for (int i = 0; i < 1024; i++)
		pa[i] = (float)i, pb[i] = 2.0f * (float)i;
	for (int i = -20; i < 1000; i++) {
		t0 = now();
		Xm2vCommandBuffer *cb = xm2v_command_buffer_new(q);
		Xm2vComputeEncoder *e = xm2v_compute_encoder_new(cb);
		CK(cb && e && xm2v_compute_encoder_set_pipeline(e, cp));
		xm2v_compute_encoder_set_buffer(e, a, 0, 0);
		xm2v_compute_encoder_set_buffer(e, b, 0, 1);
		xm2v_compute_encoder_set_buffer(e, o, 0, 2);
		xm2v_compute_encoder_dispatch_threads(e, 1024, 1, 1, 64, 1, 1);
		xm2v_compute_encoder_end(e);
		CK(xm2v_command_buffer_commit(cb) && xm2v_command_buffer_wait_until_completed(cb, 0));
		xm2v_command_buffer_release(cb);
		if (i >= 0)
			t[i] = now() - t0;
	}
	if (po[5] != 15.0f || po[1023] != 3069.0f)
		wrong++, printf("bench: WRONG: out[5] %g out[1023] %g\n", po[5], po[1023]);
	report("dispatch", t, 1000, 0);

	// 4 MB back by default: a texture cleared on the GPU, read with get_bytes; a buffer filled by a blit
	Xm2vTextureDesc td = { 2, 80, W, H, 1, 1, 1, 1, 16, 5 };
	Xm2vTexture *tex = xm2v_texture_new(dev, &td);
	CK(tex);
	unsigned char *px = malloc((size_t)W * H * 4);
	double *tb = malloc((size_t)rounds * sizeof(*tb));
	if (!px || !tb) {
		fprintf(stderr, "out of memory for %dx%d readback\n", W, H);
		return 1;
	}
	for (int i = 0; i < rounds; i++) {
		Xm2vCommandBuffer *cb = xm2v_command_buffer_new(q);
		Xm2vRenderPassDesc rp;
		memset(&rp, 0, sizeof(rp));
		rp.color_attachment_count = 1;
		rp.color_attachments[0].texture = tex;
		rp.color_attachments[0].load_action = 2;
		rp.color_attachments[0].store_action = 1;
		rp.color_attachments[0].clear_r = (i % 5) / 4.0;
		rp.color_attachments[0].clear_b = (i % 3) / 2.0;
		rp.color_attachments[0].clear_a = 1;
		Xm2vRenderEncoder *e = xm2v_render_encoder_new(cb, &rp);
		CK(cb && e && xm2v_render_encoder_end(e) && xm2v_command_buffer_commit(cb));
		CK(xm2v_command_buffer_wait_until_completed(cb, 0));
		xm2v_command_buffer_release(cb);
		t0 = now();
		CK(xm2v_texture_get_bytes(tex, px, W * 4, 0, 0, 0, 0, W, H, 1, 0, 0));
		tb[i] = now() - t0;
		unsigned char *c = px + ((size_t)(H - 1) * W + W - 1) * 4;
		if (abs(c[2] - (i % 5) * 255 / 4) > 2 || abs(c[0] - (i % 3) * 255 / 2) > 2)
			wrong++, printf("bench: WRONG: round %d: last pixel bgra %d %d %d %d\n", i, c[0], c[1], c[2], c[3]);
	}
	report("readback", tb, rounds, (double)W * H * 4);
	Xm2vBuffer *big = xm2v_buffer_new(dev, (uint64_t)W * H * 4, 0, 0);
	CK(big);
	for (int i = 0; i < rounds; i++) {
		t0 = now();
		Xm2vCommandBuffer *cb = xm2v_command_buffer_new(q);
		Xm2vBlitEncoder *e = xm2v_blit_encoder_new(cb);
		CK(cb && e && xm2v_blit_encoder_fill_buffer(e, big, 0, (uint64_t)W * H * 4, (uint8_t)(i + 1)));
		xm2v_blit_encoder_end(e);
		CK(xm2v_command_buffer_commit(cb) && xm2v_command_buffer_wait_until_completed(cb, 0));
		xm2v_command_buffer_release(cb);
		tb[i] = now() - t0;
		unsigned char *m = xm2v_buffer_contents(big);
		if (m[0] != i + 1 || m[(size_t)W * H * 4 - 1] != i + 1)
			wrong++, printf("bench: WRONG: round %d: buffer bytes %d %d\n", i, m[0], m[(size_t)W * H * 4 - 1]);
	}
	report("fill+wait", tb, rounds, (double)W * H * 4);

	// 4 MB up
	for (int i = 0; i < rounds; i++) {
		memset(px, i * 7 + 1, (size_t)W * H * 4);
		t0 = now();
		CK(xm2v_texture_replace_region(tex, 0, 0, 0, W, H, 1, 0, 0, px, W * 4, 0));
		xm2v_device_name(dev, name, sizeof(name));
		tb[i] = now() - t0;
	}
	report("upload", tb, rounds, (double)W * H * 4);
	ring_line("before idle");

	// idle
	if (idle > 0) {
		c0 = cpu_s();
		t0 = now();
		sleep((unsigned int)idle);
		printf("bench: idle %.1f s: this process used %.1f ms of CPU\n", now() - t0, (cpu_s() - c0) * 1e3);
		ring_line("after idle");
	}
	printf(wrong ? "bench: %d WRONG\n" : "bench: all as expected\n", wrong);
	return wrong != 0;
}
