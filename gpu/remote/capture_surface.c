// SPDX-License-Identifier: MIT
/* The capture surface registry and its two acknowledged slots (capture_surface.h). */
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "capture_surface.h"

#define CAPTURE_MAX_SURFACES 64u        /* one entry per surface_id; the plan's V1 default is 16 windows */
#define CAPTURE_SLOT_RANGES 64u         /* out-of-order chunks a frame may still be missing; in-order stays at 1 */
#define CAPTURE_FRAME_MAX (256ull << 20) /* VAIL v2's section cap; a larger total_len is refused */

enum capture_slot_state {
	CAPTURE_SLOT_FREE,
	CAPTURE_SLOT_WRITING,           /* chunks are being assembled into pixels */
	CAPTURE_SLOT_READY,             /* whole, being published (the callback may ACK inside publish) */
	CAPTURE_SLOT_IN_FLIGHT,         /* published, waiting for capture_ack */
};

struct capture_range {
	uint64_t off, len;
};

struct capture_slot {
	enum capture_slot_state state;
	struct capture_frame_meta meta;
	uint64_t total_len;
	unsigned char *pixels;
	unsigned nranges;               /* sorted, disjoint, merged byte ranges present in pixels */
	struct capture_range ranges[CAPTURE_SLOT_RANGES];
	uint64_t published_ns;          /* when it became READY: the STALLED deadline starts here */
};

struct capture_surface {
	int used;
	int gone;                       /* unmapped (or its ring closed): frames of this epoch are ignored */
	int have_epoch;
	int stalled;
	uint32_t surface_id;
	unsigned ring;
	uint64_t epoch;
	int have_dropped;               /* a rejected frame's remaining chunks are ignored, not counted again */
	uint64_t dropped_frame, dropped_epoch;
	struct capture_slot slot[2];
};

struct capture_registry {
	struct capture_ops ops;
	struct capture_surface surfaces[CAPTURE_MAX_SURFACES];
	uint64_t dropped, partial, stalled, acks;
};

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

static void slot_release(struct capture_slot *s)
{
	free(s->pixels);
	s->pixels = NULL;
	s->state = CAPTURE_SLOT_FREE;
	s->total_len = 0;
	s->nranges = 0;
	s->published_ns = 0;
}

/* Adds [off, off+len) and merges every range it overlaps or touches. 0 when the fixed array is full. */
static int slot_add_range(struct capture_slot *s, uint64_t off, uint64_t len)
{
	uint64_t lo = off, hi = off + len;
	int merged;

	do {
		merged = 0;
		for (unsigned i = 0; i < s->nranges; i++) {
			uint64_t a = s->ranges[i].off, b = a + s->ranges[i].len;

			if (lo <= b && a <= hi) {
				if (a < lo)
					lo = a;
				if (b > hi)
					hi = b;
				s->ranges[i] = s->ranges[--s->nranges];
				merged = 1;
				break;
			}
		}
	} while (merged);
	if (s->nranges == CAPTURE_SLOT_RANGES)
		return 0;
	s->ranges[s->nranges++] = (struct capture_range){ lo, hi - lo };
	return 1;
}

static int slot_complete(const struct capture_slot *s)
{
	return s->nranges == 1 && s->ranges[0].off == 0 && s->ranges[0].len == s->total_len;
}

static struct capture_slot *slot_free(struct capture_surface *s)
{
	for (unsigned i = 0; i < 2; i++)
		if (s->slot[i].state == CAPTURE_SLOT_FREE)
			return &s->slot[i];
	return NULL;
}

static struct capture_slot *slot_writing(struct capture_surface *s, uint64_t frame, uint64_t epoch)
{
	for (unsigned i = 0; i < 2; i++)
		if (s->slot[i].state == CAPTURE_SLOT_WRITING && s->slot[i].meta.frame == frame &&
		    s->slot[i].meta.epoch == epoch)
			return &s->slot[i];
	return NULL;
}

static struct capture_surface *surface_find(struct capture_registry *r, uint32_t surface_id)
{
	for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++)
		if (r->surfaces[i].used && r->surfaces[i].surface_id == surface_id)
			return &r->surfaces[i];
	return NULL;
}

static struct capture_surface *surface_alloc(struct capture_registry *r, uint32_t surface_id)
{
	struct capture_surface *s = NULL;

	for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++)
		if (!r->surfaces[i].used) {
			s = &r->surfaces[i];
			break;
		}
	if (!s)                          /* a tombstone's slots were released when it was unmapped */
		for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++)
			if (r->surfaces[i].gone) {
				s = &r->surfaces[i];
				break;
			}
	if (!s)
		return NULL;
	memset(s, 0, sizeof(*s));
	s->used = 1;
	s->surface_id = surface_id;
	return s;
}

/* Lets go of every frame this surface holds, counting an unfinished one as partial and a whole one as dropped. */
static void surface_discard(struct capture_registry *r, struct capture_surface *s)
{
	for (unsigned i = 0; i < 2; i++) {
		switch (s->slot[i].state) {
		case CAPTURE_SLOT_WRITING:
			r->partial++;
			break;
		case CAPTURE_SLOT_READY:
		case CAPTURE_SLOT_IN_FLIGHT:
			r->dropped++;
			break;
		default:
			break;
		}
		slot_release(&s->slot[i]);
	}
}

struct capture_registry *capture_registry_new(const struct capture_ops *ops)
{
	struct capture_registry *r;

	if (!ops || !ops->publish)
		return NULL;
	r = calloc(1, sizeof(*r));
	if (!r)
		return NULL;
	r->ops = *ops;
	return r;
}

/*
 * A frame's geometry must describe exactly its bytes before any of it is assembled: every consumer
 * (viewer-link v2's copy, the debug checksum) reads stride * height bytes and allocates total_len,
 * so a mismatched frame would be an out-of-bounds read on the host. width/height are bounded by
 * V1's window cap, the format is the only one defined, and stride is at least one BGRA row.
 */
#define CAPTURE_DIM_MAX 16384u

static int capture_meta_sane(const struct capture_frame_meta *m, uint64_t total_len)
{
	uint64_t stride = m->stride;

	if (!m->width || !m->height || m->width > CAPTURE_DIM_MAX || m->height > CAPTURE_DIM_MAX)
		return 0;
	if (m->format != BGR_CAPTURE_FMT_BGRA)
		return 0;
	if (stride < (uint64_t)m->width * 4 || stride > (uint64_t)CAPTURE_DIM_MAX * 4)
		return 0;
	return stride * m->height == total_len;
}

void capture_registry_free(struct capture_registry *r)
{
	if (!r)
		return;
	for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++)
		for (unsigned j = 0; j < 2; j++)
			slot_release(&r->surfaces[i].slot[j]);
	free(r);
}

int capture_frame_chunk(struct capture_registry *r, unsigned ring, const struct bgr_capture_frame *m,
			const void *chunk)
{
	struct capture_surface *s;
	struct capture_slot *slot;
	unsigned char *pixels;
	int rc;

	if (!r || !m || (!chunk && m->len))
		return -EINVAL;
	if (!m->len || m->len > BGR_CAPTURE_CHUNK_MAX)
		return -EINVAL;
	if (m->offset > m->total_len || (uint64_t)m->len > m->total_len - m->offset)
		return -EINVAL;
	if (!m->total_len || m->total_len > CAPTURE_FRAME_MAX) {
		r->dropped++;
		return 0;
	}

	s = surface_find(r, m->meta.surface_id);
	if (!s) {
		s = surface_alloc(r, m->meta.surface_id);
		if (!s) {
			r->dropped++;
			return 0;
		}
	}

	if (!s->have_epoch) {
		s->have_epoch = 1;
		s->epoch = m->meta.epoch;
		s->ring = ring;
	} else if (m->meta.epoch != s->epoch) {
		/* a resize or a new stream: nothing of the old epoch is published */
		uint64_t old_epoch = s->epoch;

		surface_discard(r, s);
		s->epoch = m->meta.epoch;
		s->ring = ring;
		s->gone = 0;
		s->stalled = 0;
		s->have_dropped = 0;
		if (r->ops.unmap)
			r->ops.unmap(r->ops.ctx, s->surface_id, old_epoch);
	} else if (s->ring != ring) {
		surface_discard(r, s);
		s->ring = ring;
		s->gone = 0;
		s->stalled = 0;
		s->have_dropped = 0;
	} else if (s->gone) {
		return 0;               /* UNMAP forgot this epoch; its frames are not published again */
	}

	if (s->stalled) {
		if (m->offset == 0)
			r->dropped++;   /* one count per frame, not per chunk */
		return 0;
	}

	/* A frame whose geometry does not describe exactly total_len is dropped whole at offset 0, before
	 * a slot (and its total_len-byte buffer) exists; its remaining chunks match have_dropped below. */
	if (m->offset == 0 && !capture_meta_sane(&m->meta, m->total_len)) {
		r->dropped++;
		s->have_dropped = 1;
		s->dropped_frame = m->meta.frame;
		s->dropped_epoch = m->meta.epoch;
		return 0;
	}

	if (s->have_dropped) {
		if (m->meta.frame == s->dropped_frame && m->meta.epoch == s->dropped_epoch)
			return 0;
		if (m->offset != 0)
			return 0;
		s->have_dropped = 0;
	}

	if (m->offset == 0) {
		/* a new frame: an unfinished assembly of this surface is abandoned (partial++) */
		for (unsigned i = 0; i < 2; i++)
			if (s->slot[i].state == CAPTURE_SLOT_WRITING) {
				r->partial++;
				slot_release(&s->slot[i]);
			}
		slot = slot_free(s);
		if (!slot) {
			r->dropped++;   /* both slots await an ACK: never write over one */
			s->have_dropped = 1;
			s->dropped_frame = m->meta.frame;
			s->dropped_epoch = m->meta.epoch;
			return 0;
		}
		pixels = malloc((size_t)m->total_len);
		if (!pixels) {
			r->dropped++;
			s->have_dropped = 1;
			s->dropped_frame = m->meta.frame;
			s->dropped_epoch = m->meta.epoch;
			return 0;
		}
		slot->state = CAPTURE_SLOT_WRITING;
		slot->meta = m->meta;
		slot->total_len = m->total_len;
		slot->pixels = pixels;
		slot->nranges = 0;
		slot->published_ns = 0;
	} else {
		slot = slot_writing(s, m->meta.frame, m->meta.epoch);
		if (!slot)
			return 0;       /* not the frame being assembled: already published, dropped or another frame */
		if (slot->total_len != m->total_len) {
			r->dropped++;
			s->have_dropped = 1;
			s->dropped_frame = slot->meta.frame;
			s->dropped_epoch = slot->meta.epoch;
			slot_release(slot);
			return 0;
		}
	}

	memcpy(slot->pixels + m->offset, chunk, m->len);
	if (!slot_add_range(slot, m->offset, m->len)) {
		r->dropped++;
		s->have_dropped = 1;
		s->dropped_frame = slot->meta.frame;
		s->dropped_epoch = slot->meta.epoch;
		slot_release(slot);
		return 0;
	}
	if (!slot_complete(slot))
		return 0;

	slot->state = CAPTURE_SLOT_READY;
	slot->published_ns = now_ns();
	rc = r->ops.publish(r->ops.ctx, &slot->meta, slot->pixels);
	if (slot->state != CAPTURE_SLOT_READY)
		return 0;               /* the sink acknowledged inside publish; the slot is FREE again */
	if (rc == 0) {
		slot->state = CAPTURE_SLOT_IN_FLIGHT;
	} else {
		r->dropped++;
		slot_release(slot);
	}
	return 0;
}

void capture_surface_unmap(struct capture_registry *r, uint32_t surface_id, uint64_t epoch)
{
	struct capture_surface *s;

	if (!r)
		return;
	s = surface_find(r, surface_id);
	if (!s || !s->have_epoch || s->epoch != epoch || s->gone)
		return;
	surface_discard(r, s);
	s->gone = 1;
	s->stalled = 0;
	s->have_dropped = 0;
	if (r->ops.unmap)
		r->ops.unmap(r->ops.ctx, surface_id, epoch);
}

void capture_ring_unmap(struct capture_registry *r, unsigned ring)
{
	if (!r)
		return;
	for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++) {
		struct capture_surface *s = &r->surfaces[i];

		if (!s->used || s->gone || s->ring != ring)
			continue;
		surface_discard(r, s);
		s->gone = 1;
		s->stalled = 0;
		s->have_dropped = 0;
		if (r->ops.unmap)
			r->ops.unmap(r->ops.ctx, s->surface_id, s->epoch);
	}
}

void capture_ack(struct capture_registry *r, uint32_t surface_id, uint64_t frame, uint64_t epoch)
{
	struct capture_surface *s;

	if (!r)
		return;
	s = surface_find(r, surface_id);
	if (!s || s->gone)
		return;
	for (unsigned i = 0; i < 2; i++) {
		struct capture_slot *slot = &s->slot[i];

		if ((slot->state == CAPTURE_SLOT_READY || slot->state == CAPTURE_SLOT_IN_FLIGHT) &&
		    slot->meta.frame == frame && slot->meta.epoch == epoch) {
			slot_release(slot);
			r->acks++;
			s->stalled = 0; /* a late ACK says the presenter is alive again */
			return;
		}
	}
}

void capture_tick(struct capture_registry *r, uint64_t now)
{
	if (!r)
		return;
	for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++) {
		struct capture_surface *s = &r->surfaces[i];

		if (!s->used || s->gone || s->stalled)
			continue;
		for (unsigned j = 0; j < 2; j++) {
			struct capture_slot *slot = &s->slot[j];

			if ((slot->state != CAPTURE_SLOT_READY && slot->state != CAPTURE_SLOT_IN_FLIGHT) ||
			    !slot->published_ns || now < slot->published_ns)
				continue;
			if (now - slot->published_ns >= CAPTURE_STALL_NS) {
				s->stalled = 1;
				r->stalled++;
				break;
			}
		}
	}
}

void capture_stats(const struct capture_registry *r, struct capture_stats *out)
{
	if (!out)
		return;
	memset(out, 0, sizeof(*out));
	if (!r)
		return;
	out->dropped = r->dropped;
	out->partial = r->partial;
	out->stalled = r->stalled;
	out->acks = r->acks;
	for (unsigned i = 0; i < CAPTURE_MAX_SURFACES; i++)
		if (r->surfaces[i].used && !r->surfaces[i].gone)
			out->surfaces++;
}
