// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * present_dump.c: the images PRESENTs show, as lossless PNGs, inside a window of the guest's clock and at a bounded
 * rate, so a run can show what the guest drew at a given moment of its boot (BERINGIA_GPUD_PRESENT_DUMP,
 * gpu/remote/README.md). Each frame recorded is a line in DIR/frames.tsv (shots.h, clock guest_ms); one whose pixels
 * and size are the last recorded frame's is that line alone, "=prev", and no file.
 *
 * The clock is the PRESENT's guest_ns (display.h). BeringiaDisplayPipe stamps it with
 * absolutetime_to_nanoseconds(mach_absolute_time()) (native/macos/kexts/BeringiaFramebuffer/BeringiaAccelerator.cpp:732, :743).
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
 * Recording is synchronous: each frame is hashed (SHA-256 of 4 MB at 1280x800) and a new one deflated (shots.c), some
 * tens of milliseconds of that PRESENT's answer, at most once every EVERY_MS. Unset, the daemon holds NULL and calls
 * nothing here.
 */
#include <errno.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

#include "present_dump.h"
#include "shots.h"

#define DIR_MAX 4096u		/* BERINGIA_GPUD_PRESENT_DUMP's length at most */
#define NAME_LEN 96u		/* "present-g%08llu-sid%u-seed%08x-%ux%u.png" is 82 bytes at its longest */
#define LOG_ERRORS 8		/* I/O errors logged; the rest only counted */

struct present_dump {
	uint64_t from_ms, to_ms;		/* [from_ms, to_ms) of guest time */
	uint64_t every_ms;			/* the least guest time between two frames recorded */
	uint64_t max;				/* files at most */
	uint64_t written, repeated;		/* files; repeated frames' lines */
	bool tried;				/* last_ms is valid */
	uint64_t last_ms;			/* the guest time of the last frame tried */
	unsigned long long not_bgra8, errors;	/* skipped for their geometry; failed frames */
	struct shots *shots;			/* DIR/frames.tsv */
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
	d->shots = shots_open(dir, "guest_ms");
	if (!d->shots) {
		fprintf(stderr, "present-dump: off: %s/" SHOTS_TSV ": %s\n", dir, strerror(errno));
		free(d);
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

int present_dump_maybe(struct present_dump *d, uint64_t guest_ns, uint32_t sid, uint32_t seed,
		       const void *pixels, uint32_t width, uint32_t height, uint32_t bytes_per_row)
{
	char name[NAME_LEN];
	uint64_t g;
	int r;

	if (!d)
		return 0;
	g = guest_ns / 1000000u;
	if (g < d->from_ms || g >= d->to_ms)
		return 0;
	/* Rows of fewer than width * 4 bytes are not 32-bpp; a PNG holds at most 2^31 - 1 a side. */
	if (!pixels || !width || !height || (uint64_t)bytes_per_row < (uint64_t)width * 4 || width > 0x7fffffffu ||
	    height > 0x7fffffffu) {
		if (!d->not_bgra8++)
			fprintf(stderr, "present-dump: skipped sid=%u %ux%u bytes_per_row=%u: not 32-bpp BGRA (counted, "
				"logged once)\n", sid, width, height, bytes_per_row);
		return 0;
	}
	if (d->written >= d->max)
		return 0;
	if (d->tried && (g < d->last_ms || g - d->last_ms < d->every_ms))
		return 0;
	/* A failed frame takes its slot as well, so a full disk costs a try every EVERY_MS, not every frame. */
	d->tried = true;
	d->last_ms = g;
	snprintf(name, sizeof(name), "present-g%08llu-sid%u-seed%08x-%ux%u.png", (unsigned long long)g, sid, seed, width,
		 height);
	r = shots_frame(d->shots, g, name, pixels, width, height, bytes_per_row);
	if (r < 0) {
		if (d->errors++ < LOG_ERRORS)
			fprintf(stderr, "present-dump: %s/%s: %s\n", d->dir, name,
				r == -EEXIST ? "exists, not written over (DIR holds an earlier boot's dump: give each boot "
					       "its own)" : strerror(-r));
		return -1;
	}
	if (r == SHOTS_REPEAT) {
		d->repeated++;
		fprintf(stderr, "present-dump: g=%llu sid=%u seed=%#x file=" SHOTS_PREV "\n", (unsigned long long)g, sid,
			seed);
		return 2;
	}
	d->written++;
	fprintf(stderr, "present-dump: g=%llu sid=%u seed=%#x file=%s/%s\n", (unsigned long long)g, sid, seed, d->dir,
		name);
	if (d->written == d->max)
		fprintf(stderr, "present-dump: %llu written (and %llu repeated frames' lines), the most "
			"BERINGIA_GPUD_PRESENT_DUMP_MAX allows: no more\n", (unsigned long long)d->written,
			(unsigned long long)d->repeated);
	return 1;
}
