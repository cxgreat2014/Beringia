// SPDX-License-Identifier: GPL-2.0-or-later
// Blocking reads and writes of a stage 1 ring for Linux user space (ringio.h).
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include "ringio.h"

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

uint64_t bgr_io_spin_ns(void)
{
	const char *e = getenv("BERINGIA_GPU_SPIN_US");

	return (e && *e ? strtoull(e, 0, 10) : 50) * 1000;
}

int bgr_io_init(struct bgr_io *io, void *base, uint64_t ring_size, int guest, int bell, int watch,
		int (*kick)(struct bgr_io *), void *ctx)
{
	memset(io, 0, sizeof(*io));
	if (bgr_attach(&io->r, base, ring_size, guest))
		return -1;
	io->guest = guest;
	io->bell = bell;
	io->watch = watch;
	io->kick = kick;
	io->ctx = ctx;
	io->spin_ns = bgr_io_spin_ns();
	pthread_mutex_init(&io->rd_mu, 0);
	pthread_mutex_init(&io->wr_mu, 0);
	pthread_mutex_init(&io->bell_mu, 0);
	pthread_cond_init(&io->bell_cv, 0);
	return 0;
}

static void wake_own(struct bgr_io *io)
{
	uint64_t one = 1;

	if (write(io->bell, &one, sizeof(one)) < 0 && errno != EAGAIN)
		perror("ring: waking the sleepers");
}

void bgr_io_fail(struct bgr_io *io, const char *why)
{
	if (!io->gone && why)
		fprintf(stderr, "[%d] ring: %s\n", getpid(), why);
	io->gone = 1;
	if (!io->guest) {	// T1: a broken ring is the host's to mark DEAD; the guest then stops using it
		__atomic_store_n(&io->r.h->state, BERINGIA_GPU_DEAD, __ATOMIC_RELEASE);
		__atomic_thread_fence(__ATOMIC_SEQ_CST);
		io->kick(io);
	}
	wake_own(io);
}

// Whether the ring may still be used: open, not broken, not found gone
static int usable(struct bgr_io *io)
{
	if (io->gone)
		return 0;
	if (io->r.broken) {
		bgr_io_fail(io, "the other side's counter is out of range: the ring is broken");
		return 0;
	}
	if (bgr_state(&io->r) != BERINGIA_GPU_OPEN_STATE) {
		io->gone = 1;
		wake_own(io);
		return 0;
	}
	return 1;
}

static void do_kick(struct bgr_io *io)
{
	__atomic_fetch_add(&io->kicks, 1, __ATOMIC_RELAXED);
	if (io->kick(io) < 0) {	// the device says the ring is dead
		io->gone = 1;
		wake_own(io);
	}
}

static int ready(struct bgr_io *io, unsigned int what)
{
	return what == BGR_WAIT_DATA ? bgr_peek_data(&io->r) : bgr_peek_room(&io->r);
}

// Spin for spin_ns: nonzero as soon as there is something to do (or the ring changed state)
static int spin(struct bgr_io *io, unsigned int what)
{
	uint64_t t0;

	if (!io->spin_ns)
		return 0;
	t0 = now_ns();
	do {
		for (int i = 0; i < 64; i++) {
			if (ready(io, what))
				return 1;
			__builtin_ia32_pause();
		}
		if (io->gone || bgr_state(&io->r) != BERINGIA_GPU_OPEN_STATE)
			return 1;
	} while (now_ns() - t0 < io->spin_ns);
	return 0;
}

// Sleep until `what` is ready or the ring is unusable. The first sleeper polls the eventfd (and the watched fd), and
// wakes the other one after each doorbell, so that neither misses one the other's poll took.
static void sleep_for(struct bgr_io *io, unsigned int what)
{
	pthread_mutex_lock(&io->bell_mu);
	bgr_sleep_begin(&io->r, what);
	__atomic_fetch_add(&io->sleeps, 1, __ATOMIC_RELAXED);
	if (what == BGR_WAIT_SPACE)	// a writer that filled the ring: the other side has not taken what is there
		__atomic_fetch_add(&io->room_sleeps, 1, __ATOMIC_RELAXED);
	else
		__atomic_fetch_add(&io->data_sleeps, 1, __ATOMIC_RELAXED);
	while (usable(io) && !ready(io, what)) {
		if (io->bell_owner) {
			pthread_cond_wait(&io->bell_cv, &io->bell_mu);
			continue;
		}
		io->bell_owner = 1;
		pthread_mutex_unlock(&io->bell_mu);
		struct pollfd pf[2] = { { io->bell, POLLIN, 0 }, { io->watch, POLLIN, 0 } };
		int n = poll(pf, io->watch >= 0 ? 2 : 1, -1);
		uint64_t v;
		if (n > 0 && pf[0].revents && read(io->bell, &v, sizeof(v)) < 0 && errno != EAGAIN)
			perror("ring: reading the doorbell");
		if (n > 0 && io->watch >= 0 && pf[1].revents) {
			// the loopback device hung up: its daemon is gone, which the host would mark on the ring
			if (io->guest)
				__atomic_store_n(&io->r.h->state, BERINGIA_GPU_DEAD, __ATOMIC_RELEASE);
			io->gone = 1;
		}
		__atomic_fetch_add(&io->wakeups, 1, __ATOMIC_RELAXED);
		pthread_mutex_lock(&io->bell_mu);
		io->bell_owner = 0;
		pthread_cond_broadcast(&io->bell_cv);
		if (!io->gone && !ready(io, what))
			__atomic_fetch_add(&io->idle_wakeups, 1, __ATOMIC_RELAXED);
	}
	bgr_sleep_end(&io->r, what);
	pthread_mutex_unlock(&io->bell_mu);
}

ssize_t bgr_io_read(struct bgr_io *io, void *p, size_t n)
{
	ssize_t got = 0;

	pthread_mutex_lock(&io->rd_mu);
	while (usable(io)) {
		size_t k = bgr_read(&io->r, p, n);

		if (bgr_consumed(&io->r))
			do_kick(io);
		if (k) {
			got = (ssize_t)k;
			break;
		}
		if (io->r.broken || spin(io, BGR_WAIT_DATA))
			continue;
		sleep_for(io, BGR_WAIT_DATA);
	}
	io->bytes_in += (unsigned long)got;
	pthread_mutex_unlock(&io->rd_mu);
	return got;
}

ssize_t bgr_io_write(struct bgr_io *io, const void *p, size_t n)
{
	size_t done = 0;
	ssize_t ret = (ssize_t)n;

	pthread_mutex_lock(&io->wr_mu);
	for (;;) {
		if (!usable(io)) {
			errno = EPIPE;
			ret = -1;
			break;
		}
		done += bgr_write(&io->r, (const unsigned char *)p + done, n - done);
		if (done == n && !bgr_pad_pending(&io->r))
			break;
		if (io->r.broken)
			continue;
		if (bgr_publish(&io->r))	// full: what is there goes now, so that the other side can take it
			do_kick(io);
		if (spin(io, BGR_WAIT_SPACE))
			continue;
		sleep_for(io, BGR_WAIT_SPACE);
	}
	if (ret >= 0 && bgr_frame_boundary(&io->r.wr) && bgr_publish(&io->r))
		do_kick(io);
	if (ret > 0)
		io->bytes_out += n;
	pthread_mutex_unlock(&io->wr_mu);
	return ret;
}

int bgr_io_stats(struct bgr_io *io, char *buf, size_t size)
{
	return snprintf(buf, size, "ring %s: %lu bytes in, %lu out, %lu doorbells rung, %lu sleeps (%lu for room), %lu wake-ups "
			"(%lu with nothing to do), spin %llu us", io->guest ? "guest" : "host", io->bytes_in, io->bytes_out,
			io->kicks, io->sleeps, io->room_sleeps, io->wakeups, io->idle_wakeups,
			(unsigned long long)io->spin_ns / 1000);
}
