/* SPDX-License-Identifier: MIT */
/*
 * The capture ring's producer (guest agent) and parser (gpud): capture.h's messages in a ring.h ring.
 *
 * bgr_capture_send splits one frame into chunks of at most max_chunk bytes, writes each as a 24 + 96 + chunk
 * message, and publishes after every write that made progress. bgr_write accepts fewer bytes than offered and
 * publishes nothing, so without the publish the reader of a 64 KiB ring would never see the first fill and the
 * sender would wait forever; when a message is not done and the ring has no room, the caller's wait() runs and the
 * write is retried. Padding is written the same way. A message is only complete for the host once its payload and
 * padding are written, and one message is exactly one chunk, so an interrupted send leaves the host's reader
 * mid-message rather than with a complete-looking message; the caller closes the ring after -EPIPE or -ETIMEDOUT.
 *
 * deadline_ns is an absolute CLOCK_MONOTONIC time in nanoseconds (0: no deadline); when it passes while waiting,
 * the send returns -ETIMEDOUT. A ring the other side broke (struct bgr.broken) returns -EPIPE. Either leaves the
 * ring mid-message, so the caller must close the ring rather than keep using it.
 */
#ifndef BERINGIA_GPU_CAPTURE_RING_H
#define BERINGIA_GPU_CAPTURE_RING_H

#include <stddef.h>
#include <stdint.h>
#include "beringia/capture.h"
#include "beringia/ring.h"

/* Number of chunks a total-byte frame needs with max_chunk (0 for an empty frame); -EINVAL if max_chunk is 0 or
 * larger than BGR_CAPTURE_CHUNK_MAX, or if the count does not fit an int. */
int bgr_capture_chunk_count(uint64_t total, uint32_t max_chunk);

/* Parses one FRAME message's 24-byte header and 96-byte descriptor from msg (len bytes available, at least 120;
 * the chunk follows outside this call). Returns 0 or -EINVAL: bad op or version, hdr.len != 96 + frame.len, a
 * chunk length outside 1..BGR_CAPTURE_CHUNK_MAX, or offset/len outside total_len. Never reads past len. */
int bgr_capture_parse(const void *msg, size_t len, struct bgr_capture_frame *out);

/* Sends one frame (meta and len bytes of pixels) as chunks of at most max_chunk bytes. wait (optional) is called
 * with cb->ctx whenever the ring is full. kick (optional) is called with cb->ctx after a publish that found the
 * consumer waiting for data (bgr_publish's answer), for a consumer that announces BGR_WAIT_DATA; gpud's capture
 * supervisor does not, so for a capture ring this callback is never invoked and the 1 ms poll is the working
 * mechanism. The hook is kept as reserved/defensive plumbing (and exercised by capture_ring_test's simulated
 * waiter). cb may be NULL. Returns 0, -EINVAL (bad arguments), -EPIPE or -ETIMEDOUT. */
struct bgr_capture_callbacks {
	void (*wait)(void *ctx);
	void (*kick)(void *ctx);
	void *ctx;
};

int bgr_capture_send(struct bgr *ring, const struct capture_frame_meta *m, const void *pixels, size_t len,
		     uint32_t max_chunk, uint64_t deadline_ns, const struct bgr_capture_callbacks *cb);

#endif /* BERINGIA_GPU_CAPTURE_RING_H */
