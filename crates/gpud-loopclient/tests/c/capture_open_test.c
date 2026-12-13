// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * One ring open with chosen flags, through the same two stand-ins the loopback tests use, to test the capture ring's
 * opening path (BERINGIA_GPU_OPEN_CAPTURE, native/include/beringia/abi.h) without macOS:
 *
 *   capture-open-test [--expect-fail] FLAGS [HOLD_MS]
 *
 * - XM2V_RING=PATH (the loop client's spelling, crates/gpud-loopclient): gpudev.c's loopback device on a unix socket stands in for the host's
 *   half of BERINGIA_CALL_GPU_OPEN: the ring in a memfd, the header as the kext writes it, the doorbell an eventfd.
 * - XM2V_RING=dev:PATH: tests/gpu/kmod/gputest.c's guest stand-in on /dev/beringia-gpu9-guest, which registers the
 *   ring with the real native/linux/host/gpu.c (bh_gpu_open) as the loader does.
 *
 * The ring is held open HOLD_MS (default 0) so that beringia-gpud can take its OPEN record, then closed as the kext's
 * close does (a hang-up of the loopback socket, or close(2) of the guest stand-in's file). One line says whether the
 * open was accepted; exit 0 when that is the expected outcome (accepted, or refused with --expect-fail), 1 when it is
 * not, 2 on a transport error.
 *
 * XM2V_RING_DATA overrides data_size (default BGR_DATA_MIN, 64 KiB).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include "beringia/abi.h"
#include "beringia/gpu_loop.h"
#include "gputest.h"
#include "beringia/ring.h"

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

// gpudev.c's loopback device: 0 or -1 (errno), *status the open's answer
static int run_loop(const char *path, unsigned int flags, unsigned int data, int hold, int *status)
{
	unsigned int size = BGR_HDR_PAGE + 2 * data;
	struct sockaddr_un sa = { .sun_family = AF_UNIX };
	struct gpuloop_msg m = { GPULOOP_OPEN, 0, size, 0, flags };
	struct iovec iov = { &m, sizeof(m) };
	union { struct cmsghdr h; char b[CMSG_SPACE(2 * sizeof(int))]; } c;
	struct msghdr mh = { .msg_iov = &iov, .msg_iovlen = 1, .msg_control = c.b, .msg_controllen = sizeof(c.b) };
	int s = -1, memfd = -1, bell = -1, fds[2], err = 0;
	void *base = MAP_FAILED;

	if (strlen(path) >= sizeof(sa.sun_path)) {
		errno = ENAMETOOLONG;
		return -1;
	}
	strcpy(sa.sun_path, path);
	memset(&c, 0, sizeof(c));
	s = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
	memfd = memfd_create("beringia-capture-open-test", MFD_CLOEXEC);
	if (s < 0 || connect(s, (struct sockaddr *)&sa, sizeof(sa)) || memfd < 0 ||
	    ftruncate(memfd, (off_t)size)) {
		err = errno;
		goto out;
	}
	base = mmap(0, size, PROT_READ | PROT_WRITE, MAP_SHARED, memfd, 0);
	bell = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
	if (base == MAP_FAILED || bell < 0) {
		err = errno;
		goto out;
	}
	bgr_init_header(base, data);
	fds[0] = memfd;
	fds[1] = bell;
	CMSG_FIRSTHDR(&mh)->cmsg_level = SOL_SOCKET;
	CMSG_FIRSTHDR(&mh)->cmsg_type = SCM_RIGHTS;
	CMSG_FIRSTHDR(&mh)->cmsg_len = CMSG_LEN(sizeof(fds));
	memcpy(CMSG_DATA(CMSG_FIRSTHDR(&mh)), fds, sizeof(fds));
	if (sendmsg(s, &mh, MSG_NOSIGNAL) != sizeof(m)) {
		err = errno;
		goto out;
	}
	mh.msg_controllen = sizeof(c.b);
	if (recvmsg(s, &mh, MSG_CMSG_CLOEXEC) != sizeof(m)) {
		err = EPROTO;
		goto out;
	}
	/* the daemon's doorbell arrives with the answer; this test never rings it, so it goes back at once */
	for (struct cmsghdr *ch = CMSG_FIRSTHDR(&mh); ch; ch = CMSG_NXTHDR(&mh, ch))
		if (ch->cmsg_level == SOL_SOCKET && ch->cmsg_type == SCM_RIGHTS &&
		    ch->cmsg_len >= CMSG_LEN(sizeof(int))) {
			int got;

			memcpy(&got, CMSG_DATA(ch), sizeof(got));
			close(got);
		}
	if (m.type != GPULOOP_OPENED) {
		err = EPROTO;
		goto out;
	}
	*status = m.status;
	if (!m.status) {
		hold_ms(hold);
		m = (struct gpuloop_msg){ GPULOOP_CLOSE, 0, 0, 0, 0 };
		mh.msg_control = NULL;		// no stale SCM_RIGHTS on the close message
		mh.msg_controllen = 0;
		sendmsg(s, &mh, MSG_NOSIGNAL | MSG_DONTWAIT);	// not waited for: the hang-up also closes the ring
	}
out:
	if (base != MAP_FAILED)
		munmap(base, size);
	close_fd(&s);
	close_fd(&memfd);
	close_fd(&bell);
	errno = err;
	return err ? -1 : 0;
}

// gputest.c's guest stand-in: 0 or -1 (errno), *status bh_gpu_open's answer
static int run_dev(const char *path, unsigned int flags, unsigned int data, int hold, int *status)
{
	struct gputest_open o = { .data_size = data, .flags = flags };
	int fd, err = 0;

	fd = open(path, O_RDWR | O_CLOEXEC | O_NONBLOCK);
	if (fd < 0)
		return -1;
	if (ioctl(fd, GPUTEST_IOC_OPEN, &o)) {
		err = errno;
		*status = o.status ? o.status : -err;
	} else {
		*status = o.status;
		if (!o.status)
			hold_ms(hold);
	}
	close(fd);	// the guest stand-in's release: bh_gpu_close, as the kext's clientDied
	errno = err;
	return err ? -1 : 0;
}

int main(int argc, char **argv)
{
	const char *path = getenv("XM2V_RING");
	const char *e = getenv("XM2V_RING_DATA");
	unsigned int flags, data = BGR_DATA_MIN;
	int expect_fail = 0, hold = 0, status = 0, argi = 1, r, ok;

	if (argi < argc && !strcmp(argv[argi], "--expect-fail")) {
		expect_fail = 1;
		argi++;
	}
	if (argi >= argc) {
		fprintf(stderr, "usage: %s [--expect-fail] FLAGS [HOLD_MS]  (XM2V_RING, XM2V_RING_DATA)\n", argv[0]);
		return 2;
	}
	flags = (unsigned int)strtoul(argv[argi++], 0, 0);
	if (argi < argc)
		hold = atoi(argv[argi++]);
	if (!path) {
		fprintf(stderr, "%s: XM2V_RING is not set\n", argv[0]);
		return 2;
	}
	if (e && *e)
		data = (unsigned int)strtoul(e, 0, 0);
	if (!bgr_data_size(BGR_HDR_PAGE + 2 * data)) {
		fprintf(stderr, "%s: data_size %#x is not one T1 allows\n", argv[0], data);
		return 2;
	}
	r = !strncmp(path, "dev:", 4) ? run_dev(path + 4, flags, data, hold, &status) :
	    run_loop(path, flags, data, hold, &status);
	if (r) {
		fprintf(stderr, "capture-open-test: flags %#x: %s\n", flags, strerror(errno));
		return 2;
	}
	printf("capture-open-test: flags %#x: open %s (status %d)\n", flags, status ? "refused" : "accepted", status);
	ok = expect_fail ? status != 0 : status == 0;
	return ok ? 0 : 1;
}
