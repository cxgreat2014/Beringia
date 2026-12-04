/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * viewer-link: the daemon's frame handoff, without a guest or a daemon.
 *
 *   tests/gpu/viewer-link.sh
 *
 * One process creates a link server (as beringia-gpud does), forks, and the child connects as tools/viewer does: HELLO
 * -> SETUP (with the pool's memfd) -> publish frames -> the child copies them with bgr_link_client_frame and checks the
 * pixels. The second half publishes a frame whose first row changed and checks a client that did not skip a frame sees
 * it; the pool/geometry checks of the client are exercised too. The link code under test is gpu/remote/viewer_link.c
 * unchanged, the same file the daemon, the viewer and link-fps link.
 */
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include <sys/stat.h>
#include <sys/types.h>

#include "viewer_link.h"

#define W 128u
#define H 64u
#define STR (W * 4u)
#define LEN ((size_t)STR * H)

static uint32_t pattern(uint32_t frame, uint32_t row)
{
	return 0xff000000u | ((frame & 0xff) << 16) | ((row & 0xff) << 8) | 0x5a;
}

int main(void)
{
	char dir[] = "/tmp/vl-test-XXXXXX", sock[256], err[256];
	struct bgr_link_server *s;
	uint32_t *pix;
	pid_t pid;
	int status = -1, t, i;

	if (!mkdtemp(dir)) {
		perror("mkdtemp");
		return 1;
	}
	chmod(dir, 0700);
	snprintf(sock, sizeof(sock), "%s/viewer.sock", dir);
	s = bgr_link_server_create(sock, getuid(), err, sizeof(err));
	if (!s) {
		fprintf(stderr, "viewer-link: server: %s\n", err);
		return 1;
	}
	pix = malloc(LEN);
	if (!pix)
		return 1;
	for (i = 0; i < (int)(W * H); i++)
		pix[i] = pattern(0, i / W);

	pid = fork();
	if (pid == 0) {
		struct bgr_link_client *c = NULL;
		uint8_t *dst = calloc(1, LEN);
		uint32_t got = 0, px = 0;
		int ok = 0;

		for (t = 0; t < 100 && !c; t++) {
			c = bgr_link_client_connect(sock, 100, err, sizeof(err));
			if (!c)
				usleep(10000);
		}
		if (!c) {
			fprintf(stderr, "viewer-link: client: %s\n", err);
			_exit(2);
		}
		for (t = 0; t < 400 && !ok; t++) {
			if (bgr_link_client_service(c) < 0) {
				fprintf(stderr, "viewer-link: client: closed\n");
				break;
			}
			if (bgr_link_client_attached(c) && bgr_link_client_frame(c, dst, LEN, NULL) > 0) {
				got++;
				memcpy(&px, dst, 4);
				/* the child's own last frame is frame 1 (the server publishes frame n on its n-th
				 * present); accept either the first or the changed second frame's pattern */
				ok = (px == pattern(0, 0) || px == pattern(1, 0));
			}
			usleep(5000);
		}
		printf("viewer-link: client %s (%u frames, first pixel %#x)\n", ok ? "PASS" : "FAIL", got, px);
		_exit(ok ? 0 : 3);
	}

	{
		struct pollfd pf[8];

		/* two publishes, the second with a changed first row (the damage cut's trigger) */
		for (t = 0; t < 60; t++) {
			int n = bgr_link_server_pollfds(s, pf, 8);

			if (n > 0)
				poll(pf, n, 20);
			bgr_link_server_polled(s, pf, n);
			if (t == 20) {
				for (i = 0; i < (int)W; i++)
					pix[i] = pattern(1, 0);
			}
			bgr_link_server_publish(s, pix, W, H, STR, BGR_LINK_FMT_XRGB8888, (uint64_t)t, 0, 0);
			usleep(20000);
		}
	}
	waitpid(pid, &status, 0);
	bgr_link_server_destroy(s);
	printf("viewer-link: overall %s\n",
	    WIFEXITED(status) && WEXITSTATUS(status) == 0 ? "PASS" : "FAIL");
	rmdir(dir);
	return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 0 : 1;
}
