/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * beringia-gpud's side of /dev/beringia-gpu (native/linux/host/gpu.c, native/linux/host/include/beringia/gpu_dev.h), and a stand-in for it on a
 * unix socket that needs no host module (spec "loop:PATH"; loopclient.c is the client's half). The daemon sees the same
 * thing either way:
 *
 * - records: OPEN {id, ring_size, flags} when the guest registered a ring (flags: struct beringia_gpu_open's,
 *   BERINGIA_GPU_OPEN_DISPLAY for the display pipe's ring, native/linux/host/include/beringia/gpu_dev.h), CLOSE {id} when it
 *   closes it (or its process died); gpudev_fd() is readable while one waits;
 * - gpudev_map(): the ring's pages, shared with the guest;
 * - gpudev_bell(): an eventfd that the guest's doorbell for that ring makes readable;
 * - gpudev_kick(): ring the guest;
 * - gpudev_closed(): the ring's client is gone from the daemon, and its mapping too.
 *
 * With the loopback device the daemon also plays the host's part: it marks a closed ring CLOSED, and its own death
 * reaches the client as a hang-up of the socket (the host marks every ring DEAD). Its OPEN record carries the open's
 * flags (struct beringia_gpu_open's, as native/linux/host/gpu.c's does), and an unknown flag is refused with -EINVAL, as the host
 * refuses it.
 */
#ifndef BERINGIA_GPUDEV_H
#define BERINGIA_GPUDEV_H

#include <stddef.h>
#include "beringia/gpu_dev.h"

struct gpudev;

struct gpudev *gpudev_open(const char *spec, char *err, size_t errlen);
int gpudev_fd(struct gpudev *d);
/* The next record: 1, 0 when none waits, -errno when the device failed. */
int gpudev_next(struct gpudev *d, struct beringia_gpu_rec *rec);
/* len bytes of ring id from its start (its ring_size, or 4096 for the header alone); NULL on failure. */
void *gpudev_map(struct gpudev *d, unsigned int id, size_t len);
/* len bytes of the guest's physical range pa (a display PRESENT's phys), read-only; NULL on failure (the loopback
 * device has no guest RAM). */
void *gpudev_map_guest(struct gpudev *d, unsigned long long pa, size_t len);
int gpudev_bell(struct gpudev *d, unsigned int id);
int gpudev_kick(struct gpudev *d, unsigned int id);
int gpudev_closed(struct gpudev *d, unsigned int id);
/* In the process forked to serve ring id: let go of everything that belongs to the others and to the records. */
void gpudev_child(struct gpudev *d, unsigned int id);
// A serving process forked before its ring is known (beringia-gpud's warm process): gpudev_spare drops every ring's
// descriptors (and the loopback's socket and epoll), keeping the device; gpudev_ring_fds lists what a serving
// process needs of ring id (the device: its eventfd; the loopback: its memfd and both eventfds), at most
// GPUDEV_RING_FDS, -1 when it lacks one; gpudev_ring_adopt takes them in the warm process, in the same order.
#define GPUDEV_RING_FDS 3
void gpudev_spare(struct gpudev *d);
int gpudev_ring_fds(struct gpudev *d, unsigned int id, int *fds);
void gpudev_ring_adopt(struct gpudev *d, unsigned int id, const int *fds, int n);

/* ---- the loopback device's messages (SOCK_SEQPACKET) ---- */

enum {
	GPULOOP_OPEN = 1,       /* client: ring_size, flags; with the ring's memfd and the eventfd that rings the client */
	GPULOOP_CLOSE = 2,      /* client: the client closes its ring */
	GPULOOP_OPENED = 3,     /* device: id, status; with the eventfd that rings the daemon */
	GPULOOP_CLOSED = 4,     /* device: the ring is closed */
};

struct gpuloop_msg {
	unsigned int type;
	unsigned int id;
	unsigned int ring_size;
	int status;
	unsigned int flags;     /* GPULOOP_OPEN: struct beringia_gpu_open's flags; otherwise 0 */
};

#endif
