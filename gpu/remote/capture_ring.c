// SPDX-License-Identifier: MIT
/* The Route C capture ring's producer and parser (capture_ring.h). */
#include <errno.h>
#include <string.h>
#include <time.h>
#include "capture_ring.h"

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

int bgr_capture_chunk_count(uint64_t total, uint32_t max_chunk)
{
	uint64_t n;

	if (!max_chunk || max_chunk > BGR_CAPTURE_CHUNK_MAX)
		return -EINVAL;
	n = total / max_chunk + (total % max_chunk != 0);
	if (n > 0x7fffffffu)
		return -EINVAL;
	return (int)n;
}

int bgr_capture_parse(const void *msg, size_t len, struct bgr_capture_frame *out)
{
	struct bgr_capture_hdr h;
	struct bgr_capture_frame f;

	if (!msg || !out || len < sizeof(h) + sizeof(f))
		return -EINVAL;
	memcpy(&h, msg, sizeof(h));
	memcpy(&f, (const unsigned char *)msg + sizeof(h), sizeof(f));
	if (h.op != BGR_CAPTURE_OP_FRAME || h.version != BGR_CAPTURE_VERSION)
		return -EINVAL;
	if (h.len != sizeof(f) + (uint64_t)f.len)
		return -EINVAL;
	if (f.len == 0 || f.len > BGR_CAPTURE_CHUNK_MAX)
		return -EINVAL;
	if (f.offset > f.total_len || (uint64_t)f.len > f.total_len - f.offset)
		return -EINVAL;
	*out = f;
	return 0;
}

/*
 * Writes one message's bytes and the padding that follows it, publishing after every write that made progress.
 * bgr_write's return value counts source bytes only, so progress is out_pos: it also moves for padding written
 * when n is already 0. bgr_publish answers whether the consumer announced it was waiting for data; that is the
 * one moment a doorbell is useful, so kick (when the caller has one) rings it then.
 */
static int write_all(struct bgr *ring, const void *src, size_t n, uint64_t deadline_ns,
		     const struct bgr_capture_callbacks *cb)
{
	const unsigned char *p = src;

	for (;;) {
		uint64_t before = ring->out_pos;
		size_t k = bgr_write(ring, p, n);

		if (ring->out_pos != before) {
			p += k;
			n -= k;
			if (bgr_publish(ring) && cb && cb->kick)
				cb->kick(cb->ctx);
		}
		if (!n && !bgr_pad_pending(ring))
			return 0;
		if (ring->broken)
			return -EPIPE;
		if (deadline_ns && now_ns() >= deadline_ns)
			return -ETIMEDOUT;
		if (cb && cb->wait)
			cb->wait(cb->ctx);
	}
}

int bgr_capture_send(struct bgr *ring, const struct capture_frame_meta *m, const void *pixels, size_t len,
		     uint32_t max_chunk, uint64_t deadline_ns, const struct bgr_capture_callbacks *cb)
{
	struct {
		struct bgr_capture_hdr h;
		struct bgr_capture_frame f;
	} msg;
	size_t off, chunk;
	uint64_t seq;
	int rc;

	if (!ring || !m || !len || (!pixels && len))
		return -EINVAL;
	if (bgr_capture_chunk_count(len, max_chunk) < 0)
		return -EINVAL;

	memset(&msg, 0, sizeof(msg));
	msg.h.op = BGR_CAPTURE_OP_FRAME;
	msg.h.version = BGR_CAPTURE_VERSION;
	msg.f.meta = *m;
	msg.f.total_len = len;
	msg.f.flags = 0;

	for (seq = 0, off = 0; off < len; seq++, off += chunk) {
		chunk = len - off < max_chunk ? len - off : max_chunk;
		msg.h.len = sizeof(msg.f) + chunk;
		msg.h.seq = seq;
		msg.f.offset = off;
		msg.f.len = (uint32_t)chunk;
		if ((rc = write_all(ring, &msg, sizeof(msg), deadline_ns, cb)))
			return rc;
		if ((rc = write_all(ring, (const unsigned char *)pixels + off, chunk, deadline_ns, cb)))
			return rc;
	}
	return 0;
}
