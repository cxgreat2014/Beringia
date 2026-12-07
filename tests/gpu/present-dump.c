/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * present-dump: beringia-gpud's dump of presented images (gpu/remote/present_dump.c on gpu/remote/shots.c), without a
 * guest or a daemon.
 *
 *   tests/gpu/present-dump.sh
 *
 * Each case sets the BERINGIA_GPUD_PRESENT_DUMP* variables itself and takes a new dump from present_dump_from_env(),
 * as the daemon does once at start, then hands it frames: the guest-time window, the rate limit and the cap decide
 * what is recorded. A recorded frame is a line in DIR/frames.tsv and, unless its pixels and size are the line before's,
 * a PNG. The PNG is decoded here (zlib's inflate and the five PNG filters, nothing of shots.c) and must give back the
 * source's pixels: rows top-down, B, G, R, A reordered to R, G, B, A with the fourth byte unchanged (0 included), and
 * nothing of a row's padding. The SHA-256 is checked on the standard's vectors, then frames.tsv's column against it
 * over the decoded bytes. A DIR dumped into again (the next boot) keeps every file an earlier line names. The code under
 * test is gpu/remote/present_dump.c and shots.c unchanged, the daemon's files.
 */
#include <dirent.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <zlib.h>

#include "present_dump.h"
#include "shots.h"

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
#define HEADER "guest_ms\tfile\tsha256\twidth\theight\n"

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

/* Entries in dir whose names end in suffix ("" for all), "." and ".." aside; -1 when it cannot be read. */
static int files_in(const char *dir, const char *suffix)
{
	DIR *d = opendir(dir);
	struct dirent *e;
	size_t sl = strlen(suffix);
	int n = 0;

	if (!d)
		return -1;
	while ((e = readdir(d))) {
		size_t l = strlen(e->d_name);

		if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..") && l >= sl && !strcmp(e->d_name + l - sl, suffix))
			n++;
	}
	closedir(d);
	return n;
}

/* The whole file, NUL-terminated, in a new buffer (*len its length); NULL when it cannot be read. */
static unsigned char *slurp(const char *path, size_t *len)
{
	FILE *f = fopen(path, "rb");
	unsigned char *buf = NULL;
	size_t cap = 0, n = 0;

	if (!f)
		return NULL;
	for (;;) {
		if (n + 4096 + 1 > cap) {
			unsigned char *nb = realloc(buf, cap = (cap + 4096 + 1) * 2);

			if (!nb) {
				free(buf);
				fclose(f);
				return NULL;
			}
			buf = nb;
		}
		size_t r = fread(buf + n, 1, cap - n - 1, f);

		n += r;
		if (!r)
			break;
	}
	fclose(f);
	buf[n] = 0;
	*len = n;
	return buf;
}

static uint32_t be32(const unsigned char *p)
{
	return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 | (uint32_t)p[2] << 8 | (uint32_t)p[3];
}

static int paeth(int a, int b, int c)
{
	int p = a + b - c, pa = abs(p - a), pb = abs(p - b), pc = abs(p - c);

	return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

/*
 * The PNG at path as 8-bit RGBA bytes, rows top-down (*rgba, malloc'd): it must be 8-bit RGBA and not interlaced,
 * every chunk's CRC right; any of the five filters is undone. NULL, or what is wrong with it.
 */
static const char *png_read(const char *path, uint32_t *w, uint32_t *h, unsigned char **rgba)
{
	static const unsigned char sig[8] = { 0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n' };
	unsigned char *f, *idat = NULL, *raw = NULL;
	size_t len, pos = 8, nidat = 0, row;
	uLongf rawlen;
	const char *err = NULL;
	int ihdr = 0, iend = 0;

	*rgba = NULL;
	f = slurp(path, &len);
	if (!f)
		return "cannot read the file";
	if (len < 8 || memcmp(f, sig, 8)) {
		free(f);
		return "no PNG signature";
	}
	idat = malloc(len);
	while (!err && !iend) {
		uint32_t n;
		const unsigned char *t;

		if (pos + 12 > len) {
			err = "truncated chunk";
			break;
		}
		n = be32(f + pos);
		t = f + pos + 4;
		if (n > len - pos - 12) {
			err = "chunk past the end";
			break;
		}
		if (crc32(0, t, n + 4) != be32(t + 4 + n)) {
			err = "bad CRC";
			break;
		}
		if (!memcmp(t, "IHDR", 4)) {
			if (n != 13 || t[12] != 8 || t[13] != 6 || t[14] || t[15] || t[16])
				err = "IHDR is not 8-bit RGBA, compression 0, filter 0, not interlaced";
			*w = be32(t + 4);
			*h = be32(t + 8);
			ihdr = 1;
		} else if (!memcmp(t, "IDAT", 4)) {
			memcpy(idat + nidat, t + 4, n);
			nidat += n;
		} else if (!memcmp(t, "IEND", 4)) {
			iend = 1;
		}
		pos += 12 + n;
	}
	if (!err && (!ihdr || !iend))
		err = "no IHDR or IEND";
	if (!err) {
		row = (size_t)*w * 4;
		rawlen = (uLongf)((row + 1) * *h);
		raw = malloc(rawlen + 1);
		*rgba = malloc(row * *h + 1);
		if (uncompress(raw, &rawlen, idat, nidat) != Z_OK || rawlen != (row + 1) * *h)
			err = "IDAT does not inflate to the image's size";
	}
	for (uint32_t y = 0; !err && y < *h; y++) {
		const unsigned char *in = raw + y * (row + 1) + 1;
		unsigned char *out = *rgba + y * row, *up = y ? out - row : NULL;
		unsigned char type = in[-1];

		if (type > 4) {
			err = "unknown filter type";
			break;
		}
		for (size_t i = 0; i < row; i++) {
			int a = i >= 4 ? out[i - 4] : 0, b = up ? up[i] : 0, c = up && i >= 4 ? up[i - 4] : 0;
			int pred = type == 1 ? a : type == 2 ? b : type == 3 ? (a + b) / 2 : type == 4 ? paeth(a, b, c) : 0;

			out[i] = (unsigned char)(in[i] + pred);
		}
	}
	free(f);
	free(idat);
	free(raw);
	if (err) {
		free(*rgba);
		*rgba = NULL;
	}
	return err;
}

static void hex(const uint8_t sha[32], char out[65])
{
	for (int i = 0; i < 32; i++)
		sprintf(out + 2 * i, "%02x", sha[i]);
}

/* The source pixel (a little-endian 32-bit word: B, G, R, A in memory) as the PNG must give it back. */
static int pixel_is(const unsigned char *rgba, uint32_t px)
{
	return rgba[0] == (unsigned char)(px >> 16) && rgba[1] == (unsigned char)(px >> 8) &&
	       rgba[2] == (unsigned char)px && rgba[3] == (unsigned char)(px >> 24);
}

/* DIR/frames.tsv must be exactly want. */
static int tsv_is(const char *dir, const char *want, char *got_out, size_t got_len)
{
	char path[768];
	unsigned char *t;
	size_t n;
	int same;

	snprintf(path, sizeof(path), "%s/frames.tsv", dir);
	t = slurp(path, &n);
	snprintf(got_out, got_len, "%s", t ? (char *)t : "(unreadable)");
	same = t && !strcmp((char *)t, want);
	free(t);
	return same;
}

static int unset_env_is_null(void)
{
	env_clear();
	CHECK(present_dump_from_env() == NULL, "a dump while BERINGIA_GPUD_PRESENT_DUMP is unset");
	return 0;
}

static int sha256_vectors(void)
{
	static const struct {
		const char *msg;
		const char *sha;
	} v[] = {
		{ "", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" },
		{ "abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" },
		{ "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
		  "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1" },
	};
	uint8_t sha[32];
	char h[65];
	char *million = malloc(1000000);

	for (unsigned int i = 0; i < sizeof(v) / sizeof(v[0]); i++) {
		shots_sha256(v[i].msg, strlen(v[i].msg), sha);
		hex(sha, h);
		CHECK(!strcmp(h, v[i].sha), "SHA-256(\"%s\") = %s, want %s", v[i].msg, h, v[i].sha);
	}
	CHECK(million, "out of memory");
	memset(million, 'a', 1000000);
	shots_sha256(million, 1000000, sha);
	free(million);
	hex(sha, h);
	CHECK(!strcmp(h, "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"),
	      "SHA-256 of a million 'a' = %s", h);
	return 0;
}

static int writes_in_window(void)
{
	char dir[512], path[768], want[512], got[512], h[65];
	uint32_t px[4 * 2], w, hh;
	unsigned char *rgba;
	uint8_t sha[32];
	struct present_dump *d;
	const char *err;
	int r;

	env_clear();
	env_dir("writes_in_window", dir, sizeof(dir));
	setenv("BERINGIA_GPUD_PRESENT_DUMP_WINDOW", "10000-60000", 1);
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	CHECK(tsv_is(dir, HEADER, got, sizeof(got)), "frames.tsv at start is \"%s\", want the header alone", got);
	for (unsigned int i = 0; i < 8; i++)
		px[i] = 0xff000000u | (i + 1) * 0x010203u;
	px[0] = 0x11223344u;					/* the source's top-left pixel */
	px[5] = 0x00abcdefu;					/* alpha (or X) 0: kept as 0 */
	r = present_dump_maybe(d, 20000 * MS, 3, 0x2a, px, 4, 2, 16);
	CHECK(r == 1, "present_dump_maybe at g=20000 returned %d, want 1", r);
	snprintf(path, sizeof(path), "%s/present-g00020000-sid3-seed0000002a-4x2.png", dir);
	err = png_read(path, &w, &hh, &rgba);
	CHECK(!err, "%s: %s", path, err);
	CHECK(w == 4 && hh == 2, "PNG %ux%u, want 4x2", w, hh);
	for (unsigned int i = 0; i < 8; i++)
		CHECK(pixel_is(rgba + 4 * i, px[i]), "pixel %u (row %u) is %02x %02x %02x %02x, want R G B A of %#010x", i,
		      i / 4, rgba[4 * i], rgba[4 * i + 1], rgba[4 * i + 2], rgba[4 * i + 3], px[i]);
	shots_sha256(rgba, 4 * 4 * 2, sha);
	free(rgba);
	hex(sha, h);
	snprintf(want, sizeof(want), HEADER "20000\tpresent-g00020000-sid3-seed0000002a-4x2.png\t%s\t4\t2\n", h);
	CHECK(tsv_is(dir, want, got, sizeof(got)), "frames.tsv is \"%s\", want \"%s\"", got, want);
	CHECK(files_in(dir, "") == 2, "%d files in %s, want the PNG and frames.tsv (no temporary left behind)",
	      files_in(dir, ""), dir);
	return 0;
}

static int outside_window(void)
{
	static const uint64_t g[] = { 70000 * MS, 60000 * MS, 10000 * MS - 1, 5000 * MS, 0 };
	char dir[512], got[512];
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
	CHECK(files_in(dir, ".png") == 0, "%d PNGs in %s, want none", files_in(dir, ".png"), dir);
	CHECK(tsv_is(dir, HEADER, got, sizeof(got)), "frames.tsv is \"%s\", want the header alone", got);
	return 0;
}

/* frames.tsv's lines, the header among them */
static int tsv_lines(const char *dir)
{
	char path[768];
	unsigned char *t;
	size_t n;
	int lines = 0;

	snprintf(path, sizeof(path), "%s/frames.tsv", dir);
	t = slurp(path, &n);
	if (!t)
		return -1;
	for (size_t i = 0; i < n; i++)
		lines += t[i] == '\n';
	free(t);
	return lines;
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
	px[0] = 1;
	r = present_dump_maybe(d, 20000 * MS, 3, 1, px, 4, 2, 16);
	CHECK(r == 1, "first frame returned %d, want 1", r);
	px[0] = 2;
	r = present_dump_maybe(d, 20100 * MS, 3, 2, px, 4, 2, 16);
	CHECK(r == 0, "a frame 100 ms later returned %d, want 0", r);
	px[0] = 3;
	r = present_dump_maybe(d, 20250 * MS - 1, 5, 3, px, 4, 2, 16);
	CHECK(r == 0, "a frame 249.999999 ms later (another surface) returned %d, want 0", r);
	px[0] = 4;
	r = present_dump_maybe(d, 20250 * MS, 3, 4, px, 4, 2, 16);
	CHECK(r == 1, "a frame 250 ms after the last written returned %d, want 1", r);
	/* a repeated frame takes its slot as well */
	r = present_dump_maybe(d, 20500 * MS, 3, 5, px, 4, 2, 16);
	CHECK(r == 2, "the same pixels 250 ms later returned %d, want 2 (a line)", r);
	px[0] = 6;
	r = present_dump_maybe(d, 20600 * MS, 3, 6, px, 4, 2, 16);
	CHECK(r == 0, "a frame 100 ms after a repeated one returned %d, want 0", r);
	CHECK(files_in(dir, ".png") == 2, "%d PNGs in %s, want 2", files_in(dir, ".png"), dir);
	CHECK(tsv_lines(dir) == 4, "frames.tsv has %d lines, want the header and 3", tsv_lines(dir));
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
	px[0] = 1;
	r = present_dump_maybe(d, 20000 * MS, 3, 1, px, 4, 2, 16);
	CHECK(r == 1, "frame 1 returned %d, want 1", r);
	r = present_dump_maybe(d, 21000 * MS, 3, 2, px, 4, 2, 16);
	CHECK(r == 2, "frame 2, frame 1's pixels, returned %d, want 2: a line, which MAX does not count", r);
	px[0] = 2;
	r = present_dump_maybe(d, 22000 * MS, 3, 3, px, 4, 2, 16);
	CHECK(r == 1, "frame 3 returned %d, want 1", r);
	r = present_dump_maybe(d, 23000 * MS, 3, 4, px, 4, 2, 16);
	CHECK(r == 0, "frame 4 past MAX=2 files returned %d, want 0: nothing more, a repeat neither", r);
	px[0] = 3;
	r = present_dump_maybe(d, 24000 * MS, 3, 5, px, 4, 2, 16);
	CHECK(r == 0, "frame 5 past MAX=2 returned %d, want 0", r);
	CHECK(files_in(dir, ".png") == 2, "%d PNGs in %s, want 2", files_in(dir, ".png"), dir);
	CHECK(tsv_lines(dir) == 4, "frames.tsv has %d lines, want the header and 3", tsv_lines(dir));
	return 0;
}

static int padded_rows(void)
{
	char dir[512], path[768];
	uint32_t px[8 * 2], w, h;	/* bytes_per_row 32: 4 pixels and 4 words of padding a row */
	unsigned char *rgba;
	struct present_dump *d;
	const char *err;
	int r;

	env_clear();
	env_dir("padded_rows", dir, sizeof(dir));
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	for (unsigned int i = 0; i < 16; i++)
		px[i] = 0xeeeeeeeeu;				/* the padding, which must not be written */
	for (unsigned int x = 0; x < 4; x++) {
		px[x] = 0xff000000u | x;			/* row 0 */
		px[8 + x] = 0x00010000u | x;			/* row 1, alpha 0 */
	}
	px[8] = 0xaabbccddu;					/* the source's second row's first pixel */
	r = present_dump_maybe(d, 30000 * MS, 7, 0x10, px, 4, 2, 32);
	CHECK(r == 1, "present_dump_maybe returned %d, want 1", r);
	snprintf(path, sizeof(path), "%s/present-g00030000-sid7-seed00000010-4x2.png", dir);
	err = png_read(path, &w, &h, &rgba);
	CHECK(!err, "%s: %s", path, err);
	CHECK(w == 4 && h == 2, "PNG %ux%u, want 4x2 (rows of width pixels, no padding)", w, h);
	for (unsigned int y = 0; y < 2; y++)
		for (unsigned int x = 0; x < 4; x++)
			CHECK(pixel_is(rgba + 4 * (y * 4 + x), px[y * 8 + x]), "pixel (%u, %u) is not the source's %#010x",
			      x, y, px[y * 8 + x]);
	free(rgba);
	/* a row shorter than width * 4 cannot be 32-bpp BGRA: skipped, nothing written */
	r = present_dump_maybe(d, 31000 * MS, 7, 0x11, px, 4, 2, 12);
	CHECK(r == 0, "bytes_per_row 12 for width 4 returned %d, want 0", r);
	CHECK(files_in(dir, ".png") == 1, "%d PNGs in %s, want 1", files_in(dir, ".png"), dir);
	return 0;
}

static int repeated_frame_is_a_line(void)
{
	char dir[512], want[1024], got[1024], ha[65], hb[65];
	uint32_t a[4 * 2], b[4 * 2];
	uint8_t sha[32];
	struct present_dump *d;
	int r;

	env_clear();
	env_dir("repeated_frame_is_a_line", dir, sizeof(dir));
	d = present_dump_from_env();
	CHECK(d, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	for (unsigned int i = 0; i < 8; i++) {
		a[i] = 0x80000000u | i;
		b[i] = 0x80000000u | (i + 100);
	}
	r = present_dump_maybe(d, 20000 * MS, 3, 1, a, 4, 2, 16);
	CHECK(r == 1, "frame A returned %d, want 1", r);
	r = present_dump_maybe(d, 20250 * MS, 4, 2, a, 4, 2, 16);	/* another surface, the same pixels */
	CHECK(r == 2, "frame A again returned %d, want 2", r);
	r = present_dump_maybe(d, 20500 * MS, 3, 3, b, 4, 2, 16);
	CHECK(r == 1, "frame B returned %d, want 1", r);
	r = present_dump_maybe(d, 20750 * MS, 3, 4, a, 4, 2, 16);	/* A, but not the line before's pixels */
	CHECK(r == 1, "frame A after B returned %d, want 1", r);
	r = present_dump_maybe(d, 21000 * MS, 3, 5, a, 2, 4, 8);	/* A's 32 bytes as 2x4: another picture */
	CHECK(r == 1, "A's bytes as 2x4 returned %d, want 1", r);
	CHECK(files_in(dir, ".png") == 4, "%d PNGs in %s, want 4", files_in(dir, ".png"), dir);
	{
		unsigned char ra[32], rb[32];

		for (unsigned int i = 0; i < 8; i++) {
			ra[4 * i] = (unsigned char)(a[i] >> 16), ra[4 * i + 1] = (unsigned char)(a[i] >> 8);
			ra[4 * i + 2] = (unsigned char)a[i], ra[4 * i + 3] = (unsigned char)(a[i] >> 24);
			rb[4 * i] = (unsigned char)(b[i] >> 16), rb[4 * i + 1] = (unsigned char)(b[i] >> 8);
			rb[4 * i + 2] = (unsigned char)b[i], rb[4 * i + 3] = (unsigned char)(b[i] >> 24);
		}
		shots_sha256(ra, 32, sha);
		hex(sha, ha);
		shots_sha256(rb, 32, sha);
		hex(sha, hb);
	}
	snprintf(want, sizeof(want), HEADER
		 "20000\tpresent-g00020000-sid3-seed00000001-4x2.png\t%s\t4\t2\n"
		 "20250\t=prev\t%s\t4\t2\n"
		 "20500\tpresent-g00020500-sid3-seed00000003-4x2.png\t%s\t4\t2\n"
		 "20750\tpresent-g00020750-sid3-seed00000004-4x2.png\t%s\t4\t2\n"
		 "21000\tpresent-g00021000-sid3-seed00000005-2x4.png\t%s\t2\t4\n", ha, ha, hb, ha, ha);
	CHECK(tsv_is(dir, want, got, sizeof(got)), "frames.tsv is\n%s\nwant\n%s", got, want);
	return 0;
}

/*
 * The next boot's daemon dumping into the same DIR starts g again, so its names can be the earlier boot's. A frame whose
 * file exists is refused: the earlier PNG, which an earlier line names with its hash, stays as it was, and the refused
 * frame leaves no line and no temporary file. Frames under new names are recorded after it.
 */
static int reused_dir_keeps_earlier_files(void)
{
	char dir[512], path[768], want[1024], got[1024], ha[65], hb[65];
	uint32_t a[4 * 2], b[4 * 2], w, hh;
	unsigned char *rgba;
	uint8_t sha[32];
	struct present_dump *d1, *d2;
	const char *err;
	int r;

	env_clear();
	env_dir("reused_dir_keeps_earlier_files", dir, sizeof(dir));
	for (unsigned int i = 0; i < 8; i++) {
		a[i] = 0xff000000u | i;
		b[i] = 0xff000000u | (i + 50);
	}
	d1 = present_dump_from_env();
	CHECK(d1, "no dump with BERINGIA_GPUD_PRESENT_DUMP set");
	r = present_dump_maybe(d1, 20000 * MS, 3, 1, a, 4, 2, 16);
	CHECK(r == 1, "the first boot's frame returned %d, want 1", r);
	d2 = present_dump_from_env();				/* the next boot's daemon, the same DIR */
	CHECK(d2, "no second dump into %s", dir);
	r = present_dump_maybe(d2, 20000 * MS, 3, 1, b, 4, 2, 16);
	CHECK(r == -1, "a frame under the first boot's file name returned %d, want -1 (refused)", r);
	r = present_dump_maybe(d2, 20500 * MS, 3, 2, b, 4, 2, 16);
	CHECK(r == 1, "the next frame, a new name, returned %d, want 1", r);
	snprintf(path, sizeof(path), "%s/present-g00020000-sid3-seed00000001-4x2.png", dir);
	err = png_read(path, &w, &hh, &rgba);
	CHECK(!err, "%s: %s", path, err);
	for (unsigned int i = 0; i < 8; i++)
		CHECK(pixel_is(rgba + 4 * i, a[i]), "%s pixel %u is not the first boot's: written over", path, i);
	shots_sha256(rgba, 32, sha);
	free(rgba);
	hex(sha, ha);
	snprintf(path, sizeof(path), "%s/present-g00020500-sid3-seed00000002-4x2.png", dir);
	err = png_read(path, &w, &hh, &rgba);
	CHECK(!err, "%s: %s", path, err);
	shots_sha256(rgba, 32, sha);
	free(rgba);
	hex(sha, hb);
	snprintf(want, sizeof(want), HEADER
		 "20000\tpresent-g00020000-sid3-seed00000001-4x2.png\t%s\t4\t2\n"
		 "20500\tpresent-g00020500-sid3-seed00000002-4x2.png\t%s\t4\t2\n", ha, hb);
	CHECK(tsv_is(dir, want, got, sizeof(got)), "frames.tsv is\n%s\nwant\n%s", got, want);
	CHECK(files_in(dir, "") == 3, "%d files in %s, want 2 PNGs and frames.tsv (no temporary left behind)",
	      files_in(dir, ""), dir);
	return 0;
}

static int frames_tsv_unwritable_is_off(void)
{
	char dir[512], tsv[768];

	env_clear();
	env_dir("frames_tsv_unwritable_is_off", dir, sizeof(dir));
	snprintf(tsv, sizeof(tsv), "%s/frames.tsv", dir);
	CHECK(!mkdir(dir, 0755) && !mkdir(tsv, 0755), "cannot make %s", tsv);	/* a directory: even root cannot write it */
	CHECK(present_dump_from_env() == NULL, "a dump though %s cannot be written", tsv);
	return 0;
}

int main(int argc, char **argv)
{
	static const struct {
		const char *name;
		int (*fn)(void);
	} cases[] = {
		{ "unset_env_is_null", unset_env_is_null },
		{ "sha256_vectors", sha256_vectors },
		{ "writes_in_window", writes_in_window },
		{ "outside_window", outside_window },
		{ "rate_limited", rate_limited },
		{ "cap_reached", cap_reached },
		{ "padded_rows", padded_rows },
		{ "repeated_frame_is_a_line", repeated_frame_is_a_line },
		{ "reused_dir_keeps_earlier_files", reused_dir_keeps_earlier_files },
		{ "frames_tsv_unwritable_is_off", frames_tsv_unwritable_is_off },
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
