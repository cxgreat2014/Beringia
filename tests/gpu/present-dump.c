/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * present-dump: beringia-gpud's dump of presented images (gpu/remote/present_dump.c), without a guest or a daemon.
 *
 *   tests/gpu/present-dump.sh
 *
 * Each case sets the BERINGIA_GPUD_PRESENT_DUMP* variables itself and takes a new dump from present_dump_from_env(),
 * as the daemon does once at start, then hands it frames: the guest-time window, the rate limit and the cap decide
 * what is written, and the BMP must be 32-bpp BGRA with the rows bottom-up, copied row by row when bytes_per_row is
 * wider than width * 4. The code under test is gpu/remote/present_dump.c unchanged, the file the daemon links.
 */
#include <dirent.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "present_dump.h"

#define CHECK(cond, ...)                                                        \
	do {                                                                    \
		if (!(cond)) {                                                  \
			printf("  %s:%d: ", __func__, __LINE__);                \
			printf(__VA_ARGS__);                                    \
			printf("\n");                                           \
			return 1;                                               \
		}                                                               \
	} while (0)

#define MS 1000000ull	/* ns */

static const char *base;	/* the script's mktemp -d */

static void env_clear(void)
{
	unsetenv("BERINGIA_GPUD_PRESENT_DUMP");
	unsetenv("BERINGIA_GPUD_PRESENT_DUMP_WINDOW");
	unsetenv("BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS");
	unsetenv("BERINGIA_GPUD_PRESENT_DUMP_MAX");
}

/* The case's own dump directory, BASE/NAME, which the dump creates itself. */
static void env_dir(const char *name, char *dir, size_t len)
{
	snprintf(dir, len, "%s/%s", base, name);
	setenv("BERINGIA_GPUD_PRESENT_DUMP", dir, 1);
}

/* Entries in dir, "." and ".." aside; -1 when it cannot be read. */
static int files_in(const char *dir)
{
	DIR *d = opendir(dir);
	struct dirent *e;
	int n = 0;

	if (!d)
		return -1;
	while ((e = readdir(d)))
		if (strcmp(e->d_name, ".") && strcmp(e->d_name, ".."))
			n++;
	closedir(d);
	return n;
}

/* The whole file into buf; its length, or -1. */
static long slurp(const char *path, unsigned char *buf, size_t len)
{
	FILE *f = fopen(path, "rb");
	size_t n;

	if (!f)
		return -1;
	n = fread(buf, 1, len, f);
	fclose(f);
	return (long)n;
}

static uint32_t le16(const unsigned char *p)
{
	return (uint32_t)p[0] | (uint32_t)p[1] << 8;
}

static uint32_t le32(const unsigned char *p)
{
	return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static int unset_env_is_null(void)
{
	env_clear();
	CHECK(present_dump_from_env() == NULL, "a dump while BERINGIA_GPUD_PRESENT_DUMP is unset");
	return 0;
}

static int writes_in_window(void)
{
	char dir[512], path[768];
	unsigned char f[256];
	uint32_t px[4 * 2];
	struct present_dump *d;
	long n;
	int r;

	env_clear();
	env_dir("writes_in_window", dir, sizeof(dir));
	setenv("BERINGIA_GPUD_PRESENT_DUMP_WINDOW", "10000-60000", 1);
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	for (unsigned int i = 0; i < 8; i++)
		px[i] = 0xff000000u | (i + 1);
	px[0] = 0x11223344u;					/* the source's top-left pixel */
	r = present_dump_maybe(d, 20000 * MS, 3, 0x2a, px, 4, 2, 16);
	CHECK(r == 1, "present_dump_maybe at g=20000 returned %d, want 1", r);
	snprintf(path, sizeof(path), "%s/present-g00020000-sid3-seed0000002a-4x2.bmp", dir);
	n = slurp(path, f, sizeof(f));
	CHECK(n == 54 + 4 * 4 * 2, "%s: %ld bytes, want %d", path, n, 54 + 4 * 4 * 2);
	CHECK(f[0] == 'B' && f[1] == 'M', "no BM signature");
	CHECK(le32(f + 2) == (uint32_t)n, "file size field %u, want %ld", le32(f + 2), n);
	CHECK(le32(f + 10) == 54, "pixel offset %u, want 54", le32(f + 10));
	CHECK(le32(f + 14) == 40, "info header size %u, want 40", le32(f + 14));
	CHECK(le32(f + 18) == 4 && le32(f + 22) == 2, "BMP %ux%u, want 4x2 (height positive: bottom-up)",
	      le32(f + 18), le32(f + 22));
	CHECK(le16(f + 26) == 1 && le16(f + 28) == 32, "planes %u bpp %u, want 1 and 32", le16(f + 26), le16(f + 28));
	/* bottom-up: the file's first row is the source's last, so the source's top-left is the second row's first */
	CHECK(le32(f + 54 + 4 * 4) == 0x11223344u, "top-left pixel %#x in the file's last row, want 0x11223344",
	      le32(f + 54 + 4 * 4));
	CHECK(le32(f + 54) == px[4], "file row 0 starts %#x, want the source's bottom row %#x", le32(f + 54), px[4]);
	CHECK(files_in(dir) == 1, "%d files in %s, want 1 (no temporary left behind)", files_in(dir), dir);
	return 0;
}

static int outside_window(void)
{
	static const uint64_t g[] = { 70000 * MS, 60000 * MS, 10000 * MS - 1, 5000 * MS, 0 };
	char dir[512];
	uint32_t px[4 * 2] = { 0 };
	struct present_dump *d;

	env_clear();
	env_dir("outside_window", dir, sizeof(dir));
	setenv("BERINGIA_GPUD_PRESENT_DUMP_WINDOW", "10000-60000", 1);
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	/* past the end (the end itself is outside: [FROM, TO)), and before the start */
	for (unsigned int i = 0; i < sizeof(g) / sizeof(g[0]); i++) {
		int r = present_dump_maybe(d, g[i], 3, 0x2a, px, 4, 2, 16);

		CHECK(r == 0, "guest_ns %llu returned %d, want 0", (unsigned long long)g[i], r);
	}
	CHECK(files_in(dir) == 0, "%d files in %s, want none", files_in(dir), dir);
	return 0;
}

static int rate_limited(void)
{
	char dir[512];
	uint32_t px[4 * 2] = { 0 };
	struct present_dump *d;
	int r;

	env_clear();
	env_dir("rate_limited", dir, sizeof(dir));
	setenv("BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS", "250", 1);
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	r = present_dump_maybe(d, 20000 * MS, 3, 1, px, 4, 2, 16);
	CHECK(r == 1, "first frame returned %d, want 1", r);
	r = present_dump_maybe(d, 20100 * MS, 3, 2, px, 4, 2, 16);
	CHECK(r == 0, "a frame 100 ms later returned %d, want 0", r);
	r = present_dump_maybe(d, 20250 * MS - 1, 5, 3, px, 4, 2, 16);
	CHECK(r == 0, "a frame 249.999999 ms later (another surface) returned %d, want 0", r);
	r = present_dump_maybe(d, 20250 * MS, 3, 4, px, 4, 2, 16);
	CHECK(r == 1, "a frame 250 ms after the last written returned %d, want 1", r);
	CHECK(files_in(dir) == 2, "%d files in %s, want 2", files_in(dir), dir);
	return 0;
}

static int cap_reached(void)
{
	char dir[512];
	uint32_t px[4 * 2] = { 0 };
	struct present_dump *d;
	int r;

	env_clear();
	env_dir("cap_reached", dir, sizeof(dir));
	setenv("BERINGIA_GPUD_PRESENT_DUMP_MAX", "2", 1);
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	r = present_dump_maybe(d, 20000 * MS, 3, 1, px, 4, 2, 16);
	CHECK(r == 1, "frame 1 returned %d, want 1", r);
	r = present_dump_maybe(d, 21000 * MS, 3, 2, px, 4, 2, 16);
	CHECK(r == 1, "frame 2 returned %d, want 1", r);
	r = present_dump_maybe(d, 22000 * MS, 3, 3, px, 4, 2, 16);
	CHECK(r == 0, "frame 3 past MAX=2 returned %d, want 0", r);
	CHECK(files_in(dir) == 2, "%d files in %s, want 2", files_in(dir), dir);
	return 0;
}

static int padded_rows(void)
{
	char dir[512], path[768];
	unsigned char f[256];
	uint32_t px[8 * 2];	/* bytes_per_row 32: 4 pixels and 4 words of padding a row */
	struct present_dump *d;
	long n;
	int r;

	env_clear();
	env_dir("padded_rows", dir, sizeof(dir));
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	for (unsigned int i = 0; i < 16; i++)
		px[i] = 0xeeeeeeeeu;				/* the padding, which must not be written */
	for (unsigned int x = 0; x < 4; x++) {
		px[x] = 0xff000000u | x;			/* row 0 */
		px[8 + x] = 0xff010000u | x;			/* row 1 */
	}
	px[8] = 0xaabbccddu;					/* the source's second row's first pixel */
	r = present_dump_maybe(d, 30000 * MS, 7, 0x10, px, 4, 2, 32);
	CHECK(r == 1, "present_dump_maybe returned %d, want 1", r);
	snprintf(path, sizeof(path), "%s/present-g00030000-sid7-seed00000010-4x2.bmp", dir);
	n = slurp(path, f, sizeof(f));
	CHECK(n == 54 + 4 * 4 * 2, "%s: %ld bytes, want %d (rows of width * 4, no padding)", path, n,
	      54 + 4 * 4 * 2);
	CHECK(le32(f + 54) == 0xaabbccddu, "file row 0 (the source's row 1) starts %#x, want 0xaabbccdd",
	      le32(f + 54));
	CHECK(le32(f + 54 + 16) == 0xff000000u, "file row 1 (the source's row 0) starts %#x, want 0xff000000",
	      le32(f + 54 + 16));
	for (long o = 54; o + 4 <= n; o += 4)
		CHECK(le32(f + o) != 0xeeeeeeeeu, "padding written at file offset %ld", o);
	/* a row shorter than width * 4 cannot be 32-bpp BGRA: skipped, nothing written */
	r = present_dump_maybe(d, 31000 * MS, 7, 0x11, px, 4, 2, 12);
	CHECK(r == 0, "bytes_per_row 12 for width 4 returned %d, want 0", r);
	CHECK(files_in(dir) == 1, "%d files in %s, want 1", files_in(dir), dir);
	return 0;
}

int main(int argc, char **argv)
{
	static const struct {
		const char *name;
		int (*fn)(void);
	} cases[] = {
		{ "unset_env_is_null", unset_env_is_null },
		{ "writes_in_window", writes_in_window },
		{ "outside_window", outside_window },
		{ "rate_limited", rate_limited },
		{ "cap_reached", cap_reached },
		{ "padded_rows", padded_rows },
	};
	int passed = 0, failed = 0;

	if (argc != 2) {
		fprintf(stderr, "usage: %s DIR (an empty directory for the cases' dumps)\n", argv[0]);
		return 2;
	}
	base = argv[1];
	setvbuf(stdout, NULL, _IOLBF, 0);
	for (unsigned int i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
		if (cases[i].fn() == 0) {
			printf("ok   %s\n", cases[i].name);
			passed++;
		} else {
			printf("FAIL %s\n", cases[i].name);
			failed++;
		}
	}
	printf("present-dump: %d passed\n", passed);
	if (failed)
		printf("present-dump: %d FAILED\n", failed);
	return failed ? 1 : 0;
}
