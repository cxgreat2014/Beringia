// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * beringia-gpud: xnulinux's xm2v-server (gpu/xnu-m2v-remote/server.c at the commit gpu/dxg/scripts/xnulinux.sh pins,
 * GPL-2.0-or-later, compiled in unchanged) on the stage 1 rings of ADR 0008 instead of TCP.
 *
 *   beringia-gpud [-i N] [-d DEVICE] LOADER ICD_JSON [CACHE_DIR]   the rings of a hosted macOS (native/linux/host/gpu.c)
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
 * The display ring (ADR 0008 stage 3, display.h) is an OPEN whose flags carry BERINGIA_GPU_OPEN_DISPLAY. It is served by
 * this process itself, in the supervisor's poll loop, not by a forked Metal process: the supervisor reads the PRESENTs
 * the guest produces, answers each in order with PRESENTED, and never rings that ring's doorbell (display.h: the guest
 * never waits for an answer). A PRESENT names an IOSurface id and the ring of the task that presented; the supervisor
 * looks that pair up in the daemon's image table (display_lookup_image), which a ring's serving process fills over a
 * socketpair channel (bgr_gpud_image_register; server.c's IOSurface registration op, image-lookup.md). The plugin calls
 * xm2v_texture_display_register after each IOSurface sync (native/macos/metal-plugin/XnuCpuMetalPlugin.mm); the serving
 * process reads the texture into a memfd and registers it (Cut 1 below). A surface with no registered image (a
 * CPU-drawn one) is UNKNOWN, and display.h shows the pipe's framebuffer copy; SHOWN means the viewer actually took the
 * frame. When the answer ring has no room the answer is dropped and counted: the guest is never blocked. Its counters
 * print every 10 s.
 *
 * The capture ring (Route C, capture.h) is an OPEN whose flags carry BERINGIA_GPU_OPEN_CAPTURE. It is this process's
 * too, never a forked Metal process: the supervisor assembles its FRAME chunks into capture_surface.c's registry,
 * which holds two acknowledged slots per surface and publishes whole frames over viewer-link v2 (viewer_link2.c) to
 * the relay in the WSLg system distribution; that layer's ACK comes back through bgr_link2_server_poll() and frees
 * the registry's slot. The socket is /mnt/wslg/beringia-vail2.sock when /mnt/wslg exists (the path both WSLg
 * distributions see), else the v1 directory convention with a viewer2.sock name; the daemon prints
 * "viewer link v2 READY path=..." for the relay. The supervisor drains capture rings every CAPTURE_POLL_MS (1 ms);
 * that poll is the working mechanism. It does not announce BGR_WAIT_DATA for a capture ring, so the producer's
 * GPU_KICK doorbell path is never armed there (the kick plumbing is kept as reserved/defensive code, not an active
 * wake-up); a presenter that stops acknowledging turns its surface STALLED after 500 ms.
 * BERINGIA_CAPTURE_SINK=1 selects the old A3 sink (record the frame, ACK at once) for a capture-only test such as
 * capture-agent, which has no relay; it is a test/debug mode, never the product path. BERINGIA_VIEWER_LINK2=0 disables the v2
 * link.
 *
 * It needs no privilege: the device belongs to the run's owner, and Vulkan on dzn is /dev/dxg. XM2V_STATS: each serving
 * process prints server.c's and the ring's counters every 10 s. BERINGIA_GPU_SPIN_US: ringio.h.
 * The warm process (warm_start): the supervisor keeps one serving process forked ahead of need, which opens the device
 * at once and waits for its ring; an OPEN hands it the ring and the next one is forked. Opening the device (D3D12 on
 * dzn, with the internal pipelines dzn compiles then) took every Metal process 0.9-1.0 s before its first answer,
 * WindowServer's at boot included (docs/superpowers/plans/2026-12-08-boot-speed.md, Task 5.9). BERINGIA_GPUD_WARM=0
 * turns it off; after three warm processes die before a ring, the supervisor forks per ring as before.
 * For debugging (gputrace.c): BERINGIA_GPUD_DUMP_LIBS (the guest's libraries), BERINGIA_GPUD_TRACE (each serving
 * process's textures, passes, draws, blits and commits) and BERINGIA_GPUD_SNAP (the textures a few command buffers use,
 * read back); BERINGIA_GPUD_ICD, another Vulkan driver's manifest in place of the command line's (lavapipe's, to tell
 * dzn's part in a rendering from the rest of the path). In the supervisor (present_dump.c): BERINGIA_GPUD_PRESENT_DUMP,
 * the registered images PRESENTs show, as lossless PNGs named by the guest's clock with a frames.tsv line each (a
 * repeated image is the line alone), in a window of it and at a bounded rate.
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
#include <sys/stat.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "ringio.h"
#include "beringia/display.h"
#include "beringia/capture.h"
#include "capture_ring.h"
#include "capture_surface.h"
#include "viewer_link2.h"
#include "gpudev.h"
#include "gputrace.h"
#include "present_dump.h"
#include "viewer_link.h"

/* display_publish() hands PRESENT.flags straight to the viewer link, which reads its own BGR_LINK_F_* values
 * (beringia/link.h:106-107): they must stay the same bit. */
_Static_assert(BGR_DISPLAY_IN_FB == BGR_LINK_F_IN_FB, "PRESENT flags are the viewer link's flags");

static struct bgr_io *gpud_io;	// the ring this process serves; NULL: TCP

static void gpud_budget_ring_write(uint64_t ns);	// below, with the other budgets
static void gpud_budget_loop_busy(uint64_t ns);

static uint64_t send_now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

/* server.c's read of the next message. A read that had to sleep for data ends a busy period of the serving loop: the
 * time from the wake-up before to this read, in which the loop made every call the guest had sent (the loop_busy
 * budget; a guest that waits for an answer waits for the busy period its request is in). Only the loop reads. */
static ssize_t gpud_recv(int s, void *p, size_t n, int flags)
{
	static uint64_t busy_since;

	if (!gpud_io)
		return recv(s, p, n, flags);
	unsigned long slept = __atomic_load_n(&gpud_io->data_sleeps, __ATOMIC_RELAXED);
	uint64_t t0 = send_now_ns();
	ssize_t k = bgr_io_read(gpud_io, p, n);	// 0 once the ring is closed or dead: server.c then exits

	if (__atomic_load_n(&gpud_io->data_sleeps, __ATOMIC_RELAXED) != slept) {
		if (busy_since)
			gpud_budget_loop_busy(t0 - busy_since);
		busy_since = send_now_ns();
	} else if (!busy_since) {
		busy_since = t0;
	}
	if (!k)
		errno = ECONNRESET;
	return k;
}

/* server.c's send of an answer's bytes: into the ring, and when the ring is full, the wait for the guest to take
 * what is there (the ring_write budget: a long answer streams through the ring). */
static ssize_t gpud_send(int s, const void *p, size_t n, int flags)
{
	if (!gpud_io)
		return send(s, p, n, flags);
	uint64_t t0 = send_now_ns();
	ssize_t k = bgr_io_write(gpud_io, p, n);

	gpud_budget_ring_write(send_now_ns() - t0);
	return k;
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
#define xm2v_command_buffer_wait_until_completed gpud_command_buffer_wait_until_completed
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
/*
 * Include the bridge header while the gpud_* macros above are active. This declares every wrapped call with its real
 * return type under its gpud_* name; including it earlier would leave those wrappers implicitly typed as int and truncate
 * returned pointers to 32 bits. server.c's own include is then skipped by the header guard.
 */
#include "xnu_m2v.h"
/* The display registration/fused readbacks keep their own budgets (register_readback/fused_readback);
 * this alias calls the bridge without touching the plain `readback` meter, which is the
 * per-command-buffer display path E1 measures. */
extern bool gpud_texture_get_bytes_untraced(const Xm2vTexture *t, void *out_bytes, uint64_t bpr,
					    uint64_t bpi, uint64_t x, uint64_t y, uint64_t z, uint64_t w,
					    uint64_t h, uint64_t d, uint64_t mip, uint64_t slice);
/*
 * What a ring's serving process registers when the plugin makes an IOSurface-backed image (the new op in
 * image-lookup.md): the descriptor and dzn's exported fd go to the supervisor over the ring's image channel. All of
 * this is visible to server.c's op handler, which is included below.
 */
struct display_image_reg {
	uint32_t ring;
	uint32_t surface_id;
	uint32_t width, height;
	uint32_t pixel_format;
	uint32_t bytes_per_row;
	uint64_t seed;
	uint64_t resource_id;
	uint64_t reserved;             // nonzero: a fused registration sequence requiring an ACK
};
struct display_image_ack {
	uint32_t ring;
	int32_t status;
	uint64_t sequence;
};
int bgr_gpud_image_register(const struct display_image_reg *reg, int fd);
int bgr_gpud_image_register_sync(struct display_image_reg *reg, int fd);
unsigned int bgr_gpud_ring_id(void);   // the ring this serving process owns, for a registration
static int image_pub_fd = -1;          // a serving process's end of its ring's image channel; -1 in the supervisor
static bool gpud_display_acquire(Xm2vTexture *tex, uint32_t surface_id, uint64_t seed,
	uint32_t width, uint32_t height, uint32_t pixel_format, uint32_t bytes_per_row,
	uint8_t **out, void **owner);
static void gpud_display_release(void *owner, uint8_t *pixels, uint64_t len);
static bool gpud_display_upload(Xm2vTexture *tex, const uint8_t *packed, uint64_t rowlen,
	uint32_t surface_id, uint64_t seed, uint32_t width, uint32_t height,
	uint32_t pixel_format, uint32_t bytes_per_row);
#define XR_DISPLAY_ACQUIRE gpud_display_acquire
#define XR_DISPLAY_RELEASE gpud_display_release
#define XR_DISPLAY_UPLOAD gpud_display_upload
#include "server.c"
#undef XR_DISPLAY_ACQUIRE
#undef XR_DISPLAY_RELEASE
#undef XR_DISPLAY_UPLOAD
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

unsigned int bgr_gpud_ring_id(void)
{
	return ring_id;
}

static int link_instance;		// this instance's number, for the viewer link's paths
static struct bgr_link_server *disp_link;	// the presented frames' handoff to beringia-viewer
static struct present_dump *pdump;		// BERINGIA_GPUD_PRESENT_DUMP (present_dump.c); NULL, the default: off

static uint64_t now_ms(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000;
}

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

/* ---- a process serving one ring ---- */

#define BUDGET_BINS 17
struct budget_metric {
	uint64_t n, sum_ns, max_ns, bins[BUDGET_BINS];
};
static struct budget_metric registration_total, registration_readback;
static struct budget_metric fused_total, fused_readback;
static struct budget_metric upload_total, upload_copy;
static struct budget_metric readback, wait_completed, ring_write, loop_busy, commit_call, upload_call;
static uint64_t fused_ack_ok, fused_ack_fail;
static uint64_t upload_ack_ok, upload_ack_fail;
static pthread_mutex_t registration_lock = PTHREAD_MUTEX_INITIALIZER;
static int budget_report(struct budget_metric *m, const char *name, char *buf, size_t size,
			 pthread_mutex_t *lock);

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
		budget_report(&registration_total, "register_total", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&registration_readback, "register_readback", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&fused_total, "fused_total", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&fused_readback, "fused_readback", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		fprintf(stderr, "[%d] FUSED ack_ok=%llu ack_fail=%llu\n", getpid(),
			(unsigned long long)fused_ack_ok, (unsigned long long)fused_ack_fail);
		budget_report(&upload_total, "upload_total", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&upload_copy, "upload_copy", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&readback, "readback", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&wait_completed, "wait_completed", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&ring_write, "ring_write", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&loop_busy, "loop_busy", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&commit_call, "commit", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		budget_report(&upload_call, "upload", b, sizeof(b), &registration_lock);
		fprintf(stderr, "[%d] %s\n", getpid(), b);
		fprintf(stderr, "[%d] UPLOAD ack_ok=%llu ack_fail=%llu\n", getpid(),
			(unsigned long long)upload_ack_ok, (unsigned long long)upload_ack_fail);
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
	signal(SIGBUS, SIG_DFL);	// the supervisor's handler is for its own rings (on_ring_sigbus)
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
	int img_fd;             // the supervisor's end of the ring's image channel, or -1
} kid[BERINGIA_GPU_MAX_RINGS];

// The process of a ring died by itself: the ring is DEAD (unless the guest is closing it already) and the guest is told.
// A display ring is never rung (display.h): ring_guest is 0 for it, and the guest learns of the state from the header.
static void mark_dead(unsigned int id, int ring_guest)
{
	struct beringia_gpu_ring_hdr *h = gpudev_map(dev, id, BGR_HDR_PAGE);
	unsigned int open = BERINGIA_GPU_OPEN_STATE;

	if (h) {
		__atomic_compare_exchange_n(&h->state, &open, BERINGIA_GPU_DEAD, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
		munmap(h, BGR_HDR_PAGE);
	}
	if (ring_guest)
		gpudev_kick(dev, id);
}

/* ---- the display ring (display.h): the supervisor serves it itself ---- */

#define DISPLAY_STATS_MS 10000u

/* G0's frame-budget evidence. Recording is one lock and a histogram update per operation; reporting resets a private
 * snapshot every 10 s, so a live 144 Hz stream never writes a log line per frame. The last bin is >100 ms, not a fake
 * maximum. display rings are supervisor-only and pass no lock; registration shares its metrics with ring_stats. */
static const uint64_t budget_edges_ns[BUDGET_BINS - 1] = {
	50000, 100000, 200000, 350000, 500000, 750000, 1000000, 1500000,
	2000000, 3000000, 4000000, 6944000, 10000000, 20000000, 50000000, 100000000
};

static void budget_record(struct budget_metric *m, uint64_t ns, pthread_mutex_t *lock)
{
	size_t i = 0;

	if (lock)
		pthread_mutex_lock(lock);
	while (i + 1 < BUDGET_BINS && ns > budget_edges_ns[i])
		i++;
	m->n++;
	m->sum_ns += ns;
	m->bins[i]++;
	if (ns > m->max_ns)
		m->max_ns = ns;
	if (lock)
		pthread_mutex_unlock(lock);
}

/* The plain xm2v_texture_get_bytes call, timed in its gputrace wrapper (gputrace.c). */
void gpud_budget_readback(uint64_t ns)
{
	budget_record(&readback, ns, &registration_lock);
}

/* The bridge's wait for a command buffer, timed in its gputrace wrapper (gputrace.c). */
void gpud_budget_wait(uint64_t ns)
{
	budget_record(&wait_completed, ns, &registration_lock);
}

static void gpud_budget_ring_write(uint64_t ns)
{
	budget_record(&ring_write, ns, &registration_lock);
}

static void gpud_budget_loop_busy(uint64_t ns)
{
	budget_record(&loop_busy, ns, &registration_lock);
}

/* The serving loop's two long calls in line, timed in their gputrace wrappers (gputrace.c). */
void gpud_budget_commit(uint64_t ns)
{
	budget_record(&commit_call, ns, &registration_lock);
}

void gpud_budget_upload(uint64_t ns)
{
	budget_record(&upload_call, ns, &registration_lock);
}

static void budget_percentile(const struct budget_metric *m, unsigned int pct, char out[24])
{
	uint64_t want = (m->n * pct + 99) / 100, seen = 0;

	for (size_t i = 0; i < BUDGET_BINS; i++) {
		seen += m->bins[i];
		if (seen >= want) {
			if (i + 1 == BUDGET_BINS)
				snprintf(out, 24, ">100.000");
			else
				snprintf(out, 24, "<=%.3f", budget_edges_ns[i] / 1e6);
			return;
		}
	}
	snprintf(out, 24, "=n/a");
}

static int budget_report(struct budget_metric *m, const char *name, char *buf, size_t size,
			 pthread_mutex_t *lock)
{
	struct budget_metric s;
	char p50[24], p95[24], p99[24];

	if (lock)
		pthread_mutex_lock(lock);
	s = *m;
	memset(m, 0, sizeof(*m));
	if (lock)
		pthread_mutex_unlock(lock);
	if (!s.n)
		return snprintf(buf, size, "BUDGET %s n=0", name);
	budget_percentile(&s, 50, p50);
	budget_percentile(&s, 95, p95);
	budget_percentile(&s, 99, p99);
	int off = snprintf(buf, size,
		"BUDGET %s n=%llu mean=%.3f ms p50%s ms p95%s ms p99%s ms max=%.3f ms",
		name, (unsigned long long)s.n, s.sum_ns / (double)s.n / 1e6, p50, p95, p99,
		s.max_ns / 1e6);
	for (size_t i = 0; i < BUDGET_BINS; i++) {
		if (off < 0 || (size_t)off >= size)
			break;
		off += snprintf(buf + off, size - (size_t)off, "%s%llu", i ? "," : " bins=",
				(unsigned long long)s.bins[i]);
	}
	return off;
}

/* GPU images the daemon knows; the oldest is replaced when the table is full. A daemon-local capacity, not an ABI
 * value (image-lookup.md section 3/8). */
#define DISPLAY_IMAGES	128u

/*
 * A GPU image a PRESENT can name. ADR 0008 stage 3's xm2v_texture_display_register (xnu_m2v.h, called by the plugin
 * after a sync) makes the serving process register one per IOSurface-backed display texture by (ring, surface id); it
 * hands it to the supervisor over the ring's image channel (struct display_image_reg, above server.c). Cut 1 fills
 * `fd` with a memfd holding the texture's pixels: a regular file the supervisor maps as `shm`. `resource_id` is
 * dzn's id for the same image, for a later same-device import. This is the image table; `struct display_image`
 * below is the one frame viewer-handoff consumes (pixels, geometry, format).
 */
struct display_image_entry {
	int used;
	uint32_t ring;                  // the ring of the task that presented (PRESENT.ring)
	uint32_t surface_id;            // plane 0's IOSurface id (global in the guest)
	uint64_t seed;                  // the IOSurface seed the image was made from: a newer seed is newer content
	uint32_t width, height;
	uint32_t pixel_format;          // the guest's fourcc ('BGRA' = 0x42475241)
	uint32_t bytes_per_row;
	uint64_t resource_id;           // xm2v_texture_gpu_resource_id: dzn's id for the image, for a same-device import
	int fd;                         // dzn's exported image, or -1
	void *shm;                      // the image mapped here (read-only), or NULL
	size_t shm_len;
	uint64_t order;                 // registration order: the oldest is replaced when the table is full
	uint64_t last_seq;              // the last PRESENT answered from this image
	uint64_t visible_at_ns;         // B7 fault injection: hidden from lookup until this CLOCK_MONOTONIC time (0: now)
};

enum { DISP_HDR, DISP_PAY, DISP_PAD, DISP_HELD };

struct display_ring {
	int display;                    // an OPEN with BERINGIA_GPU_OPEN_DISPLAY named this id
	int open;                       // mapped here and served by the supervisor
	volatile sig_atomic_t revoked;  // the host took the mapping back before its CLOSE was read (on_ring_sigbus)
	unsigned int id;
	void *base;
	uint64_t ring_size;
	int bell;                       // the eventfd the guest's kicks of this ring make readable
	struct bgr r;
	int phase;                      // where the message being parsed is
	unsigned int hgot;              // header bytes collected
	unsigned char hdr[24];
	uint64_t seq;
	uint64_t left;                  // payload bytes still to take
	unsigned int pgot, pad;
	int present;                    // the message is a well-formed PRESENT
	bool link_bad;                  // the viewer link refused a frame (logged once)
	unsigned char pay[sizeof(struct bgr_display_present)];
	// sent: PRESENTs the guest produced; answers: PRESENTEDs written; shown/unknown: their statuses (DROPPED is never
	// used here); dropped: answers the full ring had no room for; bad: malformed messages or a broken ring
	uint64_t sent, answers, shown, unknown, dropped, bad;
	uint64_t last_seq, seq_gaps, seq_gap_events, seq_repeats, seq_out_of_order;
	// An accepted lookup compares the registered image seed with the PRESENT seed. B7's exact-frame matching needs
	// to know whether they are equal in the real path or whether a lock/seed bump makes the PRESENT seed newer.
	uint64_t seed_eq, seed_lt, seed_none, seed_lt_max;
	// B7 pending PRESENT: one held frame waits at the ring head for its exact image. The deadline bounds the wait;
	// later messages stay unread in the ring so answers remain in PRESENT order (display.h).
	bool pending;
	struct bgr_display_present pending_p;
	uint64_t pending_seq, pending_since_ns;
	uint64_t pending_held, pending_shown, pending_dropped;
	bool have_seq;
	struct budget_metric process_ns, publish_ns;
	uint64_t anchor_at;              // one guest/host clock pair per second, never one per frame
};

static struct display_ring disp[BERINGIA_GPU_MAX_RINGS];

static struct display_image_entry images[DISPLAY_IMAGES];
static uint64_t image_order;

static void display_image_close(struct display_image_entry *img)
{
	if (img->fd >= 0)
		close(img->fd);
	if (img->shm)
		munmap(img->shm, img->shm_len);
	memset(img, 0, sizeof(*img));
	img->fd = -1;
}

static struct display_image_entry *display_image_find(uint32_t ring, uint32_t surface_id)
{
	for (unsigned int i = 0; i < DISPLAY_IMAGES; i++)
		if (images[i].used && images[i].ring == ring && images[i].surface_id == surface_id)
			return &images[i];
	return 0;
}

/* B7 fault injection: hide a freshly installed image from lookup for N ms, reproducing the async order in which a
 * PRESENT reaches the daemon before its registration is visible. 0 (the default) leaves the image visible at once. */
static uint64_t display_image_hold_ns(void)
{
	const char *s = getenv("BERINGIA_DISPLAY_PENDING_HOLD_MS");
	char *end;
	long ms;

	if (!s || !*s)
		return 0;
	ms = strtol(s, &end, 0);
	if (end == s || ms <= 0)
		return 0;
	if (ms > 1000)
		ms = 1000;
	return (uint64_t)ms * 1000000ull;
}

static bool display_pending_on(void)
{
	const char *s = getenv("BERINGIA_DISPLAY_PENDING");

	return s && *s && strcmp(s, "0");
}

static uint64_t display_pending_deadline_ns(void)
{
	const char *s = getenv("BERINGIA_DISPLAY_PENDING_MS");
	char *end;
	long ms = s && *s ? strtol(s, &end, 0) : 14;

	if (ms < 1)
		ms = 1;
	if (ms > 50)
		ms = 50;
	return (uint64_t)ms * 1000000ull;
}

/* T4 measured seed_eq 3379, seed_lt 2 with a largest delta of 1 out of 3381 shows. The default is exact equality
 * (never publish an image that is not proven to be the frame); the override lets a run test the one-seed allowance. */
static uint64_t display_pending_seed_delta(void)
{
	const char *s = getenv("BERINGIA_DISPLAY_PENDING_SEED_DELTA");
	char *end;
	long d = s && *s ? strtol(s, &end, 0) : 0;

	if (d < 0)
		d = 0;
	if (d > 2)
		d = 2;
	return (uint64_t)d;
}

/* Take a registration from a ring's serving process. A newer seed replaces the old image of the same surface (its
 * pixels are the newer ones); a repeated seed with a valid fd is the same image and the fd is closed. */
static bool display_image_put(const struct display_image_reg *reg, int fd)
{
	struct display_image_entry *img = display_image_find(reg->ring, reg->surface_id);
	struct display_image_entry *slot = img;
	struct stat st;

	if (!reg->surface_id || !reg->width || !reg->height) {	// retirement: a released texture names no image
		if (img)
			display_image_close(img);
		if (fd >= 0)
			close(fd);
		return true;
	}
	if (img && fd < 0) {
		/* A seed/geometry update with no new image: image-lookup.md's "seed update after each sync" (the plugin
		 * synced the same texture again). Keep the fd and its mapping; the newer seed is what a PRESENT must match. */
		img->seed = reg->seed;
		img->width = reg->width;
		img->height = reg->height;
		img->pixel_format = reg->pixel_format;
		img->bytes_per_row = reg->bytes_per_row;
		img->resource_id = reg->resource_id;
		{
			uint64_t hold = display_image_hold_ns();

			img->visible_at_ns = hold ? now_ns() + hold : 0;
		}
		return img->shm != NULL;
	}
	if (img && img->seed == reg->seed && img->fd >= 0) {
		if (fd >= 0)
			close(fd);
		return img->shm != NULL;
	}
	if (!slot) {
		struct display_image_entry *oldest = 0;

		for (unsigned int i = 0; i < DISPLAY_IMAGES; i++) {
			if (!images[i].used) {
				slot = &images[i];
				break;
			}
			if (!oldest || images[i].order < oldest->order)
				oldest = &images[i];
		}
		if (!slot)
			slot = oldest;
	}
	if (!slot) {
		if (fd >= 0)
			close(fd);
		return false;
	}
	if (slot->used)
		display_image_close(slot);
	*slot = (struct display_image_entry){
		.used = 1, .ring = reg->ring, .surface_id = reg->surface_id, .seed = reg->seed,
		.width = reg->width, .height = reg->height, .pixel_format = reg->pixel_format,
		.bytes_per_row = reg->bytes_per_row, .resource_id = reg->resource_id, .fd = fd,
		.order = ++image_order,
	};
	{
		uint64_t hold = display_image_hold_ns();

		slot->visible_at_ns = hold ? now_ns() + hold : 0;
	}
	/*
	 * The CPU view the viewer link copies from. Cut 1 registers a memfd, a regular file; dzn's exported OPAQUE_FD is
	 * not expected to be mappable (image-lookup.md section 8), so a registration that is one still answers UNKNOWN
	 * (the framebuffer copy), never SHOWN. The fd is kept either way for a later sink that imports the image.
	 */
	if (fd >= 0 && fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0) {
		void *p = mmap(0, (size_t)st.st_size, PROT_READ, MAP_SHARED, fd, 0);

		if (p != MAP_FAILED) {
			slot->shm = p;
			slot->shm_len = (size_t)st.st_size;
		}
	}
	return slot->shm != NULL;
}

static void display_images_drop_ring(uint32_t ring)
{
	for (unsigned int i = 0; i < DISPLAY_IMAGES; i++)
		if (images[i].used && images[i].ring == ring)
			display_image_close(&images[i]);
}

/* The supervisor's end of a ring's image channel: registrations until the process closes it. */
static void display_image_ack_send(unsigned int id, int fd, uint32_t ring, uint64_t sequence, int32_t status)
{
	struct display_image_ack ack = { .ring = ring, .status = status, .sequence = sequence };

	if (send(fd, &ack, sizeof(ack), MSG_NOSIGNAL | MSG_DONTWAIT) != (ssize_t)sizeof(ack))
		fprintf(stderr, "beringia-gpud: ring %u: registration ACK seq=%llu failed: %s\n",
			id, (unsigned long long)sequence, strerror(errno));
}

static void display_image_recv(unsigned int id, int fd)
{
	for (;;) {
		struct display_image_reg reg;
		char cbuf[CMSG_SPACE(sizeof(int))];
		struct iovec iov = { .iov_base = &reg, .iov_len = sizeof(reg) };
		struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = cbuf, .msg_controllen = sizeof(cbuf) };
		ssize_t n = recvmsg(fd, &mh, MSG_DONTWAIT);
		int img_fd = -1;

		if (n <= 0) {
			if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR))
				return;
			display_images_drop_ring(id);	// its images cannot be shown any more
			close(fd);
			kid[id].img_fd = -1;
			return;
		}
		for (struct cmsghdr *c = CMSG_FIRSTHDR(&mh); c; c = CMSG_NXTHDR(&mh, c))
			if (c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS && c->cmsg_len >= CMSG_LEN(sizeof(int)))
				memcpy(&img_fd, CMSG_DATA(c), sizeof(img_fd));
		if (n == (ssize_t)sizeof(reg)) {
			bool installed = false;

			if (reg.ring == id)
				installed = display_image_put(&reg, img_fd);
			else if (img_fd >= 0)
				close(img_fd);
			if (reg.reserved) {
				const char *fault = getenv("BERINGIA_DISPLAY_ACK_FAULT");
				int32_t status = reg.ring == id && installed ? 0 : -EIO;

				if (fault && !strcmp(fault, "stale"))
					display_image_ack_send(id, fd, reg.ring, reg.reserved + 1, status);
				if (!fault || (strcmp(fault, "drop") && strcmp(fault, "eof"))) {
					display_image_ack_send(id, fd, reg.ring, reg.reserved, status);
					if (fault && !strcmp(fault, "duplicate"))
						display_image_ack_send(id, fd, reg.ring, reg.reserved, status);
				}
				if (fault && !strcmp(fault, "eof")) {	// the child's blocking read sees its peer close
					close(fd);
					kid[id].img_fd = -1;
					return;
				}
			}
		} else if (img_fd >= 0)
			close(img_fd);
	}
}

/* A ring's serving process: register an image with the supervisor (the new op's call, image-lookup.md). Takes
 * ownership of fd: it is sent (the supervisor gets its own copy) and closed here. */
int bgr_gpud_image_register(const struct display_image_reg *reg, int fd)
{
	struct msghdr mh = { 0 };
	struct iovec iov = { .iov_base = (void *)reg, .iov_len = sizeof(*reg) };
	char cbuf[CMSG_SPACE(sizeof(int))];
	int pub = image_pub_fd;
	ssize_t n;

	if (pub < 0) {
		if (fd >= 0)
			close(fd);
		return -1;
	}
	mh.msg_iov = &iov;
	mh.msg_iovlen = 1;
	if (fd >= 0) {
		memset(cbuf, 0, sizeof(cbuf));
		mh.msg_control = cbuf;
		mh.msg_controllen = sizeof(cbuf);
		struct cmsghdr *c = CMSG_FIRSTHDR(&mh);

		c->cmsg_level = SOL_SOCKET;
		c->cmsg_type = SCM_RIGHTS;
		c->cmsg_len = CMSG_LEN(sizeof(int));
		memcpy(CMSG_DATA(c), &fd, sizeof(fd));
	}
	n = sendmsg(pub, &mh, MSG_NOSIGNAL);
	if (fd >= 0)
		close(fd);
	return n == (ssize_t)sizeof(*reg) ? 0 : -1;
}

/* A fused registration is complete only after the supervisor has installed and mapped its image. A sequence rejects
 * late ACKs after a timeout. */
static int image_register_sync_one(struct display_image_reg *reg, int fd)
{
	static uint64_t sequence;
	const char *e = getenv("BERINGIA_DISPLAY_ACK_TIMEOUT_MS");
	uint64_t timeout = e && *e ? strtoull(e, 0, 0) : 1000;
	uint64_t seq = ++sequence, deadline;

	if (!seq) seq = ++sequence;
	if (timeout < 1) timeout = 1;
	if (timeout > 10000) timeout = 10000;
	reg->reserved = seq;
	if (bgr_gpud_image_register(reg, fd))
		return -EIO;
	deadline = now_ms() + timeout;
	for (;;) {
		struct display_image_ack ack;
		uint64_t left = deadline > now_ms() ? deadline - now_ms() : 0;
		struct pollfd p = { .fd = image_pub_fd, .events = POLLIN };
		int r = poll(&p, 1, (int)left);
		ssize_t n;

		if (r < 0 && errno == EINTR)
			continue;
		if (r < 0)
			return -errno;
		if (!r)
			return -ETIMEDOUT;
		n = recv(image_pub_fd, &ack, sizeof(ack), MSG_DONTWAIT);
		if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK))
			continue;
		if (n < 0)
			return -errno;
		if (!n)
			return -ECONNRESET;
		if (n != (ssize_t)sizeof(ack) || ack.ring != reg->ring || ack.sequence != seq)
			continue;
		return ack.status ? ack.status : 0;
	}
}

/* The channel carries one registration at a time, from its message to its ACK. The display readbacks run on threads
 * of their own and the upload in the serving loop (server.c), so they take turns here. */
int bgr_gpud_image_register_sync(struct display_image_reg *reg, int fd)
{
	static pthread_mutex_t turn = PTHREAD_MUTEX_INITIALIZER;
	int r;

	pthread_mutex_lock(&turn);
	r = image_register_sync_one(reg, fd);
	pthread_mutex_unlock(&turn);
	return r;
}

/*
 * The registration the plugin makes after syncing an IOSurface-backed texture (xnu_m2v.h's
 * xm2v_texture_display_register, generated into server.c's op switch by gen.py). It is not a bridge call in this
 * process: this definition is what server.c's serving process calls, with the Xm2vTexture it already holds.
 *
 * Cut 1 of ADR 0008 stage 3: the daemon cannot map dzn's OPAQUE_FD (display_image_put only maps a regular file), and
 * the plugin cannot pass an fd over the ring. So the serving process reads the texture it has (the one the plugin just
 * synced to the IOSurface) into a memfd, a regular file, and sends that fd to the supervisor over the ring's image
 * channel (bgr_gpud_image_register). The supervisor maps the memfd in display_image_put; display_lookup_image then
 * finds it by (ring, surface id) and a PRESENT answers SHOWN. The metadata is the PRESENT's: the id and seed from
 * IOSurfaceGetID/IOSurfaceGetSeed (IOSurface.bin 0x7ff80ec6b088/0x7ff80ec6b4ed; the seed is the kernel's
 * IOSurface::getLockSeed, IOSurfaceKext 0x108b6), the plane-0 geometry and fourcc. Only 'BGRA' is registered: the
 * viewer link's pool is XRGB8888, the same bytes (beringia/link.h:104), and display_lookup_image converts nothing else.
 *
 * The readback happens on the serving process's ring thread, so it delays later messages of that ring while it copies;
 * Cut 1 accepts that for correctness. Returns false (server.c's generated op logs the failure) when the texture is not
 * a displayable image or there is no image channel; the ring itself never waits for an answer.
 */
#define DISPLAY_IMAGE_MAX	(256u << 20)	// a CU-wide sanity bound, not an ABI value

static bool display_register_impl(Xm2vTexture *tex, uint32_t surface_id, uint64_t seed,
				   uint32_t width, uint32_t height, uint32_t pixel_format,
				   uint32_t bytes_per_row)
{
	struct display_image_reg reg;
	static int sFailLogs;
	uint64_t len, readback_at;
	bool readback_ok;
	void *map;
	int fd;

	if (!tex || !surface_id || !width || !height || !bytes_per_row || pixel_format != 0x42475241u)
		return false;
	if ((uint64_t)bytes_per_row < (uint64_t)width * 4)
		return false;
	len = (uint64_t)bytes_per_row * height;
	if (len > DISPLAY_IMAGE_MAX)
		return false;
	if (getenv("BERINGIA_DISPLAY_REG") && !atoi(getenv("BERINGIA_DISPLAY_REG"))) {
		/* The guest's PRESENT carries the scanout surface's own RAM (display.h's phys), so the supervisor
		 * publishes from it: reading the same texture back here would be the second 8.3 MB readback of every
		 * frame. Register the metadata without pixels: a PRESENT whose phys is unusable then falls back to the
		 * framebuffer copy (BGR_DISPLAY_IN_FB), never to a stale image. */
		reg = (struct display_image_reg){
			.ring = bgr_gpud_ring_id(),
			.surface_id = surface_id,
			.seed = seed,
			.width = width,
			.height = height,
			.pixel_format = pixel_format,
			.bytes_per_row = bytes_per_row,
			.resource_id = xm2v_texture_gpu_resource_id(tex),
		};
		return bgr_gpud_image_register(&reg, -1) == 0;
	}
	fd = memfd_create("beringia-display", MFD_CLOEXEC);
	if (fd < 0)
		return false;
	if (ftruncate(fd, (off_t)len)) {
		if (sFailLogs++ < 5)
			fprintf(stderr, "[%d] display register: ftruncate(%llu): %s\n", getpid(),
				(unsigned long long)len, strerror(errno));
		close(fd);
		return false;
	}
	map = mmap(NULL, (size_t)len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (map == MAP_FAILED) {
		if (sFailLogs++ < 5)
			fprintf(stderr, "[%d] display register: mmap(%llu): %s\n", getpid(),
				(unsigned long long)len, strerror(errno));
		close(fd);
		return false;
	}
	readback_at = now_ns();
	readback_ok = gpud_texture_get_bytes_untraced(tex, map, bytes_per_row, 0, 0, 0, 0, width, height, 1, 0, 0);
	budget_record(&registration_readback, now_ns() - readback_at, &registration_lock);
	if (!readback_ok) {
		if (sFailLogs++ < 5)
			fprintf(stderr, "[%d] display register: get_bytes(sid=%u %ux%u bpr=%u): %s\n", getpid(),
				surface_id, width, height, bytes_per_row, xm2v_last_error() ?: "?");
		munmap(map, (size_t)len);
		close(fd);
		return false;
	}
	munmap(map, (size_t)len);	// the supervisor maps its own copy of the memfd
	reg = (struct display_image_reg){
		.ring = bgr_gpud_ring_id(),
		.surface_id = surface_id,
		.seed = seed,
		.width = width,
		.height = height,
		.pixel_format = pixel_format,
		.bytes_per_row = bytes_per_row,
		.resource_id = xm2v_texture_gpu_resource_id(tex),
	};
	if (bgr_gpud_image_register(&reg, fd)) {	// takes the fd, even on failure
		if (sFailLogs++ < 5)
			fprintf(stderr, "[%d] display register: no image channel for ring %u\n", getpid(),
				bgr_gpud_ring_id());
		return false;
	}
	return true;
}

bool xm2v_texture_display_register(Xm2vTexture *tex, uint32_t surface_id, uint64_t seed,
				   uint32_t width, uint32_t height, uint32_t pixel_format,
				   uint32_t bytes_per_row)
{
	uint64_t started = now_ns();
	bool ok = display_register_impl(tex, surface_id, seed, width, height, pixel_format, bytes_per_row);

	budget_record(&registration_total, now_ns() - started, &registration_lock);
	return ok;
}

/* server.c's fused hook: allocate and populate one memfd, install that exact image, then let server.c build the guest
 * response from the same mapping. No display_register_impl call and no second texture readback occurs here. server.c
 * calls it on the display readback's own thread, several at a time for different textures. */
static bool gpud_display_acquire(Xm2vTexture *tex, uint32_t surface_id, uint64_t seed,
	uint32_t width, uint32_t height, uint32_t pixel_format, uint32_t bytes_per_row,
	uint8_t **out, void **owner)
{
	uint64_t started = now_ns(), len = (uint64_t)bytes_per_row * height, readback_at;
	struct display_image_reg reg;
	void *map;
	int fd, ack;

	if (!tex || !surface_id || !width || !height || pixel_format != 0x42475241u ||
	    (uint64_t)bytes_per_row < (uint64_t)width * 4 || len > DISPLAY_IMAGE_MAX) {
		__atomic_add_fetch(&fused_ack_fail, 1, __ATOMIC_RELAXED);
		return false;
	}
	fd = memfd_create("beringia-display-fused", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, (off_t)len)) {
		if (fd >= 0) close(fd);
		__atomic_add_fetch(&fused_ack_fail, 1, __ATOMIC_RELAXED);
		return false;
	}
	map = mmap(NULL, (size_t)len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (map == MAP_FAILED) {
		close(fd);
		__atomic_add_fetch(&fused_ack_fail, 1, __ATOMIC_RELAXED);
		return false;
	}
	readback_at = now_ns();
	bool ok = gpud_texture_get_bytes_untraced(tex, map, bytes_per_row, 0, 0, 0, 0, width, height, 1, 0, 0);
	budget_record(&fused_readback, now_ns() - readback_at, &registration_lock);
	if (!ok) {
		munmap(map, (size_t)len);
		close(fd);
		__atomic_add_fetch(&fused_ack_fail, 1, __ATOMIC_RELAXED);
		budget_record(&fused_total, now_ns() - started, &registration_lock);
		return false;
	}
	reg = (struct display_image_reg){
		.ring = bgr_gpud_ring_id(),
		.surface_id = surface_id,
		.seed = seed,
		.width = width,
		.height = height,
		.pixel_format = pixel_format,
		.bytes_per_row = bytes_per_row,
		.resource_id = xm2v_texture_gpu_resource_id(tex),
	};
	ack = bgr_gpud_image_register_sync(&reg, fd); // takes and closes fd on every path
	if (ack) {
		static int fail_logs;
		if (fail_logs++ < 8)
			fprintf(stderr, "[%d] fused display registration sid=%u seq=%llu failed: %s\n", getpid(),
				surface_id, (unsigned long long)reg.reserved, strerror(-ack));
		munmap(map, (size_t)len);
		__atomic_add_fetch(&fused_ack_fail, 1, __ATOMIC_RELAXED);
		budget_record(&fused_total, now_ns() - started, &registration_lock);
		return false;
	}
	__atomic_add_fetch(&fused_ack_ok, 1, __ATOMIC_RELAXED);
	budget_record(&fused_total, now_ns() - started, &registration_lock);
	*out = map;
	*owner = map;
	return true;
}

static void gpud_display_release(void *owner, uint8_t *pixels, uint64_t len)
{
	(void)owner;
	munmap(pixels, (size_t)len);
}

/* server.c's upload hook: the guest has already written these pixels into the remote texture with replace_region.
 * Copy the same CPU bytes into a host image and install it synchronously, instead of reading the texture back. */
static bool gpud_display_upload(Xm2vTexture *tex, const uint8_t *packed, uint64_t rowlen,
	uint32_t surface_id, uint64_t seed, uint32_t width, uint32_t height,
	uint32_t pixel_format, uint32_t bytes_per_row)
{
	uint64_t started = now_ns(), len = (uint64_t)bytes_per_row * height, copy_at;
	struct display_image_reg reg;
	uint8_t *map;
	uint32_t y;
	int fd, ack;

	if (!tex || !packed || !surface_id || !width || !height || pixel_format != 0x42475241u ||
	    (uint64_t)bytes_per_row < (uint64_t)width * 4 || rowlen != (uint64_t)width * 4 ||
	    len > DISPLAY_IMAGE_MAX || (uint64_t)rowlen * height > len) {
		upload_ack_fail++;
		return false;
	}
	fd = memfd_create("beringia-display-upload", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, (off_t)len)) {
		if (fd >= 0) close(fd);
		upload_ack_fail++;
		return false;
	}
	map = mmap(NULL, (size_t)len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (map == MAP_FAILED) {
		close(fd);
		upload_ack_fail++;
		return false;
	}
	copy_at = now_ns();
	if (rowlen == bytes_per_row) {
		memcpy(map, packed, (size_t)rowlen * height);
	} else {
		for (y = 0; y < height; y++)
			memcpy(map + (uint64_t)y * bytes_per_row, packed + (uint64_t)y * rowlen, (size_t)rowlen);
	}
	budget_record(&upload_copy, now_ns() - copy_at, &registration_lock);
	reg = (struct display_image_reg){
		.ring = bgr_gpud_ring_id(),
		.surface_id = surface_id,
		.seed = seed,
		.width = width,
		.height = height,
		.pixel_format = pixel_format,
		.bytes_per_row = bytes_per_row,
		.resource_id = xm2v_texture_gpu_resource_id(tex),
	};
	ack = bgr_gpud_image_register_sync(&reg, fd); // takes and closes fd on every path
	if (ack) {
		static int fail_logs;
		if (fail_logs++ < 8)
			fprintf(stderr, "[%d] upload display registration sid=%u seq=%llu failed: %s\n", getpid(),
				surface_id, (unsigned long long)reg.reserved, strerror(-ack));
		munmap(map, (size_t)len);
		upload_ack_fail++;
		budget_record(&upload_total, now_ns() - started, &registration_lock);
		return false;
	}
	upload_ack_ok++;
	budget_record(&upload_total, now_ns() - started, &registration_lock);
	munmap(map, (size_t)len);
	return true;
}

/*
 * The one frame viewer-handoff consumes: pixels, geometry and format for bgr_link_server_publish(). The image table
 * above (struct display_image_entry) says what the serving process registered; this is the CPU view of it.
 */
struct display_image {
	const void *pixels;
	uint32_t width, height, stride, format;	// format: BGR_LINK_FMT_*
};

/*
 * The image a PRESENT names, or false: a CPU-drawn surface (never registered), a ring that has gone, or an image the
 * daemon has no CPU mapping for. There is no per-client server.c table to consult: server.c's obj[] is keyed by the
 * client's own object ids, lives in the forked process serving that ring, and never learns an IOSurface id
 * (image-lookup.md). Without a registered image the framebuffer bootstrap below may still have the pixels, and the
 * answer stays BGR_DISPLAY_UNKNOWN.
 */
/* Why a PRESENT found no image: the present's key/geometry/format/seed against the entry's (first 12 only). */
static void display_lookup_log(const struct bgr_display_present *p, const char *why,
			       const struct display_image_entry *e)
{
	static int n;

	if (n++ >= 12)
		return;
	fprintf(stderr, "beringia-gpud: display lookup miss ring=%u sid=%u (%s): present %ux%u pf=%#x bpr=%u seed=%#llx; "
		"image %s%s%ux%u pf=%#x bpr=%u seed=%#llx\n",
		p->ring, p->surface_id, why, p->width, p->height, p->pixel_format, p->bytes_per_row,
		(unsigned long long)p->seed, e ? "" : "none", e ? "" : "", e ? e->width : 0, e ? e->height : 0,
		e ? e->pixel_format : 0, e ? e->bytes_per_row : 0, (unsigned long long)(e ? e->seed : 0));
}

static bool display_lookup_image(struct display_ring *d, const struct bgr_display_present *p,
				 struct display_image *img)
{
	struct display_image_entry *e;
	const uint32_t ring = p->ring;

	/* display.h: BGR_DISPLAY_RING_NONE (0xffffffff) means the kext found no device ring for the presenting task.
	 * Do not look that up: the image table is keyed by a real ring id. (Ring ids are the host's slots,
	 * native/linux/host/gpu.c:150, 0..BERINGIA_GPU_MAX_RINGS-1.) */
	if (ring == BGR_DISPLAY_RING_NONE || ring >= BERINGIA_GPU_MAX_RINGS) {
		display_lookup_log(p, "ring none or out of range", NULL);
		return false;
	}
	e = display_image_find(ring, p->surface_id);
	if (!e || !e->shm || !e->bytes_per_row) {
		display_lookup_log(p, e ? "no shm/bpr" : "no entry", e);
		return false;		// no CPU view of the GPU image: the fb bootstrap may have the pixels
	}
	/* The registration is the image the plugin last synced. A PRESENT naming other geometry, format or seed means
	 * the surface has moved on since (a CPU draw changes the seed, t13-host.md #4): show the fb (UNKNOWN), not a
	 * stale image. A zero seed is "unknown" on either side and is not compared. */
	if (e->width != p->width || e->height != p->height || e->pixel_format != p->pixel_format ||
	    (p->bytes_per_row && e->bytes_per_row != p->bytes_per_row) ||
	    (p->seed && e->seed > p->seed)) {
		/* A greater present seed is the display locks after the plugin's own unlock (same contents);
		 * only a present older than the registered image is stale. */
		display_lookup_log(p, "geometry/format/seed", e);
		return false;
	}
	/* The CPU pool is XRGB8888 bytes only: 'BGRA' (0x42475241) is B,G,R,X in memory, the same bytes as wl_shm's
	 * XRGB8888 (beringia/link.h:104). Any other format needs a conversion this path has not got, so it is UNKNOWN. */
	if (p->pixel_format != 0x42475241u) {
		display_lookup_log(p, "pixel format not BGRA", e);
		return false;
	}
	if (p->seed && e->seed) {
		if (e->seed == p->seed)
			d->seed_eq++;
		else {
			d->seed_lt++;
			if (p->seed - e->seed > d->seed_lt_max)
				d->seed_lt_max = p->seed - e->seed;
		}
	} else {
		d->seed_none++;
	}
	img->pixels = e->shm;
	img->width = e->width;
	img->height = e->height;
	img->stride = e->bytes_per_row;
	img->format = BGR_LINK_FMT_XRGB8888;
	{
		static int dumped;
		dumped++;
		if (dumped == 1 || dumped % 8 == 0) {
			const uint8_t *q = e->shm;
			fprintf(stderr, "beringia-gpud: image #%d sid=%u seed=%#x bpr=%u first B,G,R,A: "
				"%02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x\n",
				dumped, p->surface_id, p->seed, e->bytes_per_row,
				q[0], q[1], q[2], q[3], q[4], q[5], q[6], q[7],
				q[8], q[9], q[10], q[11], q[12], q[13], q[14], q[15]);
		}
	}
	return true;
}

/* ---- the bootstrap frame source: the framebuffer the pipe also copied the frame into ---- */
/*
 * Until ADR 0008's per-client GPU-image table exists, a PRESENT carries only the surface id; the pipe's
 * BGR_DISPLAY_IN_FB flag says it copied the pixels into /dev/beringia-fbN, and that copy is what this reads.
 * The viewer link can then feed the native viewer while no GPU image is resolvable. It needs read access to
 * the device; when the daemon cannot open it, only GPU images are published and the viewer keeps reading the
 * framebuffer itself. BERINGIA_VIEWER_LINK_FB=0 turns this bootstrap off.
 */
static struct {
	int fd;
	const uint8_t *map;
	size_t len;
	uint32_t width, height, stride;
	bool tried, ok;
} fbsrc = { .fd = -1 };

/*
 * The framebuffer the pipe writes is a write-back mapping on this side (native/linux/host/fb.c): a mapped reader must flush the
 * lines it is about to read, as read() does, or the publish can copy a stale line. clflush/clflushopt are allowed in
 * user space; only the mapped framebuffer needs it (the GPU image is this daemon's own memory).
 */
static void fb_flush_lines(const void *p, size_t len)
{
#if defined(__x86_64__)
	const char *c = (const char *)((uintptr_t)p & ~(uintptr_t)63), *end = (const char *)p + len;

	for (; c < end; c += 64)
		__asm__ volatile("clflush %0" : "+m"(*(volatile char *)c));
	__asm__ volatile("mfence" ::: "memory");
#else
	(void)p;
	(void)len;
#endif
}

static bool display_fb_image(const struct bgr_display_present *p, struct display_image *img)
{
	/* Instance N's device is /dev/beringia-fbN with no suffix for 0 (native/linux/host/fb.c: BH_DEV_NAME("beringia-fb"),
	 * docs/adr/0009-two-instances.md:170, scripts/lib/env.sh:66,69-70); "beringia-fb0" names nothing. */
	char path[64], geom[96], fmt[16], sfx[12] = "";
	FILE *f;

	if (!fbsrc.tried) {
		fbsrc.tried = true;
		if (getenv("BERINGIA_VIEWER_LINK_FB") && !atoi(getenv("BERINGIA_VIEWER_LINK_FB")))
			return false;
		if (link_instance)
			snprintf(sfx, sizeof(sfx), "%d", link_instance);
		snprintf(geom, sizeof(geom), "/sys/class/misc/beringia-fb%s/geometry", sfx);
		f = fopen(geom, "r");
		if (!f)
			return false;
		if (fscanf(f, "%u %u %u %15s", &fbsrc.width, &fbsrc.height, &fbsrc.stride, fmt) != 4 ||
		    strcmp(fmt, "xrgb8888")) {
			fclose(f);
			return false;
		}
		fclose(f);
		snprintf(path, sizeof(path), "/dev/beringia-fb%s", sfx);
		fbsrc.fd = open(path, O_RDONLY | O_CLOEXEC);
		if (fbsrc.fd < 0) {
			fprintf(stderr, "beringia-gpud: viewer link: no %s (%s): only GPU images are published\n",
				path, strerror(errno));
			return false;
		}
		fbsrc.len = (size_t)fbsrc.stride * fbsrc.height;
		fbsrc.map = mmap(NULL, fbsrc.len, PROT_READ, MAP_SHARED, fbsrc.fd, 0);
		if (fbsrc.map == MAP_FAILED) {
			fprintf(stderr, "beringia-gpud: viewer link: mmap %s: %s\n", path, strerror(errno));
			fbsrc.map = NULL;
			close(fbsrc.fd);
			fbsrc.fd = -1;
			return false;
		}
		fbsrc.ok = true;
		fprintf(stderr, "beringia-gpud: viewer link: frames also from %s (%ux%u)\n", path, fbsrc.width,
			fbsrc.height);
	}
	if (!fbsrc.ok || !(p->flags & BGR_DISPLAY_IN_FB))
		return false;
	fb_flush_lines(fbsrc.map, fbsrc.len);
	img->pixels = fbsrc.map;
	img->width = fbsrc.width;
	img->height = fbsrc.height;
	img->stride = fbsrc.stride;
	img->format = BGR_LINK_FMT_XRGB8888;
	return true;
}

static void display_unmap(unsigned int id)
{
	struct display_ring *d = &disp[id];

	if (!d->open)
		return;
	if (d->revoked)	// on_ring_sigbus put anonymous pages there; whichever comes first, its CLOSE or the loop
		fprintf(stderr, "beringia-gpud: ring %u: display ring revoked before its close was read\n", id);
	munmap(d->base, d->ring_size);
	d->base = 0;
	d->open = 0;
}

/*
 * One whole answer, or none: a message written in part would break the framing, and waiting for room could block the
 * guest. When the answer ring is full the answer is dropped and counted; the guest's PRESENT was still consumed. The
 * ring is never rung (bgr_publish's "ring the guest" answer is ignored: display.h keeps guest_sleeping at 0).
 * The wire is display.h's: 16 bytes (proto.h xr_ans, len at offset 8: sizeof(struct bgr_display_presented) == 24)
 * then the 24-byte payload; 40 is a multiple of 8, so ring.h writes no padding. display_answer() runs as each PRESENT
 * is drained, so answers are written in PRESENT (seq) order.
 */
static void display_answer(struct display_ring *d, uint32_t status, uint32_t surface_id)
{
	struct {
		struct bgr_display_ans a;
		struct bgr_display_presented p;
	} ans;

	memset(&ans, 0, sizeof(ans));
	ans.a.op = BGR_DISPLAY_PRESENT;
	ans.a.status = status;
	ans.a.len = sizeof(ans.p);
	ans.p.seq = d->seq;
	ans.p.host_ns = status == BGR_DISPLAY_SHOWN ? now_ns() : 0;   // 0: not shown
	ans.p.surface_id = surface_id;
	if (bgr_room(&d->r) < sizeof(ans) || bgr_write(&d->r, &ans, sizeof(ans)) != sizeof(ans)) {
		d->dropped++;
		return;
	}
	bgr_publish(&d->r);
	d->answers++;
}

/* Hands one frame to the viewer link; a pool the link refuses is logged once per ring. True when the viewer took it. */
static bool display_publish(struct display_ring *d, const struct bgr_display_present *p,
			    const struct display_image *img)
{
	int r;
	uint64_t started;

	if (!disp_link)
		return false;
	started = now_ns();
	r = bgr_link_server_publish(disp_link, img->pixels, img->width, img->height, img->stride, img->format,
				    d->seq, p->vbl, p->flags);
	budget_record(&d->publish_ns, now_ns() - started, NULL);
	if (r < 0 && !d->link_bad) {
		d->link_bad = true;
		fprintf(stderr, "beringia-gpud: ring %u: viewer link: %s\n", d->id, strerror(-r));
	}
	return r == 0;
}

/*
 * BERINGIA_GPUD_PRESENT_DUMP: the registered image a PRESENT found, as a PNG named by the PRESENT's guest_ns, sid and
 * seed (or a frames.tsv line alone when it repeats the last one recorded), before it goes to the viewer (present_dump.c
 * decides the window, the rate and the cap). Unset, pdump is NULL
 * and this is one test. The geometry is the image's (display_lookup_image and display_image_relation take it from the
 * registration and have checked it is 'BGRA' and the PRESENT's).
 */
static void display_dump(const struct bgr_display_present *p, const struct display_image *img)
{
	if (pdump)
		(void)present_dump_maybe(pdump, p->guest_ns, p->surface_id, p->seed, img->pixels, img->width, img->height,
					 img->stride);
}

/*
 * Experimental single-readback path, disabled by default. A display transaction/fence covers the GPU writer, but
 * not the plugin's later asynchronous syncToIOSurface. Publishing this mapping without a CPU-flush acknowledgement
 * exposed zero, stale and partially written scanout pages (2026-12-04 visual A/B and per-page comparison).
 * BERINGIA_DISPLAY_GUEST=1 keeps the path available for a future completion protocol; the registered readback image
 * is the correct default until that acknowledgement exists.
 */
static struct {
	unsigned long long pa;
	size_t len;
	uint8_t *map;
} gsurf;

static bool display_guest_image(const struct bgr_display_present *p, struct display_image *img)
{
	size_t need = (size_t)p->bytes_per_row * p->height;

	if (!getenv("BERINGIA_DISPLAY_GUEST") || !atoi(getenv("BERINGIA_DISPLAY_GUEST")))
		return false;
	if (!p->pagelist_pa || !p->bytes_per_row || (size_t)p->pagelist_pages * 4096 < need)
		return false;
	if (!gsurf.map || gsurf.pa != p->pagelist_pa || gsurf.len < need) {
		if (gsurf.map) {
			munmap(gsurf.map, gsurf.len);
			gsurf.map = NULL;
		}
		gsurf.pa = p->pagelist_pa;
		gsurf.len = need;
		gsurf.map = gpudev_map_guest(dev, p->pagelist_pa, need);
		if (!gsurf.map) {
			static bool logged;

			if (!logged) {
				logged = true;
				fprintf(stderr, "beringia-gpud: display page list PA %#llx is not mappable; using the framebuffer\n",
				    (unsigned long long)p->pagelist_pa);
			}
			return false;
		}
	}
	img->pixels = gsurf.map;
	img->width = p->width;
	img->height = p->height;
	img->stride = p->bytes_per_row;
	img->format = BGR_LINK_FMT_XRGB8888;
	return true;
}

enum display_image_rel { DIMG_NONE, DIMG_OLDER, DIMG_EXACT, DIMG_NEWER };

/* The registered image for a PRESENT, ignoring the B7 hold. DIMG_EXACT covers the no-seed comparison (either side
 * zero) as well as equal seeds; visible says whether the hold has expired. */
static enum display_image_rel display_image_relation(const struct bgr_display_present *p,
						     struct display_image *img, bool *visible)
{
	struct display_image_entry *e = display_image_find(p->ring, p->surface_id);

	if (!e || !e->shm || !e->bytes_per_row)
		return DIMG_NONE;
	if (e->width != p->width || e->height != p->height || e->pixel_format != p->pixel_format ||
	    (p->bytes_per_row && e->bytes_per_row != p->bytes_per_row) || p->pixel_format != 0x42475241u)
		return DIMG_NONE;
	*visible = !e->visible_at_ns || e->visible_at_ns <= now_ns();
	img->pixels = e->shm;
	img->width = e->width;
	img->height = e->height;
	img->stride = e->bytes_per_row;
	img->format = BGR_LINK_FMT_XRGB8888;
	if (!p->seed || !e->seed ||
	    (p->seed >= e->seed && (uint64_t)(p->seed - e->seed) <= display_pending_seed_delta()))
		return DIMG_EXACT;
	return e->seed < p->seed ? DIMG_OLDER : DIMG_NEWER;
}

/* Resolve the one held PRESENT at this ring's head. True when it was answered (the parser may continue). Commit=false
 * is the deadline/settle pass; commit=true is the registration pass, which the drop fault ignores. */
static bool display_pending_resolve(struct display_ring *d, bool commit)
{
	struct display_image img;
	bool visible;
	enum display_image_rel rel;
	uint64_t now;

	if (!d->pending)
		return false;
	if (commit) {
		const char *fault = getenv("BERINGIA_DISPLAY_PENDING_FAULT");

		if (fault && !strcmp(fault, "drop"))
			return false;
	}
	now = now_ns();
	d->seq = d->pending_seq;
	rel = display_image_relation(&d->pending_p, &img, &visible);
	if (rel == DIMG_EXACT && visible) {
		display_dump(&d->pending_p, &img);
		if (display_publish(d, &d->pending_p, &img)) {
			d->shown++;
			d->pending_shown++;
			display_answer(d, BGR_DISPLAY_SHOWN, d->pending_p.surface_id);
		} else {
			d->unknown++;
			display_answer(d, BGR_DISPLAY_UNKNOWN, d->pending_p.surface_id);
		}
		d->pending = false;
		d->phase = DISP_PAD;
		return true;
	}
	if (rel == DIMG_NEWER || now - d->pending_since_ns >= display_pending_deadline_ns()) {
		d->pending_dropped++;
		display_answer(d, BGR_DISPLAY_DROPPED, d->pending_p.surface_id);
		d->pending = false;
		d->phase = DISP_PAD;
		return true;
	}
	return false;
}

static bool display_present_one(struct display_ring *d)
{
	struct bgr_display_present p;
	struct display_image img;

	memcpy(&p, d->pay, sizeof(p));
	d->sent++;
	if (display_guest_image(&p, &img)) {
		if (display_publish(d, &p, &img)) {
			d->shown++;
			display_answer(d, BGR_DISPLAY_SHOWN, p.surface_id);
			return true;
		}
	} else if (display_pending_on() && p.seed) {
		bool visible;
		enum display_image_rel rel = display_image_relation(&p, &img, &visible);

		if (rel == DIMG_EXACT && !visible) {
			d->pending = true;
			d->pending_p = p;
			d->pending_seq = d->seq;
			d->pending_since_ns = now_ns();
			d->pending_held++;
			return false;   // held: the answer waits for the visible exact image
		}
		if (rel == DIMG_NEWER) {
			d->pending_dropped++;
			display_answer(d, BGR_DISPLAY_DROPPED, p.surface_id);
			return true;
		}
		if (rel == DIMG_OLDER) {
			d->pending = true;
			d->pending_p = p;
			d->pending_seq = d->seq;
			d->pending_since_ns = now_ns();
			d->pending_held++;
			return false;   // an older image is not this frame: wait for the exact one or the deadline
		}
	}
	if (display_lookup_image(d, &p, &img)) {
		display_dump(&p, &img);
		// the GPU image goes into the viewer's pool, and only then does the answer say SHOWN
		if (display_publish(d, &p, &img)) {
			d->shown++;
			display_answer(d, BGR_DISPLAY_SHOWN, p.surface_id);
			return true;
		}
	} else if (display_fb_image(&p, &img)) {
		(void)display_publish(d, &p, &img);	// the framebuffer copy: still UNKNOWN
	}
	// Never DROPPED, which means a newer PRESENT displaced this one.
	d->unknown++;
	display_answer(d, BGR_DISPLAY_UNKNOWN, p.surface_id);
	return true;
}

static bool display_present(struct display_ring *d)
{
	const struct bgr_display_present *p = (const struct bgr_display_present *)d->pay;
	uint64_t started = now_ns(), done;
	bool anchor = started >= d->anchor_at;

	if (anchor)
		d->anchor_at = started + 1000000000ull;
	if (d->have_seq) {
		if (d->seq == d->last_seq)
			d->seq_repeats++;
		else if (d->seq < d->last_seq)
			d->seq_out_of_order++;
		else if (d->seq > d->last_seq + 1) {
			d->seq_gaps += d->seq - d->last_seq - 1;
			d->seq_gap_events++;
		}
	}
	d->last_seq = d->seq;
	d->have_seq = true;
	bool answered = display_present_one(d);
	done = now_ns();
	budget_record(&d->process_ns, done - started, NULL);
	if (anchor) {
		fprintf(stderr,
			"[%d] FRAME ring=%u seq=%llu sid=%u seed=%#x guest_ns=%llu recv_ns=%llu done_ns=%llu "
			"sent=%llu answers=%llu shown=%llu unknown=%llu dropped=%llu bad=%llu "
			"seq_gaps=%llu seq_gap_events=%llu seq_repeats=%llu seq_out_of_order=%llu "
			"pending_held=%llu pending_shown=%llu pending_dropped=%llu\n",
			getpid(), d->id, (unsigned long long)d->seq, p->surface_id, p->seed,
			(unsigned long long)p->guest_ns, (unsigned long long)started, (unsigned long long)done,
			(unsigned long long)d->sent, (unsigned long long)d->answers,
			(unsigned long long)d->shown, (unsigned long long)d->unknown,
			(unsigned long long)d->dropped, (unsigned long long)d->bad,
			(unsigned long long)d->seq_gaps, (unsigned long long)d->seq_gap_events,
			(unsigned long long)d->seq_repeats, (unsigned long long)d->seq_out_of_order,
			(unsigned long long)d->pending_held, (unsigned long long)d->pending_shown,
			(unsigned long long)d->pending_dropped);
	}
	return answered;
}

/* Takes what the guest produced, without ever waiting for room to answer. Nonzero if it took any byte. */
static int display_drain(struct display_ring *d)
{
	int did = 0;

	if (d->phase == DISP_HELD || d->revoked)
		return 0;
	for (;;) {
		uint64_t avail = bgr_avail(&d->r), take;

		if (!avail)
			break;
		if (d->phase == DISP_HDR) {
			/* display.h: 24 bytes (proto.h xr_hdr), the payload length at offset 8, the message padded with
			 * ring.h's rule (pad = -len & 7) */
			take = sizeof(d->hdr) - d->hgot;
			if (take > avail)
				take = avail;
			bgr_copy_from(&d->r, d->hdr + d->hgot, d->r.in_pos, take);
			d->hgot += (unsigned int)take;
			d->r.in_pos += take;
			if (d->hgot == sizeof(d->hdr)) {
				struct bgr_display_hdr h;

				memcpy(&h, d->hdr, sizeof(h));
				d->seq = h.seq;
				d->left = h.len;
				d->pgot = 0;
				d->pad = (unsigned int)(-h.len & 7);
				d->present = h.op == BGR_DISPLAY_PRESENT && h.version == BGR_DISPLAY_VERSION &&
					     h.len == sizeof(struct bgr_display_present);
				if (h.op != BGR_DISPLAY_PRESENT || !d->present)
					d->bad++;
				d->phase = d->left ? DISP_PAY : DISP_PAD;
			}
		} else if (d->phase == DISP_PAY) {
			uint64_t npay = 0;

			take = d->left < avail ? d->left : avail;
			if (d->present) {
				npay = sizeof(d->pay) - d->pgot;
				if (npay > take)
					npay = take;
				bgr_copy_from(&d->r, d->pay + d->pgot, d->r.in_pos, npay);
				d->pgot += (unsigned int)npay;
			}
			d->left -= take;
			d->r.in_pos += take;
			if (!d->left) {
				if (d->present && !display_present(d)) {
					d->phase = DISP_HELD;
					did = 1;
					break;
				}
				d->phase = DISP_PAD;
			}
		} else {
			take = d->pad < avail ? d->pad : avail;
			d->pad -= (unsigned int)take;
			d->r.in_pos += take;
			if (!d->pad) {
				d->phase = DISP_HDR;
				d->hgot = 0;
			}
		}
		did = 1;
	}
	bgr_consumed(&d->r);    // publishes the tail; its "ring the guest" answer is ignored: this ring is never rung
	if (d->r.broken)
		d->bad++;
	return did;
}

static int display_stats(const struct display_ring *d, char *buf, size_t size)
{
	return snprintf(buf, size, "ring %u (display): %llu sent, %llu answers, %llu shown, %llu unknown, %llu dropped, "
			"%llu bad, %llu seq_gaps, %llu seq_gap_events, %llu seq_repeats, %llu seq_out_of_order, "
			"seed_eq %llu, seed_lt %llu (max %llu), seed_none %llu, "
			"pending_held %llu, pending_shown %llu, pending_dropped %llu",
			d->id, (unsigned long long)d->sent, (unsigned long long)d->answers,
			(unsigned long long)d->shown, (unsigned long long)d->unknown, (unsigned long long)d->dropped,
			(unsigned long long)d->bad, (unsigned long long)d->seq_gaps,
			(unsigned long long)d->seq_gap_events, (unsigned long long)d->seq_repeats,
			(unsigned long long)d->seq_out_of_order, (unsigned long long)d->seed_eq,
			(unsigned long long)d->seed_lt, (unsigned long long)d->seed_lt_max,
			(unsigned long long)d->seed_none, (unsigned long long)d->pending_held,
			(unsigned long long)d->pending_shown, (unsigned long long)d->pending_dropped);
}

static void display_open(unsigned int id, unsigned int ring_size)
{
	struct display_ring *d = &disp[id];
	void *base;
	int bell;

	if (d->open)    // the host does not reuse an id while it is mapped; do not leak it if it does
		display_unmap(id);
	memset(d, 0, sizeof(*d));
	d->display = 1;
	d->id = id;
	bell = gpudev_bell(dev, id);
	if (bell < 0) {
		fprintf(stderr, "beringia-gpud: ring %u: display ring: no doorbell: %s\n", id, strerror(errno));
		mark_dead(id, 0);
		return;
	}
	base = gpudev_map(dev, id, ring_size);
	if (!base || bgr_attach(&d->r, base, ring_size, 0)) {
		fprintf(stderr, "beringia-gpud: ring %u (%u bytes): display ring: %s\n", id, ring_size, !base ?
			"cannot map it" : "not a version 1 ring of a size T1 allows");
		if (base)
			munmap(base, ring_size);
		mark_dead(id, 0);
		return;
	}
	d->base = base;
	d->ring_size = ring_size;
	d->bell = bell;
	d->phase = DISP_HDR;
	d->open = 1;
	fprintf(stderr, "beringia-gpud: ring %u (%u bytes): display ring served here\n", id, ring_size);
}

/*
 * The capture ring's server: native/linux/host/gpu.c has checked the ring and its OPEN record announced it, so the supervisor maps
 * it, assembles its FRAME chunks with capture_surface.c, and never forks a Metal serving process for it.
 *
 * A capture message is capture.h's 24-byte header (its payload length at offset 8, which ring.h frames by), then:
 * FRAME's 96-byte descriptor and the chunk, or a HELLO/UNMAP's 16 bytes. bgr_read keeps the framing state and skips
 * each message's padding, so the phases below only track how much of the current header, descriptor, chunk or small
 * payload was taken when the ring ran dry.
 */
#define CAPTURE_POLL_MS 1       /* the supervisor's sleep bound while capture rings are open: this poll drains them;
				 * no BGR_WAIT_DATA is announced for a capture ring, so no kick is armed */
#define CAPTURE_MSG_MAX (sizeof(struct bgr_capture_frame) + (uint64_t)BGR_CAPTURE_CHUNK_MAX)

enum { CAP_HDR, CAP_DESC, CAP_CHUNK, CAP_SMALL, CAP_SKIP };

struct capture_ring {
	int open;
	volatile sig_atomic_t revoked;  // as the display ring's (on_ring_sigbus)
	unsigned int id;
	void *base;
	uint64_t ring_size;
	int bell;
	struct bgr r;
	int phase;
	unsigned int got;
	unsigned char msg[sizeof(struct bgr_capture_hdr) + sizeof(struct bgr_capture_frame)];
	struct bgr_capture_hdr h;
	struct bgr_capture_frame f;
	struct bgr_capture_unmap u;
	uint64_t skip;                  // payload bytes of an ignored message still to take
	uint64_t bad;                   // malformed messages
	unsigned char *chunk;           // this ring's chunk buffer, allocated on its first FRAME (a chunk may span drains)
};

static struct capture_ring cap[BERINGIA_GPU_MAX_RINGS];
static struct capture_registry *capture_reg;
static struct bgr_link2_server *disp_link2;     // the capture surfaces' handoff to vail-relay2
static uint64_t capture_published_frames;
static int capture_check;               // BERINGIA_CAPTURE_CHECK: log each published frame's checksum (tests)
static int capture_sink_mode;           // BERINGIA_CAPTURE_SINK: the A3 test sink instead of viewer-link v2
static int capture_link_warned;

void capture_close(unsigned int ring);

static uint64_t capture_sum(const void *p, size_t n)
{
	const unsigned char *b = p;
	uint64_t h = 1469598103934665603ull;

	while (n--) {
		h ^= *b++;
		h *= 1099511628211ull;
	}
	return h;
}

/* The first-frame line and the BERINGIA_CAPTURE_CHECK checksum, shared by the real link and the test sink. */
static void capture_note_publish(const struct capture_frame_meta *m, const void *pixels)
{
	if (!capture_published_frames)
		fprintf(stderr, "beringia-gpud: capture: first frame surface %u frame %llu epoch %llu\n",
			m->surface_id, (unsigned long long)m->frame, (unsigned long long)m->epoch);
	capture_published_frames++;
	if (capture_check) {
		size_t len = (size_t)m->stride * m->height;

		fprintf(stderr, "beringia-gpud: capture check surface=%u frame=%llu epoch=%llu sum=%016llx len=%zu\n",
			m->surface_id, (unsigned long long)m->frame, (unsigned long long)m->epoch,
			(unsigned long long)capture_sum(pixels, len), len);
	}
}

/*
 * The product sink: hand the frame to viewer-link v2, which copies it into one of the surface's FREE slots and
 * sends FRAME to the relay. The ACK that frees the registry slot arrives later through bgr_link2_server_poll().
 * A persistent failure (both slots in flight, no room in the pool) is counted by the registry's dropped counter;
 * only a missing link is worth a line, once.
 */
static int capture_link_publish(void *ctx, const struct capture_frame_meta *m, const void *pixels)
{
	int rc;

	(void)ctx;
	capture_note_publish(m, pixels);
	if (!disp_link2) {
		if (!capture_link_warned) {
			fprintf(stderr, "beringia-gpud: capture: no viewer link v2; captured frames are dropped "
				"(start the relay, or set BERINGIA_CAPTURE_SINK=1 for a capture-only run)\n");
			capture_link_warned = 1;
		}
		return -ENOSYS;
	}
	rc = bgr_link2_server_publish(disp_link2, pixels, m);
	return rc;
}

/* The relay ACKed {surface_id, frame, epoch}: free the registry slot that frame was assembled in. */
static void capture_link_ack(void *ctx, uint32_t surface_id, uint64_t frame, uint64_t epoch)
{
	(void)ctx;
	capture_ack(capture_reg, surface_id, frame, epoch);
}

/* UNMAP or a new epoch: withdraw the surface from the relay's pool as well. */
static void capture_link_unmap(void *ctx, uint32_t surface_id, uint64_t epoch)
{
	(void)ctx;
	if (disp_link2)
		bgr_link2_server_unmap(disp_link2, surface_id, epoch);
}

/*
 * The A3 sink, kept for capture-only tests (BERINGIA_CAPTURE_SINK=1) such as capture-agent, which has no relay: record that the
 * frame reached the assembly buffer and acknowledge it immediately, so both slots do not stay busy until the 500 ms
 * stall. It must never be the default: capture-presenter's whole point is that the frames reach the relay and the presenter.
 */
static int capture_sink_publish(void *ctx, const struct capture_frame_meta *m, const void *pixels)
{
	(void)ctx;
	capture_note_publish(m, pixels);
	capture_ack(capture_reg, m->surface_id, m->frame, m->epoch);
	return 0;
}

/* Takes every whole capture message the ring holds. Nonzero if it took any byte; the caller checks r.broken. */
static int capture_drain(struct capture_ring *c)
{
	int did = 0;

	if (c->revoked)
		return 0;
	for (;;) {
		size_t k;

		switch (c->phase) {
		case CAP_HDR:
			k = bgr_read(&c->r, c->msg + c->got, sizeof(struct bgr_capture_hdr) - c->got);
			if (!k)
				goto out;
			c->got += (unsigned int)k;
			did = 1;
			if (c->got < sizeof(struct bgr_capture_hdr))
				break;
			memcpy(&c->h, c->msg, sizeof(c->h));
			c->got = 0;
			if (c->h.version != BGR_CAPTURE_VERSION || c->h.len > CAPTURE_MSG_MAX) {
				c->bad++;
				if (c->h.len > CAPTURE_MSG_MAX) {
					fprintf(stderr, "beringia-gpud: ring %u: capture message of %llu bytes: the ring is dead\n",
						c->id, (unsigned long long)c->h.len);
					c->r.broken = 1;
					goto out;
				}
				c->skip = c->h.len;
				c->phase = CAP_SKIP;
				break;
			}
			switch (c->h.op) {
			case BGR_CAPTURE_OP_FRAME:
				if (c->h.len < sizeof(struct bgr_capture_frame)) {
					c->bad++;
					c->skip = c->h.len;
					c->phase = CAP_SKIP;
				} else {
					c->phase = CAP_DESC;
				}
				break;
			case BGR_CAPTURE_OP_HELLO:
			case BGR_CAPTURE_OP_UNMAP:
				if (c->h.len != sizeof(struct bgr_capture_unmap)) {
					c->bad++;
					c->skip = c->h.len;
					c->phase = CAP_SKIP;
				} else {
					c->phase = CAP_SMALL;
				}
				break;
			default:
				c->bad++;
				c->skip = c->h.len;
				c->phase = CAP_SKIP;
				break;
			}
			break;
		case CAP_DESC:
			k = bgr_read(&c->r, c->msg + sizeof(struct bgr_capture_hdr) + c->got,
				     sizeof(struct bgr_capture_frame) - c->got);
			if (!k)
				goto out;
			c->got += (unsigned int)k;
			did = 1;
			if (c->got < sizeof(struct bgr_capture_frame))
				break;
			if (bgr_capture_parse(c->msg, sizeof(c->msg), &c->f)) {
				c->bad++;
				c->skip = c->h.len - sizeof(struct bgr_capture_frame);
				c->got = 0;
				c->phase = CAP_SKIP;
				break;
			}
			c->got = 0;
			c->phase = CAP_CHUNK;
			break;
		case CAP_CHUNK:
			/* A chunk can span drains, so its bytes must stay in this ring's own buffer: another ring's drain must
			 * never write where this one will append. Allocated on the first FRAME, not as static BSS. */
			if (!c->chunk) {
				c->chunk = malloc(BGR_CAPTURE_CHUNK_MAX);
				if (!c->chunk) {
					fprintf(stderr, "beringia-gpud: ring %u: capture chunk buffer: out of memory\n", c->id);
					c->r.broken = 1;
					goto out;
				}
			}
			k = bgr_read(&c->r, c->chunk + c->got, c->f.len - c->got);
			if (!k)
				goto out;
			c->got += (unsigned int)k;
			did = 1;
			if (c->got < c->f.len)
				break;
			if (capture_reg)
				capture_frame_chunk(capture_reg, c->id, &c->f, c->chunk);
			c->got = 0;
			c->phase = CAP_HDR;
			break;
		case CAP_SMALL:
			k = bgr_read(&c->r, &c->u, sizeof(c->u) - c->got);
			if (!k)
				goto out;
			c->got += (unsigned int)k;
			did = 1;
			if (c->got < sizeof(c->u))
				break;
			if (c->h.op == BGR_CAPTURE_OP_UNMAP && capture_reg)
				capture_surface_unmap(capture_reg, c->u.surface_id, c->u.epoch);
			c->got = 0;
			c->phase = CAP_HDR;
			break;
		default:                /* CAP_SKIP */
			if (!c->skip) {
				c->got = 0;
				c->phase = CAP_HDR;
				break;
			}
			k = bgr_read(&c->r, &c->u, c->skip < sizeof(c->u) ? (size_t)c->skip : sizeof(c->u));
			if (!k)
				goto out;
			c->skip -= k;
			did = 1;
			if (!c->skip) {
				c->got = 0;
				c->phase = CAP_HDR;
			}
			break;
		}
	}
out:
	bgr_consumed(&c->r);
	return did;
}

int capture_open(unsigned int ring, uint64_t ring_size)
{
	struct capture_ring *c;
	void *base;
	int bell;

	if (ring >= BERINGIA_GPU_MAX_RINGS)
		return -1;
	if (cap[ring].open)
		capture_close(ring);
	c = &cap[ring];
	if (!capture_reg) {
		struct capture_ops ops = {
			.publish = capture_sink_mode ? capture_sink_publish : capture_link_publish,
			.unmap = capture_link_unmap,
			.ctx = NULL,
		};

		capture_reg = capture_registry_new(&ops);
		if (!capture_reg) {
			fprintf(stderr, "beringia-gpud: ring %u: capture registry: out of memory\n", ring);
			return -1;
		}
	}
	memset(c, 0, sizeof(*c));
	c->id = ring;
	c->bell = -1;
	bell = gpudev_bell(dev, ring);
	if (bell < 0) {
		fprintf(stderr, "beringia-gpud: ring %u: capture ring: no doorbell: %s\n", ring, strerror(errno));
		return -1;
	}
	base = gpudev_map(dev, ring, ring_size);
	if (!base || bgr_attach(&c->r, base, ring_size, 0)) {
		fprintf(stderr, "beringia-gpud: ring %u (%llu bytes): capture ring: %s\n", ring,
			(unsigned long long)ring_size,
			!base ? "cannot map it" : "not a version 1 ring of a size T1 allows");
		if (base)
			munmap(base, ring_size);
		return -1;
	}
	c->base = base;
	c->ring_size = ring_size;
	c->bell = bell;
	c->phase = CAP_HDR;
	c->open = 1;
	fprintf(stderr,
	    "beringia-gpud: ring %u (%llu bytes): capture ring open (served by this process, no Metal process)\n",
	    ring, (unsigned long long)ring_size);
	return 0;
}

void capture_close(unsigned int ring)
{
	struct capture_ring *c;

	if (ring >= BERINGIA_GPU_MAX_RINGS || !cap[ring].open)
		return;
	c = &cap[ring];
	if (capture_reg)
		capture_ring_unmap(capture_reg, ring);  // its surfaces are not published again
	if (c->revoked)
		fprintf(stderr, "beringia-gpud: ring %u: capture ring revoked before its close was read\n", ring);
	munmap(c->base, c->ring_size);
	free(c->chunk);
	if (c->bad)
		fprintf(stderr, "beringia-gpud: ring %u: capture ring closed (%llu malformed messages)\n", ring,
			(unsigned long long)c->bad);
	else
		fprintf(stderr, "beringia-gpud: ring %u: capture ring closed\n", ring);
	memset(c, 0, sizeof(*c));
}

/* ---- the warm process (the header comment) ---- */

static Xm2vDevice *warm_device;         // a warm process's device, until its first device_open takes it
static struct {
	pid_t pid;                      // the warm process, or 0
	int ctl;                        // the supervisor's end of its socket, or -1
	unsigned int failures;          // warm processes that died before a ring
	bool off;
} warm = { 0, -1, 0, false };

struct warm_msg {
	unsigned int id, ring_size, nfds;       // nfds: gpudev_ring_fds's, then the image channel's
};

Xm2vDevice *gpud_warm_take(void)
{
	Xm2vDevice *d = warm_device;

	warm_device = 0;
	return d;
}

// What a forked serving process drops of the supervisor's: its signalfd, display and capture rings, image channels
static void serving_child_cleanup(int sfd)
{
	close(sfd);
	for (unsigned int i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		if (disp[i].open)
			munmap(disp[i].base, disp[i].ring_size);
		if (cap[i].open)
			munmap(cap[i].base, cap[i].ring_size);
		if (kid[i].img_fd >= 0)
			close(kid[i].img_fd);
	}
	bgr_link_server_child(disp_link);
	bgr_link2_server_child(disp_link2);
}

/* The first ring a daemon serves is WindowServer's (macOS opens it before any application's): its warm process keeps
 * the journal of the D3D12 pipeline states it makes and, before its ring comes, makes again those the journal holds
 * from the boots before (DZN_PSO_JOURNAL and DZN_PSO_PREWARM, patches/mesa-dzn/0002). The driver compiles a state
 * again in every process and keeps nothing between processes, and those compiles were 1.75-2.0 s of WindowServer's
 * first frames at boot; made while it boots, a state its client asks for is there. Only that process: the journal
 * stays WindowServer's own, and the other warm processes do not each compile every application's pipelines.
 * BERINGIA_GPUD_PIPELINES=0 turns it off. */
static void warm_pipelines(void)
{
	static char journal[4096];
	const char *off = getenv("BERINGIA_GPUD_PIPELINES");

	unsetenv("DZN_PSO_PREWARM");
	unsetenv("DZN_PSO_JOURNAL");
	if (!cache || (off && !atoi(off)) ||
	    snprintf(journal, sizeof(journal), "%s.d3d12-pipelines", cache) >= (int)sizeof(journal))
		return;
	setenv("DZN_PSO_JOURNAL", journal, 1);
	setenv("DZN_PSO_PREWARM", "1", 1);
}

static void warm_start(int sfd)
{
	static unsigned started;
	bool first;
	int sv[2];
	pid_t p;

	if (warm.off || warm.pid)
		return;
	first = started++ == 0;
	if (socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, sv)) {
		fprintf(stderr, "beringia-gpud: no warm process: %s\n", strerror(errno));
		warm.off = true;
		return;
	}
	p = fork();
	if (p == 0) {
		struct warm_msg m;
		int fds[GPUDEV_RING_FDS + 1];
		union {
			char buf[CMSG_SPACE(sizeof(fds))];
			struct cmsghdr align;
		} cbuf;
		struct iovec iov = { &m, sizeof(m) };
		struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = cbuf.buf,
				     .msg_controllen = sizeof(cbuf.buf) };
		struct cmsghdr *cm;
		ssize_t n;

		prctl(PR_SET_PDEATHSIG, SIGKILL);
		if (getppid() != supervisor)
			_exit(0);
		close(sv[0]);
		serving_child_cleanup(sfd);
		gpudev_spare(dev);
		if (first)
			warm_pipelines();
		else {
			unsetenv("DZN_PSO_PREWARM");
			unsetenv("DZN_PSO_JOURNAL");
		}
		warm_device = gpud_bridge_device_open(loader, icd, cache);
		do
			n = recvmsg(sv[1], &mh, MSG_CMSG_CLOEXEC);
		while (n < 0 && errno == EINTR);
		if (n != (ssize_t)sizeof(m))
			_exit(0);       // the supervisor ended, or let this process go
		cm = CMSG_FIRSTHDR(&mh);
		if (!cm || cm->cmsg_level != SOL_SOCKET || cm->cmsg_type != SCM_RIGHTS || m.nfds < 2 ||
		    m.nfds > GPUDEV_RING_FDS + 1 || cm->cmsg_len != CMSG_LEN(m.nfds * sizeof(int)))
			_exit(1);
		memcpy(fds, CMSG_DATA(cm), m.nfds * sizeof(int));
		close(sv[1]);
		gpudev_ring_adopt(dev, m.id, fds, (int)m.nfds - 1);
		image_pub_fd = fds[m.nfds - 1];
		serve_ring(m.id, m.ring_size);
	}
	close(sv[1]);
	if (p < 0) {
		fprintf(stderr, "beringia-gpud: no warm process: fork: %s\n", strerror(errno));
		close(sv[0]);
		warm.off = true;
		return;
	}
	warm.pid = p;
	warm.ctl = sv[0];
}

// Ring id to the warm process: 1 when it has it (it is then the ring's serving process), else 0
static int warm_hand(unsigned int id, unsigned int ring_size)
{
	int fds[GPUDEV_RING_FDS + 1], n;
	union {
		char buf[CMSG_SPACE(sizeof(fds))];
		struct cmsghdr align;
	} cbuf;
	struct warm_msg m = { id, ring_size, 0 };
	struct iovec iov = { &m, sizeof(m) };
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = cbuf.buf };
	struct cmsghdr *cm;

	if (!warm.pid || image_pub_fd < 0 || (n = gpudev_ring_fds(dev, id, fds)) < 0)
		return 0;
	fds[n++] = image_pub_fd;
	m.nfds = (unsigned int)n;
	mh.msg_controllen = CMSG_SPACE(n * sizeof(int));
	memset(cbuf.buf, 0, sizeof(cbuf.buf));
	cm = CMSG_FIRSTHDR(&mh);
	cm->cmsg_level = SOL_SOCKET;
	cm->cmsg_type = SCM_RIGHTS;
	cm->cmsg_len = CMSG_LEN(n * sizeof(int));
	memcpy(CMSG_DATA(cm), fds, n * sizeof(int));
	if (sendmsg(warm.ctl, &mh, MSG_NOSIGNAL) != (ssize_t)sizeof(m))
		return 0;
	return 1;
}

static void reap(void)
{
	pid_t p;
	int st;

	while ((p = waitpid(-1, &st, WNOHANG)) > 0) {
		unsigned int id;

		if (warm.pid && p == warm.pid) {        // died before a ring: forked again by the loop, three times
			warm.pid = 0;
			close(warm.ctl);
			warm.ctl = -1;
			if (++warm.failures >= 3)
				warm.off = true;
			fprintf(stderr, "beringia-gpud: the warm process %d ended before a ring (%s %d)%s\n", p,
				WIFSIGNALED(st) ? "signal" : "status", WIFSIGNALED(st) ? WTERMSIG(st) : WEXITSTATUS(st),
				warm.off ? "; serving processes are forked per ring from now on" : "");
			continue;
		}

		for (id = 0; id < BERINGIA_GPU_MAX_RINGS && kid[id].pid != p; id++)
			;
		if (id == BERINGIA_GPU_MAX_RINGS)
			continue;
		kid[id].pid = 0;
		if (kid[id].img_fd >= 0) {
			close(kid[id].img_fd);          // its images cannot be shown any more
			kid[id].img_fd = -1;
		}
		display_images_drop_ring(id);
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
		mark_dead(id, 1);
	}
}

static void on_record(const struct beringia_gpu_rec *rec, int sfd)
{
	unsigned int id = rec->id;
	bool warmed = false;
	pid_t p;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return;
	switch (rec->type) {
	case BERINGIA_GPU_REC_OPEN:
		if (rec->flags & BERINGIA_GPU_OPEN_CAPTURE) {	// the capture agent's ring: served here, not forked
			if (disp[id].display) {	// the host does not reuse an id while it is mapped
				display_unmap(id);
				disp[id].display = 0;
			}
			if (kid[id].pid) {
				fprintf(stderr, "beringia-gpud: ring %u opened as capture while process %d serves it\n", id,
					kid[id].pid);
				kill(kid[id].pid, SIGKILL);
				waitpid(kid[id].pid, 0, 0);
				kid[id].pid = 0;
				if (kid[id].img_fd >= 0) {
					close(kid[id].img_fd);
					kid[id].img_fd = -1;
				}
				display_images_drop_ring(id);
			}
			if (capture_open(id, rec->ring_size))
				mark_dead(id, 1);
			break;
		}
		if (cap[id].open)	// a Metal or display ring with a capture ring's id
			capture_close(id);
		if (rec->flags & BERINGIA_GPU_OPEN_DISPLAY) {	// the display pipe's ring: served here, not forked
			if (kid[id].pid) {
				fprintf(stderr, "beringia-gpud: ring %u opened as display while process %d serves it\n", id,
					kid[id].pid);
				kill(kid[id].pid, SIGKILL);
				waitpid(kid[id].pid, 0, 0);
				kid[id].pid = 0;
			}
			if (kid[id].img_fd >= 0) {	// a display ring names images; it registers none
				close(kid[id].img_fd);
				kid[id].img_fd = -1;
			}
			display_images_drop_ring(id);
			display_open(id, rec->ring_size);
			break;
		}
		if (disp[id].display) {	// a Metal ring with the id a closed display ring had
			display_unmap(id);
			disp[id].display = 0;
		}
		if (kid[id].pid) {	// the host does not reuse an id while it is mapped: an older process is still going
			fprintf(stderr, "beringia-gpud: ring %u opened again while process %d serves it\n", id, kid[id].pid);
			kill(kid[id].pid, SIGKILL);
			waitpid(kid[id].pid, 0, 0);
			kid[id].pid = 0;
			if (kid[id].img_fd >= 0) {	// that process's registrations are not this ring's any more
				close(kid[id].img_fd);
				kid[id].img_fd = -1;
			}
			display_images_drop_ring(id);
		}
		if (gpudev_bell(dev, id) < 0) {	// made before the fork, so that the process inherits it
			fprintf(stderr, "beringia-gpud: ring %u: no doorbell: %s\n", id, strerror(errno));
			mark_dead(id, 1);
			return;
		}
		{
			int sv[2];

			if (!socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, sv)) {
				kid[id].img_fd = sv[0];         // the supervisor's end
				image_pub_fd = sv[1];           // the child's
			} else {
				image_pub_fd = -1;
				fprintf(stderr, "beringia-gpud: ring %u: image channel: %s\n", id, strerror(errno));
			}
		}
		if (warm_hand(id, rec->ring_size)) {      // the warm process serves it: its device is open already
			warmed = true;
			p = warm.pid;
			warm.pid = 0;
			close(warm.ctl);
			warm.ctl = -1;
		} else {
			p = fork();
			if (p == 0) {
				// the supervisor's display and capture rings and image channels are its own: a Metal process
				// inherits them
				serving_child_cleanup(sfd);
				serve_ring(id, rec->ring_size);
			}
		}
		if (image_pub_fd >= 0) {        // only the child keeps the write end
			close(image_pub_fd);
			image_pub_fd = -1;
		}
		if (p < 0) {
			fprintf(stderr, "beringia-gpud: ring %u: fork: %s\n", id, strerror(errno));
			if (kid[id].img_fd >= 0) {
				close(kid[id].img_fd);
				kid[id].img_fd = -1;
			}
			mark_dead(id, 1);
			return;
		}
		kid[id].pid = p;
		kid[id].closing = false;
		fprintf(stderr, "beringia-gpud: ring %u (%u bytes): process %d%s\n", id, rec->ring_size, p,
			warmed ? " (warm)" : "");
		warm_start(sfd);        // the next ring's
		break;
	case BERINGIA_GPU_REC_CLOSE:
		if (cap[id].open) {	// the supervisor's own: unmap first, then let the host close it
			capture_close(id);
			if (gpudev_closed(dev, id))
				fprintf(stderr, "beringia-gpud: ring %u: confirming the close: %s\n", id, strerror(errno));
			else
				fprintf(stderr, "beringia-gpud: ring %u closed\n", id);
			break;
		}
		if (disp[id].display) {	// the supervisor's own: unmap first, then let the host close it
			display_unmap(id);
			disp[id].display = 0;
			if (gpudev_closed(dev, id))
				fprintf(stderr, "beringia-gpud: ring %u: confirming the close: %s\n", id, strerror(errno));
			else
				fprintf(stderr, "beringia-gpud: ring %u closed\n", id);
			break;
		}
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

/*
 * A ring the supervisor serves itself (display, capture) can be taken back before its CLOSE is read: bh_gpu_reset
 * revokes every ring at once when the loader unloads (native/linux/host/gpu.c, README.md), and a close the daemon has not confirmed
 * is revoked after 1 s. The next touch of the ring's pages is then SIGBUS (native/linux/host/gpu.c, gpu_fault), and it ended the
 * daemon at the end of display acceptance and T12 trial runs: bgr_sleep_end on the display ring, right after the poll that the CLOSE
 * records woke (four core dumps of 2026-12-07 read, of the ten in WSL's crash folder). The handler puts anonymous pages
 * where the ring was mapped, so that the access completes on memory nobody shares, and marks the ring revoked; the loop
 * then neither drains nor waits on it, and unmaps it once it has read the CLOSE that came with the revocation. A fault
 * outside these rings is not the host's revocation: the default action, as before.
 */
static void on_ring_sigbus(int sig, siginfo_t *si, void *ctx)
{
	uintptr_t a = (uintptr_t)si->si_addr;

	(void)ctx;
	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
		void *base = 0;
		uint64_t size = 0;
		volatile sig_atomic_t *mark = 0;

		if (disp[id].open && a - (uintptr_t)disp[id].base < disp[id].ring_size) {
			base = disp[id].base;
			size = disp[id].ring_size;
			mark = &disp[id].revoked;
		} else if (cap[id].open && a - (uintptr_t)cap[id].base < cap[id].ring_size) {
			base = cap[id].base;
			size = cap[id].ring_size;
			mark = &cap[id].revoked;
		}
		if (!base)
			continue;
		// mmap is a plain system call here (not on POSIX's async-signal-safe list, but it takes no lock of libc's)
		if (mmap(base, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0) == MAP_FAILED)
			break;
		*mark = 1;
		return;
	}
	signal(sig, SIG_DFL);	// the access faults again and the process ends with SIGBUS
}

// SIGTERM or SIGINT: the serving processes end first and are reaped, so that once this process is gone nothing of the
// daemon holds the device (it may be opened by one process at a time) and a new daemon can start at once
static int shutdown_rings(void)
{
	unsigned int n = 0, d = 0;

	if (warm.pid) {
		kill(warm.pid, SIGKILL);
		waitpid(warm.pid, 0, 0);
		warm.pid = 0;
	}

	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
		if (kid[id].pid) {
			kill(kid[id].pid, SIGKILL);
			waitpid(kid[id].pid, 0, 0);
			kid[id].pid = 0;
			n++;
		}
	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
		if (kid[id].img_fd >= 0) {
			close(kid[id].img_fd);
			kid[id].img_fd = -1;
		}
		display_images_drop_ring(id);
	}
	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
		if (disp[id].open) {
			display_unmap(id);	// the device's release marks the ring DEAD; this ring is never rung
			d++;
		}
	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
		if (cap[id].open) {
			capture_close(id);
			d++;
		}
	if (capture_reg) {
		capture_registry_free(capture_reg);
		capture_reg = NULL;
	}
	bgr_link_server_destroy(disp_link);	// BYE to the viewers, socket unlinked, pool closed
	disp_link = 0;
	bgr_link2_server_destroy(disp_link2);	// BYE to the relay, socket unlinked, pool closed
	disp_link2 = 0;
	fprintf(stderr, "beringia-gpud: stopped (%u serving processes, %u supervisor-served rings ended)\n", n, d);
	return 0;
}

/*
 * The viewer-link v2 socket. WSLg's system distribution runs the relay and shares /mnt/wslg, so that is the first
 * choice; the v1 convention's directory (viewer_link.h) is the fallback on a machine without WSLg, with viewer2.sock
 * as the name so it never collides with v1's viewer.sock. $BERINGIA_VIEWER_LINK2_SOCK overrides both (tests).
 */
static int link2_socket_path(char *buf, size_t len, int instance)
{
	const char *env = getenv("BERINGIA_VIEWER_LINK2_SOCK");
	char name[64];
	int n;

	if (env && *env) {
		n = snprintf(buf, len, "%s", env);
		return n >= 0 && (size_t)n < len ? 0 : -ENAMETOOLONG;
	}
	if (instance)
		snprintf(name, sizeof(name), "beringia-vail2-%d.sock", instance);
	else
		snprintf(name, sizeof(name), "beringia-vail2.sock");
	if (access("/mnt/wslg", W_OK) == 0) {
		n = snprintf(buf, len, "/mnt/wslg/%s", name);
		return n >= 0 && (size_t)n < len ? 0 : -ENAMETOOLONG;
	}
	{
		char v1[108], v2[64];
		const char *slash;
		size_t dirlen;

		if (bgr_link_socket_path(v1, sizeof(v1), instance, geteuid(), 1) < 0)
			return -ENOENT;
		slash = strrchr(v1, '/');
		dirlen = slash ? (size_t)(slash - v1) : 0;
		if (instance)
			snprintf(v2, sizeof(v2), "viewer2%d.sock", instance);
		else
			snprintf(v2, sizeof(v2), "viewer2.sock");
		n = snprintf(buf, len, "%.*s/%s", (int)dirlen, v1, v2);
		return n >= 0 && (size_t)n < len ? 0 : -ENAMETOOLONG;
	}
}

static int supervise(const char *spec)
{
	char err[256];
	sigset_t chld;
	int sfd;
	uint64_t disp_stats_at;

	if (!getuid() || !geteuid())
		fprintf(stderr, "beringia-gpud: warning: running as root; it needs no privilege\n");
	for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
		kid[id].img_fd = -1;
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
	{
		struct sigaction sa = { 0 };

		sa.sa_sigaction = on_ring_sigbus;
		sa.sa_flags = SA_SIGINFO;
		sigemptyset(&sa.sa_mask);
		sigaction(SIGBUS, &sa, 0);
	}
	fprintf(stderr, "beringia-gpud: rings of %s, %s, spin %llu us\n", spec, icd,
		(unsigned long long)bgr_io_spin_ns() / 1000);
	// The presented frames' handoff to the native viewer: one socket per instance. Off with
	// BERINGIA_VIEWER_LINK=0 (tests of the ring alone).
	if (!getenv("BERINGIA_VIEWER_LINK") || atoi(getenv("BERINGIA_VIEWER_LINK"))) {
		char lpath[108], lerr[160];

		if (bgr_link_socket_path(lpath, sizeof(lpath), link_instance, geteuid(), 1) == 0) {
			disp_link = bgr_link_server_create(lpath, geteuid(), lerr, sizeof(lerr));
			if (disp_link)
				fprintf(stderr, "beringia-gpud: viewer link on %s\n", lpath);
			else
				fprintf(stderr, "beringia-gpud: viewer link off: %s\n", lerr);
		} else {
			fprintf(stderr, "beringia-gpud: viewer link off: no socket directory for uid %u\n",
				(unsigned int)geteuid());
		}
	}
	// The capture surfaces' handoff to vail-relay2. Off with BERINGIA_VIEWER_LINK2=0; the A3 test sink
	// (BERINGIA_CAPTURE_SINK=1) has no relay to hand anything to, so it does not create the socket.
	if (capture_sink_mode) {
		fprintf(stderr, "beringia-gpud: viewer link v2 off: BERINGIA_CAPTURE_SINK=1\n");
	} else if (!getenv("BERINGIA_VIEWER_LINK2") || atoi(getenv("BERINGIA_VIEWER_LINK2"))) {
		char l2path[108], l2err[160];

		if (link2_socket_path(l2path, sizeof(l2path), link_instance) == 0) {
			disp_link2 = bgr_link2_server_create(l2path, geteuid(), l2err, sizeof(l2err));
			if (disp_link2) {
				bgr_link2_server_set_ack_cb(disp_link2, capture_link_ack, NULL);
				fprintf(stderr, "beringia-gpud: viewer link v2 READY path=%s\n", l2path);
			} else {
				fprintf(stderr, "beringia-gpud: viewer link v2 off: %s\n", l2err);
			}
		} else {
			fprintf(stderr, "beringia-gpud: viewer link v2 off: no socket path for uid %u\n",
				(unsigned int)geteuid());
		}
	}
	pdump = present_dump_from_env();	// NULL unless BERINGIA_GPUD_PRESENT_DUMP is set
	warm.off = getenv("BERINGIA_GPUD_WARM") && !atoi(getenv("BERINGIA_GPUD_WARM"));
	warm_start(sfd);
	disp_stats_at = now_ms() + DISPLAY_STATS_MS;
	for (;;) {
		struct beringia_gpu_rec rec;
		struct signalfd_siginfo si;
		int r, timeout = -1, nfds, pending = 0, any = 0;
		unsigned int pfid[2 * BERINGIA_GPU_MAX_RINGS];
		unsigned char pfkind[2 * BERINGIA_GPU_MAX_RINGS];       /* 0: a display ring's bell, 1: an image channel,
									 * 2: a capture ring's bell */
		struct pollfd pf[2 + 2 * BERINGIA_GPU_MAX_RINGS + 1 + BGR_LINK_MAX_CLIENTS];
		int link_base, link_n;
		uint64_t now;

		while ((r = gpudev_next(dev, &rec)) > 0)
			on_record(&rec, sfd);
		if (r < 0) {
			fprintf(stderr, "beringia-gpud: the device failed: %s\n", strerror(-r));
			bgr_link_server_destroy(disp_link);	// the socket goes with the daemon
			disp_link = 0;
			bgr_link2_server_destroy(disp_link2);
			disp_link2 = 0;
			return 1;	// the serving processes die with this one
		}
		while (read(sfd, &si, sizeof(si)) == sizeof(si))
			if (si.ssi_signo != SIGCHLD)
				return shutdown_rings();
		reap();
		warm_start(sfd);        // one that ended before a ring
		// Rings the host took back before their CLOSE came (on_ring_sigbus): no longer served; the CLOSE confirms
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
			if (disp[id].open && disp[id].revoked)
				display_unmap(id);
			if (cap[id].open && cap[id].revoked)
				capture_close(id);
		}

		// Registrations that arrived since the last poll: a PRESENT that names one is not a miss
		bool got_reg = false;
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (kid[id].img_fd >= 0) {
				display_image_recv(id, kid[id].img_fd);
				got_reg = true;
			}

		// The display rings are the supervisor's own: take what the guest produced, never waiting for room to answer
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
			if (!disp[id].open)
				continue;
			display_drain(&disp[id]);
			// A commit this loop may complete the held PRESENT; the second pass applies the deadline even when a
			// commit was seen (display_pending_resolve's drop fault ignores only the commit pass).
			if (disp[id].pending) {
				if (display_pending_resolve(&disp[id], got_reg))
					display_drain(&disp[id]);
				if (disp[id].pending && display_pending_resolve(&disp[id], false))
					display_drain(&disp[id]);
			}
			if (disp[id].r.broken) {
				fprintf(stderr, "beringia-gpud: ring %u: display ring: the other side's counter is out of range: "
					"the ring is dead\n", id);
				display_unmap(id);
				mark_dead(id, 0);
			}
		}

		// The relay's HELLOs, ACKs and hangups: poll before draining the capture rings so an ACK frees a
		// registry slot before a new frame is refused. 0 ms here; the loop's own timeout is CAPTURE_POLL_MS
		// while a capture ring is open, so this runs at that cadence, and a FRAME published later in this
		// pass still reaches a viewer accepted now.
		if (disp_link2)
			(void)bgr_link2_server_poll(disp_link2, 0);

		// The capture rings too, drained by this loop's CAPTURE_POLL_MS bound alone: a capture ring is never
		// announced as BGR_WAIT_DATA, so the producer's kick is not armed; capture_tick then turns a presenter
		// that stopped acknowledging into STALLED.
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
			if (!cap[id].open)
				continue;
			capture_drain(&cap[id]);
			if (cap[id].r.broken) {
				fprintf(stderr, "beringia-gpud: ring %u: capture ring: the ring is dead\n", id);
				capture_close(id);
				mark_dead(id, 0);
			}
		}
		if (capture_reg)
			capture_tick(capture_reg, now_ns());

		now = now_ms();
		if (now >= disp_stats_at) {
			for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
				if (disp[id].open) {
					char b[384];

					display_stats(&disp[id], b, sizeof(b));
					fprintf(stderr, "[%d] %s\n", getpid(), b);
					budget_report(&disp[id].process_ns, "display_process", b, sizeof(b), NULL);
					fprintf(stderr, "[%d] %s\n", getpid(), b);
					budget_report(&disp[id].publish_ns, "viewer_publish", b, sizeof(b), NULL);
					fprintf(stderr, "[%d] %s\n", getpid(), b);
				}
			if (disp_link) {
				char b[256];

				bgr_link_server_stats(disp_link, b, sizeof(b));
				fprintf(stderr, "[%d] %s\n", getpid(), b);
			}
			if (capture_reg) {
				struct capture_stats cs;
				char b[160];

				capture_stats(capture_reg, &cs);
				snprintf(b, sizeof(b),
					 "CAPTURE surfaces=%llu dropped=%llu partial=%llu stalled=%llu acks=%llu",
					 (unsigned long long)cs.surfaces, (unsigned long long)cs.dropped,
					 (unsigned long long)cs.partial, (unsigned long long)cs.stalled,
					 (unsigned long long)cs.acks);
				fprintf(stderr, "[%d] %s\n", getpid(), b);
			}
			if (disp_link2) {
				struct bgr_link2_stats ls;
				char b[256];

				bgr_link2_server_stats(disp_link2, &ls);
				snprintf(b, sizeof(b),
					 "VIEWER_LINK2 clients=%llu surfaces=%llu publishes=%llu dropped=%llu acks=%llu "
					 "ignored_acks=%llu denied=%llu pool_bytes=%llu",
					 (unsigned long long)ls.clients, (unsigned long long)ls.surfaces,
					 (unsigned long long)ls.publishes, (unsigned long long)ls.dropped,
					 (unsigned long long)ls.acks, (unsigned long long)ls.ignored_acks,
					 (unsigned long long)ls.denied, (unsigned long long)ls.pool_bytes);
				fprintf(stderr, "[%d] %s\n", getpid(), b);
			}
			disp_stats_at = now + DISPLAY_STATS_MS;
		}
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (disp[id].open || cap[id].open)
				any++;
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
		if (any && disp_stats_at > now && (timeout < 0 || disp_stats_at - now < (uint64_t)timeout))
			timeout = (int)(disp_stats_at - now);
		{
			uint64_t pnow = now_ns();
			bool cap_any = false;

			for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++) {
				uint64_t deadline, left;
				int left_ms;

				if (!disp[id].open || !disp[id].pending)
					continue;
				deadline = disp[id].pending_since_ns + display_pending_deadline_ns();
				left = deadline > pnow ? deadline - pnow : 0;
				left_ms = (int)((left + 999999) / 1000000);
				if (timeout < 0 || left_ms < timeout)
					timeout = left_ms;
			}
			/* Capture rings are drained by this poll bound: the daemon never announces BGR_WAIT_DATA for
			 * one, so no kick wakes this loop. Never sleep longer than CAPTURE_POLL_MS while a capture
			 * ring is open, or nothing would read the ring and capture_tick would not run. */
			for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
				if (cap[id].open) {
					cap_any = true;
					break;
				}
			if (cap_any && (timeout < 0 || timeout > CAPTURE_POLL_MS))
				timeout = CAPTURE_POLL_MS;
		}

		// Say that a display ring's consumer sleeps before checking again, so that the guest's producer rings its
		// doorbell (ring.h); waking clears it. Data that is already there means not sleeping yet.
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (disp[id].open && !disp[id].revoked) {
				bgr_sleep_begin(&disp[id].r, BGR_WAIT_DATA);
				if (bgr_peek_data(&disp[id].r))
					pending = 1;
			}
		if (pending) {
			for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
				if (disp[id].open && !disp[id].revoked)
					bgr_sleep_end(&disp[id].r, BGR_WAIT_DATA);
			continue;	// read it before sleeping
		}

		pf[0] = (struct pollfd){ gpudev_fd(dev), POLLIN, 0 };
		pf[1] = (struct pollfd){ sfd, POLLIN, 0 };
		nfds = 2;
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (disp[id].open) {
				pfid[nfds - 2] = id;
				pfkind[nfds - 2] = 0;
				pf[nfds++] = (struct pollfd){ disp[id].bell, POLLIN, 0 };
			}
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (cap[id].open) {
				pfid[nfds - 2] = id;
				pfkind[nfds - 2] = 2;
				pf[nfds++] = (struct pollfd){ cap[id].bell, POLLIN, 0 };
			}
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (kid[id].img_fd >= 0) {
				pfid[nfds - 2] = id;
				pfkind[nfds - 2] = 1;
				pf[nfds++] = (struct pollfd){ kid[id].img_fd, POLLIN, 0 };
			}
		link_base = nfds;
		link_n = bgr_link_server_pollfds(disp_link, pf + nfds, (int)(sizeof(pf) / sizeof(pf[0])) - nfds);
		nfds += link_n;
		poll(pf, nfds, timeout);
		for (unsigned int id = 0; id < BERINGIA_GPU_MAX_RINGS; id++)
			if (disp[id].open && !disp[id].revoked)
				bgr_sleep_end(&disp[id].r, BGR_WAIT_DATA);
		for (int i = 2; i < link_base; i++)
			if (pf[i].revents && pfkind[i - 2] == 1) {	// registrations first: a PRESENT of the same loop can name one
				display_image_recv(pfid[i - 2], pf[i].fd);
				pf[i].revents = 0;		// handled; the ring pass below must not read the bell twice
			}
		for (int i = 2; i < link_base; i++)
			if (pf[i].revents) {
				uint64_t v;

				while (read(pf[i].fd, &v, sizeof(v)) == sizeof(v))
					;
				if (pfkind[i - 2] == 2) {
					if (cap[pfid[i - 2]].open)
						capture_drain(&cap[pfid[i - 2]]);
				} else if (disp[pfid[i - 2]].open) {
					display_drain(&disp[pfid[i - 2]]);
				}
			}
		if (link_n)
			bgr_link_server_polled(disp_link, pf + link_base, link_n);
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
		/* The host module names instance N's device BH_DEV_NAME("beringia-gpu"): /dev/beringia-gpu for instance 0,
		 * /dev/beringia-gpuN from 1 on (native/linux/host/include/beringia/gpu_dev.h:4-5, docs/adr/0009-two-instances.md:170,
		 * scripts/lib/env.sh:66,72). Appending "0" would open a device no module creates. */
		if (n)
			snprintf(path, sizeof(path), "%s%ld", BERINGIA_GPU_DEVICE, n);
		else
			snprintf(path, sizeof(path), "%s", BERINGIA_GPU_DEVICE);
		spec = path;
	}
	link_instance = inst && *inst ? (int)strtol(inst, 0, 10) : 0;
	loader = argv[optind];
	icd = argv[optind + 1];
	if (getenv("BERINGIA_GPUD_ICD") && *getenv("BERINGIA_GPUD_ICD"))	// debugging: another driver
		icd = getenv("BERINGIA_GPUD_ICD");
	if (argc - optind > 2)
		cache = argv[optind + 2];
	stats = getenv("XM2V_STATS") != 0;
	capture_check = getenv("BERINGIA_CAPTURE_CHECK") != 0;
	capture_sink_mode = getenv("BERINGIA_CAPTURE_SINK") && atoi(getenv("BERINGIA_CAPTURE_SINK"));
	return supervise(spec);
}
