// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * Two capture rings whose FRAME chunks are interleaved across drains, through gpudev.c's loopback device.
 *
 * Ring A's 1024-byte chunk is written in two halves with a whole frame on ring B between them: the daemon drains A
 * mid-chunk (its second half has not been published yet), drains B, then drains the rest of A. If the two rings shared
 * one chunk buffer, A's published frame would be B's first half followed by A's second half (silent corruption). With
 * a buffer per ring, each published frame is its own bytes.
 *
 * gpud runs with BERINGIA_CAPTURE_CHECK=1, so its A3 sink logs each published frame's checksum. This test prints the
 * checksums of the frames it sent; test-loopback.sh compares them with the daemon's lines.
 *
 *   capture-rings-test      exit 0 when both frames were written; XM2V_RING is the loopback socket
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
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

#define RING_DATA (64u << 10)
#define CHUNK_BYTES 1024u
#define HALF (CHUNK_BYTES / 2)
#define HDR (sizeof(struct bgr_capture_hdr) + sizeof(struct bgr_capture_frame))
#define MSG_SIZE (HDR + CHUNK_BYTES)

struct ring {
	int sock, memfd, bell;
	unsigned int id;
	void *base;
	uint64_t size;
	struct bgr guest;
};

static void hold_ms(int ms)
{
	struct timespec t = { ms / 1000, (long)(ms % 1000) * 1000000L };

	while (nanosleep(&t, &t) && errno == EINTR)
		;
}

static uint64_t fnv1a(const void *p, size_t n)
{
	const unsigned char *b = p;
	uint64_t h = 1469598103934665603ull;

	while (n--) {
		h ^= *b++;
		h *= 1099511628211ull;
	}
	return h;
}

static void close_fd(int *fd)
{
	if (*fd >= 0)
		close(*fd);
	*fd = -1;
}

// gpudev.c's loopback device: 0 or -1 (errno); the ring stays mapped and the connection open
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
	r->sock = r->memfd = r->bell = -1;
	r->base = MAP_FAILED;
	if (strlen(path) >= sizeof(sa.sun_path)) {
		errno = ENAMETOOLONG;
		return -1;
	}
	strcpy(sa.sun_path, path);
	memset(&c, 0, sizeof(c));
	r->sock = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
	r->memfd = memfd_create("beringia-capture-rings-test", MFD_CLOEXEC);
	if (r->sock < 0 || connect(r->sock, (struct sockaddr *)&sa, sizeof(sa)) || r->memfd < 0 ||
	    ftruncate(r->memfd, (off_t)size)) {
		err = errno;
		goto fail;
	}
	r->base = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, r->memfd, 0);
	r->bell = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
	if (r->base == MAP_FAILED || r->bell < 0) {
		err = errno;
		goto fail;
	}
	bgr_init_header(r->base, RING_DATA);
	fds[0] = r->memfd;
	fds[1] = r->bell;
	CMSG_FIRSTHDR(&mh)->cmsg_level = SOL_SOCKET;
	CMSG_FIRSTHDR(&mh)->cmsg_type = SCM_RIGHTS;
	CMSG_FIRSTHDR(&mh)->cmsg_len = CMSG_LEN(sizeof(fds));
	memcpy(CMSG_DATA(CMSG_FIRSTHDR(&mh)), fds, sizeof(fds));
	if (sendmsg(r->sock, &mh, MSG_NOSIGNAL) != sizeof(m)) {
		err = errno;
		goto fail;
	}
	mh.msg_controllen = sizeof(c.b);
	if (recvmsg(r->sock, &mh, MSG_CMSG_CLOEXEC) != sizeof(m)) {
		err = EPROTO;
		goto fail;
	}
	/* the daemon's doorbell arrives with the answer; this test never rings it, so it goes back at once */
	for (struct cmsghdr *ch = CMSG_FIRSTHDR(&mh); ch; ch = CMSG_NXTHDR(&mh, ch))
		if (ch->cmsg_level == SOL_SOCKET && ch->cmsg_type == SCM_RIGHTS &&
		    ch->cmsg_len >= CMSG_LEN(sizeof(int))) {
			int got;

			memcpy(&got, CMSG_DATA(ch), sizeof(got));
			close(got);
		}
	if (m.type != GPULOOP_OPENED || m.status) {
		err = EPROTO;
		goto fail;
	}
	r->id = m.id;
	r->size = size;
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
	close_fd(&r->bell);
	errno = err;
	return -1;
}

struct message {
	struct bgr_capture_hdr h;
	struct bgr_capture_frame f;
	unsigned char px[CHUNK_BYTES];
};

static void message_init(struct message *m, uint32_t surface_id, unsigned seed)
{
	memset(m, 0, sizeof(*m));
	m->h.op = BGR_CAPTURE_OP_FRAME;
	m->h.version = BGR_CAPTURE_VERSION;
	m->h.len = sizeof(m->f) + CHUNK_BYTES;
	m->h.seq = 0;
	m->f.meta.surface_id = surface_id;
	m->f.meta.window_id = 1;
	m->f.meta.frame = 1;
	m->f.meta.epoch = 1;
	m->f.meta.display_time = 1000;
	m->f.meta.width = 64;
	m->f.meta.height = 4;
	m->f.meta.stride = 256;
	m->f.meta.format = 0x42475241u;        /* 'BGRA' */
	m->f.meta.dirty_w = 64;
	m->f.meta.dirty_h = 4;
	m->f.total_len = CHUNK_BYTES;
	m->f.offset = 0;
	m->f.len = CHUNK_BYTES;
	m->f.flags = 0;
	for (unsigned i = 0; i < CHUNK_BYTES; i++)
		m->px[i] = (unsigned char)(i * 37u + seed);
}

static void send_part(struct ring *r, const void *p, size_t n)
{
	size_t k = bgr_write(&r->guest, p, n);

	if (k != n) {
		fprintf(stderr, "capture-rings-test: ring %u: short write %zu of %zu\n", r->id, k, n);
		exit(2);
	}
	bgr_publish(&r->guest);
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
	close_fd(&r->bell);
}

int main(void)
{
	const char *path = getenv("XM2V_RING");
	struct message ma, mb;
	struct ring a, b;

	if (!path) {
		fprintf(stderr, "capture-rings-test: XM2V_RING is not set\n");
		return 2;
	}
	if (ring_open(path, &a) || ring_open(path, &b)) {
		fprintf(stderr, "capture-rings-test: open: %s\n", strerror(errno));
		return 2;
	}
	message_init(&ma, 0x2222, 0xa0);
	message_init(&mb, 0x3333, 0xb0);

	/* A mid-chunk, a poll pass for the daemon to take it, a whole B frame, then A's second half */
	send_part(&a, &ma, HDR + HALF);
	hold_ms(100);
	send_part(&b, &mb, MSG_SIZE);
	hold_ms(100);
	send_part(&a, (const unsigned char *)&ma + HDR + HALF, HALF);
	hold_ms(300);

	printf("capture-rings-test: A surface=%u sum=%016llx; B surface=%u sum=%016llx\n",
	       ma.f.meta.surface_id, (unsigned long long)fnv1a(ma.px, sizeof(ma.px)),
	       mb.f.meta.surface_id, (unsigned long long)fnv1a(mb.px, sizeof(mb.px)));
	ring_close(&a);
	ring_close(&b);
	return 0;
}
