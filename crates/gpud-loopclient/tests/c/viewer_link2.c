// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * viewer_link2: a C client of viewer link v2 (the protocol, the pool layout and the lifecycle:
 * native/include/beringia/link2.h), for capture_chain_test.c, which plays the relay against the real daemon. The relay
 * itself is Rust (crates/relay), and so is the daemon's end (crates/gpud/src/display/link2.rs).
 *
 * One memfd, a 4 KiB header with a table of 17 surfaces of two slots each (surface 0 the desktop). Publishing writes only a
 * FREE slot; an ACK {surface_id, frame, epoch} finds the slot holding that frame and frees it. The slot
 * number never crosses the socket, and an ACK that matches no in-flight slot (duplicate, late, wrong
 * epoch) is counted and ignored.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <unistd.h>

#include "viewer_link2.h"

static void link2_err(char *err, size_t errlen, const char *fmt, ...)
{
	va_list ap;

	if (!err || !errlen)
		return;
	va_start(ap, fmt);
	vsnprintf(err, errlen, fmt, ap);
	va_end(ap);
}

static uint64_t link2_align4k(uint64_t n)
{
	return (n + 4095u) & ~(uint64_t)4095u;
}

/* One control message (and, for SETUP, one fd) in one SOCK_SEQPACKET record. */
static int link2_send(int fd, const void *msg, size_t len, int pass_fd)
{
	struct msghdr mh;
	struct iovec iov;
	char cbuf[CMSG_SPACE(sizeof(int))];
	ssize_t n;

	memset(&mh, 0, sizeof(mh));
	memset(cbuf, 0, sizeof(cbuf));
	iov.iov_base = (void *)msg;
	iov.iov_len = len;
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
	n = sendmsg(fd, &mh, MSG_DONTWAIT | MSG_NOSIGNAL);
	if (n == (ssize_t)len)
		return 0;
	return n < 0 ? -errno : -EIO;
}

/* The next record; *got_fd is the SCM_RIGHTS fd or -1. 0 is EOF (n == 0), -1 an error (errno set). */
static ssize_t link2_recv(int fd, void *buf, size_t len, int *got_fd)
{
	struct msghdr mh;
	struct iovec iov;
	char cbuf[CMSG_SPACE(sizeof(int))];
	struct cmsghdr *cm;
	ssize_t n;

	memset(&mh, 0, sizeof(mh));
	memset(cbuf, 0, sizeof(cbuf));
	iov.iov_base = buf;
	iov.iov_len = len;
	mh.msg_iov = &iov;
	mh.msg_iovlen = 1;
	mh.msg_control = cbuf;
	mh.msg_controllen = sizeof(cbuf);
	n = recvmsg(fd, &mh, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);
	if (got_fd)
		*got_fd = -1;
	if (n < 0)
		return -1;
	for (cm = CMSG_FIRSTHDR(&mh); cm; cm = CMSG_NXTHDR(&mh, cm)) {
		if (cm->cmsg_level == SOL_SOCKET && cm->cmsg_type == SCM_RIGHTS &&
		    cm->cmsg_len >= CMSG_LEN(sizeof(int))) {
			int fd2;

			memcpy(&fd2, CMSG_DATA(cm), sizeof(fd2));
			if (got_fd && *got_fd < 0)
				*got_fd = fd2;
			else
				close(fd2);     /* we send at most one; never leak another */
		}
	}
	return n;
}

/* ---- the relay's end ---- */

struct bgr_link2_client {
	int fd;
	int dead;
	int attached;
	int pool_fd;
	void *base;
	size_t map_size;
	struct bgr_link2_shm *hdr;
	struct bgr_link2_client_cbs cbs;
	void *ctx;
	uint64_t setups;
	uint64_t frames;
	uint64_t unmaps;
	uint32_t bye_reason;
};

/* Wait for a non-blocking connect to finish: 0, or -1 with errno set. */
static int link2_client_connect_wait(int fd, uint32_t timeout_ms)
{
	struct pollfd pf;
	int r, err = 0;
	socklen_t len = sizeof(err);

	pf.fd = fd;
	pf.events = POLLOUT;
	pf.revents = 0;
	do {
		r = poll(&pf, 1, (int)timeout_ms);
	} while (r < 0 && errno == EINTR);
	if (r <= 0) {
		errno = r == 0 ? ETIMEDOUT : errno;
		return -1;
	}
	if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &err, &len) < 0) {
		return -1;
	}
	if (err) {
		errno = err;
		return -1;
	}
	return 0;
}

/*
 * Map the SETUP's memfd and check the header it carries. The pool may have grown between SETUP and
 * our recvmsg (growth SETUPs queue), so the header's map_size, not the message's, is what we map.
 * Takes ownership of fd: closes it on every path. 0, or -1 when the SETUP is unusable.
 */
static int link2_client_apply_setup(struct bgr_link2_client *c, const struct bgr_link2_setup *m, int fd)
{
	struct bgr_link2_shm *h;
	void *base;
	size_t map;
	unsigned i, k;
	int stale_fd = -1;

	if (fd < 0)
		return -1;
	if (m->version != BGR_LINK2_VERSION || m->hdr_size != BGR_LINK2_HDR ||
	    m->nslots != BGR_LINK2_SLOTS || m->map_size < BGR_LINK2_HDR ||
	    m->map_size > BGR_LINK2_POOL_MAX)
		goto bad;
	map = (size_t)m->map_size;
	base = mmap(NULL, map, PROT_READ, MAP_SHARED, fd, 0);
	if (base == MAP_FAILED)
		goto bad;
	h = base;
	if (h->magic != BGR_LINK2_MAGIC || h->version != BGR_LINK2_VERSION ||
	    h->state != BGR_LINK2_STATE_READY || h->nslots != m->nslots)
		goto bad_map;
	if (h->map_size != map) {
		uint64_t grown = __atomic_load_n(&h->map_size, __ATOMIC_ACQUIRE);

		if (grown < BGR_LINK2_HDR || grown > BGR_LINK2_POOL_MAX)
			goto bad_map;
		munmap(base, map);
		map = (size_t)grown;
		base = mmap(NULL, map, PROT_READ, MAP_SHARED, fd, 0);
		if (base == MAP_FAILED)
			goto bad;
		h = base;
		if (h->magic != BGR_LINK2_MAGIC || h->version != BGR_LINK2_VERSION ||
		    h->state != BGR_LINK2_STATE_READY || h->nslots != m->nslots ||
		    h->map_size != grown)
			goto bad_map;
	}
	/* never copy outside the memfd the server sent, even if its header lies */
	for (i = 0; i < BGR_LINK2_MAX_SURFACES; i++) {
		struct bgr_link2_surface *sh = &h->surf[i];

		if (sh->slots != BGR_LINK2_SLOTS)
			continue;
		if (!sh->width || !sh->height || sh->stride < (uint64_t)sh->width * 4)
			goto bad_map;
		if (!sh->slot_size || sh->slot_size < (uint64_t)sh->stride * sh->height ||
		    sh->slot_size > map)
			goto bad_map;
		for (k = 0; k < BGR_LINK2_SLOTS; k++)
			if (sh->slot_off[k] < BGR_LINK2_HDR ||
			    sh->slot_off[k] > map - sh->slot_size)
				goto bad_map;
	}
	/* a client may see a second SETUP before it ever processed the first */
	if (c->base)
		munmap(c->base, c->map_size);
	if (c->pool_fd >= 0)
		stale_fd = c->pool_fd;
	c->base = base;
	c->map_size = map;
	c->hdr = h;
	c->pool_fd = fd;
	c->attached = 1;
	if (stale_fd >= 0)
		close(stale_fd);
	return 0;

bad_map:
	munmap(base, map);
bad:
	close(fd);
	return -1;
}

struct bgr_link2_client *bgr_link2_client_connect(const char *path, uid_t owner, char *err, size_t errlen)
{
	struct bgr_link2_client *c;
	struct bgr_link2_hello hello;
	struct sockaddr_un sa;
	struct ucred uc;
	socklen_t uclen = sizeof(uc);
	int fd, r;

	if (!path || strlen(path) >= sizeof(sa.sun_path)) {
		link2_err(err, errlen, "socket path too long");
		return NULL;
	}
	fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
	if (fd < 0) {
		link2_err(err, errlen, "socket: %s", strerror(errno));
		return NULL;
	}
	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	snprintf(sa.sun_path, sizeof(sa.sun_path), "%s", path);
	r = connect(fd, (struct sockaddr *)&sa, sizeof(sa));
	if (r < 0 && errno != EINPROGRESS && errno != EAGAIN) {
		link2_err(err, errlen, "connect %s: %s", path, strerror(errno));
		close(fd);
		return NULL;
	}
	if (r < 0 && link2_client_connect_wait(fd, 1000) < 0) {
		link2_err(err, errlen, "connect %s: %s", path, strerror(errno));
		close(fd);
		return NULL;
	}
	if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &uc, &uclen) < 0) {
		link2_err(err, errlen, "%s: SO_PEERCRED: %s", path, strerror(errno));
		close(fd);
		return NULL;
	}
	if (uc.uid != 0 && uc.uid != owner) {
		link2_err(err, errlen, "%s: served by uid %u, not root or %u", path,
			  (unsigned int)uc.uid, (unsigned int)owner);
		close(fd);
		return NULL;
	}
	c = calloc(1, sizeof(*c));
	if (!c) {
		link2_err(err, errlen, "out of memory");
		close(fd);
		return NULL;
	}
	c->fd = fd;
	c->pool_fd = -1;
	memset(&hello, 0, sizeof(hello));
	hello.type = BGR_LINK2_HELLO;
	hello.version = BGR_LINK2_VERSION;
	if (link2_send(fd, &hello, sizeof(hello), -1) < 0) {
		link2_err(err, errlen, "hello %s: %s", path, strerror(errno));
		bgr_link2_client_destroy(c);
		return NULL;
	}
	return c;
}

void bgr_link2_client_set_cbs(struct bgr_link2_client *c, const struct bgr_link2_client_cbs *cbs, void *ctx)
{
	if (!c)
		return;
	if (cbs)
		c->cbs = *cbs;
	else
		memset(&c->cbs, 0, sizeof(c->cbs));
	c->ctx = ctx;
}

int bgr_link2_client_fd(const struct bgr_link2_client *c)
{
	return c && !c->dead ? c->fd : -1;
}

int bgr_link2_client_attached(const struct bgr_link2_client *c)
{
	return c && c->attached && !c->dead;
}

uint32_t bgr_link2_client_bye_reason(const struct bgr_link2_client *c)
{
	return c ? c->bye_reason : 0;
}

static void link2_client_deliver_frame(struct bgr_link2_client *c, const struct bgr_link2_frame *f)
{
	struct bgr_link2_surface *sh = NULL;
	struct capture_frame_meta meta;
	const uint8_t *pixels;
	unsigned i;

	if (!c->attached || !c->hdr || !c->cbs.frame)
		return;
	for (i = 0; i < BGR_LINK2_MAX_SURFACES; i++) {
		struct bgr_link2_surface *s = &c->hdr->surf[i];

		if (s->slots == BGR_LINK2_SLOTS && s->id == f->surface_id) {
			sh = s;
			break;
		}
	}
	if (!sh || sh->epoch != f->epoch || f->slot >= sh->slots)
		return;
	if (!sh->width || !sh->height || sh->stride < (uint64_t)sh->width * 4 ||
	    sh->slot_size < (uint64_t)sh->stride * sh->height || sh->slot_size > c->map_size ||
	    sh->slot_off[f->slot] < BGR_LINK2_HDR ||
	    sh->slot_off[f->slot] > c->map_size - sh->slot_size)
		return;
	memset(&meta, 0, sizeof(meta));
	meta.surface_id = sh->id;
	meta.window_id = sh->window_id;
	meta.window_x = sh->window_x;
	meta.window_y = sh->window_y;
	meta.frame = f->frame;
	meta.epoch = f->epoch;
	meta.width = sh->width;
	meta.height = sh->height;
	meta.stride = sh->stride;
	meta.format = sh->format;
	pixels = (const uint8_t *)c->base + sh->slot_off[f->slot];
	c->frames++;
	c->cbs.frame(c->ctx, f, &meta, pixels);
}

int bgr_link2_client_poll(struct bgr_link2_client *c, int timeout_ms)
{
	struct pollfd pf;
	int processed = 0, r;

	if (!c || c->dead)
		return -1;
	pf.fd = c->fd;
	pf.events = POLLIN;
	pf.revents = 0;
	do {
		r = poll(&pf, 1, timeout_ms);
	} while (r < 0 && errno == EINTR);
	if (r < 0) {
		c->dead = 1;
		return -1;
	}
	if (r == 0)
		return 0;
	for (;;) {
		uint8_t buf[256];
		int got = -1;
		uint32_t type;
		ssize_t n;

		n = link2_recv(c->fd, buf, sizeof(buf), &got);
		if (n < 0) {
			if (got >= 0)
				close(got);
			if (errno == EAGAIN || errno == EWOULDBLOCK)
				return processed;
			c->dead = 1;
			return -1;
		}
		if (n == 0) {
			if (got >= 0)
				close(got);
			c->dead = 1;            /* EOF: the daemon is gone */
			return -1;
		}
		if ((size_t)n < sizeof(type)) {
			if (got >= 0)
				close(got);
			processed++;
			continue;
		}
		memcpy(&type, buf, sizeof(type));
		if (type == BGR_LINK2_SETUP && (size_t)n >= sizeof(struct bgr_link2_setup)) {
			struct bgr_link2_setup m;

			memcpy(&m, buf, sizeof(m));
			if (link2_client_apply_setup(c, &m, got) < 0) {
				c->dead = 1;
				return -1;
			}
			got = -1;               /* consumed */
			c->setups++;
			processed++;
			if (c->cbs.setup)
				c->cbs.setup(c->ctx, c->base, c->map_size);
			continue;
		}
		if (got >= 0)
			close(got);
		if (type == BGR_LINK2_FRAME && (size_t)n >= sizeof(struct bgr_link2_frame)) {
			struct bgr_link2_frame f;

			memcpy(&f, buf, sizeof(f));
			link2_client_deliver_frame(c, &f);
			processed++;
		} else if (type == BGR_LINK2_UNMAP && (size_t)n >= sizeof(struct bgr_link2_unmap)) {
			struct bgr_link2_unmap u;

			memcpy(&u, buf, sizeof(u));
			c->unmaps++;
			if (c->cbs.unmap)
				c->cbs.unmap(c->ctx, u.surface_id, u.epoch);
			processed++;
		} else if (type == BGR_LINK2_BYE) {
			if ((size_t)n >= sizeof(struct bgr_link2_bye)) {
				struct bgr_link2_bye b;

				memcpy(&b, buf, sizeof(b));
				c->bye_reason = b.reason;
			}
			c->dead = 1;
			return -1;
		} else {
			processed++;            /* HELLO from a server, junk: ignored */
		}
	}
}

int bgr_link2_client_ack(struct bgr_link2_client *c, uint32_t surface_id, uint64_t frame, uint64_t epoch)
{
	struct bgr_link2_ack a;
	int tries, r;

	if (!c || c->dead)
		return -ENOTCONN;
	memset(&a, 0, sizeof(a));
	a.type = BGR_LINK2_ACK;
	a.surface_id = surface_id;
	a.frame = frame;
	a.epoch = epoch;
	for (tries = 0; tries < 20; tries++) {
		r = link2_send(c->fd, &a, sizeof(a), -1);
		if (r == 0)
			return 0;
		if (r != -EAGAIN)
			return r;
		{
			struct pollfd pf = { c->fd, POLLOUT, 0 };

			do {
				r = poll(&pf, 1, 25);
			} while (r < 0 && errno == EINTR);
			if (r <= 0)
				return -EAGAIN;
		}
	}
	return -EAGAIN;
}

void bgr_link2_client_destroy(struct bgr_link2_client *c)
{
	if (!c)
		return;
	if (c->base)
		munmap(c->base, c->map_size);
	if (c->pool_fd >= 0)
		close(c->pool_fd);
	if (c->fd >= 0)
		close(c->fd);
	free(c);
}
