// SPDX-License-Identifier: GPL-2.0-only
/*
 * fbgen: an animated XRGB8888 test pattern in a file, to try tools/viewer without Beringia running.
 *
 *   tools/viewer/fbgen [--size 1280x800] [--mode full|box|still] [--fps 60] [--seconds N] [PATH] &
 *   tools/viewer/beringia-viewer --fb PATH --size 1280x800 --view-only
 *
 * PATH defaults to /dev/shm/beringia-fb-test; the file is the frame (stride = width * 4), rewritten in place.
 * full: every pixel changes in every frame (the worst case). box: a 64x64 square moves over a still background (a
 * small moving region, as a cursor or a spinner is). still: one frame, then nothing changes. Frames are written at
 * --fps on an absolute clock until --seconds have passed or the generator is interrupted.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <getopt.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define BOX 64

static unsigned int w = 1280, h = 800;
static uint32_t *px;
static volatile sig_atomic_t stop;

static void on_signal(int sig)
{
	(void)sig;
	stop = 1;
}

static uint32_t background(unsigned int x, unsigned int y)
{
	uint32_t r = x * 255 / w, g = y * 255 / h, b = ((x / 40) ^ (y / 40)) & 1 ? 0x60 : 0x30;

	return r << 16 | g << 8 | b;
}

static void draw_background(void)
{
	unsigned int x, y;

	for (y = 0; y < h; y++)
		for (x = 0; x < w; x++)
			px[(size_t)y * w + x] = background(x, y);
}

/* Every pixel's blue byte goes up by one per frame, so every pixel differs from the frame before. */
static void draw_full(unsigned int t)
{
	unsigned int x, y;

	for (y = 0; y < h; y++) {
		uint32_t *row = px + (size_t)y * w;

		for (x = 0; x < w; x++)
			row[x] = ((((x ^ y) >> 3) + t) & 0xff) << 16 | ((y + 2 * t) & 0xff) << 8 | ((x + t) & 0xff);
	}
}

static void fill_rect(int x0, int y0, int bw, int bh, uint32_t color, int restore)
{
	int x, y;

	for (y = y0; y < y0 + bh; y++)
		for (x = x0; x < x0 + bw; x++)
			px[(size_t)y * w + x] = restore ? background(x, y) : color;
}

/* The square bounces around the frame; its colour changes as it goes. */
static void draw_box(unsigned int t)
{
	static int x, y, dx = 7, dy = 5, drawn;

	if (drawn)
		fill_rect(x, y, BOX, BOX, 0, 1);
	x += dx;
	y += dy;
	if (x < 0 || x + BOX > (int)w) {
		dx = -dx;
		x += 2 * dx;
	}
	if (y < 0 || y + BOX > (int)h) {
		dy = -dy;
		y += 2 * dy;
	}
	fill_rect(x, y, BOX, BOX, 0xff0000 | (t * 4 & 0xff) << 8 | 0x20, 0);
	drawn = 1;
}

static void usage(void)
{
	fprintf(stderr, "usage: fbgen [--size WxH] [--mode full|box|still] [--fps N] [--seconds N] [PATH]\n");
	exit(2);
}

int main(int argc, char **argv)
{
	static const struct option longopts[] = {
		{ "size", required_argument, NULL, 's' },
		{ "mode", required_argument, NULL, 'm' },
		{ "fps", required_argument, NULL, 'f' },
		{ "seconds", required_argument, NULL, 'S' },
		{ "help", no_argument, NULL, 'h' },
		{ 0 }
	};
	const char *path = "/dev/shm/beringia-fb-test", *mode = "full";
	unsigned int fps = 60, seconds = 0, frames = 0, late = 0;
	struct timespec next, start, end;
	struct sigaction sa = { .sa_handler = on_signal };
	size_t len;
	int c, fd;

	while ((c = getopt_long(argc, argv, "", longopts, NULL)) != -1) {
		switch (c) {
		case 's':
			if (sscanf(optarg, "%ux%u", &w, &h) != 2 || w < BOX || h < BOX || w > 16384 || h > 16384)
				usage();
			break;
		case 'm':
			mode = optarg;
			if (strcmp(mode, "full") && strcmp(mode, "box") && strcmp(mode, "still"))
				usage();
			break;
		case 'f':
			fps = strtoul(optarg, NULL, 0);
			if (!fps || fps > 1000)
				usage();
			break;
		case 'S':
			seconds = strtoul(optarg, NULL, 0);
			break;
		default:
			usage();
		}
	}
	if (optind < argc)
		path = argv[optind++];
	if (optind != argc)
		usage();
	len = (size_t)w * h * 4;
	fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC, 0644);
	if (fd < 0 || ftruncate(fd, len) < 0) {
		fprintf(stderr, "fbgen: %s: %s\n", path, strerror(errno));
		return 1;
	}
	px = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (px == MAP_FAILED) {
		fprintf(stderr, "fbgen: cannot map %s: %s\n", path, strerror(errno));
		return 1;
	}
	sigaction(SIGINT, &sa, NULL);
	sigaction(SIGTERM, &sa, NULL);
	draw_background();
	printf("fbgen: %ux%u %s at %u fps into %s\n", w, h, mode, fps, path);
	fflush(stdout);
	clock_gettime(CLOCK_MONOTONIC, &start);
	next = start;
	while (!stop) {
		struct timespec t;

		if (!strcmp(mode, "full"))
			draw_full(frames);
		else if (!strcmp(mode, "box"))
			draw_box(frames);
		frames++;
		next.tv_nsec += 1000000000 / fps;
		if (next.tv_nsec >= 1000000000) {
			next.tv_nsec -= 1000000000;
			next.tv_sec++;
		}
		clock_gettime(CLOCK_MONOTONIC, &t);
		if (seconds && t.tv_sec - start.tv_sec >= (time_t)seconds)
			break;
		if (t.tv_sec > next.tv_sec || (t.tv_sec == next.tv_sec && t.tv_nsec > next.tv_nsec)) {
			late++;
			next = t;	/* behind: start again from now rather than catch up in a burst */
		}
		while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &next, NULL) == EINTR && !stop)
			;
	}
	clock_gettime(CLOCK_MONOTONIC, &end);
	printf("fbgen: %u frames in %.1f s (%u late)\n", frames,
	       end.tv_sec - start.tv_sec + (end.tv_nsec - start.tv_nsec) / 1e9, late);
	return 0;
}
