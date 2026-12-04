// SPDX-License-Identifier: GPL-2.0-only
/* Fake gpud: publish changing frames into a file-backed pool shared with native Windows. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include "shm_protocol.h"

static unsigned int number(const char *s)
{
	char *end = NULL;
	unsigned long n = strtoul(s, &end, 0);
	if (!s[0] || (end && *end) || !n) {
		fprintf(stderr, "shm-server: bad number: %s\n", s);
		exit(2);
	}
	return (unsigned int)n;
}

static void advance(struct timespec *t, unsigned int fps)
{
	long step = 1000000000L / fps;
	t->tv_nsec += step;
	if (t->tv_nsec >= 1000000000L) {
		t->tv_nsec -= 1000000000L;
		t->tv_sec++;
	}
}

int main(int argc, char **argv)
{
	const char *path = NULL;
	unsigned int width = 1920, height = 1080, fps = 160, frames = 1600;
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--shm") && i + 1 < argc) path = argv[++i];
		else if (!strcmp(argv[i], "--width") && i + 1 < argc) width = number(argv[++i]);
		else if (!strcmp(argv[i], "--height") && i + 1 < argc) height = number(argv[++i]);
		else if (!strcmp(argv[i], "--fps") && i + 1 < argc) fps = number(argv[++i]);
		else if (!strcmp(argv[i], "--frames") && i + 1 < argc) frames = number(argv[++i]);
		else {
			fprintf(stderr, "usage: shm-server --shm /mnt/c/.../pool.bin [--width N] [--height N] [--fps N] [--frames N]\n");
			return 2;
		}
	}
	if (!path || width > 16384 || height > 16384 || fps > 1000 || (uint64_t)width * height * 4 > UINT32_MAX)
		return 2;
	size_t slot_size = (size_t)width * height * 4;
	size_t total = BGR_SHM_HEADER_BYTES + BGR_SHM_SLOTS * slot_size;
	int fd = open(path, O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
	if (fd < 0 || ftruncate(fd, total) < 0) {
		perror("shm-server: create pool");
		return 1;
	}
	uint8_t *base = mmap(NULL, total, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (base == MAP_FAILED) {
		perror("shm-server: mmap");
		return 1;
	}
	struct bgr_shm_header *h = (struct bgr_shm_header *)base;
	memset(h, 0, sizeof(*h));
	h->magic = BGR_SHM_MAGIC;
	h->version = BGR_SHM_VERSION;
	h->width = width;
	h->height = height;
	h->stride = width * 4;
	h->nslots = BGR_SHM_SLOTS;
	h->slot_size = slot_size;
	atomic_thread_fence(memory_order_release);
	printf("shm-server: READY %s %ux%u stride %u, %u fps, %u frames\n", path, width, height,
	       h->stride, fps, frames);
	fflush(stdout);

	uint32_t *pixels = malloc(slot_size);
	for (size_t i = 0; i < (size_t)width * height; i++)
		pixels[i] = 0xff000000u | (uint32_t)((i * 17u) & 0x00ffff00u);
	struct timespec next, start, end;
	clock_gettime(CLOCK_MONOTONIC, &next);
	start = next;
	for (unsigned int n = 1; n <= frames; n++) {
		for (size_t i = 0; i < (size_t)width * height; i++)
			pixels[i] = (pixels[i] & 0xffffff00u) | ((i + n) & 0xffu);
		uint32_t slot = h->frame % BGR_SHM_SLOTS;
		atomic_store_explicit((_Atomic uint64_t *)&h->seqlock, h->seqlock + 1, memory_order_release);
		memcpy(base + BGR_SHM_HEADER_BYTES + (size_t)slot * slot_size, pixels, slot_size);
		atomic_store_explicit((_Atomic uint32_t *)&h->slot, slot, memory_order_relaxed);
		atomic_store_explicit((_Atomic uint64_t *)&h->frame, n, memory_order_release);
		atomic_store_explicit((_Atomic uint64_t *)&h->seqlock, h->seqlock + 1, memory_order_release);
		advance(&next, fps);
		while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &next, NULL) == EINTR)
			;
	}
	clock_gettime(CLOCK_MONOTONIC, &end);
	double elapsed = (end.tv_sec - start.tv_sec) + (end.tv_nsec - start.tv_nsec) / 1e9;
	printf("shm-server: published %u frames in %.3f s = %.2f fps, %.3f GB payload\n",
	       frames, elapsed, frames / elapsed, (double)frames * slot_size / 1e9);
	munmap(base, total);
	close(fd);
	free(pixels);
	return 0;
}
