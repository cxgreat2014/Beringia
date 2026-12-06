// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * present_dump.c: the images PRESENTs show, as BMPs, inside a window of the guest's clock and at a bounded rate, so a
 * run can show what the guest drew at a given moment of its boot (BERINGIA_GPUD_PRESENT_DUMP, gpu/remote/README.md).
 *
 * The clock is the PRESENT's guest_ns (display.h). BeringiaDisplayPipe stamps it with
 * absolutetime_to_nanoseconds(mach_absolute_time()) (kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:732, :743).
 * On x86_64 XNU mach_absolute_time() is rtc_nanotime_read() (osfmk/i386/rtclock.c:485-488), nanoseconds of the TSC
 * from the base that rtc_set_timescale sets to zero (rtc_nanotime_init(0), rtclock.c:352) when rtclock_early_init
 * runs (rtclock.c:277-281), very early in i386_init (osfmk/i386/i386_init.c:916); absolutetime_to_nanoseconds is the
 * identity there (rtclock.c:524-529). So "g" in a file name is the guest's monotonic milliseconds since XNU's early
 * boot (the clock of gpud's FRAME lines' guest_ns). kern.boottime is not that zero (paths in /home/solar/w/xnu-recover):
 * the sysctl returns clock_boottime (bsd/kern/kern_time.c:279-287, osfmk/kern/clock.c:1490-1501), which
 * clock_initialize_calendar sets to the UTC time it read (clock.c:1052, :1105), not to that time less the uptime it
 * read with it (clock.c:1053), and which calendar changes move (clock.c:787, :797). A timeline built from kern.boottime
 * is later than these names by that uptime, plus any calendar change.
 *
 * Writing is synchronous: a written frame costs the present a few milliseconds (a 1280x800 frame is 4 MB). Unset, the
 * daemon holds NULL and calls nothing here.
 */
#include <errno.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "present_dump.h"

#define BMP_HEADER 54u		/* BITMAPFILEHEADER (14) + BITMAPINFOHEADER (40), as tools/viewer/viewer-dump.c */
#define DIR_MAX 4096u		/* BERINGIA_GPUD_PRESENT_DUMP's length at most */
#define NAME_MAX_LEN 96u	/* "/present-g%08llu-sid%u-seed%08x-%ux%u.bmp" is 83 bytes at its longest */
#define LOG_ERRORS 8		/* I/O errors logged; the rest only counted */

struct present_dump {
	uint64_t from_ms, to_ms;		/* [from_ms, to_ms) of guest time */
	uint64_t every_ms;			/* the least guest time between two writes */
	uint64_t max;				/* files at most */
	uint64_t written;
	bool tried;				/* last_ms is valid */
	uint64_t last_ms;			/* the guest time of the last write tried */
	unsigned long long not_bgra8, errors;	/* skipped for their geometry; failed writes */
	char dir[];
};

/* N from the environment, def when unset or empty; false when it is not a decimal number. */
static bool env_u64(const char *name, uint64_t def, uint64_t *out)
{
	const char *s = getenv(name);
	unsigned long long v;
	char *end;

	if (!s || !*s) {
		*out = def;
		return true;
	}
	if (*s < '0' || *s > '9')			/* strtoull takes a sign and spaces */
		return false;
	errno = 0;
	v = strtoull(s, &end, 10);
	if (errno || *end)
		return false;
	*out = v;
	return true;
}

/* FROM_MS-TO_MS, FROM < TO; [0, 120000) when unset or empty. */
static bool env_window(uint64_t *from, uint64_t *to)
{
	const char *s = getenv("BERINGIA_GPUD_PRESENT_DUMP_WINDOW");
	unsigned long long a, b;
	char *end;

	if (!s || !*s) {
		*from = 0;
		*to = 120000;
		return true;
	}
	if (*s < '0' || *s > '9')
		return false;
	errno = 0;
	a = strtoull(s, &end, 10);
	if (errno || *end != '-' || end[1] < '0' || end[1] > '9')
		return false;
	b = strtoull(end + 1, &end, 10);
	if (errno || *end || a >= b)
		return false;
	*from = a;
	*to = b;
	return true;
}

struct present_dump *present_dump_from_env(void)
{
	const char *dir = getenv("BERINGIA_GPUD_PRESENT_DUMP");
	uint64_t from, to, every, max;
	struct present_dump *d;
	size_t len;

	if (!dir || !*dir)
		return NULL;
	if (!env_window(&from, &to)) {
		fprintf(stderr, "present-dump: off: BERINGIA_GPUD_PRESENT_DUMP_WINDOW=%s, want FROM_MS-TO_MS with FROM < TO\n",
			getenv("BERINGIA_GPUD_PRESENT_DUMP_WINDOW"));
		return NULL;
	}
	if (!env_u64("BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS", 250, &every) ||
	    !env_u64("BERINGIA_GPUD_PRESENT_DUMP_MAX", 240, &max)) {
		fprintf(stderr, "present-dump: off: BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS and _MAX want a decimal number\n");
		return NULL;
	}
	len = strlen(dir);
	if (len > DIR_MAX) {
		fprintf(stderr, "present-dump: off: directory name of %zu bytes\n", len);
		return NULL;
	}
	if (mkdir(dir, 0755) && errno != EEXIST) {
		fprintf(stderr, "present-dump: off: %s: %s\n", dir, strerror(errno));
		return NULL;
	}
	d = calloc(1, sizeof(*d) + len + 1);
	if (!d) {
		fprintf(stderr, "present-dump: off: out of memory\n");
		return NULL;
	}
	memcpy(d->dir, dir, len + 1);
	d->from_ms = from;
	d->to_ms = to;
	d->every_ms = every;
	d->max = max;
	fprintf(stderr, "present-dump: on: %s, guest ms [%llu, %llu) (mach_absolute_time since boot), every %llu ms, "
		"at most %llu\n", d->dir, (unsigned long long)from, (unsigned long long)to, (unsigned long long)every,
		(unsigned long long)max);
	return d;
}

static void le16(unsigned char *p, unsigned int v)
{
	p[0] = (unsigned char)v;
	p[1] = (unsigned char)(v >> 8);
}

static void le32(unsigned char *p, uint32_t v)
{
	p[0] = (unsigned char)v;
	p[1] = (unsigned char)(v >> 8);
	p[2] = (unsigned char)(v >> 16);
	p[3] = (unsigned char)(v >> 24);
}

/*
 * The layout of tools/viewer/viewer-dump.c (and of the Windows-side capture), which tests/gpu/boot_ui_check.py reads:
 * 32-bpp BITMAPINFOHEADER, the bytes as they are in memory (B, G, R, A), rows bottom-up. Each row is width * 4 bytes
 * taken bytes_per_row apart, so a padded source row leaves its padding behind. 0 or an errno.
 */
static int write_bmp(const char *path, const uint8_t *px, uint32_t w, uint32_t h, uint32_t bpr)
{
	unsigned char hdr[BMP_HEADER];
	const size_t row = (size_t)w * 4;
	const uint32_t size = (uint32_t)(row * h);
	FILE *f;
	int e;

	f = fopen(path, "wb");
	if (!f)
		return errno;
	memset(hdr, 0, sizeof(hdr));
	hdr[0] = 'B';
	hdr[1] = 'M';
	le32(hdr + 2, BMP_HEADER + size);	/* file size */
	le32(hdr + 10, BMP_HEADER);		/* pixel data offset */
	le32(hdr + 14, 40);			/* BITMAPINFOHEADER */
	le32(hdr + 18, w);
	le32(hdr + 22, h);			/* positive: bottom-up */
	le16(hdr + 26, 1);			/* planes */
	le16(hdr + 28, 32);			/* bpp */
	le32(hdr + 34, size);			/* image size, uncompressed */
	if (fwrite(hdr, 1, sizeof(hdr), f) != sizeof(hdr))
		goto fail;
	for (uint32_t y = h; y-- > 0;)
		if (fwrite(px + (size_t)y * bpr, 1, row, f) != row)
			goto fail;
	return fclose(f) ? errno : 0;
fail:
	e = errno;
	fclose(f);
	return e ? e : EIO;
}

int present_dump_maybe(struct present_dump *d, uint64_t guest_ns, uint32_t sid, uint32_t seed,
		       const void *pixels, uint32_t width, uint32_t height, uint32_t bytes_per_row)
{
	char path[DIR_MAX + NAME_MAX_LEN], tmp[DIR_MAX + NAME_MAX_LEN + 4];
	uint64_t g;
	int n, e;

	if (!d)
		return 0;
	g = guest_ns / 1000000u;
	if (g < d->from_ms || g >= d->to_ms)
		return 0;
	/* Rows of fewer than width * 4 bytes are not 32-bpp; a BMP holds at most 4 GiB and 2^31 - 1 a side. */
	if (!pixels || !width || !height || (uint64_t)bytes_per_row < (uint64_t)width * 4 || width > 0x7fffffffu ||
	    height > 0x7fffffffu || (uint64_t)width * 4 * height > 0xffffffffull - BMP_HEADER) {
		if (!d->not_bgra8++)
			fprintf(stderr, "present-dump: skipped sid=%u %ux%u bytes_per_row=%u: not 32-bpp BGRA (counted, "
				"logged once)\n", sid, width, height, bytes_per_row);
		return 0;
	}
	if (d->written >= d->max)
		return 0;
	if (d->tried && (g < d->last_ms || g - d->last_ms < d->every_ms))
		return 0;
	/* A failed write takes its slot as well, so a full disk costs a try every EVERY_MS, not every frame. */
	d->tried = true;
	d->last_ms = g;
	n = snprintf(path, sizeof(path), "%s/present-g%08llu-sid%u-seed%08x-%ux%u.bmp", d->dir, (unsigned long long)g,
		     sid, seed, width, height);
	if (n < 0 || (size_t)n >= sizeof(path)) {
		e = ENAMETOOLONG;
	} else {
		snprintf(tmp, sizeof(tmp), "%s.tmp", path);	/* a file under its real name is always whole */
		e = write_bmp(tmp, pixels, width, height, bytes_per_row);
		if (!e && rename(tmp, path))
			e = errno;
		if (e)
			unlink(tmp);
	}
	if (e) {
		if (d->errors++ < LOG_ERRORS)
			fprintf(stderr, "present-dump: %s: %s\n", path, strerror(e));
		return -1;
	}
	d->written++;
	fprintf(stderr, "present-dump: g=%llu sid=%u seed=%#x file=%s\n", (unsigned long long)g, sid, seed, path);
	if (d->written == d->max)
		fprintf(stderr, "present-dump: %llu written, the most BERINGIA_GPUD_PRESENT_DUMP_MAX allows: no more\n",
			(unsigned long long)d->written);
	return 1;
}
