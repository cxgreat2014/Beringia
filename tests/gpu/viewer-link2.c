/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * viewer-link v2: the multi-surface frame bus, without a guest, a daemon or a relay.
 *
 *   tests/gpu/viewer-link2.sh
 *
 * The test process creates a bgr_link2_server (as beringia-gpud will) and forks a fake viewer. The
 * viewer speaks the wire protocol directly: it connects, sends HELLO, receives SETUP and maps the
 * memfd, receives FRAME doorbells, copies the slot each one names and checks its pixels, and sends
 * ACKs over the socket. A small pipe from the test process tells the viewer when to ACK, so the
 * publish/ACK interleaving is deterministic; a second pipe reports progress.
 *
 * The session (SURF_A and SURF_B have different geometries to pin the per-surface table):
 *
 *   1. SETUP arrives before anything was published: magic/version/map_size, no surfaces;
 *   2. A frame 1 and 2 fill both slots; A frame 3 is refused (-EAGAIN), never overwriting frame 1;
 *      B frames 1 and 2 likewise, B frame 3 refused;
 *   3. FRAME carries {surface_id, frame, slot, epoch} and the named slot holds that frame's pixels;
 *      the two frames of a surface used different slots;
 *   4. the viewer ACKs B2 twice (the duplicate must free nothing) and A2 (out of order across
 *      surfaces) plus an A2 with a wrong epoch (mismatched, ignored); the ACK callbacks see exactly
 *      B2 and A2, in that order, and stats.ignored_acks counts both ignored ACKs;
 *   5. A3 succeeds into the slot A2 released; A4 is still refused (A1 holds the other slot), so the
 *      duplicate ACK did not free another frame's slot; B3 likewise, B4 refused;
 *   6. the viewer ACKs A3, A1, B3, B1 (out of order within each surface); callbacks match;
 *   7. A4 publishes into A1's slot; the viewer receives it and does not ACK it. It then disconnects.
 *   8. a new viewer connects and gets SETUP rebuilt with both surfaces; it presents and ACKs each
 *      surface's latest frame from the header: A4 (still in flight, so this is the reconnect
 *      recovery) and B3 (a duplicate, counted and ignored);
 *   9. A5 publishes, the new viewer sees and ACKs it;
 *  10. UNMAP with a stale epoch is ignored; UNMAP with the live epoch withdraws B, every viewer is
 *      told, and the header entry is cleared.
 *
 * Exit 0 ("viewer-link2: overall PASS") only when every check passed.
 */
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#include "viewer_link2.h"

#define CHECK(x) do { if (!(x)) {								\
		fprintf(stderr, "viewer-link2: FAIL:%d: %s\n", __LINE__, #x);			\
		exit(1);									\
	} } while (0)

#define SURF_A 101u
#define SURF_B 202u
#define EPOCH_A 11ull
#define EPOCH_B 22ull
#define WA 96u
#define HA 48u
#define WB 64u
#define HB 32u
#define STR_A (WA * 4u)
#define STR_B (WB * 4u)
#define LEN_A ((size_t)STR_A * HA)
#define LEN_B ((size_t)STR_B * HB)

/* A pixel carries the surface, the frame and its position: a slot holding another frame is visible. */
static uint32_t pattern(uint32_t sid, uint64_t frame, uint32_t x, uint32_t y)
{
	return 0xff000000u | ((sid & 0xffu) << 16) | ((frame & 0xffu) << 8) |
	       ((x * 7u + y) & 0xffu);
}

static void fill(uint8_t *buf, uint32_t w, uint32_t h, uint32_t stride, uint32_t sid, uint64_t frame)
{
	uint32_t x, y;

	memset(buf, 0, (size_t)stride * h);
	for (y = 0; y < h; y++)
		for (x = 0; x < w; x++)
			memcpy(buf + (size_t)y * stride + (size_t)x * 4, &(uint32_t){ pattern(sid, frame, x, y) }, 4);
}

static int check_pixels(const uint8_t *base, uint64_t off, const struct bgr_link2_surface *sh,
			uint32_t sid, uint64_t frame)
{
	uint32_t x, y;

	for (y = 0; y < sh->height; y++)
		for (x = 0; x < sh->width; x++) {
			uint32_t got;
			uint32_t want = pattern(sid, frame, x, y);

			memcpy(&got, base + off + (size_t)y * sh->stride + (size_t)x * 4, 4);
			if (got != want) {
				fprintf(stderr, "viewer-link2: pixel %u,%u of surface %u frame %llu: %#x != %#x\n",
					x, y, sid, (unsigned long long)frame, got, want);
				return 0;
			}
		}
	return 1;
}

static struct bgr_link2_surface *find_surface(struct bgr_link2_shm *hdr, uint32_t id)
{
	unsigned i;

	for (i = 0; i < BGR_LINK2_MAX_SURFACES; i++)
		if (hdr->surf[i].slots == BGR_LINK2_SLOTS && hdr->surf[i].id == id)
			return &hdr->surf[i];
	return NULL;
}

/* The guest window origin each surface's frames carry (publish_buf sets it from the surface). */
static void expected_origin(uint32_t sid, int32_t *x, int32_t *y)
{
	if (sid == SURF_A) {
		*x = 12;
		*y = -56;
	} else {
		*x = -34;
		*y = 78;
	}
}

/* ---- the fake viewer's wire side ---- */

static int xconnect(const char *path)
{
	struct sockaddr_un sa;
	int fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);

	CHECK(fd >= 0);
	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	snprintf(sa.sun_path, sizeof(sa.sun_path), "%s", path);
	CHECK(connect(fd, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	return fd;
}

static int xsend(int fd, const void *msg, size_t len, int pass_fd)
{
	struct iovec iov = { (void *)msg, len };
	char cbuf[CMSG_SPACE(sizeof(int))];
	struct msghdr mh;

	memset(&mh, 0, sizeof(mh));
	memset(cbuf, 0, sizeof(cbuf));
	mh.msg_iov = &iov;
	mh.msg_iovlen = 1;
	if (pass_fd >= 0) {
		struct cmsghdr *cm;

		mh.msg_control = cbuf;
		mh.msg_controllen = sizeof(cbuf);
		cm = CMSG_FIRSTHDR(&mh);
		cm->cmsg_level = SOL_SOCKET;
		cm->cmsg_type = SCM_RIGHTS;
		cm->cmsg_len = CMSG_LEN(sizeof(int));
		memcpy(CMSG_DATA(cm), &pass_fd, sizeof(pass_fd));
	}
	return sendmsg(fd, &mh, MSG_NOSIGNAL) == (ssize_t)len ? 0 : -1;
}

/* One record; *got_fd is the SCM_RIGHTS fd or -1. The caller closed the socket? 0 bytes -> -1. */
static ssize_t xrecv(int fd, void *buf, size_t len, int *got_fd)
{
	struct iovec iov = { buf, len };
	char cbuf[CMSG_SPACE(sizeof(int))];
	struct msghdr mh;
	struct cmsghdr *cm;
	ssize_t n;

	memset(&mh, 0, sizeof(mh));
	memset(cbuf, 0, sizeof(cbuf));
	mh.msg_iov = &iov;
	mh.msg_iovlen = 1;
	mh.msg_control = cbuf;
	mh.msg_controllen = sizeof(cbuf);
	n = recvmsg(fd, &mh, MSG_CMSG_CLOEXEC);
	*got_fd = -1;
	for (cm = CMSG_FIRSTHDR(&mh); cm; cm = CMSG_NXTHDR(&mh, cm)) {
		if (cm->cmsg_level == SOL_SOCKET && cm->cmsg_type == SCM_RIGHTS &&
		    cm->cmsg_len >= CMSG_LEN(sizeof(int))) {
			int fd2;

			memcpy(&fd2, CMSG_DATA(cm), sizeof(fd2));
			if (*got_fd < 0)
				*got_fd = fd2;
			else
				close(fd2);
		}
	}
	return n;
}

struct viewer {
	int sock;
	int cmd;
	int rep;
	uint8_t *base;
	size_t map_size;
	struct bgr_link2_shm *hdr;
	int setups;
};

struct observed {
	uint32_t sid;
	uint64_t frame;
	uint64_t epoch;
	uint32_t slot;
};

enum { VMSG_NONE, VMSG_SETUP, VMSG_FRAME, VMSG_UNMAP, VMSG_BYE, VMSG_EOF };

static void on_setup(struct viewer *v, const struct bgr_link2_setup *m, int fd)
{
	struct bgr_link2_shm *h;
	uint64_t map = m->map_size;
	void *base;

	CHECK(fd >= 0);
	CHECK(m->version == BGR_LINK2_VERSION);
	CHECK(m->nslots == BGR_LINK2_SLOTS);
	CHECK(m->hdr_size == BGR_LINK2_HDR);
	CHECK(map >= BGR_LINK2_HDR);
	base = mmap(NULL, map, PROT_READ, MAP_SHARED, fd, 0);
	CHECK(base != MAP_FAILED);
	h = base;
	CHECK(h->magic == BGR_LINK2_MAGIC);
	CHECK(h->version == BGR_LINK2_VERSION);
	/*
	 * The pool may have grown again before this SETUP was processed (growth SETUPs queue); the
	 * header is the truth, and the memfd is already that large. Map what it says.
	 */
	if (h->map_size > map) {
		map = h->map_size;
		munmap(base, m->map_size);
		base = mmap(NULL, map, PROT_READ, MAP_SHARED, fd, 0);
		CHECK(base != MAP_FAILED);
		h = base;
	}
	close(fd);
	CHECK(h->state == BGR_LINK2_STATE_READY);
	CHECK(h->nslots == BGR_LINK2_SLOTS);
	CHECK(h->map_size == map);
	if (v->base)
		munmap(v->base, v->map_size);
	v->base = base;
	v->map_size = map;
	v->hdr = h;
	v->setups++;
}

static void check_frame(const struct viewer *v, const struct bgr_link2_frame *f, struct observed *seen)
{
	struct bgr_link2_surface *sh = find_surface(v->hdr, f->surface_id);
	int32_t wx, wy;

	CHECK(sh != NULL);
	expected_origin(f->surface_id, &wx, &wy);
	CHECK(sh->window_x == wx && sh->window_y == wy);
	CHECK(sh->epoch == f->epoch);
	CHECK(f->slot < sh->slots);
	CHECK(sh->width && sh->height && sh->stride >= sh->width * 4);
	CHECK(sh->slot_off[f->slot] >= BGR_LINK2_HDR);
	CHECK(sh->slot_off[f->slot] + sh->slot_size <= v->map_size);
	CHECK(check_pixels(v->base, sh->slot_off[f->slot], sh, f->surface_id, f->frame));
	seen->sid = f->surface_id;
	seen->frame = f->frame;
	seen->epoch = f->epoch;
	seen->slot = f->slot;
}

/* Receive and dispatch one control message; SETUP is applied, the rest is handed back. */
static int viewer_recv(struct viewer *v, struct bgr_link2_frame *fr, struct bgr_link2_unmap *um,
		       struct bgr_link2_bye *bye)
{
	uint8_t buf[256];
	uint32_t type;
	int got;
	ssize_t n = xrecv(v->sock, buf, sizeof(buf), &got);

	if (n <= 0) {
		if (got >= 0)
			close(got);
		return VMSG_EOF;
	}
	CHECK((size_t)n >= sizeof(type));
	memcpy(&type, buf, sizeof(type));
	if (type == BGR_LINK2_SETUP) {
		struct bgr_link2_setup m;

		CHECK((size_t)n >= sizeof(m));
		memcpy(&m, buf, sizeof(m));
		on_setup(v, &m, got);
		return VMSG_SETUP;
	}
	if (got >= 0)
		close(got);
	if (type == BGR_LINK2_FRAME) {
		CHECK((size_t)n >= sizeof(*fr));
		memcpy(fr, buf, sizeof(*fr));
		return VMSG_FRAME;
	}
	if (type == BGR_LINK2_UNMAP) {
		CHECK((size_t)n >= sizeof(*um));
		memcpy(um, buf, sizeof(*um));
		return VMSG_UNMAP;
	}
	if (type == BGR_LINK2_BYE) {
		CHECK((size_t)n >= sizeof(*bye));
		memcpy(bye, buf, sizeof(*bye));
		return VMSG_BYE;
	}
	return VMSG_NONE;
}

static void send_ack(struct viewer *v, uint32_t sid, uint64_t frame, uint64_t epoch)
{
	struct bgr_link2_ack a = { BGR_LINK2_ACK, sid, frame, epoch };

	CHECK(xsend(v->sock, &a, sizeof(a), -1) == 0);
}

static void report(int fd, char c)
{
	CHECK(write(fd, &c, 1) == 1);
}

/* connect + HELLO + wait for the first SETUP. */
static void viewer_attach(struct viewer *v, const char *sock, int cmd, int rep)
{
	struct bgr_link2_hello h = { BGR_LINK2_HELLO, BGR_LINK2_VERSION, 0, 0 };
	struct bgr_link2_frame fr;
	struct bgr_link2_unmap um;
	struct bgr_link2_bye bye;

	v->sock = xconnect(sock);
	v->cmd = cmd;
	v->rep = rep;
	CHECK(xsend(v->sock, &h, sizeof(h), -1) == 0);
	{
		struct pollfd pf = { v->sock, POLLIN, 0 };

		CHECK(poll(&pf, 1, 5000) > 0);
		CHECK(viewer_recv(v, &fr, &um, &bye) == VMSG_SETUP);
	}
}

static int lookup_slot(const struct observed *seen, int n, uint32_t sid, uint64_t frame)
{
	int i;

	for (i = 0; i < n; i++)
		if (seen[i].sid == sid && seen[i].frame == frame)
			return (int)seen[i].slot;
	return -1;
}

/* The first viewer: two surfaces, three frames each, duplicate/out-of-order/mismatched ACKs, then a
 * fourth and fifth A frame it deliberately leaves in flight for the reconnect. */
static int run_first(struct viewer *v)
{
	static const struct { uint32_t sid; uint64_t frame; } seq[] = {
		{ SURF_A, 1 }, { SURF_A, 2 }, { SURF_B, 1 }, { SURF_B, 2 },
		{ SURF_A, 3 }, { SURF_B, 3 }, { SURF_A, 4 }, { SURF_A, 5 },
	};
	struct observed seen[10];
	struct bgr_link2_frame fr;
	struct bgr_link2_unmap um;
	struct bgr_link2_bye bye;
	int nseen = 0;

	CHECK(v->hdr->nsurfaces == 0);
	report(v->rep, 'R');
	for (;;) {
		struct pollfd pf[2] = { { v->sock, POLLIN, 0 }, { v->cmd, POLLIN, 0 } };
		int r = poll(pf, 2, 20000);

		CHECK(r > 0);
		if (pf[1].revents & POLLIN) {
			char c;

			CHECK(read(v->cmd, &c, 1) == 1);
			if (c == '1') {
				CHECK(nseen >= 4);
				/* out of order across surfaces; duplicate; mismatched epoch */
				send_ack(v, SURF_B, 2, EPOCH_B);
				send_ack(v, SURF_B, 2, EPOCH_B);
				send_ack(v, SURF_A, 2, EPOCH_A);
				send_ack(v, SURF_A, 2, EPOCH_A + 100);
				report(v->rep, 'A');
			} else if (c == '2') {
				CHECK(nseen >= 6);
				/* out of order within each surface */
				send_ack(v, SURF_A, 3, EPOCH_A);
				send_ack(v, SURF_A, 1, EPOCH_A);
				send_ack(v, SURF_B, 3, EPOCH_B);
				send_ack(v, SURF_B, 1, EPOCH_B);
				report(v->rep, 'D');
			} else if (c == 'q') {
				break;
			}
		}
		if (pf[0].revents & POLLIN) {
			int t = viewer_recv(v, &fr, &um, &bye);

			if (t == VMSG_FRAME) {
				CHECK(nseen < (int)(sizeof(seq) / sizeof(seq[0])));
				CHECK(fr.surface_id == seq[nseen].sid && fr.frame == seq[nseen].frame);
				check_frame(v, &fr, &seen[nseen]);
				nseen++;
				if (nseen == 4)
					report(v->rep, 'F');
				else if (nseen == 6)
					report(v->rep, 'G');
				else if (nseen == 8)
					report(v->rep, 'X');
			} else if (t == VMSG_SETUP) {
				continue;       /* the pool grew: a fresh SETUP, handled */
			} else if (t == VMSG_EOF || t == VMSG_BYE) {
				CHECK(0);
			}
		}
		if (pf[0].revents & (POLLHUP | POLLERR | POLLNVAL))
			CHECK(0);
	}
	CHECK(nseen == (int)(sizeof(seq) / sizeof(seq[0])));
	/* slots: different for the two unACKed frames, A3 reuses A2's, A4 reuses A1's */
	CHECK(lookup_slot(seen, nseen, SURF_A, 1) != lookup_slot(seen, nseen, SURF_A, 2));
	CHECK(lookup_slot(seen, nseen, SURF_A, 3) == lookup_slot(seen, nseen, SURF_A, 2));
	CHECK(lookup_slot(seen, nseen, SURF_B, 1) != lookup_slot(seen, nseen, SURF_B, 2));
	CHECK(lookup_slot(seen, nseen, SURF_B, 3) == lookup_slot(seen, nseen, SURF_B, 2));
	CHECK(lookup_slot(seen, nseen, SURF_A, 4) == lookup_slot(seen, nseen, SURF_A, 1));
	CHECK(lookup_slot(seen, nseen, SURF_A, 5) == lookup_slot(seen, nseen, SURF_A, 2));
	{
		struct bgr_link2_surface *a = find_surface(v->hdr, SURF_A);

		CHECK(a && a->latest_frame == 5);
		CHECK(a->latest_slot == (uint32_t)lookup_slot(seen, nseen, SURF_A, 5));
		CHECK(v->hdr->nsurfaces == 2);
	}
	return 0;
}

/* The reconnect viewer: SETUP is rebuilt with both surfaces, and the server replays a FRAME for each
 * slot the first connection left in flight. Presenting and ACKing both is what stops the older frame
 * from being pinned forever (and A3 from stalling). */
static int run_second(struct viewer *v)
{
	struct bgr_link2_frame fr;
	struct bgr_link2_unmap um;
	struct bgr_link2_bye bye;
	int replayed4 = 0, replayed5 = 0, seen_a6 = 0, seen_unmap = 0;

	CHECK(v->hdr->nsurfaces == 2);
	CHECK(find_surface(v->hdr, SURF_A) && find_surface(v->hdr, SURF_A)->epoch == EPOCH_A);
	CHECK(find_surface(v->hdr, SURF_B) && find_surface(v->hdr, SURF_B)->epoch == EPOCH_B);
	/* SETUP remaps the header: the surface records still carry the guest window origins. */
	CHECK(find_surface(v->hdr, SURF_A)->window_x == 12 && find_surface(v->hdr, SURF_A)->window_y == -56);
	CHECK(find_surface(v->hdr, SURF_B)->window_x == -34 && find_surface(v->hdr, SURF_B)->window_y == 78);
	report(v->rep, 'R');
	/* exactly the two in-flight A frames, in either slot order */
	while (!replayed4 || !replayed5) {
		struct pollfd pf = { v->sock, POLLIN, 0 };
		int t;

		CHECK(poll(&pf, 1, 5000) > 0);
		t = viewer_recv(v, &fr, &um, &bye);
		CHECK(t == VMSG_FRAME);
		CHECK(fr.surface_id == SURF_A && fr.epoch == EPOCH_A);
		CHECK((fr.frame == 4 && !replayed4) || (fr.frame == 5 && !replayed5));
		check_frame(v, &fr, &(struct observed){ 0 });
		send_ack(v, fr.surface_id, fr.frame, fr.epoch);
		if (fr.frame == 4)
			replayed4 = 1;
		else
			replayed5 = 1;
	}
	report(v->rep, 'K');

	for (;;) {
		struct pollfd pf[2] = { { v->sock, POLLIN, 0 }, { v->cmd, POLLIN, 0 } };
		int r = poll(pf, 2, 20000);

		CHECK(r > 0);
		if (pf[1].revents & POLLIN) {
			char c;

			CHECK(read(v->cmd, &c, 1) == 1);
			if (c == 'q')
				break;
		}
		if (pf[0].revents & POLLIN) {
			int t = viewer_recv(v, &fr, &um, &bye);

			if (t == VMSG_FRAME) {
				CHECK(fr.surface_id == SURF_A && fr.frame == 6 && fr.epoch == EPOCH_A);
				check_frame(v, &fr, &(struct observed){ 0 });
				send_ack(v, SURF_A, 6, EPOCH_A);
				seen_a6++;
				report(v->rep, 'Y');
			} else if (t == VMSG_UNMAP) {
				CHECK(um.surface_id == SURF_B && um.epoch == EPOCH_B);
				CHECK(find_surface(v->hdr, SURF_B) == NULL);
				CHECK(v->hdr->nsurfaces == 1);
				seen_unmap++;
				report(v->rep, 'U');
			} else if (t == VMSG_SETUP) {
				continue;
			} else if (t == VMSG_EOF || t == VMSG_BYE) {
				CHECK(0);
			}
		}
		if (pf[0].revents & (POLLHUP | POLLERR | POLLNVAL))
			CHECK(0);
	}
	CHECK(seen_a6 == 1);
	CHECK(seen_unmap == 1);
	return 0;
}

static int viewer_main(const char *sock, int cmd, int rep, int first)
{
	struct viewer v;

	memset(&v, 0, sizeof(v));
	v.sock = -1;
	viewer_attach(&v, sock, cmd, rep);
	if (first) {
		int r = run_first(&v);

		if (v.base)
			munmap(v.base, v.map_size);
		close(v.sock);
		return r;
	}
	{
		int r = run_second(&v);

		if (v.base)
			munmap(v.base, v.map_size);
		close(v.sock);
		return r;
	}
}

/* ---- the test process: server, publishes, ACK-callback record ---- */

struct ack_rec {
	uint32_t sid;
	uint64_t frame;
	uint64_t epoch;
};

static struct ack_rec recs[16];
static int nrecs;

static void on_ack(void *ctx, uint32_t sid, uint64_t frame, uint64_t epoch)
{
	(void)ctx;
	CHECK(nrecs < (int)(sizeof(recs) / sizeof(recs[0])));
	recs[nrecs++] = (struct ack_rec){ sid, frame, epoch };
}

static int publish_buf(struct bgr_link2_server *s, uint32_t sid, uint64_t epoch, uint64_t frame,
		       uint32_t w, uint32_t h, const uint8_t *buf)
{
	struct capture_frame_meta m;
	int32_t wx, wy;

	memset(&m, 0, sizeof(m));
	m.surface_id = sid;
	expected_origin(sid, &wx, &wy);
	m.window_x = wx;
	m.window_y = wy;
	m.frame = frame;
	m.epoch = epoch;
	m.width = w;
	m.height = h;
	m.stride = w * 4;
	m.format = BGR_LINK2_FMT_BGRA;
	return bgr_link2_server_publish(s, buf, &m);
}

static int publish(struct bgr_link2_server *s, uint32_t sid, uint64_t epoch, uint64_t frame)
{
	uint32_t w = sid == SURF_A ? WA : WB, h = sid == SURF_A ? HA : HB;
	uint8_t *buf = malloc((size_t)w * 4 * h);
	int r;

	CHECK(buf != NULL);
	fill(buf, w, h, w * 4, sid, frame);
	r = publish_buf(s, sid, epoch, frame, w, h, buf);
	free(buf);
	return r;
}

static void set_nonblock(int fd)
{
	int fl = fcntl(fd, F_GETFL, 0);

	CHECK(fl >= 0);
	CHECK(fcntl(fd, F_SETFL, fl | O_NONBLOCK) >= 0);
}

/* Poll the server (so it processes messages) until the child reports `want`. */
static void wait_byte(struct bgr_link2_server *s, int fd, char want)
{
	int waited = 0;

	for (;;) {
		char c;
		ssize_t n;

		if (waited >= 10000) {
			fprintf(stderr, "viewer-link2: timed out waiting for report '%c'\n", want);
			CHECK(0);
		}
		CHECK(bgr_link2_server_poll(s, 5) >= 0);
		waited += 5;
		n = read(fd, &c, 1);
		if (n == 1) {
			if (c != want) {
				fprintf(stderr, "viewer-link2: report '%c', wanted '%c'\n", c, want);
				CHECK(0);
			}
			return;
		}
		if (n == 0) {
			fprintf(stderr, "viewer-link2: EOF on the report pipe while waiting for '%c'\n", want);
			CHECK(0);
		}
		CHECK(n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK));
	}
}

static void wait_stats(struct bgr_link2_server *s, uint64_t acks, uint64_t ignored)
{
	int waited = 0;

	for (;;) {
		struct bgr_link2_stats st;

		bgr_link2_server_stats(s, &st);
		if (st.acks == acks && st.ignored_acks == ignored)
			return;
		if (waited >= 10000) {
			fprintf(stderr, "viewer-link2: stats acks=%llu ignored=%llu, wanted %llu/%llu\n",
				(unsigned long long)st.acks, (unsigned long long)st.ignored_acks,
				(unsigned long long)acks, (unsigned long long)ignored);
			CHECK(0);
		}
		CHECK(bgr_link2_server_poll(s, 5) >= 0);
		waited += 5;
	}
}

/*
 * A second connection's HELLO must be refused while the first viewer is active: one viewer owns the
 * pool and every ACK, so a second one could free a slot mid-copy.
 */
static void expect_denied(struct bgr_link2_server *s, const char *sock)
{
	struct bgr_link2_hello h = { BGR_LINK2_HELLO, BGR_LINK2_VERSION, 0, 0 };
	struct bgr_link2_bye b;
	struct bgr_link2_stats st;
	int fd, got = -1, waited = 0;
	ssize_t n;

	fd = xconnect(sock);
	CHECK(xsend(fd, &h, sizeof(h), -1) == 0);
	for (;;) {
		bgr_link2_server_stats(s, &st);
		if (st.denied)
			break;
		CHECK(waited < 5000);
		CHECK(bgr_link2_server_poll(s, 5) >= 0);
		waited += 5;
	}
	CHECK(st.denied == 1);
	n = xrecv(fd, &b, sizeof(b), &got);
	CHECK(n == (ssize_t)sizeof(b));
	CHECK(b.type == BGR_LINK2_BYE && b.reason == BGR_LINK2_BYE_DENIED);
	close(fd);
}

static void wait_child(pid_t pid, const char *who)
{
	int status = -1;

	CHECK(waitpid(pid, &status, 0) == pid);
	if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
		fprintf(stderr, "viewer-link2: %s exited %d\n", who,
			WIFEXITED(status) ? WEXITSTATUS(status) : -1);
		CHECK(0);
	}
}

int main(void)
{
	char dir[] = "/tmp/vl2-test-XXXXXX", sock[256], err[256];
	struct bgr_link2_server *s;
	struct bgr_link2_stats st;
	int p2c[2], c2p[2];
	pid_t pid;

	if (!mkdtemp(dir)) {
		perror("mkdtemp");
		return 1;
	}
	chmod(dir, 0700);
	snprintf(sock, sizeof(sock), "%s/viewer2.sock", dir);
	s = bgr_link2_server_create(sock, getuid(), err, sizeof(err));
	if (!s) {
		fprintf(stderr, "viewer-link2: server: %s\n", err);
		return 1;
	}
	bgr_link2_server_set_ack_cb(s, on_ack, NULL);

	CHECK(pipe(p2c) == 0 && pipe(c2p) == 0);
	set_nonblock(c2p[0]);

	/* ---- first viewer: fill both surfaces, ACK some, leave A4 and A5 in flight ---- */
	pid = fork();
	CHECK(pid >= 0);
	if (pid == 0) {
		close(p2c[1]);
		close(c2p[0]);
		_exit(viewer_main(sock, p2c[0], c2p[1], 1));
	}
	close(p2c[0]);

	wait_byte(s, c2p[0], 'R');
	expect_denied(s, sock);         /* one viewer owns the pool and its ACKs */
	CHECK(publish(s, SURF_A, EPOCH_A, 1) == 0);
	CHECK(publish(s, SURF_A, EPOCH_A, 2) == 0);
	CHECK(publish(s, SURF_A, EPOCH_A, 3) == -EAGAIN);       /* both slots unACKed */
	CHECK(publish(s, SURF_B, EPOCH_B, 1) == 0);
	CHECK(publish(s, SURF_B, EPOCH_B, 2) == 0);
	CHECK(publish(s, SURF_B, EPOCH_B, 3) == -EAGAIN);
	{
		struct bgr_link2_stats now;

		bgr_link2_server_stats(s, &now);
		CHECK(now.publishes == 4);
		CHECK(now.dropped == 2);
	}
	wait_byte(s, c2p[0], 'F');
	CHECK(write(p2c[1], "1", 1) == 1);
	wait_byte(s, c2p[0], 'A');
	wait_stats(s, 2, 2);            /* B2 accepted, A2 accepted; duplicate + mismatched ignored */

	/* the duplicate ACK must not have freed A1's or B1's slot */
	CHECK(publish(s, SURF_A, EPOCH_A, 3) == 0);             /* reuses A2's slot */
	CHECK(publish(s, SURF_A, EPOCH_A, 4) == -EAGAIN);       /* A1 still holds the other */
	CHECK(publish(s, SURF_B, EPOCH_B, 3) == 0);
	CHECK(publish(s, SURF_B, EPOCH_B, 4) == -EAGAIN);

	wait_byte(s, c2p[0], 'G');
	CHECK(write(p2c[1], "2", 1) == 1);
	wait_byte(s, c2p[0], 'D');
	wait_stats(s, 6, 2);

	/* A4 and A5 fill both slots once A1/A3 were ACKed; the first viewer ACKs neither, so both are
	 * still in flight when it disconnects. */
	CHECK(publish(s, SURF_A, EPOCH_A, 4) == 0);
	CHECK(publish(s, SURF_A, EPOCH_A, 5) == 0);
	wait_byte(s, c2p[0], 'X');
	CHECK(write(p2c[1], "q", 1) == 1);
	wait_child(pid, "first viewer");
	close(p2c[1]);

	/* ---- reconnect: SETUP rebuilt, both in-flight frames replayed and ACKed ---- */
	CHECK(pipe(p2c) == 0);
	pid = fork();
	CHECK(pid >= 0);
	if (pid == 0) {
		close(p2c[1]);
		close(c2p[0]);
		_exit(viewer_main(sock, p2c[0], c2p[1], 0));
	}
	close(p2c[0]);
	wait_byte(s, c2p[0], 'R');
	wait_byte(s, c2p[0], 'K');
	wait_stats(s, 8, 2);            /* the six earlier ACKs plus replayed A4 and A5 */

	CHECK(publish(s, SURF_A, EPOCH_A, 6) == 0);
	wait_byte(s, c2p[0], 'Y');
	wait_stats(s, 9, 2);

	/* a stale UNMAP must not withdraw the live epoch */
	bgr_link2_server_unmap(s, SURF_B, EPOCH_B + 100);
	CHECK(bgr_link2_server_poll(s, 20) >= 0);
	bgr_link2_server_stats(s, &st);
	CHECK(st.surfaces == 2);

	bgr_link2_server_unmap(s, SURF_B, EPOCH_B);
	wait_byte(s, c2p[0], 'U');
	bgr_link2_server_stats(s, &st);
	CHECK(st.surfaces == 1);

	CHECK(write(p2c[1], "q", 1) == 1);
	wait_child(pid, "reconnect viewer");
	close(p2c[1]);
	close(c2p[1]);

	/* ---- the ACK callback saw exactly the accepted ACKs, in wire order ---- */
	{
		static const struct ack_rec want[] = {
			{ SURF_B, 2, EPOCH_B }, { SURF_A, 2, EPOCH_A },
			{ SURF_A, 3, EPOCH_A }, { SURF_A, 1, EPOCH_A },
			{ SURF_B, 3, EPOCH_B }, { SURF_B, 1, EPOCH_B },
			{ SURF_A, 4, EPOCH_A }, { SURF_A, 5, EPOCH_A },
			{ SURF_A, 6, EPOCH_A },
		};
		int i;

		CHECK(nrecs == (int)(sizeof(want) / sizeof(want[0])));
		for (i = 0; i < nrecs; i++)
			CHECK(recs[i].sid == want[i].sid && recs[i].frame == want[i].frame &&
			      recs[i].epoch == want[i].epoch);
	}
	bgr_link2_server_stats(s, &st);
	CHECK(st.publishes == 9);
	CHECK(st.dropped == 4);
	CHECK(st.acks == 9);
	CHECK(st.ignored_acks == 2);
	CHECK(st.denied == 1);
	CHECK(st.doorbells == 11);      /* 8 to the first viewer, 2 replays + A6 to the second */
	CHECK(st.dropped_doorbells == 0);
	CHECK(st.surfaces == 1);

	bgr_link2_server_destroy(s);

	/* ---- pool reuse and the aggregate bound (no viewer needed) ---- */
	{
		char pool_sock[256];
		struct bgr_link2_server *p;
		uint8_t small[16 * 16 * 4];
		uint8_t *big;
		uint64_t before, after;

		snprintf(pool_sock, sizeof(pool_sock), "%s/pool.sock", dir);
		p = bgr_link2_server_create(pool_sock, getuid(), err, sizeof(err));
		CHECK(p != NULL);
		memset(small, 0, sizeof(small));
		CHECK(publish_buf(p, 301, 1, 1, 16, 16, small) == 0);
		CHECK(publish_buf(p, 302, 1, 1, 16, 16, small) == 0);
		CHECK(publish_buf(p, 303, 1, 1, 16, 16, small) == 0);
		bgr_link2_server_stats(p, &st);
		before = st.pool_bytes;
		CHECK(before == BGR_LINK2_HDR + 3 * 2 * 4096);
		/* 301 is not the tail (302 and 303 follow): its region must be reused, not appended */
		bgr_link2_server_unmap(p, 301, 1);
		CHECK(publish_buf(p, 301, 2, 1, 16, 16, small) == 0);
		bgr_link2_server_stats(p, &st);
		after = st.pool_bytes;
		CHECK(after == before);

		/* a 64 MiB slot fits; a second one exceeds the 256 MiB pool */
		big = calloc(1, (size_t)BGR_LINK2_SLOT_MAX);
		CHECK(big != NULL);
		CHECK(publish_buf(p, 401, 1, 1, 4096, 4096, big) == 0);
		bgr_link2_server_stats(p, &st);
		before = st.pool_bytes;
		CHECK(before <= BGR_LINK2_POOL_MAX);
		CHECK(publish_buf(p, 402, 1, 1, 4096, 4096, big) == -ENOSPC);
		bgr_link2_server_stats(p, &st);
		CHECK(st.pool_bytes == before);
		/* withdrawing the big surface frees its bytes for the refused one */
		bgr_link2_server_unmap(p, 401, 1);
		CHECK(publish_buf(p, 402, 1, 1, 4096, 4096, big) == 0);
		bgr_link2_server_stats(p, &st);
		CHECK(st.pool_bytes == before);
		CHECK(st.pool_bytes <= BGR_LINK2_POOL_MAX);
		free(big);
		bgr_link2_server_destroy(p);
	}

	rmdir(dir);
	close(c2p[0]);
	printf("viewer-link2: overall PASS\n");
	return 0;
}
