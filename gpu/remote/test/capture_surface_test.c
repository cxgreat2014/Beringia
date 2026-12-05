// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The capture surface registry and its two acknowledged slots (capture_surface.c), with a fake publish callback and a
 * fake clock: no ring, no GPU and no viewer link.
 *
 * 1. one frame 8 chunks in order publishes once, with the frame's meta (frame, epoch, display time, geometry, dirty
 *    rectangle) and the reassembled pixels;
 * 2. a frame missing a chunk never publishes;
 * 3. a new frame's offset 0 discards the old partial (partial++) and the new frame still completes;
 * 4. two surfaces assemble independently;
 * 5. with both slots published and unacknowledged a third frame is dropped and counted; an ACK frees its slot;
 * 6. a new epoch discards every frame of the old one;
 * 7. after UNMAP the surface's frames of that epoch are not published;
 * 8. a published frame with no ACK for 500 ms moves the surface to STALLED (capture_tick), publishing stops, and a
 *    late ACK clears it and publishing resumes;
 * 9. a publish callback that acknowledges synchronously (as gpud's A3 sink does) recycles the slots at once;
 * 10. closing a ring forgets its surfaces and leaves another ring's alone.
 *
 *   capture-surface-test    exit 0 and "all as expected" when every check passed
 */
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "capture_surface.h"

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d: %s\n", __LINE__, #x); exit(1); } } while (0)

#define SURFACE 7u
#define RING 3u
#define EPOCH 5ull
#define CHUNKS 8u
#define CHUNK_BYTES 1024u
#define FRAME_BYTES ((size_t)CHUNKS * CHUNK_BYTES)
#define FNV_BASIS 1469598103934665603ull

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

static uint64_t fnv1a(uint64_t h, const void *p, size_t n)
{
	const unsigned char *b = p;

	while (n--) {
		h ^= *b++;
		h *= 1099511628211ull;
	}
	return h;
}

static void fill(unsigned char *p, size_t n, unsigned seed)
{
	for (size_t i = 0; i < n; i++)
		p[i] = (unsigned char)(i * 37u + seed);
}

struct published {
	struct capture_frame_meta meta;
	uint64_t sum;
};

struct fake {
	struct capture_registry *reg;
	int ack_inside;                 /* acknowledge in publish, as gpud's A3 sink does */
	unsigned n;
	struct published pub[32];
	unsigned unmaps;
	uint32_t unmap_id;
	uint64_t unmap_epoch;
};

static int fake_publish(void *ctx, const struct capture_frame_meta *m, const void *pixels)
{
	struct fake *f = ctx;
	size_t len = (size_t)m->stride * m->height;

	CHECK(f->n < sizeof(f->pub) / sizeof(f->pub[0]));
	f->pub[f->n].meta = *m;
	f->pub[f->n].sum = fnv1a(FNV_BASIS, pixels, len);
	f->n++;
	if (f->ack_inside)
		capture_ack(f->reg, m->surface_id, m->frame, m->epoch);
	return 0;
}

static void fake_unmap(void *ctx, uint32_t surface_id, uint64_t epoch)
{
	struct fake *f = ctx;

	f->unmaps++;
	f->unmap_id = surface_id;
	f->unmap_epoch = epoch;
}

static struct capture_registry *fake_registry(struct fake *f)
{
	struct capture_ops ops = { 0 };

	memset(f, 0, sizeof(*f));
	ops.publish = fake_publish;
	ops.unmap = fake_unmap;
	ops.ctx = f;
	f->reg = capture_registry_new(&ops);
	CHECK(f->reg);
	return f->reg;
}

static void send_chunk_ring(struct capture_registry *r, unsigned ring, uint32_t surface_id, uint64_t frame,
			    uint64_t epoch, const unsigned char *src, unsigned idx)
{
	struct bgr_capture_frame m;

	memset(&m, 0, sizeof(m));
	m.meta.surface_id = surface_id;
	m.meta.window_id = 11;
	m.meta.window_x = -7;
	m.meta.window_y = 19;
	m.meta.frame = frame;
	m.meta.epoch = epoch;
	m.meta.display_time = 1000000ull + frame;
	m.meta.width = 64;
	m.meta.height = 32;
	m.meta.stride = 256;
	m.meta.format = 0x42475241u;    /* 'BGRA' */
	m.meta.dirty_x = 1;
	m.meta.dirty_y = 2;
	m.meta.dirty_w = 3;
	m.meta.dirty_h = 4;
	m.total_len = FRAME_BYTES;
	m.offset = (uint64_t)idx * CHUNK_BYTES;
	m.len = CHUNK_BYTES;
	CHECK(capture_frame_chunk(r, ring, &m, src + m.offset) == 0);
}

static void send_chunk(struct capture_registry *r, uint32_t surface_id, uint64_t frame, uint64_t epoch,
		       const unsigned char *src, unsigned idx)
{
	send_chunk_ring(r, RING, surface_id, frame, epoch, src, idx);
}

/* skip < 0: every chunk; otherwise that chunk is left out */
static void send_frame_ring(struct capture_registry *r, unsigned ring, uint32_t surface_id, uint64_t frame,
			    uint64_t epoch, const unsigned char *src, int skip)
{
	for (unsigned i = 0; i < CHUNKS; i++)
		if ((int)i != skip)
			send_chunk_ring(r, ring, surface_id, frame, epoch, src, i);
}

static void send_frame(struct capture_registry *r, uint32_t surface_id, uint64_t frame, uint64_t epoch,
		       const unsigned char *src, int skip)
{
	send_frame_ring(r, RING, surface_id, frame, epoch, src, skip);
}

static struct capture_stats stats(struct capture_registry *r)
{
	struct capture_stats s;

	memset(&s, 0, sizeof(s));
	capture_stats(r, &s);
	return s;
}

static void test_one_frame(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	struct capture_stats s;
	unsigned char src[FRAME_BYTES];

	fill(src, sizeof(src), 1);
	send_frame(r, SURFACE, 100, EPOCH, src, -1);
	CHECK(f.n == 1);
	CHECK(f.pub[0].meta.surface_id == SURFACE);
	CHECK(f.pub[0].meta.window_id == 11);
	CHECK(f.pub[0].meta.window_x == -7 && f.pub[0].meta.window_y == 19);
	CHECK(f.pub[0].meta.frame == 100);
	CHECK(f.pub[0].meta.epoch == EPOCH);
	CHECK(f.pub[0].meta.display_time == 1000100ull);
	CHECK(f.pub[0].meta.width == 64 && f.pub[0].meta.height == 32 && f.pub[0].meta.stride == 256);
	CHECK(f.pub[0].meta.dirty_x == 1 && f.pub[0].meta.dirty_y == 2);
	CHECK(f.pub[0].meta.dirty_w == 3 && f.pub[0].meta.dirty_h == 4);
	CHECK(f.pub[0].sum == fnv1a(FNV_BASIS, src, sizeof(src)));
	s = stats(r);
	CHECK(s.surfaces == 1);
	CHECK(s.dropped == 0 && s.partial == 0 && s.stalled == 0 && s.acks == 0);
	capture_registry_free(r);
	printf("one frame: 8 chunks, one publish, meta and pixels as sent\n");
}

static void test_missing_chunk(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char src[FRAME_BYTES];

	fill(src, sizeof(src), 2);
	send_frame(r, SURFACE, 101, EPOCH, src, 3);
	CHECK(f.n == 0);
	CHECK(stats(r).partial == 0);
	capture_registry_free(r);
	printf("missing chunk: a frame with chunk 3 absent is not published\n");
}

static void test_new_frame_discards_partial(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES], b[FRAME_BYTES];

	fill(a, sizeof(a), 3);
	fill(b, sizeof(b), 4);
	for (unsigned i = 0; i < 4; i++)
		send_chunk(r, SURFACE, 102, EPOCH, a, i);
	CHECK(f.n == 0);
	send_frame(r, SURFACE, 103, EPOCH, b, -1);
	CHECK(f.n == 1);
	CHECK(f.pub[0].meta.frame == 103);
	CHECK(f.pub[0].sum == fnv1a(FNV_BASIS, b, sizeof(b)));
	/* the rest of the abandoned frame must change nothing */
	for (unsigned i = 4; i < CHUNKS; i++)
		send_chunk(r, SURFACE, 102, EPOCH, a, i);
	CHECK(f.n == 1);
	CHECK(stats(r).partial == 1);
	capture_registry_free(r);
	printf("offset 0: the old partial is discarded (partial=1) and the new frame completes\n");
}

static void test_two_surfaces(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES], b[FRAME_BYTES];

	fill(a, sizeof(a), 5);
	fill(b, sizeof(b), 6);
	for (unsigned i = 0; i < CHUNKS; i++) {
		send_chunk(r, 21, 110, EPOCH, a, i);
		send_chunk(r, 22, 220, EPOCH, b, i);
	}
	CHECK(f.n == 2);
	CHECK(f.pub[0].meta.surface_id == 21 && f.pub[0].meta.frame == 110);
	CHECK(f.pub[1].meta.surface_id == 22 && f.pub[1].meta.frame == 220);
	CHECK(f.pub[0].sum == fnv1a(FNV_BASIS, a, sizeof(a)));
	CHECK(f.pub[1].sum == fnv1a(FNV_BASIS, b, sizeof(b)));
	CHECK(stats(r).surfaces == 2);
	capture_registry_free(r);
	printf("two surfaces: interleaved chunks assemble independently\n");
}

static void test_both_slots_busy(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES];
	struct capture_stats s;

	fill(a, sizeof(a), 7);
	send_frame(r, SURFACE, 120, EPOCH, a, -1);
	send_frame(r, SURFACE, 121, EPOCH, a, -1);
	CHECK(f.n == 2);                        /* both slots READY/IN_FLIGHT, no ACK */
	send_frame(r, SURFACE, 122, EPOCH, a, -1);
	CHECK(f.n == 2);                        /* the third frame is dropped */
	s = stats(r);
	CHECK(s.dropped == 1);
	capture_ack(r, SURFACE, 121, EPOCH);
	CHECK(stats(r).acks == 1);
	send_frame(r, SURFACE, 123, EPOCH, a, -1);
	CHECK(f.n == 3);
	CHECK(f.pub[2].meta.frame == 123);
	capture_registry_free(r);
	printf("two slots: the third unacknowledged frame is dropped (dropped=1); an ACK frees its slot\n");
}

static void test_epoch_change(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES], b[FRAME_BYTES];
	struct capture_stats s;

	fill(a, sizeof(a), 8);
	fill(b, sizeof(b), 9);
	send_frame(r, SURFACE, 130, EPOCH, a, -1);      /* published, IN_FLIGHT */
	for (unsigned i = 0; i < 2; i++)                 /* partial of the old epoch */
		send_chunk(r, SURFACE, 131, EPOCH, a, i);
	send_frame(r, SURFACE, 140, EPOCH + 1, b, -1);  /* a new stream */
	CHECK(f.n == 2);
	CHECK(f.pub[1].meta.frame == 140 && f.pub[1].meta.epoch == EPOCH + 1);
	CHECK(f.pub[1].sum == fnv1a(FNV_BASIS, b, sizeof(b)));
	s = stats(r);
	CHECK(s.dropped >= 1);          /* the old IN_FLIGHT frame */
	CHECK(s.partial >= 1);          /* the old partial */
	CHECK(f.unmaps == 1 && f.unmap_id == SURFACE && f.unmap_epoch == EPOCH);
	capture_ack(r, SURFACE, 130, EPOCH);    /* too late: that epoch is gone */
	CHECK(stats(r).acks == 0);
	capture_registry_free(r);
	printf("epoch: the old epoch's frames are discarded, the new epoch publishes\n");
}

static void test_unmap(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES];

	fill(a, sizeof(a), 10);
	send_frame(r, SURFACE, 150, EPOCH, a, -1);
	CHECK(f.n == 1);
	capture_surface_unmap(r, SURFACE, EPOCH);
	CHECK(stats(r).surfaces == 0);
	CHECK(f.unmaps == 1 && f.unmap_id == SURFACE && f.unmap_epoch == EPOCH);
	send_frame(r, SURFACE, 151, EPOCH, a, -1);
	CHECK(f.n == 1);                        /* frames of the unmapped epoch are ignored */
	CHECK(stats(r).surfaces == 0);
	capture_registry_free(r);
	printf("unmap: the surface is gone and its epoch's later frames are not published\n");
}

static void test_stalled(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES];
	struct capture_stats s;
	uint64_t t0;

	fill(a, sizeof(a), 11);
	t0 = now_ns();
	send_frame(r, SURFACE, 160, EPOCH, a, -1);
	CHECK(f.n == 1);
	capture_tick(r, t0 + CAPTURE_STALL_NS - 100000000ull);  /* under 500 ms: not stalled */
	CHECK(stats(r).stalled == 0);
	send_frame(r, SURFACE, 161, EPOCH, a, -1);
	CHECK(f.n == 2);                        /* both slots busy now */
	capture_tick(r, t0 + CAPTURE_STALL_NS + 1000000000ull); /* over 500 ms with no ACK: STALLED */
	s = stats(r);
	CHECK(s.stalled == 1);
	send_frame(r, SURFACE, 162, EPOCH, a, -1);
	CHECK(f.n == 2);                        /* publishing has stopped */
	CHECK(stats(r).dropped >= 1);
	capture_ack(r, SURFACE, 160, EPOCH);    /* the late ACK clears STALLED */
	CHECK(stats(r).acks == 1);
	send_frame(r, SURFACE, 163, EPOCH, a, -1);
	CHECK(f.n == 3);
	CHECK(f.pub[2].meta.frame == 163);
	capture_registry_free(r);
	printf("stalled: no ACK for 500 ms stops publishing (stalled=1); a late ACK resumes it\n");
}

static void test_synchronous_ack(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES];
	struct capture_stats s;

	f.ack_inside = 1;
	fill(a, sizeof(a), 12);
	send_frame(r, SURFACE, 170, EPOCH, a, -1);
	send_frame(r, SURFACE, 171, EPOCH, a, -1);
	send_frame(r, SURFACE, 172, EPOCH, a, -1);
	CHECK(f.n == 3);
	s = stats(r);
	CHECK(s.acks == 3);
	CHECK(s.dropped == 0 && s.stalled == 0);
	capture_registry_free(r);
	printf("synchronous ACK: three frames in a row reuse the two slots\n");
}

static void test_ring_unmap(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char a[FRAME_BYTES];

	f.ack_inside = 1;                       /* slots free at once, so both surfaces stay live */
	fill(a, sizeof(a), 13);
	send_frame_ring(r, RING, 31, 180, EPOCH, a, -1);
	send_frame_ring(r, RING + 1, 32, 181, EPOCH, a, -1);
	CHECK(f.n == 2);
	CHECK(stats(r).surfaces == 2);
	capture_ring_unmap(r, RING);            /* as capture_close() does */
	CHECK(stats(r).surfaces == 1);
	CHECK(f.unmaps == 1 && f.unmap_id == 31 && f.unmap_epoch == EPOCH);
	send_frame_ring(r, RING, 31, 182, EPOCH, a, -1);
	CHECK(f.n == 2);                        /* the closed ring's surface is not published again */
	send_frame_ring(r, RING + 1, 32, 183, EPOCH, a, -1);
	CHECK(f.n == 3);                        /* the other ring's surface is untouched */
	CHECK(f.pub[2].meta.surface_id == 32 && f.pub[2].meta.frame == 183);
	capture_registry_free(r);
	printf("ring unmap: one ring's surfaces are forgotten, another ring's keep publishing\n");
}

/*
 * Geometry is validated at offset 0, before a slot is allocated: every consumer reads stride * height bytes, so a
 * frame whose total_len differs (or whose width/height/stride/format is not sane) must be dropped whole, and the
 * surface must recover for the next, valid frame.
 */
static void send_bad_first_chunk(struct capture_registry *r, uint32_t surface_id, uint64_t frame, uint32_t width,
				 uint32_t height, uint32_t stride, uint32_t format, uint64_t total_len,
				 const unsigned char *src)
{
	struct bgr_capture_frame m;

	memset(&m, 0, sizeof(m));
	m.meta.surface_id = surface_id;
	m.meta.frame = frame;
	m.meta.epoch = EPOCH;
	m.meta.width = width;
	m.meta.height = height;
	m.meta.stride = stride;
	m.meta.format = format;
	m.total_len = total_len;
	m.offset = 0;
	m.len = CHUNK_BYTES;
	CHECK(capture_frame_chunk(r, RING, &m, src) == 0);
}

static void test_geometry(void)
{
	struct fake f;
	struct capture_registry *r = fake_registry(&f);
	unsigned char src[FRAME_BYTES];
	struct capture_stats s;

	fill(src, sizeof(src), 14);
	/* total_len is not stride * height: the host allocates 4096 but every reader would read 8192 */
	send_bad_first_chunk(r, SURFACE, 200, 64, 32, 256, BGR_CAPTURE_FMT_BGRA, 4096, src);
	/* stride smaller than one BGRA row */
	send_bad_first_chunk(r, SURFACE, 201, 64, 32, 128, BGR_CAPTURE_FMT_BGRA, 4096, src);
	/* not the one format V1 defines */
	send_bad_first_chunk(r, SURFACE, 202, 64, 32, 256, 0x42475240u, FRAME_BYTES, src);
	/* a zero dimension */
	send_bad_first_chunk(r, SURFACE, 203, 0, 32, 256, BGR_CAPTURE_FMT_BGRA, FRAME_BYTES, src);
	CHECK(f.n == 0);                        /* none of them was published */
	s = stats(r);
	CHECK(s.dropped == 4);
	send_frame(r, SURFACE, 204, EPOCH, src, -1);
	CHECK(f.n == 1);                        /* the next well-formed frame is assembled again */
	CHECK(f.pub[0].meta.frame == 204);
	CHECK(f.pub[0].sum == fnv1a(FNV_BASIS, src, sizeof(src)));
	capture_registry_free(r);
	printf("geometry: a frame whose total_len/stride/format/dimensions disagree is dropped whole (4), "
	       "and the surface recovers\n");
}

int main(void)
{
	test_one_frame();
	test_missing_chunk();
	test_new_frame_discards_partial();
	test_two_surfaces();
	test_both_slots_busy();
	test_epoch_change();
	test_unmap();
	test_stalled();
	test_synchronous_ack();
	test_ring_unmap();
	test_geometry();
	printf("capture-surface-test: all as expected\n");
	return 0;
}
