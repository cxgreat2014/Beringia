// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * viewer_link2: the Route C multi-surface frame bus from beringia-gpud to the relay. See
 * viewer_link2.h for the protocol, the pool layout and the lifecycle. This file is both ends: the
 * server (the daemon's) and the client (the relay's, added in vail-relay2).
 *
 * One memfd, a 4 KiB header with a table of 16 surfaces of two slots each. Publishing writes only a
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

/* A freed surface region waits here for the next surface (or resize) to reuse it. */
#define LINK2_MAX_FREE 64

enum link2_slot_state {
	LINK2_SLOT_FREE = 0,
	LINK2_SLOT_IN_FLIGHT,           /* published, waiting for its ACK */
};

struct link2_slot {
	enum link2_slot_state state;
	uint64_t frame;
	uint64_t epoch;
};

struct link2_region {
	uint64_t off;
	uint64_t size;
};

/* The server's own view of one table entry; surf[i] in the header mirrors it. */
struct link2_surface_state {
	int used;
	uint32_t id;
	uint64_t epoch;
	uint64_t slot_size;             /* capacity of each slot, page aligned */
	uint64_t region_size;           /* bytes reserved for the two slots (>= 2 * slot_size) */
	uint64_t slot_off[BGR_LINK2_SLOTS];
	struct link2_slot slot[BGR_LINK2_SLOTS];
};

struct link2_client {
	int fd;
	uid_t uid;
	int ready;                      /* HELLO accepted: SETUP and doorbells go here */
};

struct bgr_link2_server {
	int listen_fd;
	char path[sizeof(((struct sockaddr_un *)0)->sun_path)];
	uid_t owner;
	struct link2_client cl[BGR_LINK2_MAX_CLIENTS];
	int nclients;
	int pool_fd;
	void *base;
	size_t map_size;
	struct bgr_link2_shm *hdr;
	uint64_t next_off;              /* first never-allocated byte; the pool's high-water mark */
	struct link2_region free_regions[LINK2_MAX_FREE];
	int nfree;
	struct link2_surface_state surf[BGR_LINK2_MAX_SURFACES];
	uint64_t publishes;
	uint64_t dropped;
	uint64_t acks;
	uint64_t ignored_acks;
	uint64_t denied;
	uint64_t doorbells;
	uint64_t dropped_doorbells;
	void (*ack_cb)(void *, uint32_t, uint64_t, uint64_t);
	void *ack_ctx;
};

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

/* ---- the socket (same directory rule as v1) ---- */

/* A socket that answers at path: 1 live, 0 stale or absent, -errno when it cannot be told. */
static int link2_probe(const char *path)
{
	struct sockaddr_un sa;
	int fd, r;

	fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
	if (fd < 0)
		return -errno;
	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	snprintf(sa.sun_path, sizeof(sa.sun_path), "%s", path);
	r = connect(fd, (struct sockaddr *)&sa, sizeof(sa));
	close(fd);
	if (!r)
		return 1;
	if (errno == ECONNREFUSED || errno == ENOENT)
		return 0;
	return -errno;
}

static void link2_client_drop(struct bgr_link2_server *s, int i)
{
	if (s->cl[i].fd >= 0)
		close(s->cl[i].fd);
	s->cl[i].fd = -1;
	s->cl[i].ready = 0;
}

/* Close the holes the polled pass made, so cl[0..nclients) is dense again. */
static void link2_clients_compact(struct bgr_link2_server *s)
{
	int i, j = 0;

	for (i = 0; i < s->nclients; i++) {
		if (s->cl[i].fd < 0)
			continue;
		if (i != j)
			s->cl[j] = s->cl[i];
		j++;
	}
	for (i = j; i < s->nclients; i++)
		memset(&s->cl[i], 0, sizeof(s->cl[i]));
	s->nclients = j;
}

static void link2_send_setup(struct bgr_link2_server *s, int i)
{
	struct bgr_link2_setup m;

	memset(&m, 0, sizeof(m));
	m.type = BGR_LINK2_SETUP;
	m.version = BGR_LINK2_VERSION;
	m.nsurfaces = s->hdr->nsurfaces;
	m.nslots = BGR_LINK2_SLOTS;
	m.hdr_size = BGR_LINK2_HDR;
	m.map_size = s->map_size;
	m.frame = s->publishes;
	m.seq = s->hdr->seq;
	if (link2_send(s->cl[i].fd, &m, sizeof(m), s->pool_fd) < 0)
		link2_client_drop(s, i);        /* it will reconnect and get a fresh SETUP */
}

/*
 * Make the memfd at least end bytes and re-map it. Growing invalidates every viewer's mapping, so they
 * all get a fresh SETUP (same memfd) once the new size is in the header. 0 or -errno.
 */
static int link2_reserve(struct bgr_link2_server *s, uint64_t end)
{
	uint64_t new_size;
	void *base;
	int i;

	if (end <= s->map_size)
		return 0;
	new_size = link2_align4k(end);
	if (new_size > BGR_LINK2_POOL_MAX)
		return -ENOSPC;
	if (ftruncate(s->pool_fd, (off_t)new_size) < 0)
		return -errno;
	base = mremap(s->base, s->map_size, (size_t)new_size, MREMAP_MAYMOVE);
	if (base == MAP_FAILED)
		return -errno;
	s->base = base;
	s->hdr = base;
	s->map_size = (size_t)new_size;
	__atomic_store_n(&s->hdr->map_size, new_size, __ATOMIC_RELEASE);
	for (i = 0; i < s->nclients; i++)
		if (s->cl[i].fd >= 0 && s->cl[i].ready)
			link2_send_setup(s, i);
	return 0;
}

struct bgr_link2_server *bgr_link2_server_create(const char *path, uid_t owner, char *err, size_t errlen)
{
	struct bgr_link2_server *s;
	struct sockaddr_un sa;
	struct bgr_link2_shm *h;
	struct stat st;
	void *base;
	int fd, r;

	if (!path || strlen(path) >= sizeof(sa.sun_path)) {
		link2_err(err, errlen, "socket path too long");
		return NULL;
	}
	if (lstat(path, &st) == 0) {
		if (!S_ISSOCK(st.st_mode)) {
			link2_err(err, errlen, "%s exists and is not a socket", path);
			return NULL;
		}
		r = link2_probe(path);
		if (r > 0) {
			link2_err(err, errlen, "%s: another daemon serves it", path);
			return NULL;
		}
		if (r < 0) {
			link2_err(err, errlen, "%s: %s", path, strerror(-r));
			return NULL;
		}
		unlink(path);   /* a socket of a daemon that died without cleaning up */
	}
	s = calloc(1, sizeof(*s));
	if (!s) {
		link2_err(err, errlen, "out of memory");
		return NULL;
	}
	s->listen_fd = -1;
	s->pool_fd = -1;
	s->owner = owner;
	s->next_off = BGR_LINK2_HDR;

	/* the header page only: slots are added as surfaces appear */
	s->pool_fd = memfd_create("beringia-viewer2-frame", MFD_CLOEXEC);
	if (s->pool_fd < 0) {
		link2_err(err, errlen, "memfd: %s", strerror(errno));
		free(s);
		return NULL;
	}
	if (ftruncate(s->pool_fd, (off_t)BGR_LINK2_HDR) < 0) {
		link2_err(err, errlen, "ftruncate: %s", strerror(errno));
		close(s->pool_fd);
		free(s);
		return NULL;
	}
	base = mmap(NULL, BGR_LINK2_HDR, PROT_READ | PROT_WRITE, MAP_SHARED, s->pool_fd, 0);
	if (base == MAP_FAILED) {
		link2_err(err, errlen, "mmap: %s", strerror(errno));
		close(s->pool_fd);
		free(s);
		return NULL;
	}
	h = base;
	memset(h, 0, BGR_LINK2_HDR);
	h->magic = BGR_LINK2_MAGIC;
	h->version = BGR_LINK2_VERSION;
	h->state = BGR_LINK2_STATE_READY;
	h->nslots = BGR_LINK2_SLOTS;
	h->map_size = BGR_LINK2_HDR;
	s->base = base;
	s->hdr = h;
	s->map_size = BGR_LINK2_HDR;

	fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
	if (fd < 0) {
		link2_err(err, errlen, "socket: %s", strerror(errno));
		munmap(base, BGR_LINK2_HDR);
		close(s->pool_fd);
		free(s);
		return NULL;
	}
	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	snprintf(sa.sun_path, sizeof(sa.sun_path), "%s", path);
	if (bind(fd, (struct sockaddr *)&sa, sizeof(sa)) < 0 || listen(fd, BGR_LINK2_MAX_CLIENTS) < 0) {
		link2_err(err, errlen, "bind %s: %s", path, strerror(errno));
		close(fd);
		munmap(base, BGR_LINK2_HDR);
		close(s->pool_fd);
		free(s);
		return NULL;
	}
	chmod(path, 0600);
	s->listen_fd = fd;
	snprintf(s->path, sizeof(s->path), "%s", path);
	return s;
}

/* ---- the surface table ---- */

static struct link2_surface_state *link2_surface_find(struct bgr_link2_server *s, uint32_t id)
{
	unsigned i;

	for (i = 0; i < BGR_LINK2_MAX_SURFACES; i++)
		if (s->surf[i].used && s->surf[i].id == id)
			return &s->surf[i];
	return NULL;
}

static struct link2_surface_state *link2_surface_alloc(struct bgr_link2_server *s, uint32_t id)
{
	unsigned i;

	for (i = 0; i < BGR_LINK2_MAX_SURFACES; i++) {
		if (s->surf[i].used)
			continue;
		memset(&s->surf[i], 0, sizeof(s->surf[i]));
		s->surf[i].used = 1;
		s->surf[i].id = id;
		memset(&s->hdr->surf[i], 0, sizeof(s->hdr->surf[i]));
		s->hdr->nsurfaces++;
		return &s->surf[i];
	}
	return NULL;
}

/* Merge adjacent free regions, then pull a tail region back into next_off (the high-water mark). */
static void link2_pool_coalesce(struct bgr_link2_server *s)
{
	int i, j, merged = 1;

	while (merged) {
		merged = 0;
		for (i = 0; i < s->nfree && !merged; i++)
			for (j = i + 1; j < s->nfree; j++) {
				struct link2_region *a = &s->free_regions[i];
				struct link2_region *b = &s->free_regions[j];

				if (a->off + a->size == b->off) {
					a->size += b->size;
				} else if (b->off + b->size == a->off) {
					a->off = b->off;
					a->size += b->size;
				} else {
					continue;
				}
				s->free_regions[j] = s->free_regions[--s->nfree];
				merged = 1;
				break;
			}
	}
	for (;;) {
		int tail = -1;

		for (i = 0; i < s->nfree; i++)
			if (s->free_regions[i].off + s->free_regions[i].size == s->next_off) {
				tail = i;
				break;
			}
		if (tail < 0)
			break;
		s->next_off = s->free_regions[tail].off;
		s->free_regions[tail] = s->free_regions[--s->nfree];
	}
}

/* Return a surface's two-slot region to the free list (UNMAP, or a resize that moves it). */
static void link2_pool_free(struct bgr_link2_server *s, uint64_t off, uint64_t size)
{
	int i;

	if (!size)
		return;
	if (s->nfree == LINK2_MAX_FREE) {
		/* full: fold into a neighbour if there is one, else leave the bytes reserved */
		for (i = 0; i < s->nfree; i++) {
			struct link2_region *r = &s->free_regions[i];

			if (r->off + r->size == off) {
				r->size += size;
				link2_pool_coalesce(s);
				return;
			}
			if (off + size == r->off) {
				r->off = off;
				r->size += size;
				link2_pool_coalesce(s);
				return;
			}
		}
		return;
	}
	s->free_regions[s->nfree].off = off;
	s->free_regions[s->nfree].size = size;
	s->nfree++;
	link2_pool_coalesce(s);
}

/* Reserve a contiguous region of at least need bytes; *size is what was reserved. 0 or -ENOSPC. */
static int link2_pool_alloc(struct bgr_link2_server *s, uint64_t need, uint64_t *off, uint64_t *size)
{
	int i;

	for (i = 0; i < s->nfree; i++) {
		struct link2_region *r = &s->free_regions[i];

		if (r->size < need)
			continue;
		*off = r->off;
		if (r->size >= need + BGR_LINK2_HDR) {
			/* split, so the remainder can serve another surface later */
			r->off += need;
			r->size -= need;
			*size = need;
		} else {
			*size = r->size;
			s->free_regions[i] = s->free_regions[--s->nfree];
		}
		return 0;
	}
	if (need > BGR_LINK2_POOL_MAX || s->next_off > BGR_LINK2_POOL_MAX - need)
		return -ENOSPC;
	*off = s->next_off;
	*size = need;
	s->next_off += need;
	return 0;
}

static void link2_surface_free_region(struct bgr_link2_server *s, struct link2_surface_state *ls)
{
	if (!ls->slot_off[0])
		return;
	link2_pool_free(s, ls->slot_off[0], ls->region_size);
	ls->slot_off[0] = 0;
	ls->slot_off[1] = 0;
	ls->region_size = 0;
	ls->slot_size = 0;
}

/* A new epoch (resize or new stream): nothing of the old epoch may still be presented. */
static void link2_surface_new_epoch(struct link2_surface_state *ls, uint64_t epoch)
{
	unsigned i;

	for (i = 0; i < BGR_LINK2_SLOTS; i++)
		memset(&ls->slot[i], 0, sizeof(ls->slot[i]));
	ls->epoch = epoch;
}

/* Give the surface two slots of at least slot_size bytes; 0, -EAGAIN (a frame is in flight) or -ENOSPC. */
static int link2_surface_space(struct bgr_link2_server *s, struct link2_surface_state *ls, uint64_t slot_size)
{
	uint64_t need = BGR_LINK2_SLOTS * slot_size, off, size;
	unsigned i;
	int r;

	if (ls->slot_size >= slot_size && ls->slot_off[0])
		return 0;
	if (ls->slot_off[0]) {
		/* moving the region would strand a frame that is still on the wire */
		for (i = 0; i < BGR_LINK2_SLOTS; i++)
			if (ls->slot[i].state == LINK2_SLOT_IN_FLIGHT)
				return -EAGAIN;
		link2_surface_free_region(s, ls);
	}
	r = link2_pool_alloc(s, need, &off, &size);
	if (r < 0)
		return r;
	r = link2_reserve(s, off + size);
	if (r < 0) {
		link2_pool_free(s, off, size);
		return r;
	}
	ls->slot_off[0] = off;
	ls->slot_off[1] = off + slot_size;
	ls->slot_size = slot_size;
	ls->region_size = size;
	return 0;
}

int bgr_link2_server_publish(struct bgr_link2_server *s, const void *pixels, const struct capture_frame_meta *m)
{
	struct link2_surface_state *ls;
	struct bgr_link2_surface *sh;
	uint64_t slot_size;
	size_t y;
	int i, slot, r;

	if (!s || !pixels || !m || !s->hdr)
		return -EINVAL;
	if (!m->width || !m->height || m->stride < (uint64_t)m->width * 4 ||
	    m->format != BGR_LINK2_FMT_BGRA)
		return -EINVAL;
	slot_size = link2_align4k((uint64_t)m->stride * m->height);
	if (!slot_size || slot_size > BGR_LINK2_SLOT_MAX)
		return -EINVAL;

	ls = link2_surface_find(s, m->surface_id);
	if (ls && ls->epoch != m->epoch)
		link2_surface_new_epoch(ls, m->epoch);
	if (!ls) {
		ls = link2_surface_alloc(s, m->surface_id);
		if (!ls)
			return -ENOSPC;
		ls->epoch = m->epoch;
	}
	/* an ACK names only {surface_id, frame, epoch}: two slots must never hold the same one */
	for (i = 0; i < (int)BGR_LINK2_SLOTS; i++) {
		if (ls->slot[i].state == LINK2_SLOT_IN_FLIGHT && ls->slot[i].frame == m->frame &&
		    ls->slot[i].epoch == m->epoch) {
			s->dropped++;
			return -EALREADY;
		}
	}
	slot = -1;
	for (i = 0; i < (int)BGR_LINK2_SLOTS; i++)
		if (ls->slot[i].state == LINK2_SLOT_FREE) {
			slot = i;
			break;
		}
	if (slot < 0) {
		s->dropped++;           /* never write over a frame that was not ACKed */
		return -EAGAIN;
	}
	r = link2_surface_space(s, ls, slot_size);
	if (r < 0) {
		s->dropped++;           /* no room in the pool, or a resize under an in-flight frame */
		return r;
	}

	for (y = 0; y < m->height; y++)
		memcpy((uint8_t *)s->base + ls->slot_off[slot] + y * m->stride,
		       (const uint8_t *)pixels + y * m->stride, m->stride);

	ls->slot[slot].state = LINK2_SLOT_IN_FLIGHT;
	ls->slot[slot].frame = m->frame;
	ls->slot[slot].epoch = m->epoch;

	sh = &s->hdr->surf[ls - s->surf];
	sh->id = m->surface_id;
	sh->width = m->width;
	sh->height = m->height;
	sh->stride = m->stride;
	sh->format = m->format;
	sh->slots = BGR_LINK2_SLOTS;
	sh->epoch = m->epoch;
	sh->window_id = m->window_id;
	sh->window_x = m->window_x;
	sh->window_y = m->window_y;
	sh->slot_size = ls->slot_size;
	sh->slot_off[0] = ls->slot_off[0];
	sh->slot_off[1] = ls->slot_off[1];
	/* the metadata, then the slot, then the seqlock word (release) */
	__atomic_store_n(&sh->latest_frame, m->frame, __ATOMIC_RELEASE);
	__atomic_store_n(&sh->latest_slot, (uint32_t)slot, __ATOMIC_RELEASE);
	__atomic_add_fetch(&sh->publish_seq, 1, __ATOMIC_RELEASE);

	s->publishes++;
	__atomic_store_n(&s->hdr->publishes, s->publishes, __ATOMIC_RELAXED);

	for (i = 0; i < s->nclients; i++) {
		struct bgr_link2_frame fm;

		if (s->cl[i].fd < 0 || !s->cl[i].ready)
			continue;
		memset(&fm, 0, sizeof(fm));
		fm.type = BGR_LINK2_FRAME;
		fm.surface_id = m->surface_id;
		fm.slot = (uint32_t)slot;
		fm.frame = m->frame;
		fm.epoch = m->epoch;
		if (link2_send(s->cl[i].fd, &fm, sizeof(fm), -1) < 0) {
			if (errno == EAGAIN || errno == EWOULDBLOCK) {
				s->dropped_doorbells++; /* the viewer is behind: the header still has it */
				continue;
			}
			link2_client_drop(s, i);
			continue;
		}
		s->doorbells++;
	}
	link2_clients_compact(s);
	return 0;
}

/* ---- ACKs ---- */

static void link2_handle_ack(struct bgr_link2_server *s, const struct bgr_link2_ack *a)
{
	struct link2_surface_state *ls;
	unsigned i;

	ls = link2_surface_find(s, a->surface_id);
	if (!ls || ls->epoch != a->epoch) {
		s->ignored_acks++;      /* late, duplicate of a forgotten epoch, or unknown surface */
		return;
	}
	for (i = 0; i < BGR_LINK2_SLOTS; i++) {
		struct link2_slot *slot = &ls->slot[i];

		if (slot->state == LINK2_SLOT_IN_FLIGHT && slot->frame == a->frame &&
		    slot->epoch == a->epoch) {
			slot->state = LINK2_SLOT_FREE;
			s->acks++;
			if (s->ack_cb)
				s->ack_cb(s->ack_ctx, a->surface_id, a->frame, a->epoch);
			return;
		}
	}
	s->ignored_acks++;              /* duplicate or an ACK for a frame this pool no longer holds */
}

void bgr_link2_server_set_ack_cb(struct bgr_link2_server *s, void (*cb)(void *, uint32_t, uint64_t, uint64_t),
				 void *ctx)
{
	if (!s)
		return;
	s->ack_cb = cb;
	s->ack_ctx = ctx;
}

void bgr_link2_server_unmap(struct bgr_link2_server *s, uint32_t surface_id, uint64_t epoch)
{
	struct link2_surface_state *ls;
	struct bgr_link2_unmap m;
	int i;

	if (!s || !s->hdr)
		return;
	ls = link2_surface_find(s, surface_id);
	if (!ls || ls->epoch != epoch)
		return;                 /* a stale UNMAP never withdraws a newer epoch */
	for (i = 0; i < (int)BGR_LINK2_SLOTS; i++)
		memset(&ls->slot[i], 0, sizeof(ls->slot[i]));
	memset(&s->hdr->surf[ls - s->surf], 0, sizeof(s->hdr->surf[0]));
	link2_surface_free_region(s, ls);       /* the bytes are reusable by the next surface */
	memset(ls, 0, sizeof(*ls));
	if (s->hdr->nsurfaces)
		s->hdr->nsurfaces--;

	memset(&m, 0, sizeof(m));
	m.type = BGR_LINK2_UNMAP;
	m.surface_id = surface_id;
	m.epoch = epoch;
	for (i = 0; i < s->nclients; i++) {
		if (s->cl[i].fd < 0 || !s->cl[i].ready)
			continue;
		if (link2_send(s->cl[i].fd, &m, sizeof(m), -1) < 0 &&
		    errno != EAGAIN && errno != EWOULDBLOCK)
			link2_client_drop(s, i);
	}
	/* no compaction here: a viewer may send UNMAP while bgr_link2_server_poll() is walking its
	 * client index map; poll() compacts the holes itself before returning. */
}

/* ---- the server's socket pass ---- */

static int link2_client_alive(const struct bgr_link2_server *s, int i)
{
	uint8_t b[256];
	ssize_t n = recv(s->cl[i].fd, b, sizeof(b), MSG_PEEK | MSG_DONTWAIT);

	if (n == 0)
		return 0;
	if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK)
		return 0;
	return 1;
}

static int link2_other_client_ready(struct bgr_link2_server *s, int i)
{
	int k;

	for (k = 0; k < s->nclients; k++) {
		if (k == i || s->cl[k].fd < 0 || !s->cl[k].ready)
			continue;
		if (!link2_client_alive(s, k)) {
			link2_client_drop(s, k);        /* a viewer that just exited must not block a HELLO */
			continue;
		}
		return 1;
	}
	return 0;
}

/*
 * After SETUP: ring a FRAME for every slot still waiting for its ACK. A reconnecting viewer presents
 * and ACKs every frame the previous connection left behind, so no frame is pinned and A3 never stalls
 * on a slot whose frame number only the server knew.
 */
static void link2_replay_inflight(struct bgr_link2_server *s, int i)
{
	unsigned si;
	int k;

	for (si = 0; si < BGR_LINK2_MAX_SURFACES; si++) {
		struct link2_surface_state *ls = &s->surf[si];

		if (!ls->used)
			continue;
		for (k = 0; k < (int)BGR_LINK2_SLOTS; k++) {
			struct bgr_link2_frame fm;

			if (ls->slot[k].state != LINK2_SLOT_IN_FLIGHT)
				continue;
			memset(&fm, 0, sizeof(fm));
			fm.type = BGR_LINK2_FRAME;
			fm.surface_id = ls->id;
			fm.slot = (uint32_t)k;
			fm.frame = ls->slot[k].frame;
			fm.epoch = ls->slot[k].epoch;
			if (link2_send(s->cl[i].fd, &fm, sizeof(fm), -1) < 0) {
				link2_client_drop(s, i);
				return;
			}
			s->doorbells++;
		}
	}
}

static void link2_client_hello(struct bgr_link2_server *s, int i, const void *buf, size_t n)
{
	struct bgr_link2_hello h;

	if (n < sizeof(h)) {
		link2_client_drop(s, i);
		return;
	}
	memcpy(&h, buf, sizeof(h));
	if (h.type != BGR_LINK2_HELLO || h.version != BGR_LINK2_VERSION) {
		struct bgr_link2_bye b = { BGR_LINK2_BYE, h.version != BGR_LINK2_VERSION ?
					   BGR_LINK2_BYE_VERSION : BGR_LINK2_BYE_DENIED };

		link2_send(s->cl[i].fd, &b, sizeof(b), -1);
		link2_client_drop(s, i);
		return;
	}
	if (link2_other_client_ready(s, i)) {
		/* one presenter owns the pool and every ACK in it */
		struct bgr_link2_bye b = { BGR_LINK2_BYE, BGR_LINK2_BYE_DENIED };

		link2_send(s->cl[i].fd, &b, sizeof(b), -1);
		link2_client_drop(s, i);
		s->denied++;
		return;
	}
	s->cl[i].ready = 1;
	link2_send_setup(s, i);
	if (s->cl[i].fd >= 0)
		link2_replay_inflight(s, i);
}

/* Read every record that is there. -1 when the client was dropped, else the records processed. */
static int link2_client_service(struct bgr_link2_server *s, int i)
{
	int processed = 0;

	for (;;) {
		uint8_t buf[256];
		int got = -1;
		ssize_t n;
		uint32_t type;

		if (s->cl[i].fd < 0)
			return -1;
		n = link2_recv(s->cl[i].fd, buf, sizeof(buf), &got);
		if (n < 0) {
			if (got >= 0)
				close(got);
			if (errno == EAGAIN || errno == EWOULDBLOCK)
				return processed;
			link2_client_drop(s, i);
			return -1;
		}
		if (n == 0) {
			if (got >= 0)
				close(got);
			link2_client_drop(s, i);
			return -1;
		}
		if (!s->cl[i].ready) {
			if (got >= 0)
				close(got);
			link2_client_hello(s, i, buf, (size_t)n);
			if (s->cl[i].fd < 0)
				return -1;
			processed++;
			continue;
		}
		if ((size_t)n < sizeof(type)) {
			if (got >= 0)
				close(got);
			processed++;
			continue;
		}
		memcpy(&type, buf, sizeof(type));
		if (got >= 0)
			close(got);
		if (type == BGR_LINK2_ACK && (size_t)n >= sizeof(struct bgr_link2_ack)) {
			struct bgr_link2_ack a;

			memcpy(&a, buf, sizeof(a));
			link2_handle_ack(s, &a);
		} else if (type == BGR_LINK2_UNMAP && (size_t)n >= sizeof(struct bgr_link2_unmap)) {
			struct bgr_link2_unmap u;

			memcpy(&u, buf, sizeof(u));
			bgr_link2_server_unmap(s, u.surface_id, u.epoch);
		} else if (type == BGR_LINK2_BYE) {
			link2_client_drop(s, i);
			return -1;
		}
		/* HELLO again, FRAME from a viewer, or junk: ignored */
		processed++;
	}
}

static int link2_accept(struct bgr_link2_server *s)
{
	int accepted = 0;

	for (;;) {
		struct ucred uc;
		socklen_t uclen = sizeof(uc);
		int fd = accept4(s->listen_fd, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
		int i;

		if (fd < 0) {
			if (errno == EINTR)
				continue;
			break;
		}
		if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &uc, &uclen) < 0 || (uc.uid != 0 && uc.uid != s->owner)) {
			struct bgr_link2_bye b = { BGR_LINK2_BYE, BGR_LINK2_BYE_DENIED };

			link2_send(fd, &b, sizeof(b), -1);
			close(fd);
			continue;
		}
		if (s->nclients >= BGR_LINK2_MAX_CLIENTS) {
			struct bgr_link2_bye b = { BGR_LINK2_BYE, BGR_LINK2_BYE_DENIED };

			link2_send(fd, &b, sizeof(b), -1);
			close(fd);
			continue;
		}
		i = s->nclients;
		memset(&s->cl[i], 0, sizeof(s->cl[i]));
		s->cl[i].fd = fd;
		s->cl[i].uid = uc.uid;
		s->nclients++;
		link2_client_service(s, i);     /* the HELLO is usually already pending */
		accepted++;
	}
	return accepted;
}

int bgr_link2_server_poll(struct bgr_link2_server *s, int timeout_ms)
{
	struct pollfd pf[BGR_LINK2_MAX_CLIENTS + 1];
	int map[BGR_LINK2_MAX_CLIENTS];         /* pf index -> cl[] index */
	int nc = 0, n = 0, i, r, events = 0;

	if (!s)
		return -1;
	if (s->listen_fd >= 0) {
		pf[n].fd = s->listen_fd;
		pf[n].events = POLLIN;
		pf[n].revents = 0;
		n++;
	}
	for (i = 0; i < s->nclients; i++) {
		if (s->cl[i].fd < 0)
			continue;
		map[nc++] = i;
		pf[n].fd = s->cl[i].fd;
		pf[n].events = POLLIN;
		pf[n].revents = 0;
		n++;
	}
	do {
		r = poll(pf, (nfds_t)n, timeout_ms);
	} while (r < 0 && errno == EINTR);
	if (r < 0)
		return -errno;
	if (r == 0)
		return 0;
	/* Existing clients first: a viewer that just exited must be dropped before a new HELLO is judged
	 * a second viewer (the link serves exactly one). */
	for (i = 0; i < nc; i++) {
		int idx = i + (s->listen_fd >= 0 ? 1 : 0);
		int ci = map[i];

		if (s->cl[ci].fd < 0)
			continue;
		if (pf[idx].revents & (POLLHUP | POLLERR | POLLNVAL)) {
			link2_client_drop(s, ci);
			events++;
			continue;
		}
		if (pf[idx].revents & POLLIN) {
			int p = link2_client_service(s, ci);

			if (p < 0)
				events++;
			else
				events += p;
		}
	}
	if (s->listen_fd >= 0 && (pf[0].revents & POLLIN))
		events += link2_accept(s);
	link2_clients_compact(s);
	return events;
}

void bgr_link2_server_stats(const struct bgr_link2_server *s, struct bgr_link2_stats *out)
{
	unsigned i;

	if (!out)
		return;
	memset(out, 0, sizeof(*out));
	if (!s)
		return;
	out->clients = 0;
	for (i = 0; i < (unsigned)s->nclients; i++)
		out->clients += s->cl[i].fd >= 0 && s->cl[i].ready;
	for (i = 0; i < BGR_LINK2_MAX_SURFACES; i++)
		out->surfaces += s->surf[i].used;
	out->publishes = s->publishes;
	out->dropped = s->dropped;
	out->acks = s->acks;
	out->ignored_acks = s->ignored_acks;
	out->denied = s->denied;
	out->doorbells = s->doorbells;
	out->dropped_doorbells = s->dropped_doorbells;
	out->pool_bytes = s->map_size;
}

void bgr_link2_server_destroy(struct bgr_link2_server *s)
{
	int i;

	if (!s)
		return;
	for (i = 0; i < s->nclients; i++) {
		if (s->cl[i].fd < 0)
			continue;
		if (s->cl[i].ready) {
			struct bgr_link2_bye b = { BGR_LINK2_BYE, BGR_LINK2_BYE_SERVER_EXIT };

			link2_send(s->cl[i].fd, &b, sizeof(b), -1);
		}
		close(s->cl[i].fd);
	}
	if (s->base)
		munmap(s->base, s->map_size);
	if (s->pool_fd >= 0)
		close(s->pool_fd);
	if (s->listen_fd >= 0)
		close(s->listen_fd);
	if (s->path[0])
		unlink(s->path);
	free(s);
}

/*
 * A forked serving process inherits the supervisor's link. It never polls it, so it only has to
 * stop holding the fds (the socket must go when the supervisor exits) and the mapping; the path
 * and the pool belong to the supervisor, so the socket is not unlinked and no BYE is sent (the
 * supervisor's own client uses its own copy; a viewer sees the supervisor's connection).
 */
void bgr_link2_server_child(struct bgr_link2_server *s)
{
	int i;

	if (!s)
		return;
	for (i = 0; i < s->nclients; i++)
		if (s->cl[i].fd >= 0) {
			close(s->cl[i].fd);
			s->cl[i].fd = -1;
		}
	s->nclients = 0;
	if (s->base)
		munmap(s->base, s->map_size);
	s->base = 0;
	if (s->pool_fd >= 0) {
		close(s->pool_fd);
		s->pool_fd = -1;
	}
	if (s->listen_fd >= 0) {
		close(s->listen_fd);
		s->listen_fd = -1;
	}
	s->hdr = 0;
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
