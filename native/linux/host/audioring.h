/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * The ring between the foreign kernel's sound and Linux's /dev/beringia-audio, apart from the device so that it can
 * be run in user space (xtask/tests/native.rs, audio_host). Included by native/linux/host/audio.c after memcpy is declared.
 *
 * What goes in is whole frames (native/include/beringia/abi.h: 48 000 Hz, two 32-bit floats a frame), and it goes in
 * whole or not at all: a piece cut short would swap the channels for everything after it. A piece that does not fit
 * is dropped and counted; the player on Linux is behind, and the foreign kernel is not held back for it.
 */
#ifndef BERINGIA_HOST_AUDIORING_H
#define BERINGIA_HOST_AUDIORING_H

#define BH_AUDIO_RING   (256 * 1024)    /* 0.68 s; a power of two: head and tail run free */
#define BH_AUDIO_FRAME  8               /* BERINGIA_AUDIO_FRAME_BYTES */

struct bh_audio_ring {
	unsigned char *buf;
	unsigned int head, tail;                /* head - tail bytes queued */
	unsigned long long bytes, dropped, resets;
};

static inline unsigned int bh_audio_used(const struct bh_audio_ring *r)
{
	return r->head - r->tail;
}

/* n bytes in, all of them or none: returns n, or 0 after counting them as dropped. */
static inline unsigned int bh_audio_put(struct bh_audio_ring *r, const void *src, unsigned int n)
{
	unsigned int at = r->head % BH_AUDIO_RING, first = BH_AUDIO_RING - at;

	if (n > BH_AUDIO_RING - bh_audio_used(r)) {
		r->dropped += n;
		return 0;
	}
	if (first > n)
		first = n;
	memcpy(r->buf + at, src, first);
	memcpy(r->buf, (const unsigned char *)src + first, n - first);
	r->head += n;
	r->bytes += n;
	return n;
}

/* At most n bytes out, whole frames: how many. */
static inline unsigned int bh_audio_get(struct bh_audio_ring *r, void *dst, unsigned int n)
{
	unsigned int at = r->tail % BH_AUDIO_RING, first = BH_AUDIO_RING - at;

	if (n > bh_audio_used(r))
		n = bh_audio_used(r);
	n -= n % BH_AUDIO_FRAME;
	if (first > n)
		first = n;
	memcpy(dst, r->buf + at, first);
	memcpy((unsigned char *)dst + first, r->buf, n - first);
	r->tail += n;
	return n;
}

/* What is queued belongs to a stream that ended. */
static inline void bh_audio_reset(struct bh_audio_ring *r)
{
	r->tail = r->head;
	r->resets++;
}

#endif
