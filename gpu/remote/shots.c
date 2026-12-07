// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * shots.c: screenshots as lossless PNGs and a directory's frames.tsv (shots.h; the format in full: tools/debug/shots.py).
 *
 * A frame is hashed first, SHA-256 of its R, G, B, A bytes; equal to the last recorded frame's, with the same size, it
 * is a "=prev" line and costs no file. Otherwise it is deflated (zlib, level 6, filter 0 on every row: on boot and
 * desktop frames filter 0 came out smallest of None, Sub and Up, a 1280x800 frame 4 MB -> 6-160 KB in 11-23 ms) into
 * NAME.tmp, renamed to NAME, and only then given its line, so that a line always names a whole file. Lines are written
 * with one write() each to a file opened O_APPEND.
 */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <zlib.h>

#include "shots.h"

#define LEVEL 6			/* zlib's default */
#define IDAT_MAX 65536u		/* deflate's output per IDAT chunk */
#define ROW_CHUNK 256u		/* pixels converted at a time for the hash */

struct shots {
	int fd;					/* frames.tsv, O_APPEND */
	int have_last;				/* last, last_w and last_h are a recorded frame's */
	uint8_t last[32];
	uint32_t last_w, last_h;
	char dir[];
};

/* ---- SHA-256 (FIPS 180-4) */

struct sha256 {
	uint32_t h[8];
	uint64_t len;			/* bytes so far */
	uint8_t buf[64];
	size_t n;			/* bytes in buf */
};

static const uint32_t K[64] = {
	0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
	0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
	0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
	0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
	0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
	0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
	0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
	0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
};

static uint32_t ror(uint32_t x, unsigned int n)
{
	return x >> n | x << (32 - n);
}

static void sha256_block(uint32_t h[8], const uint8_t *p)
{
	uint32_t w[64], a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], k = h[7];

	for (int i = 0; i < 16; i++)
		w[i] = (uint32_t)p[4 * i] << 24 | (uint32_t)p[4 * i + 1] << 16 | (uint32_t)p[4 * i + 2] << 8 | p[4 * i + 3];
	for (int i = 16; i < 64; i++)
		w[i] = (ror(w[i - 2], 17) ^ ror(w[i - 2], 19) ^ w[i - 2] >> 10) + w[i - 7] +
		       (ror(w[i - 15], 7) ^ ror(w[i - 15], 18) ^ w[i - 15] >> 3) + w[i - 16];
	for (int i = 0; i < 64; i++) {
		uint32_t t1 = k + (ror(e, 6) ^ ror(e, 11) ^ ror(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i];
		uint32_t t2 = (ror(a, 2) ^ ror(a, 13) ^ ror(a, 22)) + ((a & b) ^ (a & c) ^ (b & c));

		k = g;
		g = f;
		f = e;
		e = d + t1;
		d = c;
		c = b;
		b = a;
		a = t1 + t2;
	}
	h[0] += a;
	h[1] += b;
	h[2] += c;
	h[3] += d;
	h[4] += e;
	h[5] += f;
	h[6] += g;
	h[7] += k;
}

static void sha256_init(struct sha256 *s)
{
	static const uint32_t h0[8] = { 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
					0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19 };

	memcpy(s->h, h0, sizeof(h0));
	s->len = 0;
	s->n = 0;
}

static void sha256_update(struct sha256 *s, const void *data, size_t len)
{
	const uint8_t *p = data;

	s->len += len;
	if (s->n) {
		size_t take = 64 - s->n < len ? 64 - s->n : len;

		memcpy(s->buf + s->n, p, take);
		s->n += take;
		p += take;
		len -= take;
		if (s->n < 64)
			return;
		sha256_block(s->h, s->buf);
		s->n = 0;
	}
	for (; len >= 64; p += 64, len -= 64)
		sha256_block(s->h, p);
	memcpy(s->buf, p, len);
	s->n = len;
}

static void sha256_final(struct sha256 *s, uint8_t out[32])
{
	uint64_t bits = s->len * 8;
	uint8_t pad[72] = { 0x80 };
	size_t padlen = (s->n < 56 ? 56 : 120) - s->n;

	for (int i = 0; i < 8; i++)
		pad[padlen + i] = (uint8_t)(bits >> (56 - 8 * i));
	sha256_update(s, pad, padlen + 8);
	for (int i = 0; i < 8; i++) {
		out[4 * i] = (uint8_t)(s->h[i] >> 24);
		out[4 * i + 1] = (uint8_t)(s->h[i] >> 16);
		out[4 * i + 2] = (uint8_t)(s->h[i] >> 8);
		out[4 * i + 3] = (uint8_t)s->h[i];
	}
}

void shots_sha256(const void *data, size_t len, uint8_t sha[32])
{
	struct sha256 s;

	sha256_init(&s);
	sha256_update(&s, data, len);
	sha256_final(&s, sha);
}

/* ---- pixels */

/* n pixels of B, G, R, A bytes as R, G, B, A */
static void to_rgba(uint8_t *out, const uint8_t *in, size_t n)
{
	for (size_t i = 0; i < n; i++, in += 4, out += 4) {
		out[0] = in[2];
		out[1] = in[1];
		out[2] = in[0];
		out[3] = in[3];
	}
}

void shots_pixel_sha256(const void *bgra, uint32_t width, uint32_t height, uint32_t bytes_per_row, uint8_t sha[32])
{
	uint8_t buf[ROW_CHUNK * 4];
	struct sha256 s;

	sha256_init(&s);
	for (uint32_t y = 0; y < height; y++) {
		const uint8_t *row = (const uint8_t *)bgra + (size_t)y * bytes_per_row;

		for (uint32_t x = 0; x < width; x += ROW_CHUNK) {
			size_t n = width - x < ROW_CHUNK ? width - x : ROW_CHUNK;

			to_rgba(buf, row + (size_t)x * 4, n);
			sha256_update(&s, buf, n * 4);
		}
	}
	sha256_final(&s, sha);
}

/* ---- PNG */

static void be32(uint8_t *p, uint32_t v)
{
	p[0] = (uint8_t)(v >> 24);
	p[1] = (uint8_t)(v >> 16);
	p[2] = (uint8_t)(v >> 8);
	p[3] = (uint8_t)v;
}

/* One chunk; 0, or -1 when the stream has failed. len may be 0 (data is then not read). */
static int put_chunk(FILE *f, const char type[4], const uint8_t *data, uint32_t len)
{
	uint8_t head[8], tail[4];
	uLong crc;

	be32(head, len);
	memcpy(head + 4, type, 4);
	crc = crc32(0L, head + 4, 4);
	if (len)
		crc = crc32(crc, data, len);		/* crc32(crc, NULL, 0) would be 0, not crc */
	be32(tail, (uint32_t)crc);
	if (fwrite(head, 1, 8, f) != 8 || (len && fwrite(data, 1, len, f) != len) || fwrite(tail, 1, 4, f) != 4)
		return -1;
	return 0;
}

/* deflate z's input (all of it; with Z_FINISH to the end), each full IDAT_MAX of output a chunk. 0, -1, or Z_ errors */
static int deflate_into(z_stream *z, int flush, FILE *f, uint8_t *out)
{
	int r;

	do {
		r = deflate(z, flush);
		if (r == Z_STREAM_ERROR)
			return -1;
		if (z->avail_out == 0) {
			if (put_chunk(f, "IDAT", out, IDAT_MAX))
				return -1;
			z->next_out = out;
			z->avail_out = IDAT_MAX;
		}
	} while (z->avail_in || (flush == Z_FINISH && r != Z_STREAM_END));
	return 0;
}

static int write_png(FILE *f, const uint8_t *px, uint32_t w, uint32_t h, uint32_t bpr)
{
	static const uint8_t sig[8] = { 0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n' };
	const size_t rowlen = 1 + (size_t)w * 4;
	uint8_t ihdr[13] = { 0 }, *row, *out;
	z_stream z;
	int e = 0;

	be32(ihdr, w);
	be32(ihdr + 4, h);
	ihdr[8] = 8;					/* bit depth */
	ihdr[9] = 6;					/* colour type: RGBA; compression, filter, interlace: 0 */
	if (fwrite(sig, 1, sizeof(sig), f) != sizeof(sig) || put_chunk(f, "IHDR", ihdr, sizeof(ihdr)))
		return errno ? errno : EIO;
	row = malloc(rowlen);
	out = malloc(IDAT_MAX);
	memset(&z, 0, sizeof(z));
	if (!row || !out || deflateInit(&z, LEVEL) != Z_OK) {
		free(row);
		free(out);
		return ENOMEM;
	}
	z.next_out = out;
	z.avail_out = IDAT_MAX;
	row[0] = 0;					/* filter: None */
	for (uint32_t y = 0; y < h && !e; y++) {
		to_rgba(row + 1, px + (size_t)y * bpr, w);
		z.next_in = row;
		z.avail_in = (uInt)rowlen;
		if (deflate_into(&z, Z_NO_FLUSH, f, out))
			e = errno ? errno : EIO;
	}
	if (!e && deflate_into(&z, Z_FINISH, f, out))
		e = errno ? errno : EIO;
	if (!e && z.avail_out < IDAT_MAX && put_chunk(f, "IDAT", out, IDAT_MAX - z.avail_out))
		e = errno ? errno : EIO;
	if (!e && put_chunk(f, "IEND", NULL, 0))
		e = errno ? errno : EIO;
	deflateEnd(&z);
	free(row);
	free(out);
	return e;
}

int shots_png_write(const char *path, const void *bgra, uint32_t width, uint32_t height, uint32_t bytes_per_row)
{
	size_t len = strlen(path);
	char *tmp;
	FILE *f;
	int e;

	/* PNG allows 2^31 - 1 a side; rows of fewer than width * 4 bytes are not 32-bpp */
	if (!bgra || !width || !height || width > 0x7fffffffu || height > 0x7fffffffu ||
	    (uint64_t)bytes_per_row < (uint64_t)width * 4)
		return EINVAL;
	tmp = malloc(len + 5);
	if (!tmp)
		return ENOMEM;
	memcpy(tmp, path, len);
	memcpy(tmp + len, ".tmp", 5);			/* a file under its real name is always whole */
	errno = 0;
	f = fopen(tmp, "wb");
	if (!f) {
		e = errno;
		free(tmp);
		return e;
	}
	e = write_png(f, bgra, width, height, bytes_per_row);
	if (fclose(f) && !e)
		e = errno ? errno : EIO;
	if (!e && rename(tmp, path))
		e = errno;
	if (e)
		unlink(tmp);
	free(tmp);
	return e;
}

/* ---- frames.tsv */

struct shots *shots_open(const char *dir, const char *clock)
{
	size_t dlen = strlen(dir);
	char *path, head[64];
	struct shots *s;
	struct stat st;
	int fd, n, e;

	if (!clock || (strcmp(clock, "guest_ms") && strcmp(clock, "epoch_ms"))) {
		errno = EINVAL;
		return NULL;
	}
	path = malloc(dlen + sizeof("/" SHOTS_TSV));
	s = calloc(1, sizeof(*s) + dlen + 1);
	if (!path || !s) {
		free(path);
		free(s);
		errno = ENOMEM;
		return NULL;
	}
	memcpy(path, dir, dlen);
	memcpy(path + dlen, "/" SHOTS_TSV, sizeof("/" SHOTS_TSV));
	fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
	e = errno;
	free(path);
	if (fd < 0)
		goto fail;
	if (fstat(fd, &st)) {
		e = errno;
		goto fail_fd;
	}
	if (st.st_size == 0) {
		n = snprintf(head, sizeof(head), "%s\tfile\tsha256\twidth\theight\n", clock);
		if (write(fd, head, (size_t)n) != n) {
			e = errno ? errno : EIO;
			goto fail_fd;
		}
	}
	s->fd = fd;
	memcpy(s->dir, dir, dlen + 1);
	return s;
fail_fd:
	close(fd);
fail:
	free(s);
	errno = e;
	return NULL;
}

void shots_close(struct shots *s)
{
	if (!s)
		return;
	close(s->fd);
	free(s);
}

int shots_frame(struct shots *s, unsigned long long time, const char *name, const void *bgra, uint32_t width,
		uint32_t height, uint32_t bytes_per_row)
{
	char line[64 + SHOTS_NAME_MAX + 64], hex[65], *path = NULL;
	size_t nlen = name ? strlen(name) : 0, dlen = strlen(s->dir);
	uint8_t sha[32];
	int repeat, n, e;
	ssize_t w;
	off_t end;

	if (!nlen || nlen > SHOTS_NAME_MAX || strpbrk(name, "/\t\n") || !strcmp(name, SHOTS_PREV) || !bgra || !width ||
	    !height || width > 0x7fffffffu || height > 0x7fffffffu || (uint64_t)bytes_per_row < (uint64_t)width * 4)
		return -EINVAL;
	shots_pixel_sha256(bgra, width, height, bytes_per_row, sha);
	for (int i = 0; i < 32; i++)
		snprintf(hex + 2 * i, 3, "%02x", sha[i]);
	repeat = s->have_last && s->last_w == width && s->last_h == height && !memcmp(s->last, sha, sizeof(sha));
	n = snprintf(line, sizeof(line), "%llu\t%s\t%s\t%u\t%u\n", time, repeat ? SHOTS_PREV : name, hex, width, height);
	if (!repeat) {
		struct stat st;

		path = malloc(dlen + 1 + nlen + 1);
		if (!path)
			return -ENOMEM;
		memcpy(path, s->dir, dlen);
		path[dlen] = '/';
		memcpy(path + dlen + 1, name, nlen + 1);
		/* never over a file an earlier line may name (a DIR reused: g starts again at the next boot) */
		if (!lstat(path, &st))
			e = EEXIST;
		else
			e = errno == ENOENT ? shots_png_write(path, bgra, width, height, bytes_per_row) : errno;
		if (e) {
			free(path);
			return -e;
		}
	}
	end = lseek(s->fd, 0, SEEK_END);		/* O_APPEND writes there: a torn line is cut back off */
	errno = 0;
	w = write(s->fd, line, (size_t)n);
	if (w != n) {
		e = errno ? errno : EIO;
		if (w > 0 && end >= 0) {
			int t = ftruncate(s->fd, end);	/* if this fails too, the torn line stays */

			(void)t;
		}
		if (path)
			unlink(path);
		free(path);
		return -e;
	}
	free(path);
	memcpy(s->last, sha, sizeof(sha));
	s->last_w = width;
	s->last_h = height;
	s->have_last = 1;
	return repeat ? SHOTS_REPEAT : SHOTS_FILE;
}
