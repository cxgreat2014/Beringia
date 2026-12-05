// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * readback-offload: the serving loop must not make a later light call wait for a get_bytes.
 *
 * A readback (OP_xm2v_texture_get_bytes and OP_GET_BYTES_CHANGED in xnulinux's server.c) is a Vulkan copy, a wait
 * and a CPU unpack — the longest calls the daemon serves. Served inline on the one message loop, they hold every
 * other caller on the same connection behind them; a thread of their own (as wait_until_completed already has) lets
 * the loop take the next message while the readback runs. This test is the pipelined shape Metal's threads produce:
 *
 *   1. an 8192x8192 texture, cleared on the GPU to a known colour, is read back on a thread;
 *   2. while that readback is in flight, the same connection sends light calls (xm2v_device_name) every 2 ms.
 *
 * PASS: every light call made while the readback runs returns promptly, and the readback's bytes are the clear
 * colour. Without the offload the loop is inside the readback for tens of milliseconds, so those calls carry the wait
 * and the test fails. The whole-surface readback's own answer is 256 MB: a light answer that lands while that is on
 * the wire waits for the transfer either way (one stream), so only light calls made before it could have finished are
 * asserted there; the changed-page answer is tiny, so every light call is asserted.
 *
 * Both handlers are exercised: the whole-surface read (OP_xm2v_texture_get_bytes) with /var/tmp/xm2v-read-whole
 * present, and the changed-page read (OP_GET_BYTES_CHANGED) with it absent. The client caches the flag once per 64
 * get_bytes calls, so the test creates the flag first, runs the whole-surface phase, removes the flag and makes 64
 * small calls to make the client re-read it before the changed-page phase. The flag is removed again at exit.
 *
 * usage: readback-offload [LOADER [ICD]]           (a beringia-gpud is started on 127.0.0.1:$READBACK_OFFLOAD_PORT,
 *                                                    default 17012; the client reaches it through XM2V_REMOTE)
 * env: READBACK_OFFLOAD_GPUD, READBACK_OFFLOAD_LOADER, READBACK_OFFLOAD_ICD, READBACK_OFFLOAD_CACHE,
 *      READBACK_OFFLOAD_PORT
 */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "xnu_m2v.h"

#define W 8192
#define H 8192
#define FLAG "/var/tmp/xm2v-read-whole"
#define PING_MAX_MS 300
#define LIGHT_WAIT_US 5000

static double now(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static bool flag_created;
static pid_t daemon_pid;

static void cleanup(void)
{
	if (flag_created)
		unlink(FLAG);
	if (daemon_pid > 0) {
		kill(daemon_pid, SIGKILL);
		waitpid(daemon_pid, 0, 0);
		daemon_pid = 0;
	}
}

static void die(const char *fmt, ...)
{
	va_list ap;

	va_start(ap, fmt);
	fprintf(stderr, "readback-offload: ");
	vfprintf(stderr, fmt, ap);
	fprintf(stderr, "\n");
	va_end(ap);
	cleanup();
	exit(1);
}

struct timed {
	Xm2vTexture *tex;
	unsigned char *px;
	double t0, t1;
	int ok;
	pthread_mutex_t mu;
	pthread_cond_t cv;
	bool started;
};

static void *readback_thread(void *p)
{
	struct timed *r = p;

	pthread_mutex_lock(&r->mu);
	r->started = true;
	pthread_cond_broadcast(&r->cv);
	pthread_mutex_unlock(&r->mu);
	r->t0 = now();
	r->ok = xm2v_texture_get_bytes(r->tex, r->px, W * 4, 0, 0, 0, 0, W, H, 1, 0, 0);
	r->t1 = now();
	return 0;
}

static bool file_exists(const char *path)
{
	return access(path, R_OK) == 0;
}

// The binary's own directory and the work tree's sibling layout, unless the environment says otherwise.
static const char *gpud_path(char *buf, size_t n, const char *me)
{
	const char *e = getenv("READBACK_OFFLOAD_GPUD");

	(void)me;
	if (e) {
		snprintf(buf, n, "%s", e);
		return buf;
	}
	ssize_t k = readlink("/proc/self/exe", buf, n - 1);
	if (k <= 0)
		return 0;
	buf[k] = 0;
	char *slash = strrchr(buf, '/');
	if (!slash)
		return 0;
	*slash = 0;
	snprintf(buf + strlen(buf), n - strlen(buf), "/beringia-gpud");
	return buf;
}

static const char *icd_path(char *buf, size_t n, const char *exe_dir)
{
	const char *e = getenv("READBACK_OFFLOAD_ICD");

	if (e)
		return e;
	snprintf(buf, n, "%s/../dzn/dzn_icd.json", exe_dir);
	return buf;
}

// One readback in flight on a thread, light calls every 2 ms. The light calls' latencies tell whether the loop kept
// serving. Which calls qualify depends on the phase: the whole-surface answer itself is 256 MB, and a light answer
// that lands while that answer is on the wire waits for the transfer either way (the stream is one), so only the
// calls made before the readback could have finished are asserted; the changed-page answer is tiny, so every call
// is asserted. mode: 0 = whole-surface, 1 = changed-page.
static double run_phase(Xm2vDevice *dev, Xm2vTexture *tex, unsigned char *px, const char *what, unsigned char *check, int mode)
{
	struct timed rb;
	char name[256];

	memset(&rb, 0, sizeof rb);
	rb.tex = tex;
	rb.px = px;
	pthread_mutex_init(&rb.mu, 0);
	pthread_cond_init(&rb.cv, 0);
	pthread_t th;
	int trc = pthread_create(&th, 0, readback_thread, &rb);
	if (trc)
		die("pthread_create: %d", trc);
	pthread_mutex_lock(&rb.mu);
	while (!rb.started)
		pthread_cond_wait(&rb.cv, &rb.mu);
	pthread_mutex_unlock(&rb.mu);

	double t_end = rb.t0 + (double)PING_MAX_MS / 1000, lat[4096], off[4096];
	int pings = 0;
	for (;;) {
		double t0 = now();
		if (t0 > t_end || pings >= (int)(sizeof lat / sizeof lat[0]))
			break;
		if (!xm2v_device_name(dev, name, sizeof name))
			die("%s: the light call failed", what);
		lat[pings] = now() - t0;
		off[pings] = t0 - rb.t0;
		pings++;
		struct timespec gap = { 0, 2 * 1000 * 1000 };
		nanosleep(&gap, 0);
		if (rb.t1 > 0 && now() > rb.t1 + 0.05)
			break;
	}
	pthread_join(th, 0);
	if (!rb.ok)
		die("%s: the pipelined get_bytes failed: %s", what, xm2v_last_error());
	if (check) {
		unsigned char *c = px + ((size_t)(H - 1) * W + W - 1) * 4;
		if (abs(c[2] - check[2]) > 2 || abs(c[0] - check[0]) > 2)
			die("%s: get_bytes returned bgra %d %d %d %d, not the clear colour", what, c[0], c[1], c[2], c[3]);
	}
	if (!pings)
		die("%s: no light call was made", what);
	double worst = 0, worst_q = 0;
	int nq = 0;
	for (int i = 0; i < pings; i++) {
		if (lat[i] > worst)
			worst = lat[i];
		if (mode == 1 || off[i] < 0.020) {	// changed-page: every call; whole-surface: the readback's own run (~100 ms)
			if (lat[i] > worst_q)
				worst_q = lat[i];
			nq++;
		}
	}
	printf("readback-offload: %s: readback %.1f ms, %d light calls, %d in the window, worst in window %.3f ms, worst overall %.3f ms\n",
	       what, (rb.t1 - rb.t0) * 1e3, pings, nq, worst_q * 1e3, worst * 1e3);
	if (!nq)
		die("%s: no light call landed in the readback's window", what);
	if (worst_q > (double)LIGHT_WAIT_US / 1e6)
		die("%s: light calls waited (worst %.1f ms) for the readback: the serving loop runs get_bytes inline",
		    what, worst_q * 1e3);
	return worst_q;
}

int main(int argc, char **argv)
{
	char gpud[4096], icdbuf[4096];
	const char *loader = getenv("READBACK_OFFLOAD_LOADER") ? getenv("READBACK_OFFLOAD_LOADER")
			     : argc > 1 ? argv[1] : "/usr/lib/x86_64-linux-gnu/libvulkan.so.1";
	const char *port = getenv("READBACK_OFFLOAD_PORT") ? getenv("READBACK_OFFLOAD_PORT") : "17012";
	const char *cache = getenv("READBACK_OFFLOAD_CACHE") ? getenv("READBACK_OFFLOAD_CACHE") : "/tmp/m2v-cache";
	char addr[64];

	atexit(cleanup);
	if (file_exists(FLAG))
		die("%s exists (another experiment?): the changed-page phase cannot be made deterministic", FLAG);
	FILE *flag = fopen(FLAG, "w");
	if (!flag)
		die("cannot create %s: %s", FLAG, strerror(errno));
	fclose(flag);
	flag_created = true;

	snprintf(addr, sizeof addr, "127.0.0.1:%s", port);
	const char *g = gpud_path(gpud, sizeof gpud, argv[0]);
	if (!g || !file_exists(g))
		die("no beringia-gpud at %s (build gpu/remote/scripts/build.sh, or set READBACK_OFFLOAD_GPUD)", g ? g : "?");
	char *slash = strrchr(gpud, '/');
	if (slash)
		*slash = 0;
	const char *icd = argc > 2 ? argv[2] : icd_path(icdbuf, sizeof icdbuf, gpud);
	if (slash)
		*slash = '/';
	if (!file_exists(icd))
		die("no ICD at %s (set READBACK_OFFLOAD_ICD)", icd);

	// The daemon under test, in its TCP mode: the same server.c serve() loop gpud runs over the ring.
	pid_t daemon = fork();
	if (daemon < 0)
		die("fork: %s", strerror(errno));
	daemon_pid = daemon;
	if (daemon == 0) {
		FILE *log = fopen("/tmp/readback-offload-gpud.log", "w");
		if (log)
			dup2(fileno(log), 2);
		execl(g, g, addr, loader, icd, cache, (char *)0);
		_exit(127);
	}
	struct timespec ms = { 0, 10 * 1000 * 1000 };

	setenv("XM2V_REMOTE", addr, 1);
	unsetenv("XM2V_RING");
	Xm2vDevice *dev = 0;
	for (int i = 0; i < 300 && !dev; i++) {
		dev = xm2v_device_open(loader, icd, cache);
		if (!dev)
			nanosleep(&ms, 0);
	}
	if (!dev)
		die("the daemon did not come up on %s (%s); see /tmp/readback-offload-gpud.log", addr, xm2v_last_error());
	Xm2vQueue *q = xm2v_queue_new(dev);
	if (!q)
		die("queue: %s", xm2v_last_error());

	// A known colour on an 8192x8192 texture: the readback must both stay off the loop and return these bytes.
	Xm2vTextureDesc td = { 2, 80, W, H, 1, 1, 1, 1, 16, 5 };
	Xm2vTexture *tex = xm2v_texture_new(dev, &td);
	if (!tex)
		die("texture_new: %s", xm2v_last_error());
	Xm2vCommandBuffer *cb = xm2v_command_buffer_new(q);
	Xm2vRenderPassDesc rp;

	memset(&rp, 0, sizeof(rp));
	rp.color_attachment_count = 1;
	rp.color_attachments[0].texture = tex;
	rp.color_attachments[0].load_action = 2;
	rp.color_attachments[0].store_action = 1;
	rp.color_attachments[0].clear_r = 0.5;
	rp.color_attachments[0].clear_b = 1.0;
	rp.color_attachments[0].clear_a = 1.0;
	Xm2vRenderEncoder *e = xm2v_render_encoder_new(cb, &rp);
	if (!cb || !e || !xm2v_render_encoder_end(e) || !xm2v_command_buffer_commit(cb) ||
	    !xm2v_command_buffer_wait_until_completed(cb, 0))
		die("clear: %s", xm2v_last_error());
	xm2v_command_buffer_release(cb);

	unsigned char *px = malloc((size_t)W * H * 4);
	if (!px)
		die("out of memory for the %dx%d texture", W, H);
	double t0 = now();
	if (!xm2v_texture_get_bytes(tex, px, W * 4, 0, 0, 0, 0, W, H, 1, 0, 0))
		die("warm-up get_bytes: %s", xm2v_last_error());
	double serial = now() - t0;
	unsigned char clear[4];
	unsigned char *c = px + ((size_t)(H - 1) * W + W - 1) * 4;
	memcpy(clear, c, sizeof clear);
	if (abs(c[2] - 128) > 2 || abs(c[0] - 255) > 2)
		die("warm-up get_bytes returned bgra %d %d %d %d, not the clear colour", c[0], c[1], c[2], c[3]);
	printf("readback-offload: warm-up get_bytes %.1f ms\n", serial * 1e3);

	// Whole-surface handler: the flag is on, so the client sends OP_xm2v_texture_get_bytes with no local hashing.
	run_phase(dev, tex, px, "whole-surface", clear, 0);

	// Changed-page handler: with the flag gone and 64 more calls made, the client re-reads the flag and hashes the
	// destination before it sends OP_GET_BYTES_CHANGED; the light calls then find the daemon in the readback.
	unlink(FLAG);
	flag_created = false;
	Xm2vTextureDesc td1 = { 2, 80, 64, 64, 1, 1, 1, 1, 16, 5 };
	Xm2vTexture *small = xm2v_texture_new(dev, &td1);
	if (!small)
		die("small texture: %s", xm2v_last_error());
	unsigned char small_px[64 * 64 * 4];
	for (int i = 0; i < 64; i++)
		if (!xm2v_texture_get_bytes(small, small_px, 64 * 4, 0, 0, 0, 0, 64, 64, 1, 0, 0))
			die("flag re-read call %d: %s", i, xm2v_last_error());
	run_phase(dev, tex, px, "changed-page", clear, 1);

	printf("readback-offload: PASS\n");
	cleanup();
	return 0;
}
