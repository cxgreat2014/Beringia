/* SPDX-License-Identifier: MIT */
/*
 * /dev/beringia-gpu (native/linux/host/gpu.c) as Linux user space sees it: the device beringia-gpud (crates/gpud) opens to serve the
 * hosted kernel's remote Metal devices (ADR 0008, stage 1). One open file at a time. Instance N >= 1's is
 * /dev/beringia-gpuN (docs/adr/0009-two-instances.md).
 *
 * - read(2) returns whole records, oldest first: OPEN when the guest registered a ring (BERINGIA_CALL_GPU_OPEN), with
 *   the ring's size and the open's flags (BERINGIA_GPU_OPEN_DISPLAY: the display pipe's ring); CLOSE
 *   when it closes one (BERINGIA_CALL_GPU_CLOSE, or the process that had it died), KICK when the guest rang a ring
 *   that has no eventfd (one record per ring, however many kicks). -EAGAIN when there is none and the file is
 *   O_NONBLOCK; otherwise it waits.
 * - poll(2): POLLIN while a record waits.
 * - mmap(2) at offset id * BERINGIA_GPU_RING_STRIDE, from there at most ring_size bytes, shared: that ring. The pages
 *   are filled on fault, write-back, and taken back when the ring is revoked (SIGBUS after that).
 * - BERINGIA_GPU_IOC_EVENTFD: from now on the guest's kicks of that ring signal this eventfd instead of making KICK
 *   records, so the process serving the ring wakes without a hop through the one that reads the records. fd -1
 *   takes it back.
 * - BERINGIA_GPU_IOC_KICK: ring the guest (device event bit 0, which makes the kext look at its rings).
 * - BERINGIA_GPU_IOC_CLOSED: the daemon dropped that ring's client and unmapped it, after a CLOSE record (or to end a
 *   ring whose serving process died). The host takes its mappings back and marks the ring CLOSED.
 * - When the file is released (the daemon exited or died), every ring is marked DEAD and the guest is rung.
 */
#ifndef BERINGIA_GPU_DEV_H
#define BERINGIA_GPU_DEV_H

#include <linux/ioctl.h>

#define BERINGIA_GPU_DEVICE         "/dev/beringia-gpu"
/* mmap offset of ring id (ADR 0008): its rings never overlap in the file's offsets, the largest (data_size 4 MiB) being
 * 8 MiB + 4 KiB, so that revoking one takes back nothing of another */
#define BERINGIA_GPU_RING_STRIDE    (16ull << 20)
/* The host's ring-id range: a ring's id is its slot here, 0..BERINGIA_GPU_MAX_RINGS-1. abi.h does not carry the
 * number (a ring id is opaque to the guest); the kext repeats it as kMaxRings and the daemon indexes by it. */
#define BERINGIA_GPU_MAX_RINGS      64

enum beringia_gpu_rec_type {
	BERINGIA_GPU_REC_OPEN = 1,
	BERINGIA_GPU_REC_CLOSE = 2,
	BERINGIA_GPU_REC_KICK = 3,
};

struct beringia_gpu_rec {
	unsigned int type;          /* enum beringia_gpu_rec_type */
	unsigned int id;
	unsigned int ring_size;     /* OPEN: the ring's size (4096 + 2 * data_size); otherwise 0 */
	unsigned int flags;         /* OPEN: struct beringia_gpu_open's flags (BERINGIA_GPU_OPEN_DISPLAY, _CAPTURE) */
};
#ifdef __cplusplus
static_assert(sizeof(struct beringia_gpu_rec) == 16, "read(2) returns one whole record");
#else
_Static_assert(sizeof(struct beringia_gpu_rec) == 16, "read(2) returns one whole record");
#endif

struct beringia_gpu_eventfd {
	unsigned int id;
	int fd;                     /* an eventfd, or -1 */
};

#define BERINGIA_GPU_IOC_MAGIC      0xbe
#define BERINGIA_GPU_IOC_KICK       _IO(BERINGIA_GPU_IOC_MAGIC, 1)      /* arg: id */
#define BERINGIA_GPU_IOC_CLOSED     _IO(BERINGIA_GPU_IOC_MAGIC, 2)      /* arg: id */
#define BERINGIA_GPU_IOC_EVENTFD    _IOW(BERINGIA_GPU_IOC_MAGIC, 3, struct beringia_gpu_eventfd)

#endif /* BERINGIA_GPU_DEV_H */
