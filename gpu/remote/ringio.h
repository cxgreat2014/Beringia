/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * Blocking reads and writes of a stage 1 ring (ring.h) for Linux user space: beringia-gpud on the host's side and the
 * loopback client on the guest's. A side spins for spin_ns when it runs out of work, then sleeps on an eventfd that
 * the other side's doorbell makes readable (on the host's side: /dev/beringia-gpu's BERINGIA_GPU_IOC_EVENTFD, or the
 * loopback device's; on the guest's: the loopback device). Up to two threads sleep at once (one reading, one writing,
 * each holding its own lock); whichever sleeps first polls the eventfd and wakes the other on every doorbell.
 */
#ifndef BERINGIA_GPU_RINGIO_H
#define BERINGIA_GPU_RINGIO_H

#include <pthread.h>
#include <stdint.h>
#include <sys/types.h>
#include "beringia/ring.h"

struct bgr_io {
	struct bgr r;
	int guest;              /* which side this is */
	int bell;               /* eventfd: readable after the other side rang */
	int watch;              /* -1, or an fd whose hang-up means the other side is gone (the loopback device) */
	int (*kick)(struct bgr_io *io);         /* ring the other side; 0 or -1 */
	void *ctx;
	uint64_t spin_ns;
	volatile int gone;      /* the ring was found closed, dead or broken: every call fails from now on */
	pthread_mutex_t rd_mu, wr_mu, bell_mu;
	pthread_cond_t bell_cv;
	int bell_owner;
	/* counters (relaxed; for statistics) */
	unsigned long kicks, sleeps, room_sleeps, data_sleeps, wakeups, idle_wakeups, bytes_in, bytes_out;
};

/* The spin time from BERINGIA_GPU_SPIN_US (default 50 us). */
uint64_t bgr_io_spin_ns(void);

/* Attach to the ring mapped at base; 0, or -1 if its header is not T1's. bell, watch and kick as above. */
int bgr_io_init(struct bgr_io *io, void *base, uint64_t ring_size, int guest, int bell, int watch,
		int (*kick)(struct bgr_io *), void *ctx);

/* At least one byte of the message stream (at most n), waiting as long as it takes; 0 once the ring is closed, dead
 * or broken. */
ssize_t bgr_io_read(struct bgr_io *io, void *p, size_t n);
/* All n bytes, waiting for room as long as it takes; published once the stream is between two messages (or the ring
 * is full). n, or -1 (errno EPIPE) once the ring is closed, dead or broken. */
ssize_t bgr_io_write(struct bgr_io *io, const void *p, size_t n);
/* Mark the ring unusable (and, on the host's side, DEAD) and wake the sleepers. */
void bgr_io_fail(struct bgr_io *io, const char *why);
/* One line of counters. */
int bgr_io_stats(struct bgr_io *io, char *buf, size_t size);

#endif
