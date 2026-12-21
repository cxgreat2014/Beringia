// SPDX-License-Identifier: GPL-2.0-only
/*
 * fbperf: the hosted macOS's display measured from Linux: how many new frames macOS puts into /dev/beringia-fb each
 * second, and how long an injected key or pointer event takes to change the pixels it should change.
 *
 *   fbperf rate [--seconds N]                       new frames per second, while something else drives macOS (or idle)
 *   fbperf drag X0,Y0 X1,Y1 [--move-hz H] [--sweep S]   the same while dragging from X0,Y0 to X1,Y1 and back (a window
 *                                                   by its title bar), the pointer moved H times a second (default 120)
 *   fbperf keys NAME [--key-hz H]                   the same while tapping a key H times a second (Page Down scrolls)
 *   fbperf latency [--count N] [--gap MS] EVENT...  input-to-pixel latency, EVENT by EVENT in turn, N trials in all;
 *       EVENT is move:X,Y (watches a 64x64 box around X,Y), key:NAME or click:X,Y (watch --region, default the screen)
 *
 * Positions are framebuffer pixels from the top left. Options for all: --seconds N (10), --hz H (sampling, 240),
 * --region X,Y,W,H (what is compared; default the whole screen), --label NAME, --out DIR (append the result to
 * DIR/perf.txt and DIR/perf.jsonl), --raw (also DIR/LABEL-samples.csv: one line per sample that saw a change),
 * --min-tiles N (a frame needs N changed tiles, default 1), --cpu N (run on Linux CPU N; default the last one, away
 * from the hosted CPUs), --fb PATH and --size WxH (another source: a file another program writes frames into), --input
 * PATH (default $BERINGIA_INPUT_DEV or /dev/beringia-input), --no-flush, --timeout MS (latency, default 1000),
 * --hosted FIRST-LAST (the Linux CPUs that run the hosted CPUs: their busy share during a rate measurement, from
 * /proc/stat; a hosted CPU's thread sleeps in the host's idle wait while XNU idles, so this is XNU's own load).
 * $BERINGIA_INSTANCE=N picks instance N's devices, /dev/beringia-fbN and /dev/beringia-inputN for N >= 1
 * (docs/adr/0009-two-instances.md). A device's geometry is /sys/class/misc/NAME/geometry for /dev/NAME.
 *
 * How a frame is counted: the framebuffer is mapped read-only and looked at --hz times a
 * second on an absolute timer (240 by default, four looks per 60 Hz frame). Each look flushes the region's cache lines
 * (macOS writes them through an uncached mapping, ours is write-back: native/linux/host/fb.c) and compares the region with the look
 * before, a row of 32x32 tiles at a time. Three counts come out of it, none exact, because macOS gives no frame
 * boundaries and its stores into the uncached framebuffer take milliseconds (6-13 ms for a 2.5 MB frame):
 *   frames     looks that saw a change. A frame still being written when it is looked at shows in two or more looks,
 *              so this overcounts slow frames.
 *   updates    runs of consecutive changed looks, counted once. Correct only with an unchanged look between frames:
 *              when frames are written back to back (40-60 a second at those store times) they merge, so this
 *              undercounts near the goal.
 *   estimated  updates, plus a new frame wherever a look changes more than 2 pixel rows that already changed in the
 *              run: a frame writes each row it changes once (top to bottom or in any order), so rows changing again
 *              are the next frame (the row being written as a look passes shows in both looks, hence the margin). It
 *              miscounts a frame written in two passes over the same rows (twice) and frames that change disjoint or
 *              nearly disjoint rows back to back (once). Checked against generated frames (docs/usage/display.md).
 * Each comes per second (median and percentiles over the one-second windows of the run), with the gaps between
 * changed looks and the share of the region that changed. "Big" frames changed more than 16 tiles: a pointer move
 * alone (the cursor) changes fewer.
 *
 * Latency: before each trial the watched region is taken as it is; the event is written to the input device, and the
 * region is compared again and again (every 0.2 ms for a small box, as fast as it can be read for a large one) until a
 * tile changes or the timeout passes. The latency is the time from the write to the end of the look that saw the
 * change. Trials are spaced by --gap (default 300 ms) plus a random part of a 60 Hz frame, so that they fall at every
 * phase of macOS's frame clock. A key is released 30 ms after it is pressed, a click 30 ms after the press.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <getopt.h>
#include <math.h>
#include <sched.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#if defined(__x86_64__)
#include <cpuid.h>
#endif

#define DEFAULT_FB	"/dev/beringia-fb"		/* instance N >= 1: with N appended */
#define DEFAULT_INPUT	"/dev/beringia-input"
#define TILE		32
#define BIG_TILES	16	/* a frame that changed more tiles than this is more than a moving cursor */
#define MAX_EVENTS	16
#define KEEP		0xffffffffu

enum { CMD_RATE, CMD_DRAG, CMD_KEYS, CMD_LATENCY };
static const char *const cmd_names[] = { "rate", "drag", "keys", "latency" };

struct region {
	unsigned int x, y, w, h;
};

static struct {
	int cmd;
	const char *fb, *input, *out, *label;
	unsigned int w, h;		/* --size */
	double seconds, hz, move_hz, key_hz, sweep;
	unsigned int count, gap_ms, timeout_ms, min_tiles;
	int cpu, hosted_first, hosted_last;
	bool raw, no_flush, have_region;
	struct region region;
	char **args;
	int nargs;
} opt = {
	.seconds = 10, .hz = 240, .move_hz = 120, .key_hz = 8, .sweep = 2,
	.count = 40, .gap_ms = 300, .timeout_ms = 1000, .min_tiles = 1, .cpu = -1, .hosted_first = -1,
	.hosted_last = -1,
};

static char *cmdline;		/* the arguments as given, for the record */

__attribute__((format(printf, 1, 2), noreturn)) static void die(const char *fmt, ...);

static uint64_t now_ns(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static void sleep_until(uint64_t t)
{
	struct timespec ts = { .tv_sec = (time_t)(t / 1000000000ull), .tv_nsec = (long)(t % 1000000000ull) };

	while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL) == EINTR)
		;
}

static void sleep_ms(double ms)
{
	sleep_until(now_ns() + (uint64_t)(ms * 1e6));
}

/* ---- input: the 32-byte records of /dev/beringia-input (struct bh_input_event, native/linux/host/include/beringia/host.h;
 * native/include/beringia/abi.h's struct beringia_input_event, which `beringia input` writes) */

static int input_fd = -1;
static bool button_held;
static int held_key = -1;

struct record {
	uint32_t type, code;
	int32_t x, y;
	uint32_t buttons, down;
	uint64_t timestamp;
};
_Static_assert(sizeof(struct record) == 32, "struct bh_input_event is 32 bytes");

static void send_record(uint32_t type, uint32_t code, int32_t x, int32_t y, uint32_t buttons, uint32_t down)
{
	struct record r = { type, code, x, y, buttons, down, 0 };

	if (input_fd < 0)
		die("no input device open");
	if (write(input_fd, &r, sizeof(r)) != (ssize_t)sizeof(r))
		die("writing to the input device: %s", strerror(errno));
}

static unsigned int fb_w, fb_h;

/* A pixel position as the absolute pointer's 0..32767, the way tests/e2e and `beringia input` turn fractions into it. */
static int32_t abs_x(double px)
{
	double v = px / fb_w * 32767.0;

	return (int32_t)(v < 0 ? 0 : v > 32767 ? 32767 : lround(v));
}

static int32_t abs_y(double py)
{
	double v = py / fb_h * 32767.0;

	return (int32_t)(v < 0 ? 0 : v > 32767 ? 32767 : lround(v));
}

static void pointer_move(double px, double py)
{
	send_record(2, 0, abs_x(px), abs_y(py), KEEP, 0);
}

static void pointer_buttons(uint32_t mask)
{
	send_record(2, 0, -1, -1, mask, 0);
	button_held = mask != 0;
}

static void key(int usage, bool down)
{
	send_record(1, (uint32_t)usage, 0, 0, 0, down);
	held_key = down ? usage : -1;
}

/* What a held key or button would do after a crash or ^C: let go of it. */
static void release_inputs(void)
{
	struct record r;

	if (input_fd < 0)
		return;
	if (button_held) {
		r = (struct record){ 2, 0, -1, -1, 0, 0, 0 };
		if (write(input_fd, &r, sizeof(r)) < 0)
			return;
		button_held = false;
	}
	if (held_key >= 0) {
		r = (struct record){ 1, (uint32_t)held_key, 0, 0, 0, 0, 0 };
		if (write(input_fd, &r, sizeof(r)) < 0)
			return;
		held_key = -1;
	}
}

static const struct {
	const char *name;
	int usage;
} key_names[] = {
	{ "return", 0x28 }, { "enter", 0x28 }, { "escape", 0x29 }, { "esc", 0x29 }, { "backspace", 0x2a },
	{ "tab", 0x2b }, { "space", 0x2c }, { "minus", 0x2d }, { "equal", 0x2e }, { "pageup", 0x4b },
	{ "home", 0x4a }, { "delete", 0x4c }, { "end", 0x4d }, { "pagedown", 0x4e }, { "right", 0x4f },
	{ "left", 0x50 }, { "down", 0x51 }, { "up", 0x52 }, { "ctrl", 0xe0 }, { "shift", 0xe1 }, { "alt", 0xe2 },
	{ "option", 0xe2 }, { "cmd", 0xe3 }, { "command", 0xe3 },
};

static int key_usage(const char *name)
{
	size_t i;

	if (name[0] && !name[1]) {
		if (name[0] >= 'a' && name[0] <= 'z')
			return 0x04 + name[0] - 'a';
		if (name[0] >= '1' && name[0] <= '9')
			return 0x1e + name[0] - '1';
		if (name[0] == '0')
			return 0x27;
	}
	for (i = 0; i < sizeof(key_names) / sizeof(key_names[0]); i++)
		if (!strcasecmp(name, key_names[i].name))
			return key_names[i].usage;
	die("no key named %s (a-z, 0-9, return, escape, space, pagedown, pageup, up, down, left, right, ...)", name);
}

/* ---- the framebuffer, mapped read-only */

static struct {
	int fd;
	const uint8_t *map;
	size_t maplen, len;
	unsigned int stride;
	bool flush;
	uint8_t *prev;		/* the last look, w * 4 bytes a row */
	unsigned int pitch;
} src;

static sigjmp_buf bus_jmp;
static volatile sig_atomic_t in_map, stop_requested;

static void on_sigbus(int sig)
{
	if (in_map)
		siglongjmp(bus_jmp, 1);
	signal(sig, SIG_DFL);
	raise(sig);
}

static void on_stop(int sig)
{
	(void)sig;
	stop_requested = 1;
}

__attribute__((format(printf, 1, 2), noreturn)) static void die(const char *fmt, ...)
{
	va_list ap;

	release_inputs();
	va_start(ap, fmt);
	fprintf(stderr, "fbperf: ");
	vfprintf(stderr, fmt, ap);
	fprintf(stderr, "\n");
	va_end(ap);
	exit(1);
}

static bool have_clflushopt;

static void flush_lines(const void *p, size_t len)
{
#if defined(__x86_64__)
	const char *c = (const char *)((uintptr_t)p & ~(uintptr_t)63), *end = (const char *)p + len;

	if (have_clflushopt)
		for (; c < end; c += 64)
			__asm__ volatile("clflushopt %0" : "+m"(*(volatile char *)c));
	else
		for (; c < end; c += 64)
			__asm__ volatile("clflush %0" : "+m"(*(volatile char *)c));
	__asm__ volatile("mfence" ::: "memory");
#else
	(void)p;
	(void)len;
#endif
}

static void open_fb(void)
{
	struct stat st;
	char fmt[32];
	FILE *f;

	if (opt.w) {
		fb_w = opt.w;
		fb_h = opt.h;
		src.stride = opt.w * 4;
	} else {
		char geometry[128];
		const char *env_geo = getenv("BERINGIA_FB_GEOMETRY");

		if (env_geo && env_geo[0]) {
			snprintf(geometry, sizeof(geometry), "%s", env_geo);
		} else {
			const char *n = getenv("BERINGIA_INSTANCE");
			if (!n || !n[0])
				n = "0";
			snprintf(geometry, sizeof(geometry), "/sys/class/beringia/beringia%s-fb/geometry", n);
		}
		f = fopen(geometry, "r");
		if (!f)
			die("no geometry (%s): is the framebuffer published? For a plain file give --size WxH", geometry);
		if (fscanf(f, "%u %u %u %31s", &fb_w, &fb_h, &src.stride, fmt) != 4 || strcmp(fmt, "xrgb8888"))
			die("cannot use the geometry in %s", geometry);
		fclose(f);
	}
	if (!fb_w || !fb_h || fb_w > 8192 || fb_h > 8192 || src.stride < fb_w * 4)
		die("bad geometry %ux%u (stride %u)", fb_w, fb_h, src.stride);
	src.len = (size_t)src.stride * fb_h;
	src.fd = open(opt.fb, O_RDONLY | O_CLOEXEC);
	if (src.fd < 0)
		die("cannot open %s: %s%s", opt.fb, strerror(errno), errno == EACCES ? " (the device is root-only)" : "");
	if (fstat(src.fd, &st) == 0 && S_ISREG(st.st_mode) && (size_t)st.st_size < src.len)
		die("%s is smaller than the geometry says", opt.fb);
	src.maplen = (src.len + 4095) & ~(size_t)4095;
	src.map = mmap(NULL, src.maplen, PROT_READ, MAP_SHARED, src.fd, 0);
	if (src.map == MAP_FAILED)
		die("cannot map %s: %s (beringia_host.ko older than the mapping?)", opt.fb, strerror(errno));
	src.flush = !opt.no_flush;
	src.pitch = fb_w * 4;
	src.prev = calloc(fb_h, src.pitch);
	if (!src.prev)
		die("out of memory");
#if defined(__x86_64__)
	{
		unsigned int a, b, c, d;

		have_clflushopt = __get_cpuid_count(7, 0, &a, &b, &c, &d) && (b & (1u << 23));
	}
#endif
	signal(SIGBUS, on_sigbus);
}

static void clip(struct region *r)
{
	if (r->x >= fb_w || r->y >= fb_h)
		die("region %u,%u,%u,%u is off the %ux%u screen", r->x, r->y, r->w, r->h, fb_w, fb_h);
	/* subtract, not add: a huge W or H must not wrap around */
	if (!r->w || r->w > fb_w - r->x)
		r->w = fb_w - r->x;
	if (!r->h || r->h > fb_h - r->y)
		r->h = fb_h - r->y;
}

static unsigned int region_tiles(const struct region *r)
{
	return ((r->w + TILE - 1) / TILE) * ((r->h + TILE - 1) / TILE);
}

static void flush_region(const struct region *r)
{
	unsigned int y;

	if (!src.flush)
		return;
	if (r->x == 0 && r->w == fb_w) {
		flush_lines(src.map + (size_t)r->y * src.stride, (size_t)r->h * src.stride);
		return;
	}
	for (y = r->y; y < r->y + r->h; y++)
		flush_lines(src.map + (size_t)y * src.stride + (size_t)r->x * 4, (size_t)r->w * 4);
}

/*
 * One look at the region: compares it with the last look a row of tiles at a time, takes the changed rows into prev and
 * returns how many tiles changed (the tiles are aligned to the region's corner). -1 when the framebuffer went away.
 * With rows, also marks each of the region's pixel rows 1 if it changed, else 0.
 */
static int look(const struct region *r, uint8_t *rows)
{
	static uint8_t *row;
	static unsigned int row_cap;
	unsigned int cols = (r->w + TILE - 1) / TILE, ty, tx, y, y0, y1, left, n = 0;
	size_t off = (size_t)r->x * 4, len = (size_t)r->w * 4;

	if (cols > row_cap) {
		free(row);
		row = malloc(cols);
		row_cap = cols;
		if (!row)
			die("out of memory");
	}
	if (sigsetjmp(bus_jmp, 1)) {
		in_map = 0;
		return -1;
	}
	in_map = 1;
	flush_region(r);
	for (ty = 0; ty * TILE < r->h; ty++) {
		y0 = r->y + ty * TILE;
		y1 = y0 + TILE < r->y + r->h ? y0 + TILE : r->y + r->h;
		memset(row, 0, cols);
		left = cols;
		for (y = y0; y < y1; y++) {
			const uint8_t *a = src.map + (size_t)y * src.stride + off;
			uint8_t *p = src.prev + (size_t)y * src.pitch + off;

			if (rows)
				rows[y - r->y] = 0;
			if (!memcmp(a, p, len))
				continue;
			if (rows)
				rows[y - r->y] = 1;
			for (tx = 0; tx < cols && left; tx++) {
				size_t x0 = (size_t)tx * TILE * 4, l = x0 + TILE * 4 <= len ? TILE * 4 : len - x0;

				if (!row[tx] && memcmp(a + x0, p + x0, l)) {
					row[tx] = 1;
					left--;
				}
			}
			memcpy(p, a, len);
		}
		n += cols - left;
	}
	in_map = 0;
	return (int)n;
}

/* Take the region as it is now, without counting it. */
static void settle(const struct region *r)
{
	if (look(r, NULL) < 0)
		die("the framebuffer went away (SIGBUS on its mapping)");
}

/* ---- statistics */

static int cmp_double(const void *a, const void *b)
{
	double x = *(const double *)a, y = *(const double *)b;

	return x < y ? -1 : x > y;
}

/* Nearest-rank percentile of a sorted array. */
static double pct(const double *v, size_t n, double q)
{
	size_t i;

	if (!n)
		return NAN;
	i = (size_t)ceil(q * (double)n);
	return v[i ? i - 1 : 0];
}

struct dist {
	size_t n;
	double median, p10, p90, p99, min, max, mean;
};

static struct dist describe(double *v, size_t n)
{
	struct dist d = { .n = n };
	double sum = 0;
	size_t i;

	if (!n) {
		d.median = d.p10 = d.p90 = d.p99 = d.min = d.max = d.mean = NAN;
		return d;
	}
	qsort(v, n, sizeof(*v), cmp_double);
	for (i = 0; i < n; i++)
		sum += v[i];
	d.mean = sum / n;
	d.median = pct(v, n, 0.5);
	d.p10 = pct(v, n, 0.1);
	d.p90 = pct(v, n, 0.9);
	d.p99 = pct(v, n, 0.99);
	d.min = v[0];
	d.max = v[n - 1];
	return d;
}

/* JSON has no NaN: an empty distribution's numbers are null. */
static void jnum(FILE *f, const char *key, double v, const char *sep)
{
	if (isnan(v))
		fprintf(f, "\"%s\":null%s", key, sep);
	else
		fprintf(f, "\"%s\":%.3f%s", key, v, sep);
}

static void jdist(FILE *f, const char *key, const struct dist *d, const char *sep)
{
	fprintf(f, "\"%s\":{\"n\":%zu,", key, d->n);
	jnum(f, "median", d->median, ",");
	jnum(f, "p10", d->p10, ",");
	jnum(f, "p90", d->p90, ",");
	jnum(f, "p99", d->p99, ",");
	jnum(f, "min", d->min, ",");
	jnum(f, "max", d->max, ",");
	jnum(f, "mean", d->mean, "");
	fprintf(f, "}%s", sep);
}

static void jstr(FILE *f, const char *key, const char *s, const char *sep)
{
	fprintf(f, "\"%s\":\"", key);
	for (; *s; s++) {
		if (*s == '"' || *s == '\\')
			fprintf(f, "\\%c", *s);
		else if ((unsigned char)*s < 0x20)
			fprintf(f, "\\u%04x", *s);
		else
			fputc(*s, f);
	}
	fprintf(f, "\"%s", sep);
}

static char stamp[32];

static FILE *open_out(const char *name, const char *mode)
{
	char path[4096];
	FILE *f;

	if (!opt.out)
		return NULL;
	if (mkdir(opt.out, 0755) && errno != EEXIST)
		die("cannot make %s: %s", opt.out, strerror(errno));
	snprintf(path, sizeof(path), "%s/%s", opt.out, name);
	f = fopen(path, mode);
	if (!f)
		die("cannot write %s: %s", path, strerror(errno));
	return f;
}

/* ---- how busy the hosted CPUs are: /proc/stat's per-CPU times */

#define MAX_CPUS	256

struct cpustat {
	unsigned long long busy, total;
};

static void read_cpustat(struct cpustat *cs)
{
	char line[512];
	FILE *f = fopen("/proc/stat", "r");

	memset(cs, 0, MAX_CPUS * sizeof(*cs));
	if (!f)
		return;
	while (fgets(line, sizeof(line), f)) {
		unsigned long long v[10] = { 0 };
		int cpu, n;

		if (strncmp(line, "cpu", 3) || line[3] < '0' || line[3] > '9')
			continue;
		n = sscanf(line + 3, "%d %llu %llu %llu %llu %llu %llu %llu %llu", &cpu, &v[0], &v[1], &v[2], &v[3],
			   &v[4], &v[5], &v[6], &v[7]);
		if (n < 5 || cpu < 0 || cpu >= MAX_CPUS)
			continue;
		/* user nice system idle iowait irq softirq steal: idle and iowait are not busy */
		cs[cpu].total = v[0] + v[1] + v[2] + v[3] + v[4] + v[5] + v[6] + v[7];
		cs[cpu].busy = cs[cpu].total - v[3] - v[4];
	}
	fclose(f);
}

/* The busy share of each hosted CPU between two readings, into busy[]; returns how many (0 without --hosted). */
static int hosted_busy(const struct cpustat *a, const struct cpustat *b, double *busy, double *mean)
{
	int c, n = 0;
	double sum = 0;

	for (c = opt.hosted_first; c >= 0 && c <= opt.hosted_last && c < MAX_CPUS; c++) {
		unsigned long long t = b[c].total - a[c].total, u = b[c].busy - a[c].busy;

		busy[n] = t ? 100.0 * (double)u / (double)t : 0.0;
		sum += busy[n++];
	}
	*mean = n ? sum / n : NAN;
	return n;
}

/* ---- the frame rate, with or without something driving macOS meanwhile */

struct sample {
	uint64_t t;		/* the start of the look, ns from the start of the measurement */
	uint32_t tiles;
	bool run_start;		/* the look before saw no change: a new update */
	bool est_start;		/* a new frame by the row estimate: run_start, or a row of the run changed again */
};

/* What drag and keys do between looks: send the next input when it is due. */
struct driver {
	double x0, y0, x1, y1;	/* drag */
	int usage;		/* keys */
	uint64_t period, next, up_at;
	uint64_t sent;
};

static void drive(int cmd, struct driver *d, uint64_t t)
{
	if (cmd == CMD_DRAG && t >= d->next) {
		double phase = fmod((double)t / 1e9, opt.sweep) / opt.sweep;
		double u = phase < 0.5 ? 2 * phase : 2 - 2 * phase;

		pointer_move(d->x0 + (d->x1 - d->x0) * u, d->y0 + (d->y1 - d->y0) * u);
		d->sent++;
		d->next += d->period;
		if (d->next < t)
			d->next = t + d->period;
	} else if (cmd == CMD_KEYS) {
		if (d->up_at && t >= d->up_at) {
			key(d->usage, false);
			d->up_at = 0;
		}
		if (t >= d->next) {
			key(d->usage, true);
			d->sent++;
			d->up_at = t + (d->period / 2 < 30000000ull ? d->period / 2 : 30000000ull);
			d->next += d->period;
			if (d->next < t)
				d->next = t + d->period;
		}
	}
}

static void parse_point(const char *s, double *x, double *y)
{
	char *e;

	*x = strtod(s, &e);
	if (e == s || (*e != ',' && *e != ':'))
		die("not a position X,Y: %s", s);
	s = e + 1;
	*y = strtod(s, &e);
	if (e == s || *e)
		die("not a position X,Y: %s", s);
}

static int run_rate(void)
{
	struct region r = opt.have_region ? opt.region : (struct region){ 0, 0, 0, 0 };
	struct driver d = { 0 };
	struct sample *s;
	size_t ns = 0, cap, i, nfr = 0, nup = 0, nest = 0, nbig = 0, nwin, nint = 0;
	uint64_t period = (uint64_t)(1e9 / opt.hz), t0, end, deadline, busy = 0, looks = 0, overruns = 0, t;
	double *win, *bigwin, *estwin, *gaps, tiles_sum = 0, dur;
	struct dist fps, bigfps, estfps, gap, cost;
	bool last_changed = false;
	uint8_t *rows, *seen;	/* the rows this look changed; the rows changed since the last unchanged look */
	unsigned int tiles = 0;
	static struct cpustat cs0[MAX_CPUS], cs1[MAX_CPUS];
	double busy_pct[MAX_CPUS], busy_mean = NAN;
	int nbusy, bi;
	char busytext[1024] = "";
	FILE *f;

	clip(&r);
	tiles = region_tiles(&r);
	if (opt.cmd == CMD_DRAG) {
		if (opt.nargs != 2)
			die("drag wants X0,Y0 X1,Y1");
		parse_point(opt.args[0], &d.x0, &d.y0);
		parse_point(opt.args[1], &d.x1, &d.y1);
		d.period = (uint64_t)(1e9 / opt.move_hz);
		pointer_move(d.x0, d.y0);
		sleep_ms(150);
		pointer_buttons(1);
		sleep_ms(150);
	} else if (opt.cmd == CMD_KEYS) {
		if (opt.nargs != 1)
			die("keys wants a key name");
		d.usage = key_usage(opt.args[0]);
		d.period = (uint64_t)(1e9 / opt.key_hz);
	} else if (opt.nargs) {
		die("rate takes no arguments");
	}
	cap = (size_t)(opt.seconds * opt.hz) + 16;
	s = malloc(cap * sizeof(*s));
	rows = calloc(r.h, 1);
	seen = calloc(r.h, 1);
	if (!s || !rows || !seen)
		die("out of memory");
	settle(&r);
	read_cpustat(cs0);
	t0 = now_ns();
	end = t0 + (uint64_t)(opt.seconds * 1e9);
	deadline = t0;
	while (!stop_requested) {
		uint64_t a = now_ns(), b;
		int n;

		if (a >= end)
			break;
		n = look(&r, rows);
		b = now_ns();
		if (n < 0) {
			release_inputs();
			die("the framebuffer went away (SIGBUS on its mapping)");
		}
		busy += b - a;
		looks++;
		if ((unsigned int)n >= opt.min_tiles) {
			/*
			 * The row estimate: a frame writes each row it changes once, so rows that changed already since
			 * the last unchanged look belong to the next frame. Frames written back to back, with no
			 * unchanged look between them (slow uncached stores), then still count apart. The row being
			 * written when a look passes it shows in both looks, so a new frame takes more than 2 such rows.
			 */
			unsigned int y, repeated = 0;
			bool again;

			for (y = 0; y < r.h; y++)
				repeated += rows[y] & seen[y];
			again = last_changed && repeated > 2;
			/* after a new frame only the repeated rows are surely its own: the rest of the look may be the
			 * last rows of the frame before, which the new one will write again */
			for (y = 0; y < r.h; y++)
				seen[y] = !last_changed ? rows[y] : again ? (rows[y] & seen[y]) : (seen[y] | rows[y]);
			if (ns < cap) {
				s[ns].t = a - t0;
				s[ns].tiles = (uint32_t)n;
				s[ns].run_start = !last_changed;
				s[ns].est_start = !last_changed || again;
				ns++;
			}
			last_changed = true;
		} else {
			last_changed = false;
		}
		if (opt.cmd != CMD_RATE)
			drive(opt.cmd, &d, b - t0);
		deadline += period;
		t = now_ns();
		if (t >= deadline) {
			overruns++;
			deadline = t;
		} else {
			sleep_until(deadline);
		}
	}
	t = now_ns();
	read_cpustat(cs1);
	nbusy = hosted_busy(cs0, cs1, busy_pct, &busy_mean);
	for (bi = 0; bi < nbusy; bi++)
		snprintf(busytext + strlen(busytext), sizeof(busytext) - strlen(busytext), "%s%.0f", bi ? " " : "",
			 busy_pct[bi]);
	if (opt.cmd == CMD_DRAG) {
		pointer_move(d.x0, d.y0);
		sleep_ms(150);
		pointer_buttons(0);
	} else if (opt.cmd == CMD_KEYS && held_key >= 0) {
		key(d.usage, false);
	}
	dur = (double)(t - t0) / 1e9;

	/* frames per one-second window, and the gaps between frames */
	nwin = (size_t)dur;
	if (!nwin)
		nwin = 1;
	win = calloc(nwin, sizeof(*win));
	bigwin = calloc(nwin, sizeof(*bigwin));
	estwin = calloc(nwin, sizeof(*estwin));
	gaps = malloc((ns ? ns : 1) * sizeof(*gaps));
	if (!win || !bigwin || !estwin || !gaps)
		die("out of memory");
	for (i = 0; i < ns; i++) {
		size_t w = (size_t)(s[i].t / 1000000000ull);

		nfr++;
		tiles_sum += s[i].tiles;
		if (s[i].run_start)
			nup++;
		if (s[i].est_start)
			nest++;
		if (s[i].tiles > BIG_TILES)
			nbig++;
		if (w < nwin) {
			win[w]++;
			if (s[i].tiles > BIG_TILES)
				bigwin[w]++;
			if (s[i].est_start)
				estwin[w]++;
		}
		if (i)
			gaps[nint++] = (double)(s[i].t - s[i - 1].t) / 1e6;
	}
	fps = describe(win, nwin);
	bigfps = describe(bigwin, nwin);
	estfps = describe(estwin, nwin);
	gap = describe(gaps, nint);
	{
		double c = looks ? (double)busy / looks / 1e6 : NAN;

		cost = (struct dist){ .n = looks, .mean = c };
	}

	printf("%s %s: %ux%u region %u,%u,%u,%u, %.1f s, %llu looks (%.0f/s, %.2f ms each, %llu late)\n",
	       opt.label, cmd_names[opt.cmd], fb_w, fb_h, r.x, r.y, r.w, r.h, dur, (unsigned long long)looks,
	       looks / dur, cost.mean, (unsigned long long)overruns);
	printf("  frames %zu (%.1f/s), per second: median %.0f, p10 %.0f, p90 %.0f, min %.0f, max %.0f\n",
	       nfr, nfr / dur, fps.median, fps.p10, fps.p90, fps.min, fps.max);
	printf("  updates %zu (%.1f/s); estimated frames %zu (%.1f/s, per second median %.0f); big frames (>%d tiles) "
	       "%zu, per second median %.0f\n", nup, nup / dur, nest, nest / dur, estfps.median, BIG_TILES, nbig,
	       bigfps.median);
	printf("  gap between frames: median %.1f ms, p90 %.1f, p99 %.1f, max %.1f; changed %.1f%% of the region a frame\n",
	       gap.median, gap.p90, gap.p99, gap.max, nfr ? 100.0 * tiles_sum / nfr / tiles : 0.0);
	if (opt.cmd != CMD_RATE)
		printf("  inputs sent: %llu\n", (unsigned long long)d.sent);
	if (nbusy)
		printf("  hosted CPUs %d-%d busy: %s %% (mean %.0f %%)\n", opt.hosted_first, opt.hosted_last, busytext,
		       busy_mean);

	if ((f = open_out("perf.txt", "a"))) {
		fprintf(f, "%s %s %s: %ux%u, %.1f s, frames %.1f/s (per-second median %.0f, p10 %.0f, p90 %.0f), "
			"updates %.1f/s, estimated %.1f/s, big %.1f/s, gap median %.1f ms p90 %.1f p99 %.1f, %.1f%% changed, "
			"looks %.0f/s %.2f ms, %llu late, inputs %llu%s%s%s\n",
			stamp, opt.label, cmd_names[opt.cmd], fb_w, fb_h, dur, nfr / dur, fps.median, fps.p10, fps.p90,
			nup / dur, nest / dur, nbig / dur, gap.median, gap.p90, gap.p99, nfr ? 100.0 * tiles_sum / nfr / tiles : 0.0,
			looks / dur, cost.mean, (unsigned long long)overruns, (unsigned long long)d.sent,
			nbusy ? ", hosted CPUs busy " : "", busytext, nbusy ? " %" : "");
		fclose(f);
	}
	if ((f = open_out("perf.jsonl", "a"))) {
		fprintf(f, "{");
		jstr(f, "time", stamp, ",");
		jstr(f, "label", opt.label, ",");
		jstr(f, "mode", cmd_names[opt.cmd], ",");
		jstr(f, "args", cmdline, ",");
		fprintf(f, "\"width\":%u,\"height\":%u,\"region\":[%u,%u,%u,%u],\"tiles\":%u,", fb_w, fb_h, r.x, r.y,
			r.w, r.h, tiles);
		jnum(f, "seconds", dur, ",");
		jnum(f, "hz", opt.hz, ",");
		fprintf(f, "\"looks\":%llu,\"late\":%llu,", (unsigned long long)looks, (unsigned long long)overruns);
		jnum(f, "look_ms", cost.mean, ",");
		fprintf(f, "\"frames\":%zu,\"updates\":%zu,\"estimated\":%zu,\"big_frames\":%zu,", nfr, nup, nest,
			nbig);
		jnum(f, "fps", nfr / dur, ",");
		jnum(f, "ups", nup / dur, ",");
		jnum(f, "est_fps", nest / dur, ",");
		jnum(f, "big_fps", nbig / dur, ",");
		jdist(f, "fps_per_second", &fps, ",");
		jdist(f, "big_fps_per_second", &bigfps, ",");
		jdist(f, "est_fps_per_second", &estfps, ",");
		jdist(f, "gap_ms", &gap, ",");
		jnum(f, "changed_pct", nfr ? 100.0 * tiles_sum / nfr / tiles : 0.0, ",");
		fprintf(f, "\"hosted_busy_pct\":[");
		for (bi = 0; bi < nbusy; bi++)
			fprintf(f, "%s%.1f", bi ? "," : "", busy_pct[bi]);
		fprintf(f, "],");
		jnum(f, "hosted_busy_mean_pct", busy_mean, ",");
		fprintf(f, "\"inputs\":%llu}\n", (unsigned long long)d.sent);
		fclose(f);
	}
	if (opt.raw) {
		char name[256];

		snprintf(name, sizeof(name), "%s-samples.csv", opt.label);
		if ((f = open_out(name, "w"))) {
			fprintf(f, "ms,tiles,update,estimated\n");
			for (i = 0; i < ns; i++)
				fprintf(f, "%.3f,%u,%d,%d\n", s[i].t / 1e6, s[i].tiles, s[i].run_start, s[i].est_start);
			fclose(f);
		}
	}
	free(s);
	free(rows);
	free(seen);
	free(win);
	free(bigwin);
	free(estwin);
	free(gaps);
	return 0;
}

/* ---- input-to-pixel latency */

struct event {
	char kind;		/* 'm' move, 'k' key, 'c' click */
	double x, y;
	int usage;
	const char *text;
};

static int run_latency(void)
{
	struct event ev[MAX_EVENTS];
	double *ms;
	size_t nok = 0, ntimeout = 0, i;
	unsigned int nev = 0, a;
	struct dist d;
	double poll_sum = 0;
	uint64_t polls = 0;
	FILE *f;
	char evtext[512] = "";

	if (!opt.nargs)
		die("latency wants events: move:X,Y key:NAME click:X,Y");
	for (a = 0; a < (unsigned int)opt.nargs; a++) {
		const char *s = opt.args[a];

		if (nev == MAX_EVENTS)
			die("at most %d events", MAX_EVENTS);
		ev[nev].text = s;
		if (!strncmp(s, "move:", 5)) {
			ev[nev].kind = 'm';
			parse_point(s + 5, &ev[nev].x, &ev[nev].y);
		} else if (!strncmp(s, "click:", 6)) {
			ev[nev].kind = 'c';
			parse_point(s + 6, &ev[nev].x, &ev[nev].y);
		} else if (!strncmp(s, "key:", 4)) {
			ev[nev].kind = 'k';
			ev[nev].usage = key_usage(s + 4);
		} else {
			die("not an event: %s (move:X,Y key:NAME click:X,Y)", s);
		}
		snprintf(evtext + strlen(evtext), sizeof(evtext) - strlen(evtext), "%s%s", a ? " " : "", s);
		nev++;
	}
	ms = malloc(opt.count * sizeof(*ms));
	if (!ms)
		die("out of memory");
	srand((unsigned int)now_ns());
	for (i = 0; i < opt.count && !stop_requested; i++) {
		struct event *e = &ev[i % nev];
		struct region r;
		uint64_t t0, t, limit, release = 0;
		bool seen = false;

		if (e->kind == 'm' && !opt.have_region) {
			/* the cursor is drawn below and to the right of its hot spot; a box around it */
			r.x = e->x > 16 ? (unsigned int)e->x - 16 : 0;
			r.y = e->y > 16 ? (unsigned int)e->y - 16 : 0;
			r.w = r.h = 64;
		} else if (opt.have_region) {
			r = opt.region;
		} else {
			r = (struct region){ 0, 0, 0, 0 };
		}
		clip(&r);
		if (e->kind == 'c') {
			pointer_move(e->x, e->y);
			sleep_ms(100);
		}
		settle(&r);
		t0 = now_ns();
		if (e->kind == 'm') {
			pointer_move(e->x, e->y);
		} else if (e->kind == 'k') {
			key(e->usage, true);
			release = t0 + 30000000ull;
		} else {
			pointer_buttons(1);
			release = t0 + 30000000ull;
		}
		limit = t0 + (uint64_t)opt.timeout_ms * 1000000ull;
		for (;;) {
			uint64_t a0 = now_ns();
			int n = look(&r, NULL);

			t = now_ns();
			if (n < 0)
				die("the framebuffer went away (SIGBUS on its mapping)");
			polls++;
			poll_sum += (double)(t - a0) / 1e6;
			if (release && t >= release) {
				if (e->kind == 'k')
					key(e->usage, false);
				else
					pointer_buttons(0);
				release = 0;
			}
			if (n > 0) {
				seen = true;
				break;
			}
			if (t >= limit || stop_requested)
				break;
			if (r.w * r.h <= 256 * 256)
				sleep_until(t + 200000ull);
		}
		if (release) {
			sleep_until(release);
			if (e->kind == 'k')
				key(e->usage, false);
			else
				pointer_buttons(0);
		}
		if (seen) {
			ms[nok++] = (double)(t - t0) / 1e6;
			printf("  %3zu %-24s %7.2f ms\n", i + 1, e->text, (double)(t - t0) / 1e6);
		} else {
			ntimeout++;
			printf("  %3zu %-24s no change in %u ms\n", i + 1, e->text, opt.timeout_ms);
		}
		fflush(stdout);
		/* the next trial at a random phase of a 60 Hz frame */
		sleep_ms(opt.gap_ms + (double)rand() / RAND_MAX * 16.667);
	}
	d = describe(ms, nok);
	printf("%s latency (%s): %zu trials, %zu changed, %zu timed out (%u ms); median %.1f ms, p90 %.1f, p99 %.1f, "
	       "min %.1f, max %.1f; a look took %.3f ms\n", opt.label, evtext, nok + ntimeout, nok, ntimeout,
	       opt.timeout_ms, d.median, d.p90, d.p99, d.min, d.max, polls ? poll_sum / polls : 0.0);
	if ((f = open_out("perf.txt", "a"))) {
		fprintf(f, "%s %s latency (%s): %zu trials, %zu timed out, median %.1f ms, p90 %.1f, p99 %.1f, "
			"min %.1f, max %.1f; look %.3f ms\n", stamp, opt.label, evtext, nok + ntimeout, ntimeout,
			d.median, d.p90, d.p99, d.min, d.max, polls ? poll_sum / polls : 0.0);
		fclose(f);
	}
	if ((f = open_out("perf.jsonl", "a"))) {
		fprintf(f, "{");
		jstr(f, "time", stamp, ",");
		jstr(f, "label", opt.label, ",");
		jstr(f, "mode", "latency", ",");
		jstr(f, "args", cmdline, ",");
		jstr(f, "events", evtext, ",");
		fprintf(f, "\"width\":%u,\"height\":%u,\"trials\":%zu,\"timeouts\":%zu,\"timeout_ms\":%u,", fb_w, fb_h,
			nok + ntimeout, ntimeout, opt.timeout_ms);
		jnum(f, "look_ms", polls ? poll_sum / polls : NAN, ",");
		jdist(f, "latency_ms", &d, "");
		fprintf(f, "}\n");
		fclose(f);
	}
	free(ms);
	return ntimeout && !nok ? 1 : 0;
}

/* ---- options */

static void parse_region(const char *s)
{
	if (sscanf(s, "%u,%u,%u,%u", &opt.region.x, &opt.region.y, &opt.region.w, &opt.region.h) != 4)
		die("--region wants X,Y,W,H in pixels");
	opt.have_region = true;
}

static double positive(const char *s, const char *what)
{
	char *e;
	double v = strtod(s, &e);

	if (e == s || *e || !(v > 0))
		die("%s wants a positive number, not %s", what, s);
	return v;
}

static void usage(void)
{
	fputs("usage: fbperf rate|drag X0,Y0 X1,Y1|keys NAME|latency EVENT... [options] (see the top of fbperf.c)\n",
	      stderr);
	exit(2);
}

static void pin_cpu(void)
{
	long n = sysconf(_SC_NPROCESSORS_ONLN);
	cpu_set_t set;
	int cpu = opt.cpu;

	/* the hosted CPUs are Linux CPUs 1.. (BERINGIA_LINUX_CPU, BERINGIA_NCPUS): stay out of their way */
	if (cpu < 0) {
		cpu = n > 1 ? (int)n - 1 : 0;
		if (cpu >= opt.hosted_first && cpu <= opt.hosted_last)
			cpu = opt.hosted_first > 0 ? 0 : opt.hosted_last + 1;
	}
	CPU_ZERO(&set);
	CPU_SET(cpu, &set);
	if (sched_setaffinity(0, sizeof(set), &set))
		fprintf(stderr, "fbperf: cannot run on CPU %d: %s\n", cpu, strerror(errno));
}

int main(int argc, char **argv)
{
	static const struct option longopts[] = {
		{ "seconds", required_argument, NULL, 's' },
		{ "hz", required_argument, NULL, 'z' },
		{ "region", required_argument, NULL, 'r' },
		{ "label", required_argument, NULL, 'l' },
		{ "out", required_argument, NULL, 'o' },
		{ "raw", no_argument, NULL, 'R' },
		{ "min-tiles", required_argument, NULL, 'm' },
		{ "cpu", required_argument, NULL, 'c' },
		{ "fb", required_argument, NULL, 'f' },
		{ "size", required_argument, NULL, 'S' },
		{ "input", required_argument, NULL, 'i' },
		{ "no-flush", no_argument, NULL, 'N' },
		{ "move-hz", required_argument, NULL, 'M' },
		{ "sweep", required_argument, NULL, 'W' },
		{ "key-hz", required_argument, NULL, 'K' },
		{ "count", required_argument, NULL, 'n' },
		{ "gap", required_argument, NULL, 'g' },
		{ "timeout", required_argument, NULL, 't' },
		{ "hosted", required_argument, NULL, 'H' },
		{ "help", no_argument, NULL, 'h' },
		{ NULL, 0, NULL, 0 },
	};
	size_t len = 0;
	time_t wall;
	int c, i;

	for (i = 0; i < argc; i++)
		len += strlen(argv[i]) + 1;
	cmdline = calloc(1, len + 1);
	if (!cmdline)
		die("out of memory");
	for (i = 1; i < argc; i++)
		snprintf(cmdline + strlen(cmdline), len + 1 - strlen(cmdline), "%s%s", i > 1 ? " " : "", argv[i]);
	while ((c = getopt_long(argc, argv, "h", longopts, NULL)) != -1) {
		switch (c) {
		case 's': opt.seconds = positive(optarg, "--seconds"); break;
		case 'z': opt.hz = positive(optarg, "--hz"); break;
		case 'r': parse_region(optarg); break;
		case 'l': opt.label = optarg; break;
		case 'o': opt.out = optarg; break;
		case 'R': opt.raw = true; break;
		case 'm': opt.min_tiles = (unsigned int)positive(optarg, "--min-tiles"); break;
		case 'c': opt.cpu = atoi(optarg); break;
		case 'f': opt.fb = optarg; break;
		case 'S':
			if (sscanf(optarg, "%ux%u", &opt.w, &opt.h) != 2)
				die("--size wants WxH");
			break;
		case 'i': opt.input = optarg; break;
		case 'N': opt.no_flush = true; break;
		case 'M': opt.move_hz = positive(optarg, "--move-hz"); break;
		case 'W': opt.sweep = positive(optarg, "--sweep"); break;
		case 'K': opt.key_hz = positive(optarg, "--key-hz"); break;
		case 'n': opt.count = (unsigned int)positive(optarg, "--count"); break;
		case 'g': opt.gap_ms = (unsigned int)atoi(optarg); break;
		case 't': opt.timeout_ms = (unsigned int)positive(optarg, "--timeout"); break;
		case 'H':
			if (sscanf(optarg, "%d-%d", &opt.hosted_first, &opt.hosted_last) != 2 || opt.hosted_first < 0 ||
			    opt.hosted_last < opt.hosted_first)
				die("--hosted wants FIRST-LAST (Linux CPUs)");
			break;
		default: usage();
		}
	}
	if (optind >= argc)
		usage();
	for (opt.cmd = 0; opt.cmd < 4 && strcmp(argv[optind], cmd_names[opt.cmd]); opt.cmd++)
		;
	if (opt.cmd == 4)
		usage();
	opt.args = argv + optind + 1;
	opt.nargs = argc - optind - 1;
	if (!opt.label)
		opt.label = cmd_names[opt.cmd];
	{
		/* instance N's devices (ADR 0019): /dev/beringia/<N>/{fb,input} */
		static char fb[64], input[64];
		const char *n = getenv("BERINGIA_INSTANCE");

		if (!n || !n[0])
			n = "0";
		if (strspn(n, "0123456789") != strlen(n) || strlen(n) > 2)
			die("BERINGIA_INSTANCE=%s: not an instance number", n);
		snprintf(fb, sizeof(fb), "/dev/beringia/%s/fb", n);
		snprintf(input, sizeof(input), "/dev/beringia/%s/input", n);
		if (!opt.fb)
			opt.fb = getenv("BERINGIA_FB_DEV") ? getenv("BERINGIA_FB_DEV") : fb;
		if (!opt.input)
			opt.input = getenv("BERINGIA_INPUT_DEV") ? getenv("BERINGIA_INPUT_DEV") : input;
	}
	if (opt.hz > 2000)
		die("--hz above 2000 only measures the tool itself");
	wall = time(NULL);
	strftime(stamp, sizeof(stamp), "%Y-%m-%dT%H:%M:%S", localtime(&wall));

	signal(SIGINT, on_stop);
	signal(SIGTERM, on_stop);
	pin_cpu();
	open_fb();
	if (opt.cmd != CMD_RATE) {
		input_fd = open(opt.input, O_WRONLY | O_CLOEXEC);
		if (input_fd < 0)
			die("cannot open %s: %s", opt.input, strerror(errno));
	}
	c = opt.cmd == CMD_LATENCY ? run_latency() : run_rate();
	release_inputs();
	return c;
}
