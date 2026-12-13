// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The Route C capture ring alone (capture.h, capture_ring.c), on a real 64 KiB ring (ring.h) with both sides in one
 * process and a pthread as the reader:
 *
 * 1. format: the wire structures' sizes and the one offset the host indexes by, and the chunk count of a 1080p frame.
 * 2. parse: a valid 24 + 96 byte message parses; a tampered version or payload length is -EINVAL.
 * 3. broken: a producer tail more than data_size past the head is -EPIPE.
 * 4. timeout: no reader, so the 64 KiB ring fills, and a 100 ms deadline is -ETIMEDOUT.
 * 5. kick: a publish that finds the host waiting for data calls the sender's kick callback; an awake host is not rung.
 * 6. stream: 1920x1080x4 bytes sent in 1 MiB chunks through the 64 KiB ring; the reader parses every message,
 *    reassembles by offset and checks the checksum and bytes against the source. The ring is far smaller than one
 *    chunk, so this is the case that fails unless every write that made progress is published.
 *
 *   capture-ring-test       exit 0 and "all as expected" when every check passed
 */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include "capture_ring.h"

#define FRAME_W 1920u
#define FRAME_H 1080u
#define FRAME_BYTES ((size_t)FRAME_W * FRAME_H * 4)
#define MAX_CHUNK (1u << 20)
#define FNV_BASIS 1469598103934665603ull

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d: %s\n", __LINE__, #x); exit(1); } } while (0)

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

static void wait_noop(void *ctx) { (void)ctx; }

/* The sender's callbacks: no wait side effect; the kick counter is for test_kick. */
static int kicks;

static void kick_count(void *ctx) { (void)ctx; kicks++; }

static const struct bgr_capture_callbacks no_callbacks;
static const struct bgr_capture_callbacks kick_callbacks = { wait_noop, kick_count, NULL };

static uint64_t fnv1a(uint64_t h, const void *p, size_t n)
{
	const unsigned char *b = p;

	while (n--) {
		h ^= *b++;
		h *= 1099511628211ull;
	}
	return h;
}

struct ring {
	void *base;
	uint64_t size, data;
	struct bgr guest, host;
};

static void ring_open(struct ring *r)
{
	r->data = 64u << 10;
	r->size = BGR_HDR_PAGE + 2 * r->data;
	r->base = mmap(NULL, r->size, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
	CHECK(r->base != MAP_FAILED);
	bgr_init_header(r->base, r->data);
	CHECK(bgr_attach(&r->guest, r->base, r->size, 1) == 0);
	CHECK(bgr_attach(&r->host, r->base, r->size, 0) == 0);
}

static void ring_close(struct ring *r) { CHECK(munmap(r->base, r->size) == 0); }

static void test_format(void)
{
	CHECK(sizeof(struct bgr_capture_hdr) == 24);
	CHECK(sizeof(struct bgr_capture_hello) == 16);
	CHECK(sizeof(struct capture_frame_meta) == 72);
	CHECK(sizeof(struct bgr_capture_frame) == 96);
	CHECK(sizeof(struct bgr_capture_unmap) == 16);
	CHECK(offsetof(struct bgr_capture_frame, meta) == 0);
	CHECK(offsetof(struct bgr_capture_frame, len) == 88);
	CHECK(offsetof(struct capture_frame_meta, window_x) == 8);
	CHECK(offsetof(struct capture_frame_meta, window_y) == 12);
	CHECK(BGR_CAPTURE_VERSION == 2u);
	CHECK(BGR_CAPTURE_CHUNK_MAX == (1u << 20));
	CHECK(bgr_capture_chunk_count(8294400, 1u << 20) == 8);
	printf("format: 24/16/72/96/16 bytes, window origin at 8/12, 8294400 bytes in 8 chunks\n");
}

static void test_parse(void)
{
	struct {
		struct bgr_capture_hdr h;
		struct bgr_capture_frame f;
	} msg;
	struct bgr_capture_frame out;

	memset(&msg, 0, sizeof(msg));
	msg.h.op = BGR_CAPTURE_OP_FRAME;
	msg.h.version = BGR_CAPTURE_VERSION;
	msg.f.total_len = 64;
	msg.f.len = 64;
	msg.h.len = sizeof(msg.f) + msg.f.len;
	CHECK(bgr_capture_parse(&msg, sizeof(msg), &out) == 0);
	CHECK(memcmp(&out, &msg.f, sizeof(out)) == 0);

	msg.h.version = BGR_CAPTURE_VERSION + 1;
	CHECK(bgr_capture_parse(&msg, sizeof(msg), &out) == -EINVAL);

	msg.h.version = BGR_CAPTURE_VERSION;
	msg.h.len++;
	CHECK(bgr_capture_parse(&msg, sizeof(msg), &out) == -EINVAL);

	msg.h.len = sizeof(msg.f) + msg.f.len;
	CHECK(bgr_capture_parse(&msg, sizeof(msg) - 1, &out) == -EINVAL);
	printf("parse: a valid message; a bad version, a bad length and a short buffer are -EINVAL\n");
}

static void test_broken(void)
{
	struct ring ring;
	struct capture_frame_meta meta;
	unsigned char px[4096];
	int rc;

	memset(&meta, 0, sizeof(meta));
	meta.surface_id = 9;
	memset(px, 0x5a, sizeof(px));
	ring_open(&ring);
	/* the guest produces on tx; a tx_tail past tx_head is the broken ring bgr_room() detects */
	__atomic_store_n(&ring.guest.h->tx_tail, ring.data + 8, __ATOMIC_RELEASE);
	rc = bgr_capture_send(&ring.guest, &meta, px, sizeof(px), MAX_CHUNK, 0, &no_callbacks);
	CHECK(rc == -EPIPE);
	CHECK(ring.guest.broken);
	ring_close(&ring);
	printf("broken: a tail %llu bytes past the head is -EPIPE\n", (unsigned long long)ring.data);
}

static void test_timeout(void)
{
	struct ring ring;
	struct capture_frame_meta meta;
	unsigned char px[256 << 10];
	uint64_t t0, dt;
	int rc;

	memset(&meta, 0, sizeof(meta));
	meta.surface_id = 4;
	memset(px, 0xa5, sizeof(px));
	ring_open(&ring);
	t0 = now_ns();
	rc = bgr_capture_send(&ring.guest, &meta, px, sizeof(px), MAX_CHUNK, t0 + 100000000ull, &no_callbacks);
	dt = now_ns() - t0;
	CHECK(rc == -ETIMEDOUT);
	CHECK(!ring.guest.broken);
	CHECK(dt >= 100000000ull);
	CHECK(dt < 2000000000ull);
	ring_close(&ring);
	printf("timeout: no reader, a 100 ms deadline is -ETIMEDOUT after %llu ms\n", (unsigned long long)(dt / 1000000));
}

/*
 * The host's doorbell: bgr_publish answers whether the consumer announced BGR_WAIT_DATA, and the sender's kick
 * callback must run exactly then. The host here is the same ring's other side; no reader is needed for a small
 * frame, so this isolates the publish answer from the data path.
 */
static void test_kick(void)
{
	struct ring ring;
	struct capture_frame_meta meta;
	unsigned char px[4096];
	int rc;

	memset(&meta, 0, sizeof(meta));
	meta.surface_id = 5;
	meta.frame = 1;
	memset(px, 0x33, sizeof(px));
	ring_open(&ring);

	kicks = 0;
	bgr_sleep_begin(&ring.host, BGR_WAIT_DATA);
	rc = bgr_capture_send(&ring.guest, &meta, px, sizeof(px), MAX_CHUNK, 0, &kick_callbacks);
	CHECK(rc == 0);
	CHECK(kicks > 0);               /* the host said it was about to sleep: ring it */
	bgr_sleep_end(&ring.host, BGR_WAIT_DATA);

	kicks = 0;
	meta.frame = 2;
	rc = bgr_capture_send(&ring.guest, &meta, px, sizeof(px), MAX_CHUNK, 0, &kick_callbacks);
	CHECK(rc == 0);
	CHECK(kicks == 0);              /* awake: no doorbell for a publish it will see by polling */
	ring_close(&ring);
	printf("kick: a publish with the host waiting rings it; an awake host is not rung\n");
}

struct reader {
	struct ring *ring;
	const struct capture_frame_meta *meta;
	size_t total, got_bytes;
	unsigned char *got;
	uint64_t sum;
	unsigned msgs;
	int failed;
};

static int read_exact(struct reader *rd, void *p, size_t n)
{
	unsigned char *b = p;

	while (n) {
		size_t k = bgr_read(&rd->ring->host, b, n);

		if (k) {
			b += k;
			n -= k;
			bgr_consumed(&rd->ring->host);
		} else if (rd->ring->host.broken) {
			return -1;
		} else {
			sched_yield();
		}
	}
	return 0;
}

static void fail(struct reader *rd, const char *what, unsigned msg)
{
	fprintf(stderr, "FAIL: reader: message %u: %s\n", msg, what);
	rd->failed = 1;
}

static void *reader_main(void *arg)
{
	struct reader *rd = arg;
	unsigned char msg[sizeof(struct bgr_capture_hdr) + sizeof(struct bgr_capture_frame)];
	unsigned char *chunk = malloc(BGR_CAPTURE_CHUNK_MAX);

	CHECK(chunk);
	while (rd->got_bytes < rd->total) {
		struct bgr_capture_hdr h;
		struct bgr_capture_frame f;

		if (read_exact(rd, msg, sizeof(msg))) {
			fail(rd, "the ring ended", rd->msgs);
			break;
		}
		memcpy(&h, msg, sizeof(h));
		if (bgr_capture_parse(msg, sizeof(msg), &f)) {
			fail(rd, "parse failed", rd->msgs);
			break;
		}
		if (h.op != BGR_CAPTURE_OP_FRAME || h.version != BGR_CAPTURE_VERSION || h.seq != rd->msgs) {
			fail(rd, "bad header", rd->msgs);
			break;
		}
		if (memcmp(&f.meta, rd->meta, sizeof(f.meta)) || f.total_len != rd->total ||
		    f.offset != rd->got_bytes || f.flags != 0 || f.len == 0 || f.len > BGR_CAPTURE_CHUNK_MAX) {
			fail(rd, "bad descriptor", rd->msgs);
			break;
		}
		if (read_exact(rd, chunk, f.len)) {
			fail(rd, "the chunk ended", rd->msgs);
			break;
		}
		memcpy(rd->got + f.offset, chunk, f.len);
		rd->sum = fnv1a(rd->sum, chunk, f.len);
		rd->got_bytes += f.len;
		rd->msgs++;
	}
	free(chunk);
	return NULL;
}

static void test_stream(void)
{
	struct ring ring;
	struct capture_frame_meta meta;
	struct reader rd;
	unsigned char *src = malloc(FRAME_BYTES);
	uint64_t want_sum;
	pthread_t th;
	int rc;

	CHECK(src);
	for (size_t i = 0; i < FRAME_BYTES; i++)
		src[i] = (unsigned char)(i * 131 + (i >> 9) + 7);
	want_sum = fnv1a(FNV_BASIS, src, FRAME_BYTES);

	memset(&meta, 0, sizeof(meta));
	meta.surface_id = 3;
	meta.window_id = 17;
	meta.window_x = -12;
	meta.window_y = 34;
	meta.frame = 42;
	meta.epoch = 2;
	meta.display_time = 123456789;
	meta.width = FRAME_W;
	meta.height = FRAME_H;
	meta.stride = FRAME_W * 4;
	meta.format = 0x42475241u;      /* 'BGRA', the IOSurface byte order */
	meta.dirty_x = 10;
	meta.dirty_y = 20;
	meta.dirty_w = 100;
	meta.dirty_h = 200;

	memset(&rd, 0, sizeof(rd));
	rd.ring = &ring;
	rd.meta = &meta;
	rd.total = FRAME_BYTES;
	rd.got = malloc(FRAME_BYTES);
	rd.sum = FNV_BASIS;
	CHECK(rd.got);

	ring_open(&ring);
	CHECK(pthread_create(&th, NULL, reader_main, &rd) == 0);
	/* the reader never sleeps here, so the 10 s deadline only catches a reader that gave up */
	rc = bgr_capture_send(&ring.guest, &meta, src, FRAME_BYTES, MAX_CHUNK, now_ns() + 10000000000ull,
			      &no_callbacks);
	CHECK(pthread_join(th, NULL) == 0);
	CHECK(rc == 0);
	CHECK(!rd.failed);
	CHECK(rd.got_bytes == FRAME_BYTES);
	CHECK(rd.msgs == (unsigned)bgr_capture_chunk_count(FRAME_BYTES, MAX_CHUNK));
	CHECK(rd.sum == want_sum);
	CHECK(memcmp(rd.got, src, FRAME_BYTES) == 0);
	ring_close(&ring);
	printf("stream: %zu bytes in %u messages through a 64 KiB ring, checksum %016llx as the source\n",
	       FRAME_BYTES, rd.msgs, (unsigned long long)rd.sum);
	free(src);
	free(rd.got);
}

int main(void)
{
	test_format();
	test_parse();
	test_broken();
	test_timeout();
	test_kick();
	test_stream();
	printf("capture-ring-test: all as expected\n");
	return 0;
}
