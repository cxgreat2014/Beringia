// SPDX-License-Identifier: GPL-2.0-only
/* B5 control source: publish real changing frames over viewer-link so the existing WSLg viewer creates a VAIL pool. */
#define _GNU_SOURCE
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include "viewer_link.h"

static uint64_t now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + ts.tv_nsec;
}

int main(int argc, char **argv)
{
	const char *path = argc > 1 ? argv[1] : "/tmp/beringia-vail-feed.sock";
	int seconds = argc > 2 ? atoi(argv[2]) : 120;
	int fps = argc > 3 ? atoi(argv[3]) : 60;
	const uint32_t width = 1920, height = 1080, stride = width * 4;
	const size_t len = (size_t)stride * height;
	char err[256];
	uint64_t frames = 0, started, next;

	if (seconds < 1 || seconds > 3600 || fps < 1 || fps > 240) {
		fprintf(stderr, "usage: vail-feed [SOCKET] [SECONDS=120] [FPS=60]\n");
		return 2;
	}
	signal(SIGPIPE, SIG_IGN);
	unlink(path);
	struct bgr_link_server *server = bgr_link_server_create(path, getuid(), err, sizeof(err));
	if (!server) {
		fprintf(stderr, "vail-feed: %s\n", err);
		return 1;
	}
	unsigned char *pixels = malloc(len);
	if (!pixels)
		return 1;
	memset(pixels, 0, len);
	started = next = now_ns();
	printf("vail-feed: READY %s %ux%u %d fps %d s\n", path, width, height, fps, seconds);
	fflush(stdout);
	while (now_ns() - started < (uint64_t)seconds * 1000000000ull) {
		struct pollfd pf[8];
		int n = bgr_link_server_pollfds(server, pf, 8);
		if (n > 0)
			poll(pf, n, 1);
		bgr_link_server_polled(server, pf, n);
		if (now_ns() >= next) {
			memset(pixels, (unsigned char)(frames + 1), len);
			if (bgr_link_server_publish(server, pixels, width, height, stride, BGR_LINK_FMT_XRGB8888,
						    frames, 0, 0) < 0)
				break;
			frames++;
			next = started + frames * 1000000000ull / (unsigned int)fps;
		}
	}
	printf("vail-feed: %llu frames in %.3f s = %.2f fps\n", (unsigned long long)frames,
	       (now_ns() - started) / 1e9, frames / ((now_ns() - started) / 1e9));
	bgr_link_server_destroy(server);
	free(pixels);
	unlink(path);
	return frames ? 0 : 1;
}
