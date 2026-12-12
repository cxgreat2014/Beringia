/* SPDX-License-Identifier: MIT */
/*
 * The stage 1 ring of ADR 0008 (struct beringia_gpu_ring_hdr in native/include/beringia/abi.h) as either side sees it:
 * the counters, the framing of xnulinux's proto.h messages in the two byte rings, and when to ring the other side.
 * Nothing here sleeps, allocates or calls the OS, so that beringia-gpud, the loopback client and a kext can share it;
 * ringio.c adds the spinning and sleeping for Linux user space.
 *
 * - The guest produces into the ring at 4096 (tx) and consumes from the one at 4096 + data_size (rx); the host side
 *   (beringia-gpud) the other way round.
 * - Messages go back to back, each starting 8-byte aligned: after a message whose payload length (the u64 at offset 8
 *   of its header) is not a multiple of 8, the writer adds zeros up to the next multiple of 8 and the reader skips
 *   them. Guest-to-host messages have xnulinux's 24-byte struct xr_hdr, host-to-guest ones its 16-byte struct xr_ans.
 *   bgr_read and bgr_write do this, so the bytes they move are exactly the TCP stream of stage 0.
 * - The counters only grow. A side keeps its own counters in private memory and only stores them to the ring; the
 *   other side's are loaded once per pass (acquire) and checked: head - tail > data_size is a broken ring.
 * - The *_sleeping words say why a side sleeps: BGR_WAIT_DATA, BGR_WAIT_SPACE, or both when two of its threads sleep.
 *   A producer rings, after publishing, only when the consumer's word has BGR_WAIT_DATA; a consumer rings, after
 *   storing its tail, only when the producer's word has BGR_WAIT_SPACE (ADR 0008's stage 1 interface, as amended: a
 *   single "asleep" flag left a consumer unable to tell a writer waiting for room from a reader waiting for data).
 * - Usable in Linux user space, a Linux kernel module (tests/gpu/kmod) and a kext.
 */
#ifndef BERINGIA_GPU_RING_H
#define BERINGIA_GPU_RING_H

#ifdef __KERNEL__
#include <linux/string.h>
#include <linux/types.h>
#else
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#endif
#include "beringia/abi.h"

#define BGR_WAIT_DATA   1u      /* asleep until there are bytes in the ring this side consumes */
#define BGR_WAIT_SPACE  2u      /* asleep until there is room in the ring this side produces */

#define BGR_HDR_PAGE    4096u
#define BGR_DATA_MIN    (64u << 10)
#define BGR_DATA_MAX    (4u << 20)

/* Where a direction's stream is within its messages. */
struct bgr_frame {
	uint64_t left;          /* payload bytes of the current message still to come */
	uint32_t hdr_len;       /* 24 (struct xr_hdr) or 16 (struct xr_ans) */
	uint32_t got;           /* header bytes seen; hdr_len while in the payload or the padding after it */
	uint32_t pad;           /* padding after the payload, set from the header, taken once left is 0 */
	unsigned char hdr[24];
};

struct bgr {
	struct beringia_gpu_ring_hdr *h;
	unsigned char *in, *out;        /* the byte ring this side consumes, the one it produces */
	uint64_t size;                  /* data_size, a power of two */
	volatile unsigned long long *in_head, *in_tail, *out_head, *out_tail;
	volatile unsigned int *mine, *theirs;   /* the sleeping words */
	uint64_t in_pos;                /* consumed: this side's in_tail, never read back from the ring */
	uint64_t in_pub;                /* consumed and stored to the ring */
	uint64_t out_pos;               /* written, published or not */
	uint64_t out_pub;               /* published: this side's out_head */
	struct bgr_frame rd, wr;
	int broken;                     /* the other side's counter was out of range: stop using the ring */
};

/* data_size from ring_size by T1's rule (4096 + 2 * data_size, data_size a power of two, 64 KiB to 4 MiB); 0 if the
 * size breaks it. */
static inline uint64_t bgr_data_size(uint64_t ring_size)
{
	uint64_t d = ring_size > BGR_HDR_PAGE ? (ring_size - BGR_HDR_PAGE) / 2 : 0;

	if (d < BGR_DATA_MIN || d > BGR_DATA_MAX || (d & (d - 1)) || BGR_HDR_PAGE + 2 * d != ring_size)
		return 0;
	return d;
}

/* The guest's first write to a new ring (the kext does this before BERINGIA_CALL_GPU_OPEN; the loopback client too). */
static inline void bgr_init_header(void *base, uint64_t data_size)
{
	struct beringia_gpu_ring_hdr *h = (struct beringia_gpu_ring_hdr *)base;

	memset(base, 0, BGR_HDR_PAGE);
	h->magic = BERINGIA_GPU_RING_MAGIC;
	h->version = BERINGIA_GPU_RING_VERSION;
	h->data_size = (unsigned int)data_size;
	__atomic_store_n(&h->state, BERINGIA_GPU_OPEN_STATE, __ATOMIC_RELEASE);
}

/* One side's view of the ring mapped at base (ring_size bytes). Reads the header once: 0, or -1 if the magic,
 * version or sizes are not T1's. guest: 1 for the guest's side, 0 for the host's. */
static inline int bgr_attach(struct bgr *r, void *base, uint64_t ring_size, int guest)
{
	struct beringia_gpu_ring_hdr *h = (struct beringia_gpu_ring_hdr *)base;
	uint64_t d = bgr_data_size(ring_size);
	unsigned char *tx = (unsigned char *)base + BGR_HDR_PAGE, *rx = tx + d;

	memset(r, 0, sizeof(*r));
	if (!d || __atomic_load_n(&h->magic, __ATOMIC_RELAXED) != BERINGIA_GPU_RING_MAGIC ||
	    __atomic_load_n(&h->version, __ATOMIC_RELAXED) != BERINGIA_GPU_RING_VERSION ||
	    __atomic_load_n(&h->data_size, __ATOMIC_RELAXED) != d)
		return -1;
	r->h = h;
	r->size = d;
	if (guest) {
		r->in = rx, r->out = tx;
		r->in_head = &h->rx_head, r->in_tail = &h->rx_tail, r->out_head = &h->tx_head, r->out_tail = &h->tx_tail;
		r->mine = &h->guest_sleeping, r->theirs = &h->host_sleeping;
		r->rd.hdr_len = 16, r->wr.hdr_len = 24;
	} else {
		r->in = tx, r->out = rx;
		r->in_head = &h->tx_head, r->in_tail = &h->tx_tail, r->out_head = &h->rx_head, r->out_tail = &h->rx_tail;
		r->mine = &h->host_sleeping, r->theirs = &h->guest_sleeping;
		r->rd.hdr_len = 24, r->wr.hdr_len = 16;
	}
	/* where this side left off: its own counters, read this once */
	r->in_pos = r->in_pub = __atomic_load_n(r->in_tail, __ATOMIC_RELAXED);
	r->out_pos = r->out_pub = __atomic_load_n(r->out_head, __ATOMIC_RELAXED);
	return 0;
}

static inline unsigned int bgr_state(const struct bgr *r)
{
	return __atomic_load_n(&r->h->state, __ATOMIC_ACQUIRE);
}

/* ---- framing ---- */

enum { BGR_HEADER, BGR_PAYLOAD, BGR_PAD };

/* The next stretch of a direction's stream: its kind and how long it is at most (never 0). */
static inline uint64_t bgr_frame_next(struct bgr_frame *f, int *kind)
{
	if (f->got == f->hdr_len && !f->left && !f->pad)
		f->got = 0;     /* a message ended: the next header starts */
	if (f->got < f->hdr_len) {
		*kind = BGR_HEADER;
		return f->hdr_len - f->got;
	}
	if (f->left) {
		*kind = BGR_PAYLOAD;
		return f->left;
	}
	*kind = BGR_PAD;
	return f->pad;
}

/* n bytes of that stretch went by; p holds them (a header's bytes are taken from p, which must be private memory:
 * what the other side can still change is never parsed). */
static inline void bgr_frame_took(struct bgr_frame *f, int kind, const void *p, uint64_t n)
{
	uint64_t len;

	if (kind == BGR_HEADER) {
		memcpy(f->hdr + f->got, p, n);
		f->got += (uint32_t)n;
		if (f->got == f->hdr_len) {
			memcpy(&len, f->hdr + 8, 8);
			f->left = len;
			f->pad = (uint32_t)(-len & 7);
		}
	} else if (kind == BGR_PAYLOAD) {
		f->left -= n;
	} else {
		f->pad -= (uint32_t)n;
	}
}

/* Between two messages (nothing of one written but not all of it, its padding included). */
static inline int bgr_frame_boundary(const struct bgr_frame *f)
{
	return f->got == 0 || (f->got == f->hdr_len && !f->left && !f->pad);
}

/* ---- the byte rings ---- */

static inline void bgr_copy_from(const struct bgr *r, void *dst, uint64_t pos, uint64_t n)
{
	uint64_t off = pos & (r->size - 1), first = r->size - off < n ? r->size - off : n;

	memcpy(dst, r->in + off, first);
	memcpy((unsigned char *)dst + first, r->in, n - first);
}

static inline void bgr_copy_to(struct bgr *r, uint64_t pos, const void *src, uint64_t n)   /* src NULL: zeros */
{
	uint64_t off = pos & (r->size - 1), first = r->size - off < n ? r->size - off : n;

	if (!src) {
		memset(r->out + off, 0, first);
		memset(r->out, 0, n - first);
		return;
	}
	memcpy(r->out + off, src, first);
	memcpy(r->out, (const unsigned char *)src + first, n - first);
}

/* Bytes published by the other side and not consumed here (one load of its head). A head that is not within
 * data_size of this side's tail breaks the ring. */
static inline uint64_t bgr_avail(struct bgr *r)
{
	uint64_t head = __atomic_load_n(r->in_head, __ATOMIC_ACQUIRE);

	if (head - r->in_pos > r->size) {
		r->broken = 1;
		return 0;
	}
	return head - r->in_pos;
}

/* Room left in the ring this side produces (one load of the other side's tail). */
static inline uint64_t bgr_room(struct bgr *r)
{
	uint64_t tail = __atomic_load_n(r->out_tail, __ATOMIC_ACQUIRE);

	if (r->out_pos - tail > r->size) {
		r->broken = 1;
		return 0;
	}
	return r->size - (r->out_pos - tail);
}

/* Cheap checks for spinning: something new to read, some room to write. */
static inline int bgr_peek_data(const struct bgr *r)
{
	return __atomic_load_n(r->in_head, __ATOMIC_ACQUIRE) != r->in_pos;
}

static inline int bgr_peek_room(const struct bgr *r)
{
	return r->out_pos - __atomic_load_n(r->out_tail, __ATOMIC_ACQUIRE) != r->size;
}

/*
 * Copies up to n bytes of the message stream into dst (private memory), leaving out each message's padding. Returns
 * how many (0: nothing new, or the ring broke). The tail is stored by bgr_consumed.
 */
static inline size_t bgr_read(struct bgr *r, void *dst, size_t n)
{
	uint64_t avail = bgr_avail(r), k;
	size_t done = 0;
	int kind;

	while (avail) {
		k = bgr_frame_next(&r->rd, &kind);
		if (kind == BGR_PAD) {
			k = k < avail ? k : avail;
			bgr_frame_took(&r->rd, kind, 0, k);
		} else {
			if (done == n)
				break;
			k = k < avail ? k : avail;
			k = k < n - done ? k : n - done;
			bgr_copy_from(r, (unsigned char *)dst + done, r->in_pos, k);
			bgr_frame_took(&r->rd, kind, (unsigned char *)dst + done, k);
			done += k;
		}
		r->in_pos += k;
		avail -= k;
	}
	return done;
}

/* Stores this side's tail after bgr_read. Nonzero: ring the other side (it may wait for room). */
static inline int bgr_consumed(struct bgr *r)
{
	unsigned int w;

	if (r->in_pub == r->in_pos)
		return 0;
	r->in_pub = r->in_pos;
	__atomic_store_n(r->in_tail, r->in_pos, __ATOMIC_RELEASE);
	__atomic_thread_fence(__ATOMIC_SEQ_CST);
	w = __atomic_load_n(r->theirs, __ATOMIC_RELAXED);
	return (w & BGR_WAIT_SPACE) != 0;
}

/*
 * Copies up to n bytes of the message stream from src (private memory) into the ring, with each message's padding.
 * Returns how many of src's bytes it took (fewer when the ring is full). Publishes nothing: bgr_publish.
 */
static inline size_t bgr_write(struct bgr *r, const void *src, size_t n)
{
	uint64_t room = bgr_room(r), k;
	size_t done = 0;
	int kind;

	while (room) {
		k = bgr_frame_next(&r->wr, &kind);
		if (kind == BGR_PAD) {
			k = k < room ? k : room;
			bgr_copy_to(r, r->out_pos, 0, k);
			bgr_frame_took(&r->wr, kind, 0, k);
		} else {
			if (done == n)
				break;
			k = k < room ? k : room;
			k = k < n - done ? k : n - done;
			bgr_copy_to(r, r->out_pos, (const unsigned char *)src + done, k);
			bgr_frame_took(&r->wr, kind, (const unsigned char *)src + done, k);
			done += k;
		}
		r->out_pos += k;
		room -= k;
	}
	return done;
}

/* The padding of a message whose payload is all written is still to come (the ring was full). */
static inline int bgr_pad_pending(const struct bgr *r)
{
	return r->wr.got == r->wr.hdr_len && !r->wr.left && r->wr.pad;
}

/* Publishes what bgr_write wrote. Nonzero: ring the other side (it may wait for data). */
static inline int bgr_publish(struct bgr *r)
{
	unsigned int w;

	if (r->out_pub == r->out_pos)
		return 0;
	r->out_pub = r->out_pos;
	__atomic_store_n(r->out_head, r->out_pos, __ATOMIC_RELEASE);
	__atomic_thread_fence(__ATOMIC_SEQ_CST);
	w = __atomic_load_n(r->theirs, __ATOMIC_RELAXED);
	return (w & BGR_WAIT_DATA) != 0;
}

/* ---- sleeping ---- */

/* Before sleeping for `what` (BGR_WAIT_*): announce it and order that before the caller's last check of the other
 * side's counter; after waking, take it back. */
static inline void bgr_sleep_begin(struct bgr *r, unsigned int what)
{
	__atomic_fetch_or(r->mine, what, __ATOMIC_SEQ_CST);
	__atomic_thread_fence(__ATOMIC_SEQ_CST);
}

static inline void bgr_sleep_end(struct bgr *r, unsigned int what)
{
	__atomic_fetch_and(r->mine, ~what, __ATOMIC_RELAXED);
}

#endif /* BERINGIA_GPU_RING_H */
