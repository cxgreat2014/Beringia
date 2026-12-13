// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * viewer_link: the viewer's end of beringia-gpud's frame handoff (ADR 0008 stage 3; the protocol, the pool and the
 * lifecycle: native/include/beringia/link.h), for the C tools that read it (tools/viewer, tools/perf's link-fps,
 * tools/winview's feeds). The daemon's end is Rust (crates/gpud/src/display/link.rs).
 *
 * A viewer keeps one client, reconnects it when it dies, adds its fd to its poll loop, and calls
 * bgr_link_client_frame() where it used to pread(2) the framebuffer.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#include "viewer_link.h"

#define LINK_SOCK_NAME "viewer"         /* + the instance suffix + ".sock" */

static void link_err(char *err, size_t errlen, const char *fmt, ...)
{
	va_list ap;

	if (!err || !errlen)
		return;
	va_start(ap, fmt);
	vsnprintf(err, errlen, fmt, ap);
	va_end(ap);
}

/* One control message (and, for SETUP, one fd) in one SOCK_SEQPACKET record. */
static int link_send(int fd, const void *msg, size_t len, int pass_fd)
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

/* The next record; *got_fd is the SCM_RIGHTS fd or -1. 0 is EOF, -1 an error (errno set). */
static ssize_t link_recv(int fd, void *buf, size_t len, int *got_fd)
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

/* ---- the socket's directory (see bgr_link_socket_path) ---- */

/* mkdir 0700 and check that it is a real directory of owner. 0 or -errno. */
static int link_private_dir(const char *dir, uid_t owner)
{
	struct stat st;

	if (mkdir(dir, 0700) < 0 && errno != EEXIST)
		return -errno;
	if (lstat(dir, &st) < 0)
		return -errno;
	if (!S_ISDIR(st.st_mode) || st.st_uid != owner || (st.st_mode & 077))
		return -EACCES;
	return 0;
}

/* The i-th candidate directory; returns 0 or -ENAMETOOLONG. */
static int link_candidate(char *out, size_t len, int i, int instance, uid_t owner)
{
	int n;

	switch (i) {
	case 0:
		n = snprintf(out, len, "/run/user/%u/beringia", (unsigned int)owner);
		break;
	case 1:
		if (instance > 0)
			n = snprintf(out, len, "/run/beringia%d/gpud-%u", instance, (unsigned int)owner);
		else
			n = snprintf(out, len, "/run/beringia/gpud-%u", (unsigned int)owner);
		break;
	case 2:
		n = snprintf(out, len, "/tmp/beringia-%u", (unsigned int)owner);
		break;
	default:
		return -ENOENT;
	}
	return n > 0 && (size_t)n < len ? 0 : -ENAMETOOLONG;
}

int bgr_link_socket_path(char *buf, size_t len, int instance, uid_t owner, int for_bind)
{
	const char *env = getenv("BERINGIA_VIEWER_SOCK");
	char dir[96];
	int i, n;

	if (env && *env) {
		n = snprintf(buf, len, "%s", env);
		return n > 0 && (size_t)n < len ? 0 : -ENAMETOOLONG;
	}
	if (instance < 0)
		instance = 0;
	for (i = 0; i < 3; i++) {
		if (link_candidate(dir, sizeof(dir), i, instance, owner) < 0)
			continue;
		if (for_bind) {
			if (link_private_dir(dir, owner) == 0)
				break;
		} else {
			struct stat st;

			if (lstat(dir, &st) == 0 && S_ISDIR(st.st_mode) && st.st_uid == owner &&
			    !(st.st_mode & 077))
				break;
		}
	}
	if (i == 3)
		return -ENOENT;
	if (instance > 0)
		n = snprintf(buf, len, "%s/" LINK_SOCK_NAME "%d.sock", dir, instance);
	else
		n = snprintf(buf, len, "%s/" LINK_SOCK_NAME ".sock", dir);
	return n > 0 && (size_t)n < len ? 0 : -ENAMETOOLONG;
}

/* ---- the viewer's end ---- */

struct bgr_link_client {
	int fd;
	int attached;
	int dead;
	int pool_fd;
	void *base;
	size_t map_size;
	struct bgr_link_shm *hdr;
	uint32_t width, height, stride, format;
	uint64_t last_frame;
	uint64_t received;
	uint32_t bye_reason;
};

static int link_connect_wait(int fd, uint32_t timeout_ms)
{
	struct pollfd pf;
	int r;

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
	{
		int err = 0;
		socklen_t len = sizeof(err);

		if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &err, &len) < 0 || err) {
			errno = err ? err : errno;
			return -1;
		}
	}
	return 0;
}

struct bgr_link_client *bgr_link_client_connect(const char *path, uint32_t timeout_ms, char *err, size_t errlen)
{
	struct bgr_link_client *c;
	struct bgr_link_hello h;
	struct sockaddr_un sa;
	int fd, r;

	if (!path || strlen(path) >= sizeof(sa.sun_path)) {
		link_err(err, errlen, "socket path too long");
		return NULL;
	}
	fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
	if (fd < 0) {
		link_err(err, errlen, "socket: %s", strerror(errno));
		return NULL;
	}
	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	snprintf(sa.sun_path, sizeof(sa.sun_path), "%s", path);
	r = connect(fd, (struct sockaddr *)&sa, sizeof(sa));
	if (r < 0 && errno != EINPROGRESS && errno != EAGAIN) {
		link_err(err, errlen, "connect %s: %s", path, strerror(errno));
		close(fd);
		return NULL;
	}
	if (r < 0 && link_connect_wait(fd, timeout_ms) < 0) {
		link_err(err, errlen, "connect %s: %s", path, strerror(errno));
		close(fd);
		return NULL;
	}
	c = calloc(1, sizeof(*c));
	if (!c) {
		link_err(err, errlen, "out of memory");
		close(fd);
		return NULL;
	}
	c->fd = fd;
	c->pool_fd = -1;
	h.type = BGR_LINK_HELLO;
	h.version = BGR_LINK_VERSION;
	h.flags = 0;
	h.reserved = 0;
	if (link_send(fd, &h, sizeof(h), -1) < 0) {
		link_err(err, errlen, "hello: %s", strerror(errno));
		bgr_link_client_close(c);
		return NULL;
	}
	return c;
}

int bgr_link_client_fd(const struct bgr_link_client *c)
{
	return c && !c->dead ? c->fd : -1;
}

int bgr_link_client_attached(const struct bgr_link_client *c)
{
	return c && c->attached && !c->dead;
}

int bgr_link_client_geometry(const struct bgr_link_client *c, uint32_t *width, uint32_t *height,
			     uint32_t *stride, uint32_t *format)
{
	if (!c || c->dead || !c->attached)
		return 0;
	if (width)
		*width = c->width;
	if (height)
		*height = c->height;
	if (stride)
		*stride = c->stride;
	if (format)
		*format = c->format;
	return 1;
}

static int link_client_setup(struct bgr_link_client *c, const struct bgr_link_setup *m, int fd)
{
	void *base;
	struct bgr_link_shm *h;
	uint32_t i;

	if (fd < 0 || m->version != BGR_LINK_VERSION || m->hdr_size != BGR_LINK_HDR || !m->map_size ||
	    !m->width || !m->height || m->stride < (size_t)m->width * 4 || !m->nslots ||
	    m->nslots > BGR_LINK_SLOTS || m->slot_size < (uint64_t)m->stride * m->height) {
		if (fd >= 0)
			close(fd);
		return -1;
	}
	base = mmap(NULL, m->map_size, PROT_READ, MAP_SHARED, fd, 0);
	if (base == MAP_FAILED) {
		close(fd);
		return -1;
	}
	h = base;
	if (h->magic != BGR_LINK_MAGIC || h->version != BGR_LINK_VERSION || h->state != BGR_LINK_STATE_READY ||
	    h->nslots != m->nslots || h->width != m->width || h->height != m->height ||
	    h->stride != m->stride || h->format != m->format || h->slot_size != m->slot_size) {
		munmap(base, m->map_size);
		close(fd);
		return -1;
	}
	/* the daemon is trusted, but never map or copy outside the memfd it sent */
	for (i = 0; i < m->nslots; i++)
		if (h->slot_size > m->map_size || h->offset[i] < BGR_LINK_HDR ||
		    h->offset[i] > m->map_size - h->slot_size) {
			munmap(base, m->map_size);
			close(fd);
			return -1;
		}
	if (c->base)
		munmap(c->base, c->map_size);
	if (c->pool_fd >= 0)
		close(c->pool_fd);
	c->base = base;
	c->map_size = m->map_size;
	c->hdr = h;
	c->pool_fd = fd;
	c->width = m->width;
	c->height = m->height;
	c->stride = m->stride;
	c->format = m->format;
	c->attached = 1;
	/* show the frame that is published now, not only the next one */
	c->last_frame = m->frame ? m->frame - 1 : 0;
	return 0;
}

int bgr_link_client_service(struct bgr_link_client *c)
{
	int changed = 0;

	if (!c || c->dead)
		return -1;
	for (;;) {
		uint8_t buf[256];
		int got = -1;
		ssize_t n = link_recv(c->fd, buf, sizeof(buf), &got);

		if (n < 0) {
			if (errno == EAGAIN || errno == EWOULDBLOCK)
				return changed;
			c->dead = 1;
			if (got >= 0)
				close(got);
			return -1;
		}
		if (n == 0) {
			c->dead = 1;
			if (got >= 0)
				close(got);
			return -1;
		}
		if (n >= 8) {
			uint32_t type;

			memcpy(&type, buf, sizeof(type));
			if (type == BGR_LINK_SETUP && (size_t)n >= sizeof(struct bgr_link_setup)) {
				struct bgr_link_setup m;

				memcpy(&m, buf, sizeof(m));
				if (link_client_setup(c, &m, got) < 0) {
					c->dead = 1;
					return -1;
				}
				got = -1;       /* consumed */
				changed = 1;
			} else if (type == BGR_LINK_BYE) {
				if ((size_t)n >= sizeof(struct bgr_link_bye)) {
					struct bgr_link_bye b;

					memcpy(&b, buf, sizeof(b));
					c->bye_reason = b.reason;
				}
				c->dead = 1;
				if (got >= 0)
					close(got);
				return -1;
			}
			/* BGR_LINK_FRAME: the header's counter is the truth; nothing to do */
		}
		if (got >= 0)
			close(got);
	}
}

int bgr_link_client_frame(struct bgr_link_client *c, uint8_t *dst, size_t len, struct bgr_link_frame_info *info)
{
	struct bgr_link_shm *h;
	uint64_t f1;
	int tries;

	if (!c || c->dead || !c->attached || !dst)
		return 0;
	h = c->hdr;
	if (h->magic != BGR_LINK_MAGIC || h->version != BGR_LINK_VERSION || h->nslots > BGR_LINK_SLOTS ||
	    !h->height || h->stride < (size_t)h->width * 4 || (size_t)h->stride * h->height > len)
		return -1;
	f1 = __atomic_load_n(&h->frame, __ATOMIC_ACQUIRE);
	if (f1 == c->last_frame)
		return 0;
	for (tries = 0; tries < 2; tries++) {
		uint32_t slot = __atomic_load_n(&h->slot, __ATOMIC_RELAXED);
		const uint8_t *src;
		uint64_t f2;
		size_t y;

		if (slot >= h->nslots || h->offset[slot] < BGR_LINK_HDR ||
		    h->slot_size > c->map_size || h->offset[slot] > c->map_size - h->slot_size)
			return -1;
		src = (const uint8_t *)c->base + h->offset[slot];
		if (h->stride == c->stride) {
			memcpy(dst, src, (size_t)h->stride * h->height);
		} else {
			for (y = 0; y < h->height; y++)
				memcpy(dst + y * c->stride, src + y * h->stride, (size_t)h->width * 4);
		}
		f2 = __atomic_load_n(&h->frame, __ATOMIC_ACQUIRE);
		if (f2 == f1) {
			c->last_frame = f1;
			c->received++;
			if (info) {
				info->width = h->width;
				info->height = h->height;
				info->stride = h->stride;
				info->format = h->format;
				info->flags = h->flags;
				info->frame = f1;
				info->seq = h->seq;
				info->publish_ns = h->publish_ns;
				info->vbl = h->vbl;
			}
			return 1;
		}
		f1 = f2;        /* superseded during the copy: try the newer slot once */
	}
	return 0;               /* superseded twice: the next doorbell or the viewer's timer retries */
}

int bgr_link_client_alive(struct bgr_link_client *c)
{
	uint8_t b;
	ssize_t n;

	if (!c || c->dead)
		return 0;
	n = recv(c->fd, &b, 1, MSG_PEEK | MSG_DONTWAIT);
	if (n == 0) {
		c->dead = 1;
		return 0;
	}
	if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK) {
		c->dead = 1;
		return 0;
	}
	return 1;
}

void bgr_link_client_close(struct bgr_link_client *c)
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
