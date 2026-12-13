// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * The Route C chain below the guest's ScreenCaptureKit, with no guest: a capture producer -> beringia-gpud's
 * loopback device -> capture_surface.c's two slots -> viewer-link v2 -> a fake relay (this process's client).
 *
 * beringia-gpud runs separately on "loop:SOCK" (tests/gpu/route-c-chain.sh starts it); this process is both the
 * guest's capture ring and the relay. It asserts what the final review found missing:
 *
 * 1. a capture frame really reaches viewer-link v2: SETUP, FRAME with the surface's geometry and window origin,
 *    and the frame's pixels at the slot (the first byte carries the frame number's pattern);
 * 2. the relay's ACK really reaches capture_surface.c: more than two frames per surface are published in sequence
 *    with at most two in flight, so a broken ACK path would stall/drop the third;
 * 3. a capture UNMAP, an epoch change (resize/new stream) and a capture ring close all become viewer-link UNMAP
 *    for the right {surface_id, epoch};
 * 4. the 1080p rate case: 60 measured 1920x1080 BGRA frames (8,294,400 bytes each) through a 4 MiB ring, gpud's
 *    1 ms poll and the link, at >= 55 frames/s end to end (the capture-presenter gate's per-window floor). A 10 ms poll can move
 *    at most 4 MiB per pass (419 MB/s), below the 497 MB/s a 1080p60 stream needs, so this case fails without the
 *    1 ms poll bound (gpud does not arm the producer's GPU_KICK for capture rings).
 *
 * BERINGIA_CAPTURE_CHECK=1 on the daemon makes it log each published frame's FNV-1a checksum; this test prints the
 * same sum for frame 1, and the shell compares them. XM2V_RING is the loopback socket, BERINGIA_LINK2_SOCK the
 * daemon's viewer-link v2 socket.
 *
 *   capture-chain-test      exit 0 and "all as expected" when every check passed
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include "beringia/abi.h"
#include "beringia/gpu_loop.h"
#include "beringia/ring.h"
#include "beringia/capture.h"
#include "capture_ring.h"
#include "viewer_link2.h"

#define RING_DATA (4u << 20)
#define CHUNK (1u << 20)
#define FRAME_W 1920u
#define FRAME_H 1080u
#define FRAME_BYTES ((size_t)FRAME_W * FRAME_H * 4)
#define SURFACE 0x42470011u
#define SURFACE2 0x42470012u
#define WINDOW_X 120
#define WINDOW_Y (-30)
#define EPOCH 7ull
#define EPOCH2 9ull
#define WARMUP 5u
#define RATE_FRAMES 60u
#define MIN_FPS 55.0
#define FNV_BASIS 1469598103934665603ull

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d: %s\n", __LINE__, #x); exit(1); } } while (0)

static uint64_t now_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

static uint64_t fnv1a(const void *p, size_t n)
{
	const unsigned char *b = p;
	uint64_t h = FNV_BASIS;

	while (n--) {
		h ^= *b++;
		h *= 1099511628211ull;
	}
	return h;
}

static void hold_ms(int ms)
{
	struct timespec t = { ms / 1000, (long)(ms % 1000) * 1000000L };

	while (nanosleep(&t, &t) && errno == EINTR)
		;
}

static void close_fd(int *fd)
{
	if (*fd >= 0)
		close(*fd);
	*fd = -1;
}

/* ---- the guest's end: a capture ring through gpudev.c's loopback device ---- */

struct ring {
	int sock, memfd, host_bell;
	unsigned int id;
	void *base;
	uint64_t size, data;
	struct bgr guest;
};

/* the guest's kick: it rings the daemon's eventfd; an eventfd counter that is already nonzero is fine. */
static void ring_kick(struct ring *r)
{
	uint64_t one = 1;

	if (r->host_bell >= 0 && write(r->host_bell, &one, sizeof(one)) < 0 && errno != EAGAIN)
		fprintf(stderr, "capture-chain-test: kick: %s\n", strerror(errno));
}

static int ring_open(const char *path, struct ring *r)
{
	unsigned int size = BGR_HDR_PAGE + 2 * RING_DATA;
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	struct gpuloop_msg m = { GPULOOP_OPEN, 0, size, 0, BERINGIA_GPU_OPEN_CAPTURE };
	struct iovec iov = { &m, sizeof(m) };
	union { struct cmsghdr h; char b[CMSG_SPACE(2 * sizeof(int))]; } c;
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = c.b, .msg_controllen = sizeof(c.b) };
	int fds[2], err = 0;

	memset(r, 0, sizeof(*r));
	r->sock = r->memfd = r->host_bell = -1;
	r->base = MAP_FAILED;
	if (strlen(path) >= sizeof(sa.sun_path)) {
		errno = ENAMETOOLONG;
		return -1;
	}
	strcpy(sa.sun_path, path);
	memset(&c, 0, sizeof(c));
	r->sock = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
	r->memfd = memfd_create("beringia-capture-chain-test", MFD_CLOEXEC);
	if (r->sock < 0 || connect(r->sock, (struct sockaddr *)&sa, sizeof(sa)) || r->memfd < 0 ||
	    ftruncate(r->memfd, (off_t)size)) {
		err = errno;
		goto fail;
	}
	r->base = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, r->memfd, 0);
	if (r->base == MAP_FAILED) {
		err = errno;
		goto fail;
	}
	bgr_init_header(r->base, RING_DATA);
	fds[0] = r->memfd;
	fds[1] = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
	if (fds[1] < 0) {
		err = errno;
		goto fail;
	}
	CMSG_FIRSTHDR(&mh)->cmsg_level = SOL_SOCKET;
	CMSG_FIRSTHDR(&mh)->cmsg_type = SCM_RIGHTS;
	CMSG_FIRSTHDR(&mh)->cmsg_len = CMSG_LEN(sizeof(fds));
	memcpy(CMSG_DATA(CMSG_FIRSTHDR(&mh)), fds, sizeof(fds));
	if (sendmsg(r->sock, &mh, MSG_NOSIGNAL) != sizeof(m)) {
		err = errno;
		close(fds[1]);
		goto fail;
	}
	mh.msg_controllen = sizeof(c.b);
	if (recvmsg(r->sock, &mh, MSG_CMSG_CLOEXEC) != sizeof(m)) {
		err = EPROTO;
		close(fds[1]);
		goto fail;
	}
	for (struct cmsghdr *ch = CMSG_FIRSTHDR(&mh); ch; ch = CMSG_NXTHDR(&mh, ch))
		if (ch->cmsg_level == SOL_SOCKET && ch->cmsg_type == SCM_RIGHTS &&
		    ch->cmsg_len >= CMSG_LEN(sizeof(int))) {
			int got;

			memcpy(&got, CMSG_DATA(ch), sizeof(got));
			r->host_bell = got;     /* the daemon's doorbell, wired here but never rung: no wait is announced */
		}
	if (m.type != GPULOOP_OPENED || m.status)
		goto fail;
	r->id = m.id;
	r->size = size;
	r->data = RING_DATA;
	if (bgr_attach(&r->guest, r->base, size, 1)) {
		err = EPROTO;
		goto fail;
	}
	return 0;
fail:
	if (r->base != MAP_FAILED)
		munmap(r->base, size);
	close_fd(&r->sock);
	close_fd(&r->memfd);
	errno = err;
	return -1;
}

/* One HELLO/UNMAP message, with the same publish-per-write and kick as capture_ring.c's sender. */
static int ring_send_small(struct ring *r, const struct bgr_capture_hdr *h, const void *payload)
{
	const unsigned char *parts[2] = { (const unsigned char *)h, payload };
	size_t lens[2] = { sizeof(*h), h->len };
	uint64_t deadline = now_ns() + 2000000000ull;

	for (int part = 0; part < 2; part++) {
		const unsigned char *p = parts[part];
		size_t n = lens[part];

		while (n || bgr_pad_pending(&r->guest)) {
			uint64_t before = r->guest.out_pos;
			size_t k = bgr_write(&r->guest, p, n);

			if (r->guest.out_pos != before) {
				p += k;
				n -= k;
				if (bgr_publish(&r->guest))
					ring_kick(r);
			}
			if (!n && !bgr_pad_pending(&r->guest))
				break;
			if (r->guest.broken)
				return -EPIPE;
			if (now_ns() >= deadline)
				return -ETIMEDOUT;
			usleep(100);
		}
	}
	return 0;
}

static int ring_hello(struct ring *r)
{
	struct {
		struct bgr_capture_hdr h;
		struct bgr_capture_hello hello;
	} msg;

	memset(&msg, 0, sizeof(msg));
	msg.h.op = BGR_CAPTURE_OP_HELLO;
	msg.h.version = BGR_CAPTURE_VERSION;
	msg.h.len = sizeof(msg.hello);
	msg.hello.version = BGR_CAPTURE_VERSION;
	msg.hello.max_chunk = BGR_CAPTURE_CHUNK_MAX;
	return ring_send_small(r, &msg.h, &msg.hello);
}

static int ring_unmap(struct ring *r, uint32_t surface_id, uint64_t epoch)
{
	struct {
		struct bgr_capture_hdr h;
		struct bgr_capture_unmap u;
	} msg;

	memset(&msg, 0, sizeof(msg));
	msg.h.op = BGR_CAPTURE_OP_UNMAP;
	msg.h.version = BGR_CAPTURE_VERSION;
	msg.h.len = sizeof(msg.u);
	msg.u.surface_id = surface_id;
	msg.u.epoch = epoch;
	return ring_send_small(r, &msg.h, &msg.u);
}

static void ring_close(struct ring *r)
{
	struct gpuloop_msg m = { GPULOOP_CLOSE, 0, 0, 0, 0 };
	struct iovec iov = { &m, sizeof(m) };
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1 };

	sendmsg(r->sock, &mh, MSG_NOSIGNAL | MSG_DONTWAIT);    // the hang-up also closes it
	munmap(r->base, r->size);
	close_fd(&r->sock);
	close_fd(&r->memfd);
	close_fd(&r->host_bell);
}

/* ---- the relay's end: a viewer-link v2 client that ACKs and checks what it got ---- */

struct viewer {
	struct bgr_link2_client *client;
	_Atomic unsigned setups;
	_Atomic unsigned acked1, acked2;
	_Atomic unsigned unmaps1, unmaps2;
	_Atomic unsigned bad;
	_Atomic int first_sum_ok;
	uint64_t first_sum;
	_Atomic int stop;
	int failed;
};

static void viewer_setup(void *ctx, const void *base, size_t len)
{
	(void)base;
	(void)len;
	__atomic_fetch_add(&((struct viewer *)ctx)->setups, 1, __ATOMIC_RELAXED);
}

static void viewer_frame(void *ctx, const struct bgr_link2_frame *msg, const struct capture_frame_meta *meta,
			 const void *pixels)
{
	struct viewer *v = ctx;
	uint32_t expect_id = msg->surface_id;
	unsigned char first = ((const unsigned char *)pixels)[0];
	unsigned char want = (unsigned char)(0x40u + (msg->frame & 0x3fu));

	if (meta->surface_id != expect_id || meta->frame != msg->frame || meta->epoch != msg->epoch ||
	    meta->window_x != WINDOW_X || meta->window_y != WINDOW_Y ||
	    !meta->width || !meta->height || meta->stride < meta->width * 4 ||
	    meta->format != BGR_LINK2_FMT_BGRA || first != want) {
		__atomic_fetch_add(&v->bad, 1, __ATOMIC_RELAXED);
	} else if (msg->surface_id == SURFACE && msg->frame == 1) {
		v->first_sum = fnv1a(pixels, (size_t)meta->stride * meta->height);
		__atomic_store_n(&v->first_sum_ok, 1, __ATOMIC_RELEASE);
	}
	if (msg->surface_id == SURFACE)
		__atomic_fetch_add(&v->acked1, 1, __ATOMIC_RELAXED);
	else if (msg->surface_id == SURFACE2)
		__atomic_fetch_add(&v->acked2, 1, __ATOMIC_RELAXED);
	if (bgr_link2_client_ack(v->client, msg->surface_id, msg->frame, msg->epoch) < 0)
		__atomic_fetch_add(&v->bad, 1, __ATOMIC_RELAXED);
}

static void viewer_unmap(void *ctx, uint32_t surface_id, uint64_t epoch)
{
	struct viewer *v = ctx;

	(void)epoch;
	if (surface_id == SURFACE)
		__atomic_fetch_add(&v->unmaps1, 1, __ATOMIC_RELAXED);
	else if (surface_id == SURFACE2)
		__atomic_fetch_add(&v->unmaps2, 1, __ATOMIC_RELAXED);
	else
		__atomic_fetch_add(&v->bad, 1, __ATOMIC_RELAXED);
}

static void *viewer_main(void *arg)
{
	struct viewer *v = arg;

	while (!__atomic_load_n(&v->stop, __ATOMIC_ACQUIRE)) {
		int rc = bgr_link2_client_poll(v->client, 20);

		if (rc < 0 && !__atomic_load_n(&v->stop, __ATOMIC_ACQUIRE)) {
			fprintf(stderr, "capture-chain-test: viewer: the link died\n");
			v->failed = 1;
			break;
		}
	}
	return NULL;
}

static void viewer_start(struct viewer *v, const char *path)
{
	struct bgr_link2_client_cbs cbs;
	char err[256];
	uint64_t deadline = now_ns() + 5000000000ull;

	memset(v, 0, sizeof(*v));
	memset(&cbs, 0, sizeof(cbs));
	cbs.setup = viewer_setup;
	cbs.frame = viewer_frame;
	cbs.unmap = viewer_unmap;
	while (!(v->client = bgr_link2_client_connect(path, getuid(), err, sizeof(err)))) {
		if (now_ns() >= deadline) {
			fprintf(stderr, "capture-chain-test: viewer link %s: %s\n", path, err);
			exit(1);
		}
		hold_ms(20);
	}
	bgr_link2_client_set_cbs(v->client, &cbs, v);
}

static int wait_count(_Atomic unsigned *counter, unsigned want, int timeout_ms)
{
	uint64_t deadline = now_ns() + (uint64_t)timeout_ms * 1000000ull;

	while (__atomic_load_n(counter, __ATOMIC_ACQUIRE) < want) {
		if (now_ns() >= deadline)
			return -ETIMEDOUT;
		usleep(500);
	}
	return 0;
}

/* ---- the producer ---- */

static void sender_wait(void *ctx)
{
	(void)ctx;
	usleep(50);
}

static _Atomic unsigned kicks;

static void sender_kick(void *ctx)
{
	ring_kick(ctx);
	__atomic_fetch_add(&kicks, 1, __ATOMIC_RELAXED);
}

static void frame_meta(struct capture_frame_meta *m, uint32_t surface_id, uint64_t frame, uint64_t epoch)
{
	memset(m, 0, sizeof(*m));
	m->surface_id = surface_id;
	m->window_id = 1;
	m->window_x = WINDOW_X;
	m->window_y = WINDOW_Y;
	m->frame = frame;
	m->epoch = epoch;
	m->display_time = 1000000000ull + frame;
	m->width = FRAME_W;
	m->height = FRAME_H;
	m->stride = FRAME_W * 4;
	m->format = BGR_CAPTURE_FMT_BGRA;
	m->dirty_w = FRAME_W;
	m->dirty_h = FRAME_H;
}

int main(void)
{
	const char *ring_path = getenv("XM2V_RING");
	const char *link2_path = getenv("BERINGIA_LINK2_SOCK");
	struct capture_frame_meta meta;
	struct bgr_capture_callbacks cb;
	struct viewer viewer;
	struct ring ring;
	pthread_t viewer_thread;
	unsigned char *frame;
	unsigned sent, total;
	uint64_t start = 0, end, first_sum = 0;
	double fps;
	int rc;

	if (!ring_path || !link2_path) {
		fprintf(stderr, "capture-chain-test: XM2V_RING and BERINGIA_LINK2_SOCK are required\n");
		return 2;
	}
	frame = malloc(FRAME_BYTES);
	CHECK(frame);
	memset(frame, 0, FRAME_BYTES);

	/* The relay first: the daemon's socket exists before any surface is published. */
	viewer_start(&viewer, link2_path);
	CHECK(pthread_create(&viewer_thread, NULL, viewer_main, &viewer) == 0);

	CHECK(ring_open(ring_path, &ring) == 0);
	CHECK(ring.host_bell >= 0);     /* the loopback's doorbell, wired but never rung: gpud does not arm it */
	CHECK(ring_hello(&ring) == 0);

	cb.wait = sender_wait;
	cb.kick = sender_kick;
	cb.ctx = &ring;

	/* Two frames in flight at most: the registry and the link each have two slots, so no frame is
	 * refused by either pool, and a missing ACK from the relay would stop the third send. */
	total = WARMUP + RATE_FRAMES;
	start = 0;
	for (sent = 0; sent < total; sent++) {
		unsigned frame_no = sent + 1;

		while (sent > 0 && sent - __atomic_load_n(&viewer.acked1, __ATOMIC_ACQUIRE) >= 2)
			CHECK(wait_count(&viewer.acked1, sent - 1, 5000) == 0);
		if (sent == WARMUP)
			start = now_ns();
		memset(frame, (int)(0x40u + (frame_no & 0x3fu)), FRAME_BYTES);
		frame_meta(&meta, SURFACE, frame_no, EPOCH);
		rc = bgr_capture_send(&ring.guest, &meta, frame, FRAME_BYTES, CHUNK,
				      now_ns() + 5000000000ull, &cb);
		CHECK(rc == 0);
		if (frame_no == 1)
			first_sum = fnv1a(frame, FRAME_BYTES);
	}
	CHECK(wait_count(&viewer.acked1, total, 10000) == 0);
	end = now_ns();
	CHECK(__atomic_load_n(&viewer.setups, __ATOMIC_ACQUIRE) >= 1);
	CHECK(__atomic_load_n(&viewer.bad, __ATOMIC_ACQUIRE) == 0);
	CHECK(__atomic_load_n(&viewer.first_sum_ok, __ATOMIC_ACQUIRE) == 1);
	CHECK(viewer.first_sum == first_sum);
	fps = (double)RATE_FRAMES * 1e9 / (double)(end - start);
	printf("capture-chain-test: frame 1 sum=%016llx; %u frames, %.1f fps, kicks=%u over the 1080p rate case\n",
	       (unsigned long long)first_sum, total, fps, __atomic_load_n(&kicks, __ATOMIC_ACQUIRE));
	CHECK(fps >= MIN_FPS);

	/* A capture UNMAP must withdraw the surface from the relay. */
	CHECK(ring_unmap(&ring, SURFACE, EPOCH) == 0);
	CHECK(wait_count(&viewer.unmaps1, 1, 5000) == 0);

	/* A second surface, then an epoch change (resize/new stream): the old epoch must be withdrawn from
	 * the relay before the new epoch's frame is published. */
	memset(frame, 0x41, FRAME_BYTES);       /* frame 1's pattern, which viewer_frame checks */
	frame_meta(&meta, SURFACE2, 1, EPOCH2);
	rc = bgr_capture_send(&ring.guest, &meta, frame, FRAME_BYTES, CHUNK, now_ns() + 5000000000ull, &cb);
	CHECK(rc == 0);
	CHECK(wait_count(&viewer.acked2, 1, 10000) == 0);
	memset(frame, 0x42, FRAME_BYTES);       /* frame 2's pattern, under the new epoch */
	frame_meta(&meta, SURFACE2, 2, EPOCH2 + 1);
	rc = bgr_capture_send(&ring.guest, &meta, frame, FRAME_BYTES, CHUNK, now_ns() + 5000000000ull, &cb);
	CHECK(rc == 0);
	CHECK(wait_count(&viewer.unmaps2, 1, 5000) == 0);
	CHECK(wait_count(&viewer.acked2, 2, 10000) == 0);

	/* The ring closes: capture_close()'s ring unmap must reach the relay for the live epoch too. */
	ring_close(&ring);
	CHECK(wait_count(&viewer.unmaps2, 2, 5000) == 0);

	__atomic_store_n(&viewer.stop, 1, __ATOMIC_RELEASE);
	CHECK(pthread_join(viewer_thread, NULL) == 0);
	CHECK(!viewer.failed);
	bgr_link2_client_destroy(viewer.client);
	printf("capture-chain-test: setup=%u acks=%u+%u unmaps=%u+%u, all as expected\n",
	       __atomic_load_n(&viewer.setups, __ATOMIC_ACQUIRE),
	       __atomic_load_n(&viewer.acked1, __ATOMIC_ACQUIRE),
	       __atomic_load_n(&viewer.acked2, __ATOMIC_ACQUIRE),
	       __atomic_load_n(&viewer.unmaps1, __ATOMIC_ACQUIRE),
	       __atomic_load_n(&viewer.unmaps2, __ATOMIC_ACQUIRE));
	free(frame);
	return 0;
}
