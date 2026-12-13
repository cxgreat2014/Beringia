// SPDX-License-Identifier: GPL-2.0-or-later
// beringia-gpud's side of /dev/beringia-gpu, and the loopback stand-in for it (gpudev.h).
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include "gpudev.h"
#include "beringia/ring.h"

enum { L_FREE, L_PENDING, L_OPEN, L_CLOSING };
#define LISTEN_TAG 0xffffffffu
#define QUEUE 256

struct lring {                  // a loopback ring
	int state;
	int sock;               // the client's connection, -1 once it hung up
	int memfd, guest_bell, host_bell;
	unsigned int ring_size;
};

struct gpudev {
	int loop;
	int fd;                 // the device, or the loopback's epoll
	int bells[BERINGIA_GPU_MAX_RINGS];      // the device: the eventfd registered for each ring, or -1
	int listen;             // the loopback's socket
	struct lring ring[BERINGIA_GPU_MAX_RINGS];
	struct beringia_gpu_rec q[QUEUE];       // the loopback's records not yet taken
	unsigned int qhead, qtail;
	int qfull_logged;       // the queue overflowed once already
};

// 0, or -ENOSPC when the queue is full: never abort, one client's burst must not end the daemon and every client with it
static int put(struct gpudev *d, unsigned int type, unsigned int id, unsigned int size, unsigned int flags)
{
	if (d->qtail - d->qhead >= QUEUE)
		return -ENOSPC;
	d->q[d->qtail++ % QUEUE] = (struct beringia_gpu_rec){ type, id, size, flags };
	return 0;
}

// The queue overflowed: say so once (twice makes a log storm, not more information), and let the caller refuse the request
static void queue_full(struct gpudev *d)
{
	if (d->qfull_logged)
		return;
	d->qfull_logged = 1;
	fprintf(stderr, "gpudev: record queue full (%u records): refusing the request, not aborting\n", QUEUE);
}

struct gpudev *gpudev_open(const char *spec, char *err, size_t errlen)
{
	struct gpudev *d = calloc(1, sizeof(*d));

	for (int i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		d->bells[i] = -1;
		d->ring[i].sock = d->ring[i].memfd = d->ring[i].guest_bell = d->ring[i].host_bell = -1;
	}
	if (strncmp(spec, "loop:", 5)) {
		d->fd = open(spec, O_RDWR | O_CLOEXEC | O_NONBLOCK);
		if (d->fd < 0) {
			snprintf(err, errlen, "%s: %s", spec, strerror(errno));
			free(d);
			return 0;
		}
		return d;
	}
	// the stand-in: a socket only this user may use (0600 by umask), records made from what its clients send
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	struct epoll_event ev = { .events = EPOLLIN, .data.u32 = LISTEN_TAG };
	mode_t old;

	d->loop = 1;
	if (strlen(spec + 5) >= sizeof(sa.sun_path)) {
		snprintf(err, errlen, "%s: the path is too long", spec);
		free(d);
		return 0;
	}
	strcpy(sa.sun_path, spec + 5);
	unlink(sa.sun_path);
	d->listen = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
	old = umask(077);
	if (d->listen < 0 || bind(d->listen, (struct sockaddr *)&sa, sizeof(sa)) || listen(d->listen, 16)) {
		snprintf(err, errlen, "%s: %s", spec, strerror(errno));
		umask(old);
		free(d);
		return 0;
	}
	umask(old);
	d->fd = epoll_create1(EPOLL_CLOEXEC);
	epoll_ctl(d->fd, EPOLL_CTL_ADD, d->listen, &ev);
	return d;
}

int gpudev_fd(struct gpudev *d)
{
	return d->fd;
}

static void close_fd(int *fd)
{
	if (*fd >= 0)
		close(*fd);
	*fd = -1;
}

static void lring_free(struct gpudev *d, unsigned int id)
{
	struct lring *l = &d->ring[id];

	if (l->sock >= 0)
		epoll_ctl(d->fd, EPOLL_CTL_DEL, l->sock, 0);
	close_fd(&l->sock);
	close_fd(&l->memfd);
	close_fd(&l->guest_bell);
	close_fd(&l->host_bell);
	l->state = L_FREE;
}

static void reply(int sock, unsigned int type, unsigned int id, int status, int fd)
{
	struct gpuloop_msg m = { type, id, 0, status };
	struct iovec iov = { &m, sizeof(m) };
	union { struct cmsghdr h; char b[CMSG_SPACE(sizeof(int))]; } c;
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1 };

	if (fd >= 0) {
		memset(&c, 0, sizeof(c));
		mh.msg_control = c.b;
		mh.msg_controllen = sizeof(c.b);
		CMSG_FIRSTHDR(&mh)->cmsg_level = SOL_SOCKET;
		CMSG_FIRSTHDR(&mh)->cmsg_type = SCM_RIGHTS;
		CMSG_FIRSTHDR(&mh)->cmsg_len = CMSG_LEN(sizeof(int));
		memcpy(CMSG_DATA(CMSG_FIRSTHDR(&mh)), &fd, sizeof(int));
	}
	if (sendmsg(sock, &mh, MSG_NOSIGNAL | MSG_DONTWAIT) < 0 && errno != EPIPE)
		perror("gpudev: answering a loopback client");
}

// What the host checks at BERINGIA_CALL_GPU_OPEN, for a ring in a memfd: T1's sizes and the header the guest wrote
static int check_ring(int memfd, unsigned int ring_size)
{
	struct stat st;
	struct beringia_gpu_ring_hdr *h;
	int ok;

	if (!bgr_data_size(ring_size) || fstat(memfd, &st) || st.st_size < ring_size)
		return -EINVAL;
	h = mmap(0, BGR_HDR_PAGE, PROT_READ, MAP_SHARED, memfd, 0);
	if (h == MAP_FAILED)
		return -errno;
	ok = h->magic == BERINGIA_GPU_RING_MAGIC && h->version == BERINGIA_GPU_RING_VERSION &&
	     h->data_size == bgr_data_size(ring_size) && h->state == BERINGIA_GPU_OPEN_STATE;
	munmap(h, BGR_HDR_PAGE);
	return ok ? 0 : -EINVAL;
}

static void loop_conn(struct gpudev *d, unsigned int id, uint32_t events)
{
	struct lring *l = &d->ring[id];
	struct gpuloop_msg m = { 0, 0, 0, 0 };
	struct iovec iov = { &m, sizeof(m) };
	union { struct cmsghdr h; char b[CMSG_SPACE(2 * sizeof(int))]; } c;
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = c.b, .msg_controllen = sizeof(c.b) };
	int fds[2] = { -1, -1 }, nfd = 0;
	ssize_t n = recvmsg(l->sock, &mh, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);

	if (n < 0 && errno == EAGAIN && !(events & (EPOLLHUP | EPOLLERR)))
		return;
	for (struct cmsghdr *ch = CMSG_FIRSTHDR(&mh); n > 0 && ch; ch = CMSG_NXTHDR(&mh, ch))
		if (ch->cmsg_level == SOL_SOCKET && ch->cmsg_type == SCM_RIGHTS) {
			nfd = (int)((ch->cmsg_len - CMSG_LEN(0)) / sizeof(int));
			memcpy(fds, CMSG_DATA(ch), (nfd > 2 ? 2 : nfd) * sizeof(int));
		}
	if (n == sizeof(m) && m.type == GPULOOP_OPEN && l->state == L_PENDING && nfd == 2) {
		/* the host's rule (native/linux/host/gpu.c): a flag it does not know is -EINVAL, and the known ones go to the record */
		int err = m.flags & ~(BERINGIA_GPU_OPEN_DISPLAY | BERINGIA_GPU_OPEN_CAPTURE) ? -EINVAL :
		    check_ring(fds[0], m.ring_size);

		if (!err && (l->host_bell = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK)) < 0)
			err = -errno;
		if (err) {
			reply(l->sock, GPULOOP_OPENED, id, err, -1);
			close(fds[0]);
			close(fds[1]);
			lring_free(d, id);
			return;
		}
		l->memfd = fds[0];
		l->guest_bell = fds[1];
		l->ring_size = m.ring_size;
		// the record before the answer: an OPEN the daemon is never told about would be a ring the guest maps and
		// nobody serves. No room for it now: fail this open, with the same -ENOSPC a full device answers (loop_accept)
		if (put(d, BERINGIA_GPU_REC_OPEN, id, m.ring_size, m.flags)) {
			queue_full(d);
			reply(l->sock, GPULOOP_OPENED, id, -ENOSPC, -1);
			lring_free(d, id);
			return;
		}
		l->state = L_OPEN;
		reply(l->sock, GPULOOP_OPENED, id, 0, l->host_bell);
		return;
	}
	for (int i = 0; i < nfd && i < 2; i++)
		close(fds[i]);
	// anything else (a CLOSE, a hang-up, nonsense) ends the client's ring, as BERINGIA_CALL_GPU_CLOSE or the death
	// of the process that had it does
	if (l->state == L_PENDING) {
		lring_free(d, id);
	} else if (l->state == L_OPEN) {
		int hung_up = n <= 0 || m.type != GPULOOP_CLOSE;	// nobody to tell CLOSED, and the socket goes now

		// the record is what frees the ring in the daemon: with no room for it the close is refused, not lost
		if (put(d, BERINGIA_GPU_REC_CLOSE, id, 0, 0)) {
			queue_full(d);
			if (!hung_up)	// the client may ask again; a hang-up is retried by the next epoll pass
				reply(l->sock, GPULOOP_CLOSED, id, -EAGAIN, -1);
			return;
		}
		l->state = L_CLOSING;
		if (hung_up) {
			epoll_ctl(d->fd, EPOLL_CTL_DEL, l->sock, 0);
			close_fd(&l->sock);
		}
	} else if (l->state == L_CLOSING && l->sock >= 0) {
		epoll_ctl(d->fd, EPOLL_CTL_DEL, l->sock, 0);
		close_fd(&l->sock);
	}
}

static void loop_accept(struct gpudev *d)
{
	int s;

	while ((s = accept4(d->listen, 0, 0, SOCK_CLOEXEC | SOCK_NONBLOCK)) >= 0) {
		unsigned int id;

		for (id = 0; id < BERINGIA_GPU_MAX_RINGS && d->ring[id].state != L_FREE; id++)
			;
		if (id == BERINGIA_GPU_MAX_RINGS) {
			reply(s, GPULOOP_OPENED, 0, -ENOSPC, -1);
			close(s);
			continue;
		}
		struct epoll_event ev = { .events = EPOLLIN | EPOLLRDHUP, .data.u32 = id };

		d->ring[id].state = L_PENDING;
		d->ring[id].sock = s;
		epoll_ctl(d->fd, EPOLL_CTL_ADD, s, &ev);
	}
}

int gpudev_next(struct gpudev *d, struct beringia_gpu_rec *rec)
{
	if (!d->loop) {
		ssize_t n = read(d->fd, rec, sizeof(*rec));

		if (n == sizeof(*rec))
			return 1;
		return n < 0 && errno == EAGAIN ? 0 : n < 0 ? -errno : -EIO;
	}
	if (d->qhead == d->qtail) {
		struct epoll_event ev[16];
		int n = epoll_wait(d->fd, ev, 16, 0);

		for (int i = 0; i < n; i++) {
			if (ev[i].data.u32 == LISTEN_TAG)
				loop_accept(d);
			else if (ev[i].data.u32 < BERINGIA_GPU_MAX_RINGS && d->ring[ev[i].data.u32].sock >= 0)
				loop_conn(d, ev[i].data.u32, ev[i].events);
		}
	}
	if (d->qhead == d->qtail)
		return 0;
	*rec = d->q[d->qhead++ % QUEUE];
	return 1;
}

void *gpudev_map(struct gpudev *d, unsigned int id, size_t len)
{
	void *p;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return 0;
	if (d->loop)
		p = d->ring[id].memfd < 0 ? MAP_FAILED : mmap(0, len, PROT_READ | PROT_WRITE, MAP_SHARED, d->ring[id].memfd, 0);
	else
		p = mmap(0, len, PROT_READ | PROT_WRITE, MAP_SHARED, d->fd, (off_t)(id * BERINGIA_GPU_RING_STRIDE));
	return p == MAP_FAILED ? 0 : p;
}

void *gpudev_map_guest(struct gpudev *d, unsigned long long pa, size_t len)
{
	void *p;

	if (!d || d->loop || !pa || (pa & 4095) || !len)
		return 0;
	p = mmap(0, len, PROT_READ, MAP_SHARED, d->fd, (off_t)(BERINGIA_GPU_GUEST_MAP_BASE + pa));
	return p == MAP_FAILED ? 0 : p;
}

int gpudev_bell(struct gpudev *d, unsigned int id)
{
	struct beringia_gpu_eventfd e = { id, -1 };

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -1;
	if (d->loop)
		return d->ring[id].host_bell;
	if (d->bells[id] >= 0)
		return d->bells[id];
	e.fd = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
	if (e.fd < 0 || ioctl(d->fd, BERINGIA_GPU_IOC_EVENTFD, &e)) {
		if (e.fd >= 0)
			close(e.fd);
		return -1;
	}
	return d->bells[id] = e.fd;
}

int gpudev_kick(struct gpudev *d, unsigned int id)
{
	uint64_t one = 1;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -1;
	if (!d->loop)
		return ioctl(d->fd, BERINGIA_GPU_IOC_KICK, (unsigned long)id) ? -1 : 0;
	if (d->ring[id].guest_bell < 0)
		return -1;
	return write(d->ring[id].guest_bell, &one, sizeof(one)) == sizeof(one) || errno == EAGAIN ? 0 : -1;
}

int gpudev_closed(struct gpudev *d, unsigned int id)
{
	struct lring *l;

	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -1;
	if (!d->loop) {
		int r = ioctl(d->fd, BERINGIA_GPU_IOC_CLOSED, (unsigned long)id);

		close_fd(&d->bells[id]);
		return r ? -1 : 0;
	}
	l = &d->ring[id];
	if (l->state == L_FREE)
		return -1;
	// the host's part: the ring is CLOSED once the daemon let go of it
	if (l->memfd >= 0) {
		struct beringia_gpu_ring_hdr *h = mmap(0, BGR_HDR_PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, l->memfd, 0);

		if (h != MAP_FAILED) {
			__atomic_store_n(&h->state, BERINGIA_GPU_CLOSED, __ATOMIC_RELEASE);
			munmap(h, BGR_HDR_PAGE);
		}
		gpudev_kick(d, id);
	}
	if (l->sock >= 0)
		reply(l->sock, GPULOOP_CLOSED, id, 0, -1);
	lring_free(d, id);
	return 0;
}

void gpudev_spare(struct gpudev *d)
{
	for (unsigned int i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		close_fd(&d->bells[i]);
		if (d->loop) {
			close_fd(&d->ring[i].sock);
			close_fd(&d->ring[i].memfd);
			close_fd(&d->ring[i].guest_bell);
			close_fd(&d->ring[i].host_bell);
		}
	}
	if (d->loop) {
		close_fd(&d->listen);
		close_fd(&d->fd);
	}
}

int gpudev_ring_fds(struct gpudev *d, unsigned int id, int *fds)
{
	if (id >= BERINGIA_GPU_MAX_RINGS)
		return -1;
	if (!d->loop) {
		fds[0] = gpudev_bell(d, id);
		return fds[0] < 0 ? -1 : 1;
	}
	fds[0] = d->ring[id].memfd;
	fds[1] = d->ring[id].host_bell;
	fds[2] = d->ring[id].guest_bell;
	return fds[0] < 0 || fds[1] < 0 || fds[2] < 0 ? -1 : 3;
}

void gpudev_ring_adopt(struct gpudev *d, unsigned int id, const int *fds, int n)
{
	if (id >= BERINGIA_GPU_MAX_RINGS)
		return;
	if (!d->loop) {
		if (n >= 1)
			d->bells[id] = fds[0];
		return;
	}
	if (n >= 3) {
		d->ring[id].memfd = fds[0];
		d->ring[id].host_bell = fds[1];
		d->ring[id].guest_bell = fds[2];
	}
}

void gpudev_child(struct gpudev *d, unsigned int id)
{
	for (unsigned int i = 0; i < BERINGIA_GPU_MAX_RINGS; i++) {
		if (i == id)
			continue;
		close_fd(&d->bells[i]);
		if (d->loop) {
			close_fd(&d->ring[i].sock);
			close_fd(&d->ring[i].memfd);
			close_fd(&d->ring[i].guest_bell);
			close_fd(&d->ring[i].host_bell);
		}
	}
	if (d->loop) {
		close_fd(&d->ring[id].sock);	// the hang-up the supervisor waits for must not wait for this process
		close_fd(&d->listen);
		close_fd(&d->fd);
	}
}
