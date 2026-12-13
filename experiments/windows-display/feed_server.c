// SPDX-License-Identifier: GPL-2.0-only
/* Experimental fake-gpud frame feed for beringia-winview --tcp. No guest and no GPU rendering. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <linux/vm_sockets.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "feed_protocol.h"

static double now(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec / 1e9;
}

static unsigned int arg_number(const char *s)
{
	char *end = NULL;
	unsigned long n = strtoul(s, &end, 0);
	if (!s[0] || (end && *end) || !n) {
		fprintf(stderr, "feed-server: bad number: %s\n", s);
		exit(2);
	}
	return (unsigned int)n;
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
	unsigned int port = 18144, width = 1920, height = 1080, frames = 1440;
	int use_vsock = 0;
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--vsock")) use_vsock = 1;
		else if (!strcmp(argv[i], "--port") && i + 1 < argc) port = arg_number(argv[++i]);
		else if (!strcmp(argv[i], "--width") && i + 1 < argc) width = arg_number(argv[++i]);
		else if (!strcmp(argv[i], "--height") && i + 1 < argc) height = arg_number(argv[++i]);
		else if (!strcmp(argv[i], "--frames") && i + 1 < argc) frames = arg_number(argv[++i]);
		else {
			fprintf(stderr, "usage: feed-server [--vsock] [--port N] [--width N] [--height N] [--frames N]\n");
			return 2;
		}
	}
	if (width > 16384 || height > 16384 || (uint64_t)width * height * 4 > UINT32_MAX)
		return 2;

	struct sockaddr_storage address = {};
	socklen_t address_len;
	int listener;
	if (use_vsock) {
		struct sockaddr_vm *vm = (struct sockaddr_vm *)&address;
		vm->svm_family = AF_VSOCK;
		vm->svm_cid = VMADDR_CID_ANY;
		vm->svm_port = port;
		address_len = sizeof(*vm);
		listener = socket(AF_VSOCK, SOCK_STREAM, 0);
	} else {
		struct sockaddr_in *ip = (struct sockaddr_in *)&address;
		ip->sin_family = AF_INET;
		ip->sin_port = htons((uint16_t)port);
		ip->sin_addr.s_addr = htonl(INADDR_LOOPBACK);
		address_len = sizeof(*ip);
		listener = socket(AF_INET, SOCK_STREAM, 0);
	}
	int one = 1;
	if (!use_vsock)
		setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
	if (listener < 0 || bind(listener, (struct sockaddr *)&address, address_len) < 0 ||
	    listen(listener, 1) < 0) {
		perror(use_vsock ? "feed-server: listen on AF_VSOCK" : "feed-server: listen on 127.0.0.1");
		return 1;
	}
	printf("feed-server: READY %s:%u %ux%u, %u frames\n", use_vsock ? "AF_VSOCK" : "127.0.0.1",
	       port, width, height, frames);
	fflush(stdout);
	int client = accept(listener, NULL, NULL);
	if (client < 0) {
		perror("feed-server: accept");
		return 1;
	}
	printf("feed-server: client connected\n");
	fflush(stdout);

	size_t count = (size_t)width * height, len = count * 4;
	uint8_t *wire = malloc(BGR_FEED_HEADER_BYTES + len);
	uint32_t *pixels = (uint32_t *)(wire + BGR_FEED_HEADER_BYTES);
	memset(wire, 0, BGR_FEED_HEADER_BYTES);
	for (size_t i = 0; i < count; i++)
		pixels[i] = 0xff000000u | (uint32_t)((i * 17u) & 0x00ffff00u);
	double start = now();
	unsigned int sent;
	for (sent = 0; sent < frames; sent++) {
		for (size_t i = 0; i < count; i++)
			pixels[i] = (pixels[i] & 0xffffff00u) | ((i + sent) & 0xffu);
		struct bgr_feed_header h = {
			.magic = BGR_FEED_MAGIC, .version = BGR_FEED_VERSION,
			.width = width, .height = height, .stride = width * 4,
			.payload = (uint32_t)len, .seq = sent,
		};
		memcpy(wire, &h, sizeof(h));
		if (send_all(client, wire, BGR_FEED_HEADER_BYTES + len) < 0)
			break;
	}
	double elapsed = now() - start;
	printf("feed-server: sent %u frames in %.3f s = %.2f frames/s, %.3f GB payload\n",
	       sent, elapsed, sent / elapsed, (double)sent * len / 1e9);
	close(client);
	close(listener);
	free(wire);
	return sent == frames ? 0 : 1;
}
