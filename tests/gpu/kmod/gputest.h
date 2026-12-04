/* SPDX-License-Identifier: MIT */
/*
 * The stand-in for the guest's end of a remote Metal device's ring (tests/gpu/kmod/gputest.c), as the loopback client
 * (gpu/remote/loopclient.c, XM2V_RING=dev:PATH) uses it. One ring per open file:
 * - GPUTEST_IOC_OPEN: make a ring of data_size and register it as BERINGIA_CALL_GPU_OPEN does; id and ring_size out.
 * - mmap(2) at offset 0, ring_size bytes, shared: the ring.
 * - GPUTEST_IOC_KICK: BERINGIA_CALL_GPU_KICK; -1 with errno ENODEV once the ring is dead.
 * - poll(2), read(2) of 8 bytes: the device events (bit 0) raised since this file last read; write(2) of 8 bytes wakes
 *   this file's own pollers.
 * - close(2), or the process's death: BERINGIA_CALL_GPU_CLOSE, as the kext's clientDied.
 */
#ifndef BERINGIA_GPUTEST_H
#define BERINGIA_GPUTEST_H

#include <linux/ioctl.h>

#define GPUTEST_GUEST_DEVICE    "/dev/beringia-gpu9-guest"

struct gputest_open {
	unsigned int data_size;     /* in */
	unsigned int ring_size;     /* out */
	unsigned int id;            /* out */
	int status;                 /* out: bh_gpu_open's result */
	unsigned int flags;         /* in: struct beringia_gpu_open's flags (BERINGIA_GPU_OPEN_DISPLAY, _CAPTURE) */
};

#define GPUTEST_IOC_OPEN        _IOWR(0xbf, 1, struct gputest_open)
#define GPUTEST_IOC_KICK        _IO(0xbf, 2)

#endif
