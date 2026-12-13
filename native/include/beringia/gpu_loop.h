/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * beringia-gpud's loopback device: a stand-in for /dev/beringia-gpu (gpu_dev.h) on a unix socket that needs no host
 * module (the daemon's device spec "loop:PATH"; crates/gpud/src/device.rs serves it, crates/gpud/src/loopdev.rs and
 * the C test programs in crates/gpud-loopclient/tests/c are its clients). One SOCK_SEQPACKET connection per ring: the
 * client sends OPEN with the ring's memfd and the eventfd that rings it, the device answers OPENED with the eventfd
 * that rings the daemon; CLOSE and CLOSED end the ring. The device plays the host's part too: it marks a closed ring
 * CLOSED, its death reaches the client as a hang-up, and it refuses an unknown open flag with -EINVAL, as the host does.
 */
#ifndef BERINGIA_GPU_LOOP_H
#define BERINGIA_GPU_LOOP_H

#include <stdint.h>

#define GPULOOP_OPEN	1u	/* client: ring_size, flags; with the ring's memfd and the eventfd that rings the client */
#define GPULOOP_CLOSE	2u	/* client: the client closes its ring */
#define GPULOOP_OPENED	3u	/* device: id, status; with the eventfd that rings the daemon */
#define GPULOOP_CLOSED	4u	/* device: the ring is closed */

struct gpuloop_msg {
	uint32_t type;		/* GPULOOP_* */
	uint32_t id;
	uint32_t ring_size;
	int32_t status;
	uint32_t flags;		/* GPULOOP_OPEN: struct beringia_gpu_open's flags; otherwise 0 */
};

#endif /* BERINGIA_GPU_LOOP_H */
