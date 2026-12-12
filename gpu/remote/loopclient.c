// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * libxnu_m2v_ring.so: xnulinux's client.c (the stand-in libxnu_m2v that sends every call of xnu_m2v.h to the renderer,
 * at the commit gpu/dxg/scripts/xnulinux.sh pins, GPL-2.0-or-later, compiled in unchanged) on the guest's side of a
 * stage 1 ring, for the loopback test on Linux. The ring is a memfd that this process makes and fills in as the kext
 * does (ring.h's bgr_init_header) and registers with beringia-gpud's loopback device (gpudev.c) on a unix socket; the
 * doorbells are eventfds both ways, and the socket's hang-up stands for the host marking the ring DEAD.
 *
 * - XM2V_RING=PATH: the loopback device's socket. client.c still wants XM2V_REMOTE=host:port to get as far as its
 *   connect(), which is this file's; the address is not used.
 * - XM2V_RING=dev:PATH instead: the guest's end of the test module's stand-in (tests/gpu/kmod/gputest.h), where the
 *   ring is in kernel pages that native/linux/host/gpu.c registered as a host call does, the doorbell toward the daemon is
 *   bh_gpu_kick, and the doorbell back is a device event.
 * - XM2V_RING_DATA: data_size in bytes (default 1 MiB; T1: a power of two, 64 KiB to 4 MiB).
 * - Without XM2V_RING it is client.c over TCP (XM2V_REMOTE), as xnulinux's libxnu_m2v_remote.so.
 *
 * send() and recv() in client.c are this file's while it is compiled, as in gpud.c; xm2v_ring_stats() is extra.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <sys/eventfd.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <unistd.h>
#include "ringio.h"
#include "gpudev.h"
#include "gputest.h"

static struct bgr_io lc_io_store, *lc_io;
static int lc_daemon_bell = -1, lc_dev = -1;

static int lc_kick(struct bgr_io *io)
{
	uint64_t one = 1;

	(void)io;
	return write(lc_daemon_bell, &one, sizeof(one)) == sizeof(one) || errno == EAGAIN ? 0 : -1;
}

// The ring, made as the kext makes one and registered as BERINGIA_CALL_GPU_OPEN does: 0, or -1 with errno set
static int lc_open(const char *path)
{
	const char *e = getenv("XM2V_RING_DATA");
	uint64_t data = e && *e ? strtoull(e, 0, 0) : 1 << 20, size = BGR_HDR_PAGE + 2 * data;
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	struct gpuloop_msg m = { GPULOOP_OPEN, 0, (unsigned int)size, 0 };
	struct iovec iov = { &m, sizeof(m) };
	union { struct cmsghdr h; char b[CMSG_SPACE(2 * sizeof(int))]; } c;
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = c.b, .msg_controllen = sizeof(c.b) };
	int s = -1, memfd = -1, bell = -1, fds[2], err = EINVAL;
	void *base = MAP_FAILED;

	if (!bgr_data_size(size) || strlen(path) >= sizeof(sa.sun_path))
		goto fail;
	strcpy(sa.sun_path, path);
	s = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
	if (s < 0 || connect(s, (struct sockaddr *)&sa, sizeof(sa)))
		goto fail_errno;
	memfd = memfd_create("beringia-gpu-ring", MFD_CLOEXEC);
	if (memfd < 0 || ftruncate(memfd, (off_t)size))
		goto fail_errno;
	base = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, memfd, 0);
	bell = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
	if (base == MAP_FAILED || bell < 0)
		goto fail_errno;
	bgr_init_header(base, data);
	fds[0] = memfd;
	fds[1] = bell;
	memset(&c, 0, sizeof(c));
	CMSG_FIRSTHDR(&mh)->cmsg_level = SOL_SOCKET;
	CMSG_FIRSTHDR(&mh)->cmsg_type = SCM_RIGHTS;
	CMSG_FIRSTHDR(&mh)->cmsg_len = CMSG_LEN(sizeof(fds));
	memcpy(CMSG_DATA(CMSG_FIRSTHDR(&mh)), fds, sizeof(fds));
	if (sendmsg(s, &mh, MSG_NOSIGNAL) != sizeof(m))
		goto fail_errno;
	mh.msg_controllen = sizeof(c.b);
	if (recvmsg(s, &mh, MSG_CMSG_CLOEXEC) != sizeof(m))
		goto fail_errno;
	if (m.type != GPULOOP_OPENED || m.status) {
		err = m.status ? -m.status : EPROTO;
		goto fail;
	}
	for (struct cmsghdr *ch = CMSG_FIRSTHDR(&mh); ch; ch = CMSG_NXTHDR(&mh, ch))
		if (ch->cmsg_level == SOL_SOCKET && ch->cmsg_type == SCM_RIGHTS)
			memcpy(&lc_daemon_bell, CMSG_DATA(ch), sizeof(int));
	if (lc_daemon_bell < 0) {
		err = EPROTO;
		goto fail;
	}
	close(memfd);	// the mapping holds it
	if (bgr_io_init(&lc_io_store, base, size, 1, bell, s, lc_kick, 0)) {
		err = EPROTO;
		goto fail;
	}
	lc_io = &lc_io_store;
	return 0;
fail_errno:
	err = errno;
fail:
	if (base != MAP_FAILED)
		munmap(base, size);
	if (s >= 0)
		close(s);
	if (memfd >= 0)
		close(memfd);
	if (bell >= 0)
		close(bell);
	errno = err;
	return -1;
}

static int lc_kick_dev(struct bgr_io *io)
{
	(void)io;
	return ioctl(lc_dev, GPUTEST_IOC_KICK) ? -1 : 0;
}

// The ring of the test module's stand-in for the guest's end: 0, or -1 with errno set (ENODEV: no daemon)
static int lc_open_dev(const char *path)
{
	const char *e = getenv("XM2V_RING_DATA");
	struct gputest_open o = { (unsigned int)(e && *e ? strtoull(e, 0, 0) : 1 << 20), 0, 0, 0 };
	void *base;
	int err;

	lc_dev = open(path, O_RDWR | O_CLOEXEC | O_NONBLOCK);
	if (lc_dev < 0)
		return -1;
	if (ioctl(lc_dev, GPUTEST_IOC_OPEN, &o))
		goto fail;
	base = mmap(0, o.ring_size, PROT_READ | PROT_WRITE, MAP_SHARED, lc_dev, 0);
	if (base == MAP_FAILED)
		goto fail;
	// the device's file is the doorbell: readable after a device event
	if (bgr_io_init(&lc_io_store, base, o.ring_size, 1, lc_dev, -1, lc_kick_dev, 0)) {
		errno = EPROTO;
		goto fail;
	}
	lc_io = &lc_io_store;
	return 0;
fail:
	err = errno;
	close(lc_dev);
	lc_dev = -1;
	errno = err;
	return -1;
}

static int lc_connect(int fd, const struct sockaddr *a, socklen_t l)
{
	const char *path = getenv("XM2V_RING");

	if (!path)
		return connect(fd, a, l);
	return strncmp(path, "dev:", 4) ? lc_open(path) : lc_open_dev(path + 4);
}

static ssize_t lc_send(int fd, const void *p, size_t n, int flags)
{
	if (!lc_io)
		return send(fd, p, n, flags);
	return bgr_io_write(lc_io, p, n);
}

static ssize_t lc_recv(int fd, void *p, size_t n, int flags)
{
	if (!lc_io)
		return recv(fd, p, n, flags);
	ssize_t k = bgr_io_read(lc_io, p, n);

	if (!k)
		errno = ECONNRESET;	// what client.c prints: the ring is closed or dead
	return k;
}

#define connect lc_connect
#define send lc_send
#define recv lc_recv
#include "client.c"
#undef recv
#undef send
#undef connect

// The guest side's ring counters (ringio.h), for tests; 0 when no ring is in use
int xm2v_ring_stats(char *buf, size_t size)
{
	return lc_io ? bgr_io_stats(lc_io, buf, size) : 0;
}
