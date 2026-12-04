// SPDX-License-Identifier: GPL-2.0-only
/*
 * winfeed: relay gpud's existing viewer-link frames to native Windows over AF_VSOCK.
 * Only this process blocks on a slow Windows client; gpud's supervisor and other viewers are untouched.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <linux/vm_sockets.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include "viewer_link.h"
#include "feed_protocol.h"

static double now(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec / 1e9;
}

static uid_t run_owner(int instance)
{
	char path[64], sfx[12] = "";
	struct stat st;
	if (instance)
		snprintf(sfx, sizeof(sfx), "%d", instance);
	snprintf(path, sizeof(path), "/dev/beringia-gpu%s", sfx);
	if (stat(path, &st) == 0)
		return st.st_uid;
	return getuid();
}

static int send_all(int fd, const void *data, size_t len)
{
	const uint8_t *p = data;
	while (len) {
		ssize_t n = send(fd, p, len, MSG_NOSIGNAL);
		if (n < 0 && errno == EINTR)
			continue;
		if (n <= 0)
			return -1;
		p += n;
		len -= (size_t)n;
	}
	return 0;
}

int main(int argc, char **argv)
{
	const char *link = NULL;
	char path[256], err[256];
	int instance = 0, port = 18145;
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--instance") && i + 1 < argc) instance = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--link") && i + 1 < argc) link = argv[++i];
		else if (!strcmp(argv[i], "--port") && i + 1 < argc) port = atoi(argv[++i]);
		else {
			fprintf(stderr, "usage: winfeed [--instance N] [--link PATH] [--port N]\n");
			return 2;
		}
	}
	if (port <= 0 || port > 65535)
		return 2;
	if (!link) {
		link = getenv("BERINGIA_VIEWER_SOCK");
		if (!link || !*link) {
			if (bgr_link_socket_path(path, sizeof(path), instance, run_owner(instance), 0) < 0) {
				fprintf(stderr, "winfeed: no viewer-link path for instance %d\n", instance);
				return 1;
			}
			link = path;
		}
	}
	struct bgr_link_client *c = NULL;
	for (int tries = 0; tries < 60 && !c; tries++) {
		c = bgr_link_client_connect(link, 1000, err, sizeof(err));
		if (!c)
			usleep(100000);
	}
	if (!c) {
		fprintf(stderr, "winfeed: %s\n", err);
		return 1;
	}

	int listener = socket(AF_VSOCK, SOCK_STREAM, 0);
	struct sockaddr_vm address = { .svm_family = AF_VSOCK, .svm_cid = VMADDR_CID_ANY, .svm_port = (unsigned int)port };
	if (listener < 0 || bind(listener, (struct sockaddr *)&address, sizeof(address)) < 0 || listen(listener, 1) < 0) {
		perror("winfeed: AF_VSOCK listen");
		return 1;
	}
	printf("winfeed: READY link=%s AF_VSOCK port=%d; waiting for Windows\n", link, port);
	fflush(stdout);
	int client = accept(listener, NULL, NULL);
	if (client < 0) {
		perror("winfeed: accept");
		return 1;
	}
	printf("winfeed: Windows connected; waiting for viewer-link geometry\n");
	fflush(stdout);

	uint32_t width = 0, height = 0, stride = 0, format = 0;
	double attach_start = now();
	while (!bgr_link_client_attached(c)) {
		if (bgr_link_client_service(c) < 0) {
			fprintf(stderr, "winfeed: viewer link closed before SETUP\n");
			return 1;
		}
		if (now() - attach_start > 30) {
			fprintf(stderr, "winfeed: no viewer-link SETUP within 30 s\n");
			return 1;
		}
		usleep(2000);
	}
	if (!bgr_link_client_geometry(c, &width, &height, &stride, &format) ||
	    format != BGR_LINK_FMT_XRGB8888 || stride != width * 4 || (uint64_t)stride * height > UINT32_MAX) {
		fprintf(stderr, "winfeed: unsupported viewer-link geometry/format\n");
		return 1;
	}
	size_t len = (size_t)stride * height;
	uint8_t *wire = calloc(1, BGR_FEED_HEADER_BYTES + len);
	if (!wire)
		return 1;
	uint8_t *pixels = wire + BGR_FEED_HEADER_BYTES;
	printf("winfeed: relaying %ux%u stride %u\n", width, height, stride);
	fflush(stdout);

	uint64_t frames = 0;
	double start = now(), send_total = 0, send_max = 0;
	for (;;) {
		struct bgr_link_frame_info info;
		if (bgr_link_client_service(c) < 0)
			break;
		int r = bgr_link_client_frame(c, pixels, len, &info);
		if (r < 0) {
			fprintf(stderr, "winfeed: unusable viewer-link frame pool\n");
			break;
		}
		if (r == 0) {
			usleep(500);
			continue;
		}
		if (info.width != width || info.height != height || info.stride != stride) {
			fprintf(stderr, "winfeed: geometry change is not supported by this experiment\n");
			break;
		}
		struct bgr_feed_header h = {
			.magic = BGR_FEED_MAGIC, .version = BGR_FEED_VERSION,
			.width = width, .height = height, .stride = stride,
			.payload = (uint32_t)len, .seq = info.seq,
		};
		memcpy(wire, &h, sizeof(h));
		double t0 = now();
		if (send_all(client, wire, BGR_FEED_HEADER_BYTES + len) < 0)
			break;
		double dt = now() - t0;
		send_total += dt;
		if (dt > send_max)
			send_max = dt;
		frames++;
	}
	double elapsed = now() - start;
	printf("winfeed: RESULT %llu frames in %.3f s = %.2f fps, %.3f GB/s; send avg %.3f ms max %.3f ms\n",
	       (unsigned long long)frames, elapsed, elapsed > 0 ? frames / elapsed : 0,
	       elapsed > 0 ? (double)frames * len / elapsed / 1e9 : 0,
	       frames ? send_total * 1000 / frames : 0, send_max * 1000);
	close(client);
	close(listener);
	bgr_link_client_close(c);
	free(wire);
	return frames ? 0 : 1;
}
