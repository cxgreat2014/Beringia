// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * beringia-gpud: xnulinux's xm2v-server (gpu/xnu-m2v-remote/server.c at the commit gpu/dxg/scripts/xnulinux.sh pins,
 * GPL-2.0-or-later, compiled in unchanged) on the stage 1 rings of ADR 0008 instead of TCP.
 *
 *   beringia-gpud [-i N] [-d DEVICE] LOADER ICD_JSON [CACHE_DIR]   the rings of a hosted macOS (host/gpu.c)
 *   beringia-gpud [ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]        TCP, exactly as xm2v-server (tests, stage 0)
 *
 * The rings are those of instance N's /dev/beringia-gpu (instance 0) or /dev/beringia-gpuN (docs/adr/0009-two-
 * instances.md), N from -i, else BERINGIA_INSTANCE, else 0; or of DEVICE: another device's path, or loop:PATH, a
 * loopback device on a unix socket (gpudev.c, for tests).
 *
 * server.c reads its messages with recv() and writes its answers with send(). While it is compiled here, those names
 * are this file's functions: in a process that serves a ring they move the bytes through it (ringio.c, which also
 * drops and adds T1's 8-byte padding between messages, so server.c sees the TCP stream it knows), elsewhere they are
 * the socket calls. Its main() is xm2v_server_main(), the TCP mode.
 *
 * Processes, as xm2v-server forks one per connection: a supervisor takes the device's records. For each OPEN it forks a
 * process that maps that ring, opens one Vulkan device and serves the ring alone (server.c's serve()), with the eventfd
 * the guest's doorbell rings. A CLOSE ends that process (SIGTERM, SIGKILL after 500 ms: its objects go with it), and
 * once it is gone the supervisor confirms (BERINGIA_GPU_IOC_CLOSED). A process that dies by itself (a driver crash, a
 * broken ring) leaves its ring marked DEAD and the guest rung; the confirmation then waits for the guest's CLOSE. The
 * serving processes die with the supervisor (PR_SET_PDEATHSIG), and the device's release marks every ring DEAD.
 *
 * Waits: server.c runs each on a thread it creates. Here a wait whose command buffer is done already is answered at
 * once, and the others go to threads that stay (gpud_spawn).
 *
 * It needs no privilege: the device belongs to the run's owner, and Vulkan on dzn is /dev/dxg. XM2V_STATS: each serving
 * process prints server.c's and the ring's counters every 10 s. BERINGIA_GPU_SPIN_US: ringio.h.
 * For debugging (gputrace.c): BERINGIA_GPUD_DUMP_LIBS (the guest's libraries), BERINGIA_GPUD_TRACE (each serving
 * process's textures, passes, draws, blits and commits) and BERINGIA_GPUD_SNAP (the textures a few command buffers use,
 * read back); BERINGIA_GPUD_ICD, another Vulkan driver's manifest in place of the command line's (lavapipe's, to tell
 * dzn's part in a rendering from the rest of the path).
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/signalfd.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "ringio.h"
#include "gpudev.h"
#include "gputrace.h"

static struct bgr_io *gpud_io;	// the ring this process serves; NULL: TCP

static ssize_t gpud_recv(int s, void *p, size_t n, int flags)
{
	if (!gpud_io)
		return recv(s, p, n, flags);
	ssize_t k = bgr_io_read(gpud_io, p, n);	// 0 once the ring is closed or dead: server.c then exits

	if (!k)
		errno = ECONNRESET;
	return k;
}

static ssize_t gpud_send(int s, const void *p, size_t n, int flags)
{
	if (!gpud_io)
		return send(s, p, n, flags);
	return bgr_io_write(gpud_io, p, n);
}

// server.c runs each wait (a command buffer's, a shared event's) on a thread it creates for it, so that what the wait
// needs can still arrive. Creating that thread cost more than the rest of an empty commit+wait together, so its
// pthread_create is this file's too: a wait whose command buffer is done already is answered at once, and the others
// go to threads that stay (gpud_spawn, below).
static int gpud_spawn(pthread_t *t, const pthread_attr_t *a, void *(*fn)(void *), void *arg);

// The bridge calls server.c makes that gputrace.c notes (BERINGIA_GPUD_TRACE, BERINGIA_GPUD_DUMP_LIBS): while server.c
// is compiled here, they are gputrace.c's gpud_* functions, which make the call.
#define xm2v_device_open gpud_device_open
#define xm2v_library_new_with_data gpud_library_new_with_data
#define xm2v_library_new_function gpud_library_new_function
#define xm2v_library_new_extern_function gpud_library_new_extern_function
#define xm2v_library_new_function_specialized gpud_library_new_function_specialized
#define xm2v_library_new_function_specialized_zero_rest gpud_library_new_function_specialized_zero_rest
#define xm2v_library_new_function_with_descriptor gpud_library_new_function_with_descriptor
#define xm2v_render_pipeline_new gpud_render_pipeline_new
#define xm2v_compute_pipeline_new gpud_compute_pipeline_new
#define xm2v_compute_pipeline_new_with_linked gpud_compute_pipeline_new_with_linked
#define xm2v_texture_new gpud_texture_new
#define xm2v_buffer_new_texture gpud_buffer_new_texture
#define xm2v_buffer_new_linear_texture gpud_buffer_new_linear_texture
#define xm2v_texture_new_view gpud_texture_new_view
#define xm2v_texture_release gpud_texture_release
#define xm2v_texture_replace_region gpud_texture_replace_region
#define xm2v_texture_get_bytes gpud_texture_get_bytes
#define xm2v_command_buffer_new gpud_command_buffer_new
#define xm2v_command_buffer_release gpud_command_buffer_release
#define xm2v_command_buffer_commit gpud_command_buffer_commit
#define xm2v_render_encoder_new gpud_render_encoder_new
#define xm2v_render_encoder_set_pipeline gpud_render_encoder_set_pipeline
#define xm2v_render_encoder_set_vertex_texture gpud_render_encoder_set_vertex_texture
#define xm2v_render_encoder_set_fragment_texture gpud_render_encoder_set_fragment_texture
#define xm2v_render_encoder_use_texture gpud_render_encoder_use_texture
#define xm2v_render_encoder_set_scissor gpud_render_encoder_set_scissor
#define xm2v_render_encoder_set_viewport gpud_render_encoder_set_viewport
#define xm2v_render_encoder_draw_primitives gpud_render_encoder_draw_primitives
#define xm2v_render_encoder_draw_indexed_primitives gpud_render_encoder_draw_indexed_primitives
#define xm2v_render_encoder_end gpud_render_encoder_end
#define xm2v_compute_encoder_new gpud_compute_encoder_new
#define xm2v_compute_encoder_set_pipeline gpud_compute_encoder_set_pipeline
#define xm2v_compute_encoder_set_texture gpud_compute_encoder_set_texture
#define xm2v_compute_encoder_use_texture gpud_compute_encoder_use_texture
#define xm2v_compute_encoder_dispatch_threadgroups gpud_compute_encoder_dispatch_threadgroups
#define xm2v_compute_encoder_dispatch_threads gpud_compute_encoder_dispatch_threads
#define xm2v_compute_encoder_end gpud_compute_encoder_end
#define xm2v_blit_encoder_new gpud_blit_encoder_new
#define xm2v_blit_encoder_copy_buffer_to_texture gpud_blit_encoder_copy_buffer_to_texture
#define xm2v_blit_encoder_copy_texture_to_buffer gpud_blit_encoder_copy_texture_to_buffer
#define xm2v_blit_encoder_copy_texture_to_texture gpud_blit_encoder_copy_texture_to_texture
#define xm2v_blit_encoder_generate_mipmaps gpud_blit_encoder_generate_mipmaps
#define xm2v_blit_encoder_end gpud_blit_encoder_end
#define xm2v_argument_encoder_set_texture gpud_argument_encoder_set_texture
#define recv gpud_recv
#define send gpud_send
#define main xm2v_server_main
#define pthread_create gpud_spawn
#include "server.c"
#undef pthread_create
#undef main
#undef send
#undef recv

static pthread_mutex_t pool_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t pool_cv = PTHREAD_COND_INITIALIZER;
static struct { void *(*fn)(void *); void *arg; } pool_q[256];
static unsigned int pool_head, pool_tail, pool_idle, pool_threads;

static void *pool_worker(void *unused)
{
	(void)unused;
	pthread_mutex_lock(&pool_mu);
	for (;;) {
		while (pool_head == pool_tail) {
			pool_idle++;
			pthread_cond_wait(&pool_cv, &pool_mu);
			pool_idle--;
		}
		void *(*fn)(void *) = pool_q[pool_head % 256].fn;
		void *arg = pool_q[pool_head % 256].arg;

		pool_head++;
		pthread_mutex_unlock(&pool_mu);
		fn(arg);
		pthread_mutex_lock(&pool_mu);
	}
	return 0;
}

static int gpud_spawn(pthread_t *t, const pthread_attr_t *a, void *(*fn)(void *), void *arg)
{
	struct wait_job *j = arg;
	int err = 0;

	if (fn != wait_thread)
		return pthread_create(t, a, fn, arg);
	if (j->cb && xm2v_command_buffer_status(j->cb) >= 4) {	// completed or failed: the wait does not wait
		wait_thread(arg);
		return 0;
	}
	pthread_mutex_lock(&pool_mu);
	if (pool_tail - pool_head >= 256) {	// that many waits at once: one more thread of its own
		pthread_mutex_unlock(&pool_mu);
		return pthread_create(t, a, fn, arg);
	}
	pool_q[pool_tail % 256].fn = fn;
	pool_q[pool_tail % 256].arg = arg;
	pool_tail++;
	// every wait may last: one idle thread per queued wait, or a new one (with server.c's attributes: detached, 256 KB)
	if (pool_idle >= pool_tail - pool_head) {
		pthread_cond_signal(&pool_cv);
	} else if (!pthread_create(t, a, pool_worker, 0)) {
		pool_threads++;
	} else if (!pool_threads) {	// nobody would take it: server.c runs it in place, as when it cannot make a thread
		pool_tail--;
		err = EAGAIN;
	}
	pthread_mutex_unlock(&pool_mu);
	return err;
}

static struct gpudev *dev;
static unsigned int ring_id;
static pid_t supervisor;

static uint64_t now_ms(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000;
}

/* ---- a process serving one ring ---- */

static int ring_kick(struct bgr_io *io)
{
	(void)io;
	return gpudev_kick(dev, ring_id);
}

static void *ring_stats(void *unused)
{
	char b[320];

	(void)unused;
	for (;;) {
		sleep(10);
		bgr_io_stats(gpud_io, b, sizeof(b));
		fprintf(stderr, "[%d] %s\n", getpid(), b);
	}
	return 0;
}

// The supervisor ends the process with SIGTERM when the guest closes the ring: its counters first (snprintf here is
// not async-signal-safe in general; the process ends right after either way)
static void on_term(int sig)
{
	char b[352];
	int n = snprintf(b, sizeof(b), "[%d] closed: ", getpid());

	(void)sig;
	n += bgr_io_stats(gpud_io, b + n, sizeof(b) - (size_t)n - 1);
	if (n > (int)sizeof(b) - 2)
		n = (int)sizeof(b) - 2;
	b[n++] = '\n';
	if (write(2, b, (size_t)n)) {}
	_exit(0);
}

static void serve_ring(unsigned int id, unsigned int ring_size)
{
	static struct bgr_io io;
	sigset_t all;
	void *base;
	int bell;

	prctl(PR_SET_PDEATHSIG, SIGKILL);
	if (getppid() != supervisor)	// it died before the line above
		_exit(0);
	sigfillset(&all);	// the supervisor takes these through its signalfd; this process ends on SIGTERM
	sigprocmask(SIG_UNBLOCK, &all, 0);
	ring_id = id;
	gpudev_child(dev, id);
	base = gpudev_map(dev, id, ring_size);
	bell = gpudev_bell(dev, id);
	if (!base || bell < 0 || bgr_io_init(&io, base, ring_size, 0, bell, -1, ring_kick, 0)) {
		fprintf(stderr, "[%d] ring %u: %s\n", getpid(), id, !base ? "cannot map it" : bell < 0 ?
			"no doorbell" : "not a version 1 ring of a size T1 allows");
		_exit(1);	// the supervisor marks it DEAD
	}
	gpud_io = &io;
	gputrace_begin((int)id);
	signal(SIGTERM, on_term);
	if (stats) {
		pthread_t t;

		pthread_create(&t, 0, ring_stats, 0);
	}
	serve();	// server.c; it ends the process when the ring is closed or dead
	gputrace_flush();
	_exit(0);
}

/* ---- the supervisor ---- */

static struct {
	pid_t pid;
	bool closing;           // the guest closed it: the process is being ended
	uint64_t kill_at;       // then SIGKILL at this time (ms)
} kid[BERINGIA_GPU_MAX_RINGS];

// The process of a ring died by itself: the ring is DEAD (unless the guest is closing it already) and the guest is told
static void mark_dead(unsigned int id)
{
	struct beringia_gpu_ring_hdr *h = gpudev_map(dev, id, BGR_HDR_PAGE);
	unsigned int open = BERINGIA_GPU_OPEN_STATE;

	if (h) {
		__atomic_compare_exchange_n(&h->state, &open, BERINGIA_GPU_DEAD, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
		munmap(h, BGR_HDR_PAGE);
	}
	gpudev_kick(dev, id);
}

static void reap(void)
{
	pid_t p;
	int st;

	while ((p = waitpid(-1, &st, WNOHANG)) > 0) {
		unsigned int id;

		for (id = 0; id < BERINGIA_GPU_MAX_RINGS && kid[id].pid != p; id++)
			;
		if (id == BERINGIA_GPU_MAX_RINGS)
			continue;
		kid[id].pid = 0;
		if (kid[id].closing) {
			kid[id].closing = false;
			if (gpudev_closed(dev, id))
				fprintf(stderr, "beringia-gpud: ring %u: confirming the close: %s\n", id, strerror(errno));
			else
				fprintf(stderr, "beringia-gpud: ring %u closed\n", id);
			continue;
		}
		if (WIFSIGNALED(st))
			fprintf(stderr, "beringia-gpud: ring %u: process %d died of signal %d; the ring is dead\n", id, p,
				WTERMSIG(st));
		else
			fprintf(stderr, "beringia-gpud: ring %u: process %d exited (%d); the ring is dead\n", id, p,
				WEXITSTATUS(st));
		mark_dead(id);
	}
}

static void on_record(const struct beringia_gpu_rec *rec, int sfd)
{
	unsigned int id = rec->id;
	pid_t p;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return;
	switch (rec->type) {
	case BERINGIA_GPU_REC_OPEN:
		if (kid[id].pid) {	// the host does not reuse an id while it is mapped: an older process is still going
			fprintf(stderr, "beringia-gpud: ring %u opened again while process %d serves it\n", id, kid[id].pid);
			kill(kid[id].pid, SIGKILL);
			waitpid(kid[id].pid, 0, 0);
			kid[id].pid = 0;
		}
		if (gpudev_bell(dev, id) < 0) {	// made before the fork, so that the process inherits it
			fprintf(stderr, "beringia-gpud: ring %u: no doorbell: %s\n", id, strerror(errno));
			mark_dead(id);
			return;
		}
		p = fork();
		if (p == 0) {
			close(sfd);
			serve_ring(id, rec->ring_size);
		}
		if (p < 0) {
			fprintf(stderr, "beringia-gpud: ring %u: fork: %s\n", id, strerror(errno));
			mark_dead(id);
			return;
		}
		kid[id].pid = p;
		kid[id].closing = false;
		fprintf(stderr, "beringia-gpud: ring %u (%u bytes): process %d\n", id, rec->ring_size, p);
		break;
	case BERINGIA_GPU_REC_CLOSE:
		if (!kid[id].pid) {	// its process is gone already
			if (gpudev_closed(dev, id))
				fprintf(stderr, "beringia-gpud: ring %u: confirming the close: %s\n", id, strerror(errno));
			else
				fprintf(stderr, "beringia-gpud: ring %u closed\n", id);
			break;
		}
		if (!kid[id].closing) {
			kid[id].closing = true;
			kid[id].kill_at = now_ms() + 500;
			kill(kid[id].pid, SIGTERM);
		}
		break;
	case BERINGIA_GPU_REC_KICK:	// only for a ring without an eventfd, which this daemon never leaves
		break;
	}
}

// SIGTERM or SIGINT: the serving processes end first and are reaped, so that once this process is gone nothing of the
// daemon holds the device (it may be opened by one process at a time) and a new daemon can start at once
static int shutdown_rings(void)
{
	unsigned int n = 0;

	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
		if (kid[id].pid) {
			kill(kid[id].pid, SIGKILL);
			waitpid(kid[id].pid, 0, 0);
			kid[id].pid = 0;
			n++;
		}
	fprintf(stderr, "beringia-gpud: stopped (%u serving processes ended)\n", n);
	return 0;
}

static int supervise(const char *spec)
{
	char err[256];
	sigset_t chld;
	int sfd;

	if (!getuid() || !geteuid())
		fprintf(stderr, "beringia-gpud: warning: running as root; it needs no privilege\n");
	dev = gpudev_open(spec, err, sizeof(err));
	if (!dev) {
		fprintf(stderr, "beringia-gpud: %s\n", err);
		return 1;
	}
	supervisor = getpid();
	sigemptyset(&chld);
	sigaddset(&chld, SIGCHLD);
	sigaddset(&chld, SIGTERM);
	sigaddset(&chld, SIGINT);
	sigprocmask(SIG_BLOCK, &chld, 0);
	sfd = signalfd(-1, &chld, SFD_CLOEXEC | SFD_NONBLOCK);
	signal(SIGPIPE, SIG_IGN);
	fprintf(stderr, "beringia-gpud: rings of %s, %s, spin %llu us\n", spec, icd,
		(unsigned long long)bgr_io_spin_ns() / 1000);
	for (;;) {
		struct beringia_gpu_rec rec;
		struct signalfd_siginfo si;
		int r, timeout = -1;
		uint64_t now;

		while ((r = gpudev_next(dev, &rec)) > 0)
			on_record(&rec, sfd);
		if (r < 0) {
			fprintf(stderr, "beringia-gpud: the device failed: %s\n", strerror(-r));
			return 1;	// the serving processes die with this one
		}
		while (read(sfd, &si, sizeof(si)) == sizeof(si))
			if (si.ssi_signo != SIGCHLD)
				return shutdown_rings();
		reap();
		now = now_ms();
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
			if (!kid[id].pid || !kid[id].closing)
				continue;
			if (now >= kid[id].kill_at) {
				kill(kid[id].pid, SIGKILL);
				kid[id].kill_at = now + 1000;
			}
			if (timeout < 0 || kid[id].kill_at - now < (uint64_t)timeout)
				timeout = (int)(kid[id].kill_at - now);
		}
		struct pollfd pf[2] = { { gpudev_fd(dev), POLLIN, 0 }, { sfd, POLLIN, 0 } };

		poll(pf, 2, timeout);
	}
}

static int usage(const char *me)
{
	fprintf(stderr, "usage: %s [-i INSTANCE] [-d DEVICE|loop:PATH] LOADER ICD_JSON [CACHE_DIR]\n"
		"       %s [ADDRESS:]PORT LOADER ICD_JSON [CACHE_DIR]   (TCP)\n", me, me);
	return 2;
}

// [ADDRESS:]PORT, as xm2v-server takes it: digits, dots and one colon (a path never looks like that)
static bool tcp_spec(const char *a)
{
	const char *colon = strrchr(a, ':');

	if (!*a || strspn(colon ? colon + 1 : a, "0123456789") != strlen(colon ? colon + 1 : a) || (colon && !colon[1]))
		return false;
	return !colon || strspn(a, "0123456789.") == (size_t)(colon - a);
}

int main(int argc, char **argv)
{
	const char *inst = getenv("BERINGIA_INSTANCE"), *spec = 0;
	char path[64];
	int c;

	if (argc > 1 && tcp_spec(argv[1]))
		return xm2v_server_main(argc, argv);
	while ((c = getopt(argc, argv, "i:d:")) != -1) {
		if (c == 'i')
			inst = optarg;
		else if (c == 'd')
			spec = optarg;
		else
			return usage(argv[0]);
	}
	if (argc - optind < 2 || argc - optind > 3)
		return usage(argv[0]);
	if (!spec) {	// the instance's device: no suffix for instance 0, as its other devices
		long n = inst && *inst ? strtol(inst, 0, 10) : 0;

		if (n < 0 || n > 9)
			return fprintf(stderr, "beringia-gpud: instance %s: want 0 to 9\n", inst), 2;
		snprintf(path, sizeof(path), "%s%.0ld", BERINGIA_GPU_DEVICE, n);
		spec = path;
	}
	loader = argv[optind];
	icd = argv[optind + 1];
	if (getenv("BERINGIA_GPUD_ICD") && *getenv("BERINGIA_GPUD_ICD"))	// debugging: another driver
		icd = getenv("BERINGIA_GPUD_ICD");
	if (argc - optind > 2)
		cache = argv[optind + 2];
	stats = getenv("XM2V_STATS") != 0;
	return supervise(spec);
}
