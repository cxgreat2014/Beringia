/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * link-fps: the viewer link's frame rate and copy rate, measured where the viewer sees them.
 *
 *   sudo tools/perf/link-fps [--instance N] [--link PATH] [--seconds S] [--dst PATH]
 *
 * With beringia_present=2 the display pipe stops copying into /dev/beringia-fb once the display ring opens, so
 * tools/perf/fbperf and fbshot read a stale framebuffer. The pixels the window shows come from beringia-gpud over the
 * viewer link (native/linux/link/viewer_link.h); this tool connects to that socket as the viewer does, copies every published
 * frame exactly as the viewer's grab() does, and reports frames/s and MB/s once a second.
 *
 * It runs as root because the socket directory belongs to the run's owner (/dev/beringia-fb's uid), and it does not
 * disturb the viewer: the daemon's publish serves every connected client.
 *
 * The socket path is the viewer's default for the instance (bgr_link_socket_path, owner from /dev/beringia-fbN), or
 * --link PATH / $BERINGIA_VIEWER_SOCK.
 */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "viewer_link.h"

static double now(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9;
}

/* The run's owner: the uid of the instance's GPU device (boot.sh gives the daemon /dev/beringia-gpu, 0600; the
 * framebuffer is root's, so it cannot be used, and the socket directory is the daemon's). */
static uid_t run_owner(int instance)
{
	char path[64], sfx[12] = "";
	struct stat st;

	if (instance)
		snprintf(sfx, sizeof(sfx), "%d", instance);
	snprintf(path, sizeof(path), "/dev/beringia-gpu%s", sfx);
	if (stat(path, &st) == 0)
		return st.st_uid;
	snprintf(path, sizeof(path), "/dev/beringia-fb%s", sfx);
	if (stat(path, &st) == 0)
		return st.st_uid;
	return getuid();
}

int main(int argc, char **argv)
{
	const char *link = NULL, *dstpath = NULL;
	char path[256], err[256];
	int instance = 0, seconds = 10;
	struct bgr_link_client *c;
	uint8_t *dst = NULL;
	size_t len = 0;
	uint32_t w = 0, h = 0, stride = 0, fmt = 0;
	double t0, next;
	unsigned long frames = 0, total = 0;

	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--instance") && i + 1 < argc)
			instance = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--link") && i + 1 < argc)
			link = argv[++i];
		else if (!strcmp(argv[i], "--seconds") && i + 1 < argc)
			seconds = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--dst") && i + 1 < argc)
			dstpath = argv[++i];
		else {
			fprintf(stderr, "usage: link-fps [--instance N] [--link PATH] [--seconds S] [--dst PATH]\n");
			return 2;
		}
	}
	if (!link) {
		link = getenv("BERINGIA_VIEWER_SOCK");
		if (!link || !*link) {
			if (bgr_link_socket_path(path, sizeof(path), instance, run_owner(instance), 0) < 0) {
				fprintf(stderr, "link-fps: no socket path for instance %d\n", instance);
				return 1;
			}
			link = path;
		}
	}
	c = bgr_link_client_connect(link, 1000, err, sizeof(err));
	if (!c) {
		fprintf(stderr, "link-fps: %s\n", err);
		return 1;
	}
	t0 = next = now();
	while (!bgr_link_client_attached(c)) {
		int r = bgr_link_client_service(c);

		if (r < 0) {
			fprintf(stderr, "link-fps: the daemon closed the connection\n");
			return 1;
		}
		if (now() - t0 > 5.0) {
			fprintf(stderr, "link-fps: no SETUP within 5 s (the daemon has no frame to publish yet)\n");
			return 1;
		}
		usleep(2000);
	}
	if (!bgr_link_client_geometry(c, &w, &h, &stride, &fmt)) {
		fprintf(stderr, "link-fps: attached without geometry\n");
		return 1;
	}
	len = (size_t)stride * h;
	dst = malloc(len);
	if (!dst) {
		fprintf(stderr, "link-fps: out of memory for %zux%u\n", len, h);
		return 1;
	}
	printf("link-fps: %s, %ux%u stride %u format %#x, %d s\n", link, w, h, stride, fmt, seconds);
	t0 = next = now();
	while (now() - t0 < seconds) {
		double t = now();

		if (bgr_link_client_service(c) < 0)
			break;
		while (bgr_link_client_frame(c, dst, len, NULL) > 0) {
			frames++;
			total++;
		}
		if (t >= next) {
			printf("%6.2f  %5lu frames/s  %6.1f MB/s\n", t - t0, frames,
			    frames * (double)len / (1024.0 * 1024.0));
			fflush(stdout);
			frames = 0;
			next = t + 1.0;
		}
		usleep(2000);
	}
	printf("link-fps: %lu frames in %.1f s: %.1f frames/s, %.1f MB/s of frame copies\n",
	    total, now() - t0, total / (now() - t0), total * (double)len / (now() - t0) / (1024.0 * 1024.0));
	if (dstpath) {
		FILE *f = fopen(dstpath, "wb");

		if (f) {
			fwrite(dst, 1, len, f);
			fclose(f);
			printf("link-fps: last frame (%zu bytes) in %s\n", len, dstpath);
		} else {
			fprintf(stderr, "link-fps: %s: %s\n", dstpath, strerror(errno));
		}
	}
	bgr_link_client_close(c);
	free(dst);
	return 0;
}
