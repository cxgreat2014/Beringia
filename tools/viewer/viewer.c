// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-viewer: a live window onto the hosted macOS, with its keyboard and pointer (a native Wayland client: WSLg
 * or any Wayland compositor with xdg-shell).
 *
 * Maps /dev/beringia-fb read-only (or reads it with pread(2) where it cannot be mapped), finds the 32x32 tiles that
 * changed since the frame before, copies only those into one of two wl_shm buffers and damages only them. The
 * compositor's frame callbacks pace the frames (60 Hz on WSLg); while nothing changes the framebuffer is looked at 60
 * times a second and (without --fps) nothing is committed. The window shows the guest's picture and nothing else; the
 * frame rate is in the title. With --fps it is also drawn on the picture every second, at the top left below the menu
 * bar ("FPS N"; WSLg offers no server-side decorations, so the title is not seen). The pointer (absolute position,
 * buttons, the wheel) and the keys (evdev codes as HID usages, by key position) go to /dev/beringia-input as the
 * records of tools/input/inject.py. The Super/Windows key is Command, Alt is Option.
 *
 *   sudo -E tools/viewer/beringia-viewer [--view-only] [--fps]
 *   tools/viewer/beringia-viewer --fb /dev/shm/beringia-fb-test --size 1280x800 --view-only   (see fbgen.c)
 *   sudo tools/viewer/beringia-viewer --bench 600      no window: time 600 grab, compare and copy cycles
 *
 * Options: --fb PATH (default /dev/beringia-fb), --size WxH (the geometry of a plain file; a device's comes from
 * sysfs, /sys/class/misc/NAME/geometry for /dev/NAME), --instance N (instance N's framebuffer and input,
 * /dev/beringia-fbN and /dev/beringia-inputN for N >= 1, docs/adr/0009-two-instances.md; default $BERINGIA_INSTANCE,
 * else 0; the title then says "Beringia N"), --view-only (send no input), --bench N, --title TEXT (the start of the window title, default "Beringia"),
 * --fps (draw the frame rate on the picture; each second's new figure is then a commit of its own, so a still screen
 * makes a frame a second), --seconds N (close after N seconds and print the frame rate), --no-flush (see
 * flush_lines), --read (pread even when the framebuffer can be mapped, as with an older beringia_host.ko),
 * --trace-input (print the pointer's entering and each scroll record with the wl_pointer axis events it came from).
 * $BERINGIA_INPUT_DEV names another input device, as for inject.py. $BERINGIA_VIEWER_DUMP and
 * $BERINGIA_VIEWER_DUMP_MS: the frame dump (dump_init).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <getopt.h>
#include <linux/input-event-codes.h>
#include <poll.h>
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
#include <sys/timerfd.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>
#include "xdg-shell-client.h"
#include "viewer_link.h"
#include "viewer-dump.h"
#if defined(__x86_64__)
#include <cpuid.h>
#endif

#define DEFAULT_FB	"/dev/beringia-fb"	/* instance N >= 1: with N appended */
#define DEFAULT_INPUT	"/dev/beringia-input"
#define TILE		32	/* pixels; tiles are compared, copied and damaged whole */
#define NBUF		2
#define POLL_HZ		60
#define OV_SCALE	3	/* the frame rate drawn on the screen: 5x7 glyphs, tripled */
#define OV_PAD		5

static struct {
	const char *fb, *title, *instance;
	unsigned int w, h;	/* --size */
	unsigned int bench, seconds;
	bool view_only, no_flush, read, trace_input, instance_given, no_link, fps;
	const char *link;	/* --link PATH: the daemon's socket; NULL: the per-instance default */
} opt;

static char fb_path[64], input_path[64], geometry[96], title[32];
static char instance_sfx[8];	/* "" for instance 0, "1" for instance 1 (docs/adr/0009) */
static int instance_num;

static double now(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec / 1e9;
}

__attribute__((format(printf, 1, 2), noreturn)) static void die(const char *fmt, ...)
{
	va_list ap;

	va_start(ap, fmt);
	fprintf(stderr, "beringia-viewer: ");
	vfprintf(stderr, fmt, ap);
	fprintf(stderr, "\n");
	va_end(ap);
	exit(1);
}

/* ---- the framebuffer ---- */

static struct {
	int fd;
	const uint8_t *map;	/* the mapping, or NULL: frames are read with pread into buf */
	size_t maplen;
	uint8_t *buf;
	size_t len;		/* stride * h */
	unsigned int w, h, stride, pitch;	/* pitch: w * 4, the rows of prev and of the buffers */
	bool flush;
	struct bgr_link_client *link;	/* the daemon's handoff, when one is connected */
	bool link_pixels;		/* frames come from the link, not from the framebuffer */
	double link_next_try;		/* when to try connecting again (now()) */
} src;

static void link_connect(void);	/* open_source() connects before the link code below is defined */

/*
 * The tiles. prev is the newest frame seen; the window shows it once the buffer being committed has caught up with it:
 * stale[b] marks the tiles buffer b does not have yet, damage the tiles changed since the last commit.
 */
static struct {
	unsigned int cols, rows, n;
	uint8_t *prev;
	uint8_t *damage;
	uint8_t *stale[NBUF];
	uint8_t *pixels[NBUF];
	uint8_t *row;		/* scratch: the changed tiles of one row of tiles */
} fr;

static sigjmp_buf bus_jmp;
static volatile sig_atomic_t in_map;

/* The mapping is taken back when the framebuffer is unpublished (or a plain file shrinks): the next read is SIGBUS. */
static void on_sigbus(int sig)
{
	if (in_map)
		siglongjmp(bus_jmp, 1);
	signal(sig, SIG_DFL);
	raise(sig);
}

static bool have_clflushopt;

/*
 * The foreign kernel writes the framebuffer through an uncached or write-combining mapping; ours is write-back, as the
 * kernel's own view is (native/linux/host/fb.c). read() flushes the lines before it copies them, so that it returns what is in
 * memory, and so does a mapped frame: clflushopt (clflush on older CPUs) is allowed in user space. --no-flush skips it.
 */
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

static void read_geometry(void)
{
	char fmt[32];
	FILE *f;

	if (opt.w) {
		src.w = opt.w;
		src.h = opt.h;
		src.stride = opt.w * 4;
		return;
	}
	/* the misc device's attribute: /sys/class/misc/NAME/geometry for /dev/NAME */
	snprintf(geometry, sizeof(geometry), "/sys/class/misc/%s/geometry",
		 strncmp(opt.fb, "/dev/", 5) ? "beringia-fb" : opt.fb + 5);
	f = fopen(geometry, "r");
	if (!f)
		die("no geometry (%s): is the framebuffer published? For a plain file give --size WxH", geometry);
	if (fscanf(f, "%u %u %u %31s", &src.w, &src.h, &src.stride, fmt) != 4 || strcmp(fmt, "xrgb8888"))
		die("cannot use the geometry in %s", geometry);
	fclose(f);
}

static void open_source(void)
{
	struct stat st;

	read_geometry();
	/* 8192x8192 at 4 bytes a pixel and NBUF buffers keeps the wl_shm pool, whose size is an int32, under 2 GiB. */
	if (!src.w || !src.h || src.w > 8192 || src.h > 8192 || src.stride < src.w * 4 ||
	    (uint64_t)src.w * 4 * src.h * NBUF > INT32_MAX)
		die("bad geometry for %s", opt.fb);
	src.pitch = src.w * 4;
	src.len = (size_t)src.stride * src.h;
	src.fd = open(opt.fb, O_RDONLY | O_CLOEXEC);
	if (src.fd < 0)
		die("cannot open %s: %s%s", opt.fb, strerror(errno), errno == EACCES ? " (the device is root-only)" : "");
	if (fstat(src.fd, &st) == 0 && S_ISREG(st.st_mode) && (size_t)st.st_size < src.len)
		die("%s is smaller than the geometry says", opt.fb);
	src.maplen = (src.len + 4095) & ~(size_t)4095;
	src.map = opt.read ? MAP_FAILED : mmap(NULL, src.maplen, PROT_READ, MAP_SHARED, src.fd, 0);
	if (src.map == MAP_FAILED) {
		if (!opt.read)
			fprintf(stderr, "beringia-viewer: cannot map %s (%s); reading it instead\n", opt.fb,
				strerror(errno));
		src.map = NULL;
		src.buf = malloc(src.len);
		if (!src.buf)
			die("out of memory");
	}
	src.flush = src.map && !opt.no_flush;
	if (!opt.no_link)
		link_connect();		/* the daemon's frames may replace the framebuffer's at any look */
#if defined(__x86_64__)
	{
		unsigned int a, b, c, d;

		have_clflushopt = __get_cpuid_count(7, 0, &a, &b, &c, &d) && (b & (1u << 23));
	}
#endif
}

static int read_frame(void)
{
	size_t done = 0;

	while (done < src.len) {
		ssize_t n = pread(src.fd, src.buf + done, src.len - done, done);

		if (n <= 0) {
			fprintf(stderr, "beringia-viewer: reading %s: %s\n", opt.fb, n ? strerror(errno) : "short read");
			return -1;
		}
		done += n;
	}
	return 0;
}

static void alloc_tiles(void)
{
	int b;

	fr.cols = (src.w + TILE - 1) / TILE;
	fr.rows = (src.h + TILE - 1) / TILE;
	fr.n = fr.cols * fr.rows;
	fr.prev = calloc(src.h, src.pitch);
	fr.damage = malloc(fr.n);
	fr.row = malloc(fr.cols);
	for (b = 0; b < NBUF; b++) {
		fr.stale[b] = malloc(fr.n);
		if (!fr.stale[b])
			die("out of memory");
		memset(fr.stale[b], 1, fr.n);	/* the first frame fills every buffer whole */
	}
	if (!fr.prev || !fr.damage || !fr.row)
		die("out of memory");
	memset(fr.damage, 1, fr.n);
}

/* Bytes x0..x1 of the tiles t0..t1 - 1 of a row, the last tile clipped to the width. */
static void tile_span(unsigned int t0, unsigned int t1, size_t *x0, size_t *len)
{
	size_t end = (size_t)t1 * TILE * 4;

	*x0 = (size_t)t0 * TILE * 4;
	*len = (end < src.pitch ? end : src.pitch) - *x0;
}

/* Compares cur with prev a row of tiles at a time and copies the changed tiles into prev; returns how many changed. */
static unsigned int compare(const uint8_t *cur)
{
	unsigned int ty, tx, t0, y, y0, y1, left, n = 0;
	int b;

	for (ty = 0; ty < fr.rows; ty++) {
		y0 = ty * TILE;
		y1 = y0 + TILE < src.h ? y0 + TILE : src.h;
		left = fr.cols;
		memset(fr.row, 0, fr.cols);
		for (y = y0; y < y1 && left; y++) {
			const uint8_t *a = cur + (size_t)y * src.stride, *p = fr.prev + (size_t)y * src.pitch;

			if (!memcmp(a, p, src.pitch))
				continue;
			for (tx = 0; tx < fr.cols; tx++) {
				size_t x0, len;

				if (fr.row[tx])
					continue;
				tile_span(tx, tx + 1, &x0, &len);
				if (memcmp(a + x0, p + x0, len)) {
					fr.row[tx] = 1;
					left--;
				}
			}
		}
		for (tx = 0; tx < fr.cols;) {
			size_t x0, len;

			if (!fr.row[tx]) {
				tx++;
				continue;
			}
			for (t0 = tx; tx < fr.cols && fr.row[tx]; tx++) {
				fr.damage[ty * fr.cols + tx] = 1;
				for (b = 0; b < NBUF; b++)
					fr.stale[b][ty * fr.cols + tx] = 1;
			}
			n += tx - t0;
			tile_span(t0, tx, &x0, &len);
			for (y = y0; y < y1; y++)
				memcpy(fr.prev + (size_t)y * src.pitch + x0, cur + (size_t)y * src.stride + x0, len);
		}
	}
	return n;
}

/* ---- the viewer link: frames from beringia-gpud instead of /dev/beringia-fb ---- */

/*
 * The daemon runs as the tree's owner (boot.sh gives it /dev/beringia-gpu, 0600); the viewer may run as
 * root. The socket is per owner and instance, so take the owner from that device.
 */
static uid_t link_owner(void)
{
	char dev[64];
	struct stat st;

	snprintf(dev, sizeof(dev), "/dev/beringia-gpu%s", instance_sfx);
	if (stat(dev, &st) == 0)
		return st.st_uid;
	return geteuid();
}

/* Connect (or reconnect) to the daemon's socket. Non-blocking in effect: SETUP may come later. */
static void link_connect(void)
{
	char path[108], err[160];
	uid_t owner = link_owner();
	struct stat st;

	if (opt.link) {
		snprintf(path, sizeof(path), "%s", opt.link);
	} else if (bgr_link_socket_path(path, sizeof(path), instance_num, owner, 0) < 0) {
		return;		/* no daemon has made its directory yet */
	} else if (stat(path, &st) < 0 && errno == ENOENT) {
		return;		/* the daemon has not bound it yet */
	}
	src.link = bgr_link_client_connect(path, 100, err, sizeof(err));
	if (src.link)
		fprintf(stderr, "beringia-viewer: viewer link: connected to %s\n", path);
}

/*
 * Services the link every look: connects or reconnects at most once a second, reads SETUP/BYE, and
 * switches the pixels to the link once its geometry matches the window's. The framebuffer stays the
 * fallback: when the link is gone the next grab() reads it again, exactly as before.
 */
static void link_watch(void)
{
	int r;

	if (!src.link) {
		if (now() < src.link_next_try)
			return;
		src.link_next_try = now() + 1.0;
		link_connect();
		if (!src.link)
			return;
	}
	r = bgr_link_client_service(src.link);
	if (r < 0) {
		bgr_link_client_close(src.link);
		src.link = NULL;
		src.link_pixels = false;
		src.link_next_try = now() + 1.0;
		return;
	}
	if (r > 0 && !src.link_pixels && bgr_link_client_attached(src.link)) {
		uint32_t w, h, stride, fmt;

		bgr_link_client_geometry(src.link, &w, &h, &stride, &fmt);
		if (w != src.w || h != src.h || stride != src.stride || fmt != BGR_LINK_FMT_XRGB8888) {
			fprintf(stderr, "beringia-viewer: viewer link: %ux%u/%u is not the window's %ux%u/%u; "
				"staying on the framebuffer\n", w, h, stride, src.w, src.h, src.stride);
			bgr_link_client_close(src.link);
			src.link = NULL;
			src.link_next_try = now() + 5.0;
			return;
		}
		src.link_pixels = true;
		fprintf(stderr, "beringia-viewer: viewer link: frames from beringia-gpud (%ux%u)\n", w, h);
	}
}

/* One look at the framebuffer (or the link): the number of tiles that changed, or -1 when it went away. */
static int grab(void)
{
	int n;

	if (!opt.no_link)
		link_watch();
	if (src.link_pixels) {
		int r;

		if (!bgr_link_client_alive(src.link)) {
			bgr_link_client_close(src.link);
			src.link = NULL;
			src.link_pixels = false;
			src.link_next_try = now() + 1.0;
		} else {
			/* The link hands its frames over through src.buf, but the framebuffer path allocates it only
			 * when the framebuffer could not be mapped (src.map == NULL): with a mapped framebuffer
			 * src.buf is NULL, and every link frame was silently "no newer frame" (the window kept the
			 * last framebuffer look). Allocate it when the link takes the pixels. */
			if (!src.buf) {
				src.buf = malloc(src.len);
				if (!src.buf)
					die("out of memory");
			}
			r = bgr_link_client_frame(src.link, src.buf, src.len, NULL);
			if (r < 0) {
				fprintf(stderr, "beringia-viewer: viewer link: unusable frame pool; the framebuffer\n");
				bgr_link_client_close(src.link);
				src.link = NULL;
				src.link_pixels = false;
				src.link_next_try = now() + 5.0;
				return 0;
			}
			if (r > 0)
				return compare(src.buf);
			/* No newer frame. Do NOT fall back to the framebuffer here: with beringia_present=2 the
			 * pipe stops copying into it as soon as the display ring opens, so it holds the boot
			 * screen. A short link pause on an idle desktop would paint that stale frame and the next
			 * link frame would paint the desktop again (flicker). The framebuffer is used only when
			 * the link is not attached or the connection is gone. */
			return 0;
		}
	}
	if (!src.map) {
		if (read_frame())
			return -1;
		return compare(src.buf);
	}
	if (sigsetjmp(bus_jmp, 1)) {
		in_map = 0;
		fprintf(stderr, "beringia-viewer: the framebuffer went away (SIGBUS on its mapping)\n");
		return -1;
	}
	in_map = 1;
	if (src.flush)
		flush_lines(src.map, src.len);
	n = compare(src.map);
	in_map = 0;
	return n;
}

/*
 * Whether the framebuffer is still there. A hidden window gets no frame callbacks, so nothing looks at the framebuffer;
 * this does, once a second, so that the viewer still closes (and lets beringia_host.ko unload) when it is unpublished.
 */
static bool alive(void)
{
	uint8_t byte;

	/* A hidden window gets no frame callbacks, so grab() may not run: service the link here too, so a
	 * BYE or the daemon's exit ends the viewer as the framebuffer's disappearance would. */
	if (src.link) {
		int r = bgr_link_client_service(src.link);

		if (r < 0 || !bgr_link_client_alive(src.link)) {
			bgr_link_client_close(src.link);
			src.link = NULL;
			src.link_pixels = false;
			src.link_next_try = now() + 1.0;
		} else if (bgr_link_client_attached(src.link)) {
			return true;
		}
	}
	if (!src.map)
		return pread(src.fd, &byte, 1, 0) == 1;
	if (sigsetjmp(bus_jmp, 1)) {
		in_map = 0;
		return false;
	}
	in_map = 1;
	byte = *(volatile const uint8_t *)src.map;
	in_map = 0;
	(void)byte;
	return true;
}

/* Brings buffer b up to date with prev: copies the tiles it lacks. */
static void fill(int b)
{
	unsigned int ty, tx, t0, y, y0, y1;
	uint8_t *stale = fr.stale[b];

	for (ty = 0; ty < fr.rows; ty++) {
		y0 = ty * TILE;
		y1 = y0 + TILE < src.h ? y0 + TILE : src.h;
		for (tx = 0; tx < fr.cols;) {
			size_t x0, len, off;

			if (!stale[ty * fr.cols + tx]) {
				tx++;
				continue;
			}
			for (t0 = tx; tx < fr.cols && stale[ty * fr.cols + tx]; tx++)
				stale[ty * fr.cols + tx] = 0;
			tile_span(t0, tx, &x0, &len);
			for (y = y0; y < y1; y++) {
				off = (size_t)y * src.pitch + x0;
				memcpy(fr.pixels[b] + off, fr.prev + off, len);
			}
		}
	}
}

static unsigned int count(const uint8_t *tiles)
{
	unsigned int i, n = 0;

	for (i = 0; i < fr.n; i++)
		n += tiles[i];
	return n;
}

/* ---- input: struct bh_input_event records, as tools/input/inject.py writes them ---- */

struct input_record {
	uint32_t type, code;
	int32_t x, y;
	uint32_t buttons, down;
	uint64_t timestamp;	/* 0: the host stamps it */
};
_Static_assert(sizeof(struct input_record) == 32, "struct bh_input_event is 32 bytes");

#define INPUT_KEY	1
#define INPUT_POINTER	2
#define INPUT_SCROLL	3	/* x, y: 120 per notch, y > 0 away from the user (up), x > 0 right */
#define INPUT_KEEP	0xffffffffu
#define WHEEL_NOTCH	120
#define SCROLL_MAX	(1 << 20)	/* native/linux/host/input.c refuses a larger delta with EINVAL, which turns the wheel off */

/* evdev key codes (what wl_keyboard sends) to Keyboard page usages, the part BeringiaInput's report descriptor has */
static const uint8_t hid_usage[KEY_COMPOSE + 1] = {
	[KEY_A] = 0x04, [KEY_B] = 0x05, [KEY_C] = 0x06, [KEY_D] = 0x07, [KEY_E] = 0x08, [KEY_F] = 0x09,
	[KEY_G] = 0x0a, [KEY_H] = 0x0b, [KEY_I] = 0x0c, [KEY_J] = 0x0d, [KEY_K] = 0x0e, [KEY_L] = 0x0f,
	[KEY_M] = 0x10, [KEY_N] = 0x11, [KEY_O] = 0x12, [KEY_P] = 0x13, [KEY_Q] = 0x14, [KEY_R] = 0x15,
	[KEY_S] = 0x16, [KEY_T] = 0x17, [KEY_U] = 0x18, [KEY_V] = 0x19, [KEY_W] = 0x1a, [KEY_X] = 0x1b,
	[KEY_Y] = 0x1c, [KEY_Z] = 0x1d,
	[KEY_1] = 0x1e, [KEY_2] = 0x1f, [KEY_3] = 0x20, [KEY_4] = 0x21, [KEY_5] = 0x22, [KEY_6] = 0x23,
	[KEY_7] = 0x24, [KEY_8] = 0x25, [KEY_9] = 0x26, [KEY_0] = 0x27,
	[KEY_ENTER] = 0x28, [KEY_ESC] = 0x29, [KEY_BACKSPACE] = 0x2a, [KEY_TAB] = 0x2b, [KEY_SPACE] = 0x2c,
	[KEY_MINUS] = 0x2d, [KEY_EQUAL] = 0x2e, [KEY_LEFTBRACE] = 0x2f, [KEY_RIGHTBRACE] = 0x30,
	[KEY_BACKSLASH] = 0x31, [KEY_SEMICOLON] = 0x33, [KEY_APOSTROPHE] = 0x34, [KEY_GRAVE] = 0x35,
	[KEY_COMMA] = 0x36, [KEY_DOT] = 0x37, [KEY_SLASH] = 0x38, [KEY_CAPSLOCK] = 0x39,
	[KEY_F1] = 0x3a, [KEY_F2] = 0x3b, [KEY_F3] = 0x3c, [KEY_F4] = 0x3d, [KEY_F5] = 0x3e, [KEY_F6] = 0x3f,
	[KEY_F7] = 0x40, [KEY_F8] = 0x41, [KEY_F9] = 0x42, [KEY_F10] = 0x43, [KEY_F11] = 0x44, [KEY_F12] = 0x45,
	[KEY_SYSRQ] = 0x46, [KEY_SCROLLLOCK] = 0x47, [KEY_PAUSE] = 0x48, [KEY_INSERT] = 0x49, [KEY_HOME] = 0x4a,
	[KEY_PAGEUP] = 0x4b, [KEY_DELETE] = 0x4c, [KEY_END] = 0x4d, [KEY_PAGEDOWN] = 0x4e, [KEY_RIGHT] = 0x4f,
	[KEY_LEFT] = 0x50, [KEY_DOWN] = 0x51, [KEY_UP] = 0x52, [KEY_NUMLOCK] = 0x53,
	[KEY_KPSLASH] = 0x54, [KEY_KPASTERISK] = 0x55, [KEY_KPMINUS] = 0x56, [KEY_KPPLUS] = 0x57,
	[KEY_KPENTER] = 0x58, [KEY_KP1] = 0x59, [KEY_KP2] = 0x5a, [KEY_KP3] = 0x5b, [KEY_KP4] = 0x5c,
	[KEY_KP5] = 0x5d, [KEY_KP6] = 0x5e, [KEY_KP7] = 0x5f, [KEY_KP8] = 0x60, [KEY_KP9] = 0x61,
	[KEY_KP0] = 0x62, [KEY_KPDOT] = 0x63, [KEY_102ND] = 0x64, [KEY_COMPOSE] = 0x65,
	[KEY_LEFTCTRL] = 0xe0, [KEY_LEFTSHIFT] = 0xe1, [KEY_LEFTALT] = 0xe2, [KEY_LEFTMETA] = 0xe3,
	[KEY_RIGHTCTRL] = 0xe4, [KEY_RIGHTSHIFT] = 0xe5, [KEY_RIGHTALT] = 0xe6, [KEY_RIGHTMETA] = 0xe7,
};

static struct {
	int fd;
	uint32_t buttons;
	bool down[256];
	bool no_scroll;		/* the host module predates scroll records */
} in = { .fd = -1 };

static void send_record(uint32_t type, uint32_t code, int32_t x, int32_t y, uint32_t buttons, uint32_t down)
{
	struct input_record r = { type, code, x, y, buttons, down, 0 };

	if (in.fd < 0 || (type == INPUT_SCROLL && in.no_scroll))
		return;
	if (write(in.fd, &r, sizeof(r)) != sizeof(r)) {
		if (type == INPUT_SCROLL && errno == EINVAL) {
			/* an older beringia_host.ko refuses the record type: keep the keys and the pointer */
			fprintf(stderr, "beringia-viewer: the host module takes no scroll records; the wheel is off\n");
			in.no_scroll = true;
			return;
		}
		fprintf(stderr, "beringia-viewer: writing input: %s; no more input is sent\n", strerror(errno));
		close(in.fd);
		in.fd = -1;
	}
}

static void send_move(wl_fixed_t sx, wl_fixed_t sy)
{
	int x = wl_fixed_to_int(sx), y = wl_fixed_to_int(sy);
	int wmax = src.w > 1 ? src.w - 1 : 1, hmax = src.h > 1 ? src.h - 1 : 1;

	x = x < 0 ? 0 : x > wmax ? wmax : x;
	y = y < 0 ? 0 : y > hmax ? hmax : y;
	send_record(INPUT_POINTER, 0, x * 32767 / wmax, y * 32767 / hmax, INPUT_KEEP, 0);
}

static void release_buttons(void)
{
	if (in.buttons) {
		in.buttons = 0;
		send_record(INPUT_POINTER, 0, -1, -1, 0, 0);
	}
}

static void release_all(void)
{
	unsigned int u;

	for (u = 0; u < 256; u++)
		if (in.down[u]) {
			in.down[u] = false;
			send_record(INPUT_KEY, u, 0, 0, 0, 0);
		}
	release_buttons();
}

/* ---- the window ---- */

static struct {
	struct wl_display *display;
	struct wl_compositor *compositor;
	struct wl_shm *shm;
	struct xdg_wm_base *wm_base;
	struct wl_seat *seat;
	struct wl_pointer *pointer;
	struct wl_keyboard *keyboard;
	struct wl_surface *surface;
	struct xdg_surface *xdg_surface;
	struct xdg_toplevel *toplevel;
	struct wl_buffer *buffer[NBUF];
	bool busy[NBUF];
	int last;		/* the buffer committed last */
	bool configured, waiting;	/* waiting: a frame callback is outstanding */
	bool pending;		/* changes are waiting for a buffer to be released */
	bool running;
	unsigned int frames, interval_frames;
	double grab_s, fill_s, tiles;
	unsigned int grabs;
	double started, interval_start;
	unsigned int rates[64], nrates;	/* frames in each second of --seconds */
} win = { .last = NBUF - 1 };

/* --fps: the frame rate, drawn on the picture at the top left: WSLg offers no server-side decorations, so the title
 * WSLg never shows is not enough to see it. A 5x7 font, tripled; the box is redrawn on the buffer being committed.
 * Without --fps nothing is drawn: the buffers hold the framebuffer's pixels alone. */
static const char ov_chars[] = "0123456789.FPS-% ";
static const uint8_t ov_font[][7] = {
	{ 0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e },	/* 0 */
	{ 0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e },	/* 1 */
	{ 0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f },	/* 2 */
	{ 0x1f, 0x01, 0x01, 0x0f, 0x01, 0x01, 0x1f },	/* 3 */
	{ 0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02 },	/* 4 */
	{ 0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e },	/* 5 */
	{ 0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e },	/* 6 */
	{ 0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08 },	/* 7 */
	{ 0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e },	/* 8 */
	{ 0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c },	/* 9 */
	{ 0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c },	/* . */
	{ 0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10 },	/* F */
	{ 0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10 },	/* P */
	{ 0x1f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1f },	/* S */
	{ 0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00 },	/* - */
	{ 0x19, 0x1a, 0x04, 0x04, 0x08, 0x0b, 0x13 },	/* % */
	{ 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00 },	/* space */
};
static double ov_fps = -1.0;	/* the frame rate of the last whole second; < 0: not yet */
static bool ov_dirty;		/* --fps: the rate changed, commit even if the screen did not */
static int ov_x, ov_y, ov_w, ov_h;	/* the box on the surface, 0x0 when not drawn */

static void ov_box(uint8_t *px, int x, int y, int w, int h, uint32_t colour)
{
	int i, j;

	if (x < 0) { w += x; x = 0; }
	if (y < 0) { h += y; y = 0; }
	if (x + w > (int)src.w) w = (int)src.w - x;
	if (y + h > (int)src.h) h = (int)src.h - y;
	for (j = 0; j < h; j++) {
		uint32_t *row = (uint32_t *)(px + (size_t)(y + j) * src.pitch) + x;

		for (i = 0; i < w; i++)
			row[i] = colour;
	}
}

/* Draws "FPS N" below the menu bar at the top left of the buffer being committed. The bottom edge is where the Dock
 * is and where a window on a scaled display loses its last rows, so the rate goes where it is always seen. The box is
 * sized for the longest text ("FPS 000"): a shorter text then cannot leave an earlier, longer one visible beside it,
 * because the box repaints the whole area it may ever use. */
static void draw_overlay(int b)
{
	char text[24];
	int len = ov_fps < 0 ? snprintf(text, sizeof(text), "FPS --") : snprintf(text, sizeof(text), "FPS %.0f", ov_fps);
	int cw = 6 * OV_SCALE, ch = 7 * OV_SCALE, i, r, c, k, x, y;
	uint8_t *px = fr.pixels[b];

	ov_w = OV_PAD * 2 + 7 * cw - OV_SCALE;	/* "FPS 000" */
	ov_h = OV_PAD * 2 + ch;
	ov_x = 8;
	ov_y = 34;	/* the menu bar is about 24-28 px */
	ov_box(px, ov_x, ov_y, ov_w, ov_h, 0x00202020);
	for (i = 0; i < len; i++) {
		const char *p = strchr(ov_chars, text[i]);
		const uint8_t *g = p ? ov_font[p - ov_chars] : ov_font[16];

		for (r = 0; r < 7; r++)
			for (c = 0; c < 5; c++) {
				if (!(g[r] & (0x10 >> c)))
					continue;
				x = ov_x + OV_PAD + i * cw + c * OV_SCALE;
				y = ov_y + OV_PAD + r * OV_SCALE;
				for (k = 0; k < OV_SCALE; k++)
					ov_box(px, x, y + k, OV_SCALE, 1, 0x00ffffff);
			}
	}
}

static volatile sig_atomic_t stop;

static void on_signal(int sig)
{
	(void)sig;
	stop = 1;
}

static void present(void);

static void frame_done(void *data, struct wl_callback *cb, uint32_t time)
{
	wl_callback_destroy(cb);
	win.waiting = false;
}

static const struct wl_callback_listener frame_listener = { .done = frame_done };

static void buffer_release(void *data, struct wl_buffer *buffer)
{
	win.busy[(intptr_t)data] = false;
	if (win.pending && !win.waiting)
		present();
}

static const struct wl_buffer_listener buffer_listener = { .release = buffer_release };

/*
 * ---- the frame dump: the window's picture every BERINGIA_VIEWER_DUMP_MS (default 1000) as a PNG in
 * BERINGIA_VIEWER_DUMP, with a line in its frames.tsv (viewer-dump.c), for the boot UI oracle
 * (tests/gpu/boot_ui_check.py) ----
 *
 * A commit is dumped when the interval has passed since the last dump. When the interval passes with no commit, the
 * buffer the window shows is dumped after a look that found nothing to commit (a "=prev" line while it is unchanged):
 * a screen that stands still is sampled at the interval too, so a black screen's length is measured from its own
 * frames, whether or not anything (--fps) commits during it. Only after a look: a window the compositor gives no
 * frame callbacks (minimized, or the compositor stalled) is not looked at (alive()), and its last picture may no
 * longer be what macOS shows, so it gets no rows, a gap, rather than rows with fresh times for a stale picture.
 */

static struct {
	struct viewer_dump *d;
	unsigned int interval_ms;
	unsigned long long last_ms;
} vdump;

static unsigned long long dump_now_ms(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_REALTIME, &ts);
	return (unsigned long long)ts.tv_sec * 1000 + (unsigned long long)ts.tv_nsec / 1000000;
}

static void dump_init(void)
{
	const char *dir = getenv("BERINGIA_VIEWER_DUMP"), *ms;

	if (!dir || !*dir)
		return;
	vdump.interval_ms = 1000;
	ms = getenv("BERINGIA_VIEWER_DUMP_MS");
	if (ms && atoi(ms) > 0)
		vdump.interval_ms = (unsigned int)atoi(ms);
	if (mkdir(dir, 0777) && errno != EEXIST) {
		fprintf(stderr, "beringia-viewer: dump dir %s: %s\n", dir, strerror(errno));
		return;
	}
	vdump.d = viewer_dump_open(dir);
	if (!vdump.d) {
		fprintf(stderr, "beringia-viewer: dump dir %s: frames.tsv: %s\n", dir, strerror(errno));
		return;
	}
	fprintf(stderr, "beringia-viewer: dumping frames to %s every %u ms\n", dir, vdump.interval_ms);
}

static void dump_present(const uint8_t *px)
{
	unsigned long long now_ms = dump_now_ms();
	char path[4096];
	int r;

	if (!vdump.d)
		return;
	if (vdump.last_ms && now_ms - vdump.last_ms < vdump.interval_ms)
		return;
	vdump.last_ms = now_ms;
	r = viewer_dump_frame(vdump.d, src.w, src.h, px, now_ms, path, sizeof path);
	if (r < 0)
		fprintf(stderr, "beringia-viewer: frame dump failed: %s: %s\n", path, strerror(-r));
}

/* Commits the changes in a free buffer, damaging the changed tiles only; or waits for a buffer to be released. */
static void present(void)
{
	unsigned int ty, tx, t0;
	double t;
	int b = (win.last + 1) % NBUF;
	struct wl_callback *cb;

	if (win.busy[b])
		b = win.last;
	if (win.busy[b]) {
		win.pending = true;
		return;
	}
	win.pending = false;
	t = now();
	fill(b);
	win.fill_s += now() - t;
	if (opt.fps)
		draw_overlay(b);
	wl_surface_attach(win.surface, win.buffer[b], 0, 0);
	for (ty = 0; ty < fr.rows; ty++)
		for (tx = 0; tx < fr.cols;) {
			if (!fr.damage[ty * fr.cols + tx]) {
				tx++;
				continue;
			}
			for (t0 = tx; tx < fr.cols && fr.damage[ty * fr.cols + tx]; tx++)
				fr.damage[ty * fr.cols + tx] = 0;
			wl_surface_damage_buffer(win.surface, t0 * TILE, ty * TILE, (tx - t0) * TILE, TILE);
		}
	if (ov_w > 0)
		wl_surface_damage_buffer(win.surface, ov_x, ov_y, ov_w, ov_h);
	ov_dirty = false;
	cb = wl_surface_frame(win.surface);
	wl_callback_add_listener(cb, &frame_listener, NULL);
	wl_surface_commit(win.surface);
	dump_present(fr.pixels[b]);
	win.busy[b] = true;
	win.last = b;
	win.waiting = true;
	win.frames++;
	win.interval_frames++;
}

/* A look at the framebuffer when the compositor is ready for a frame; a commit if anything changed. */
static void next_frame(void)
{
	double t = now();
	int n = grab();

	if (n < 0) {
		win.running = false;
		return;
	}
	win.grab_s += now() - t;
	win.grabs++;
	win.tiles += n;
	if (n || count(fr.damage) || ov_dirty)
		present();
}

static void xdg_wm_base_ping(void *data, struct xdg_wm_base *base, uint32_t serial)
{
	xdg_wm_base_pong(base, serial);
}

static const struct xdg_wm_base_listener wm_base_listener = { .ping = xdg_wm_base_ping };

static void xdg_surface_configure(void *data, struct xdg_surface *surface, uint32_t serial)
{
	xdg_surface_ack_configure(surface, serial);
	win.configured = true;
}

static const struct xdg_surface_listener xdg_surface_listener = { .configure = xdg_surface_configure };

static void toplevel_configure(void *data, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *states)
{
	/* the window is the framebuffer's size whatever is asked (min and max size say so) */
}

static void toplevel_close(void *data, struct xdg_toplevel *t)
{
	win.running = false;
}

static void toplevel_bounds(void *data, struct xdg_toplevel *t, int32_t w, int32_t h)
{
}

static void toplevel_capabilities(void *data, struct xdg_toplevel *t, struct wl_array *caps)
{
}

static const struct xdg_toplevel_listener toplevel_listener = {
	.configure = toplevel_configure,
	.close = toplevel_close,
	.configure_bounds = toplevel_bounds,
	.wm_capabilities = toplevel_capabilities,
};

static void pointer_enter(void *data, struct wl_pointer *p, uint32_t serial, struct wl_surface *s, wl_fixed_t sx,
			  wl_fixed_t sy)
{
	wl_pointer_set_cursor(p, serial, NULL, 0, 0);	/* macOS draws its own */
	if (opt.trace_input)
		fprintf(stderr, "beringia-viewer: pointer enters at %d,%d\n", wl_fixed_to_int(sx), wl_fixed_to_int(sy));
	send_move(sx, sy);
}

static void pointer_leave(void *data, struct wl_pointer *p, uint32_t serial, struct wl_surface *s)
{
	release_buttons();
}

static void pointer_motion(void *data, struct wl_pointer *p, uint32_t time, wl_fixed_t sx, wl_fixed_t sy)
{
	send_move(sx, sy);
}

static void pointer_button(void *data, struct wl_pointer *p, uint32_t serial, uint32_t time, uint32_t button,
			   uint32_t state)
{
	uint32_t bit = button == BTN_LEFT ? 1 : button == BTN_RIGHT ? 2 : button == BTN_MIDDLE ? 4 : 0;

	if (!bit)
		return;
	in.buttons = state == WL_POINTER_BUTTON_STATE_PRESSED ? in.buttons | bit : in.buttons & ~bit;
	send_record(INPUT_POINTER, 0, -1, -1, in.buttons, 0);
}

/*
 * The wheel. Wayland sends a scroll as axis events grouped into a frame (wl_seat 5 and later): the continuous value
 * always, and per notch axis_discrete (wl_seat 5-7) or axis_value120 (8 and later, in 120ths of a notch, exact for
 * high-resolution wheels). The frame's sum goes out as one scroll record in 120ths of a notch: value120 when the
 * compositor sent it, else the continuous value at 10 per notch, which is what WSLg's compositor (Weston 9's RDP
 * backend) sends for Windows' 120 per notch, fractions from a precision touchpad included. axis_discrete is not used:
 * WSLg's compositor counts it from a running remainder alongside the continuous value, so it would count twice.
 * Wayland's vertical axis grows downwards (towards the user), the record's upwards.
 */
static struct {
	double value[2];	/* continuous, this frame */
	int32_t v120[2];
	bool has_v120[2], any;
	double rest[2];		/* fractions of a 120th left from earlier frames */
	uint32_t version;	/* of the bound wl_seat: frames come with 5 and later */
} axis;

static void flush_axis(void)
{
	int32_t units[2];
	int a;

	if (!axis.any)
		return;
	for (a = 0; a < 2; a++) {
		if (axis.has_v120[a]) {
			units[a] = axis.v120[a] > SCROLL_MAX ? SCROLL_MAX :
				   axis.v120[a] < -SCROLL_MAX ? -SCROLL_MAX : axis.v120[a];
		} else {
			double d = axis.value[a] * (WHEEL_NOTCH / 10) + axis.rest[a];

			d = d > SCROLL_MAX ? SCROLL_MAX : d < -SCROLL_MAX ? -SCROLL_MAX : d;
			units[a] = (int32_t)d;	/* towards zero; the rest waits for the next frame */
			axis.rest[a] = d - units[a];
		}
	}
	if (opt.trace_input)
		fprintf(stderr, "beringia-viewer: axis v %.2f (v120 %s%d) h %.2f (v120 %s%d) -> scroll x %d y %d\n",
			axis.value[0], axis.has_v120[0] ? "" : "none ", axis.v120[0], axis.value[1],
			axis.has_v120[1] ? "" : "none ", axis.v120[1], units[1], -units[0]);
	if (units[0] || units[1])
		send_record(INPUT_SCROLL, 0, units[1], -units[0], 0, 0);
	axis.value[0] = axis.value[1] = 0;
	axis.v120[0] = axis.v120[1] = 0;
	axis.has_v120[0] = axis.has_v120[1] = false;
	axis.any = false;
}

static void pointer_axis(void *data, struct wl_pointer *p, uint32_t time, uint32_t which, wl_fixed_t value)
{
	if (which > WL_POINTER_AXIS_HORIZONTAL_SCROLL)
		return;
	axis.value[which] += wl_fixed_to_double(value);
	axis.any = true;
	if (axis.version < WL_POINTER_FRAME_SINCE_VERSION)
		flush_axis();	/* no frame will follow */
}

static void pointer_frame(void *data, struct wl_pointer *p)
{
	flush_axis();
}

static void pointer_axis_source(void *data, struct wl_pointer *p, uint32_t source)
{
}

static void pointer_axis_stop(void *data, struct wl_pointer *p, uint32_t time, uint32_t which)
{
	/* the end of a touchpad scroll: macOS gets no momentum phases from a wheel, nothing to send */
}

static void pointer_axis_discrete(void *data, struct wl_pointer *p, uint32_t which, int32_t discrete)
{
	/* the continuous value carries the same scroll (see flush_axis) */
}

#ifdef WL_POINTER_AXIS_VALUE120_SINCE_VERSION
static void pointer_axis_value120(void *data, struct wl_pointer *p, uint32_t which, int32_t value120)
{
	if (which > WL_POINTER_AXIS_HORIZONTAL_SCROLL)
		return;
	axis.v120[which] += value120;
	axis.has_v120[which] = true;
	axis.any = true;
}
#define SEAT_VERSION	WL_POINTER_AXIS_VALUE120_SINCE_VERSION
#else
#define SEAT_VERSION	WL_POINTER_FRAME_SINCE_VERSION
#endif

static const struct wl_pointer_listener pointer_listener = {
	.enter = pointer_enter,
	.leave = pointer_leave,
	.motion = pointer_motion,
	.button = pointer_button,
	.axis = pointer_axis,
	.frame = pointer_frame,
	.axis_source = pointer_axis_source,
	.axis_stop = pointer_axis_stop,
	.axis_discrete = pointer_axis_discrete,
#ifdef WL_POINTER_AXIS_VALUE120_SINCE_VERSION
	.axis_value120 = pointer_axis_value120,
#endif
};

static void keyboard_keymap(void *data, struct wl_keyboard *k, uint32_t format, int32_t fd, uint32_t size)
{
	close(fd);	/* keys go by position (evdev code), not by symbol */
}

static void keyboard_enter(void *data, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s,
			   struct wl_array *keys)
{
}

static void keyboard_leave(void *data, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s)
{
	release_all();
}

static void keyboard_key(void *data, struct wl_keyboard *k, uint32_t serial, uint32_t time, uint32_t key,
			 uint32_t state)
{
	uint8_t usage = key < sizeof(hid_usage) ? hid_usage[key] : 0;
	bool down = state == WL_KEYBOARD_KEY_STATE_PRESSED;

	if (!usage || down == in.down[usage])
		return;
	in.down[usage] = down;
	send_record(INPUT_KEY, usage, 0, 0, 0, down);
}

static void keyboard_modifiers(void *data, struct wl_keyboard *k, uint32_t serial, uint32_t depressed,
			       uint32_t latched, uint32_t locked, uint32_t group)
{
	/* the modifier keys arrive as keys of their own */
}

static void keyboard_repeat_info(void *data, struct wl_keyboard *k, int32_t rate, int32_t delay)
{
	/* macOS repeats a held key itself */
}

static const struct wl_keyboard_listener keyboard_listener = {
	.keymap = keyboard_keymap,
	.enter = keyboard_enter,
	.leave = keyboard_leave,
	.key = keyboard_key,
	.modifiers = keyboard_modifiers,
	.repeat_info = keyboard_repeat_info,
};

static void seat_capabilities(void *data, struct wl_seat *seat, uint32_t caps)
{
	if ((caps & WL_SEAT_CAPABILITY_POINTER) && !win.pointer) {
		win.pointer = wl_seat_get_pointer(seat);
		wl_pointer_add_listener(win.pointer, &pointer_listener, NULL);
	} else if (!(caps & WL_SEAT_CAPABILITY_POINTER) && win.pointer) {
		wl_pointer_destroy(win.pointer);
		win.pointer = NULL;
	}
	if ((caps & WL_SEAT_CAPABILITY_KEYBOARD) && !win.keyboard) {
		win.keyboard = wl_seat_get_keyboard(seat);
		wl_keyboard_add_listener(win.keyboard, &keyboard_listener, NULL);
	} else if (!(caps & WL_SEAT_CAPABILITY_KEYBOARD) && win.keyboard) {
		wl_keyboard_destroy(win.keyboard);
		win.keyboard = NULL;
	}
}

static void seat_name(void *data, struct wl_seat *seat, const char *name)
{
}

static const struct wl_seat_listener seat_listener = { .capabilities = seat_capabilities, .name = seat_name };

static void registry_global(void *data, struct wl_registry *reg, uint32_t name, const char *iface, uint32_t version)
{
	if (!strcmp(iface, wl_compositor_interface.name) && version >= 4) {
		win.compositor = wl_registry_bind(reg, name, &wl_compositor_interface, 4);
	} else if (!strcmp(iface, wl_shm_interface.name)) {
		win.shm = wl_registry_bind(reg, name, &wl_shm_interface, 1);
	} else if (!strcmp(iface, xdg_wm_base_interface.name)) {
		win.wm_base = wl_registry_bind(reg, name, &xdg_wm_base_interface, 1);
		xdg_wm_base_add_listener(win.wm_base, &wm_base_listener, NULL);
	} else if (!strcmp(iface, wl_seat_interface.name) && !win.seat && in.fd >= 0) {
		axis.version = version < SEAT_VERSION ? version : SEAT_VERSION;
		win.seat = wl_registry_bind(reg, name, &wl_seat_interface, axis.version);
		wl_seat_add_listener(win.seat, &seat_listener, NULL);
	}
}

static void registry_remove(void *data, struct wl_registry *reg, uint32_t name)
{
}

static const struct wl_registry_listener registry_listener = { .global = registry_global,
							       .global_remove = registry_remove };

static void create_buffers(void)
{
	size_t size = (size_t)src.pitch * src.h;
	struct wl_shm_pool *pool;
	uint8_t *mem;
	int fd, b;

	fd = memfd_create("beringia-viewer", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, size * NBUF) < 0)
		die("cannot make the shared buffers: %s", strerror(errno));
	mem = mmap(NULL, size * NBUF, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (mem == MAP_FAILED)
		die("cannot map the shared buffers: %s", strerror(errno));
	pool = wl_shm_create_pool(win.shm, fd, size * NBUF);
	for (b = 0; b < NBUF; b++) {
		fr.pixels[b] = mem + b * size;
		win.buffer[b] = wl_shm_pool_create_buffer(pool, b * size, src.w, src.h, src.pitch,
							  WL_SHM_FORMAT_XRGB8888);
		wl_buffer_add_listener(win.buffer[b], &buffer_listener, (void *)(intptr_t)b);
	}
	wl_shm_pool_destroy(pool);
	close(fd);
}

static void set_title(double fps)
{
	char title[256];

	if (fps < 0)
		snprintf(title, sizeof(title), "%s %ux%u%s", opt.title, src.w, src.h, in.fd < 0 ? " (view only)" : "");
	else
		snprintf(title, sizeof(title), "%s %ux%u - %.0f fps%s", opt.title, src.w, src.h, fps,
			 in.fd < 0 ? " (view only)" : "");
	xdg_toplevel_set_title(win.toplevel, title);
}

/* Once a second: the frame rate in the title (and with --fps on the picture), and the end of --seconds. */
static void every_second(double t)
{
	double fps = win.interval_frames / (t - win.interval_start);

	ov_fps = fps;
	ov_dirty = opt.fps;
	set_title(fps);
	if (opt.seconds && win.nrates < sizeof(win.rates) / sizeof(win.rates[0]))
		win.rates[win.nrates++] = fps + 0.5;
	if (!alive()) {
		fprintf(stderr, "beringia-viewer: the framebuffer went away\n");
		win.running = false;
	}
	win.interval_frames = 0;
	win.interval_start = t;
	if (opt.seconds && t - win.started >= opt.seconds)
		win.running = false;
}

static int run(void)
{
	struct itimerspec its = { .it_interval = { 0, 1000000000 / POLL_HZ }, .it_value = { 0, 1000000000 / POLL_HZ } };
	struct pollfd fds[3];
	struct wl_registry *reg;
	const char *dev = getenv("BERINGIA_INPUT_DEV");
	double t;
	int timer, nfds;

	/* $BERINGIA_INPUT_DEV names another device, as for inject.py, unless --instance chose one */
	if (!dev || !*dev || opt.instance_given)
		dev = input_path;
	if (!opt.view_only) {
		struct stat st;

		in.fd = open(dev, O_WRONLY | O_CLOEXEC);
		if (in.fd >= 0 && (fstat(in.fd, &st) < 0 || !S_ISCHR(st.st_mode))) {
			/* A regular file at the device path (a stale "wb" open by an injector) takes every report and the
			 * guest never sees them: say so instead of presenting a window that cannot be driven. */
			close(in.fd);
			in.fd = -1;
			fprintf(stderr, "beringia-viewer: no input (%s: not a character device): view only\n", dev);
		} else if (in.fd < 0) {
			fprintf(stderr, "beringia-viewer: no input (%s: %s): view only\n", dev, strerror(errno));
		}
	}
	win.display = wl_display_connect(NULL);
	if (!win.display)
		die("cannot connect to the Wayland display (WAYLAND_DISPLAY, XDG_RUNTIME_DIR)");
	reg = wl_display_get_registry(win.display);
	wl_registry_add_listener(reg, &registry_listener, NULL);
	wl_display_roundtrip(win.display);
	if (!win.compositor || !win.shm || !win.wm_base)
		die("the compositor lacks wl_compositor 4, wl_shm or xdg_wm_base");
	create_buffers();
	win.surface = wl_compositor_create_surface(win.compositor);
	win.xdg_surface = xdg_wm_base_get_xdg_surface(win.wm_base, win.surface);
	xdg_surface_add_listener(win.xdg_surface, &xdg_surface_listener, NULL);
	win.toplevel = xdg_surface_get_toplevel(win.xdg_surface);
	xdg_toplevel_add_listener(win.toplevel, &toplevel_listener, NULL);
	xdg_toplevel_set_app_id(win.toplevel, "beringia-viewer");
	xdg_toplevel_set_min_size(win.toplevel, src.w, src.h);
	xdg_toplevel_set_max_size(win.toplevel, src.w, src.h);
	set_title(-1);
	wl_surface_commit(win.surface);
	while (!win.configured)
		if (wl_display_dispatch(win.display) < 0)
			die("lost the Wayland display");

	timer = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC | TFD_NONBLOCK);
	if (timer < 0 || timerfd_settime(timer, 0, &its, NULL) < 0)
		die("timerfd: %s", strerror(errno));
	fds[0] = (struct pollfd){ .fd = wl_display_get_fd(win.display), .events = POLLIN };
	fds[1] = (struct pollfd){ .fd = timer, .events = POLLIN };
	fds[2] = (struct pollfd){ .fd = -1, .events = POLLIN };
	win.running = true;
	win.started = win.interval_start = now();
	next_frame();
	while (win.running && !stop) {
		bool was_waiting, look, tick = false;

		while (wl_display_prepare_read(win.display))
			wl_display_dispatch_pending(win.display);
		if (wl_display_flush(win.display) < 0 && errno != EAGAIN) {
			wl_display_cancel_read(win.display);
			break;
		}
		if (src.link && bgr_link_client_fd(src.link) >= 0) {
			fds[2].fd = bgr_link_client_fd(src.link);
			fds[2].events = POLLIN;
			fds[2].revents = 0;
		} else {
			fds[2].fd = -1;		/* no link (or between reconnects): the timer still looks */
		}
		nfds = fds[2].fd >= 0 ? 3 : 2;
		if (poll(fds, nfds, -1) < 0) {
			wl_display_cancel_read(win.display);
			if (errno == EINTR)
				continue;
			break;
		}
		if (fds[0].revents & POLLIN) {
			if (wl_display_read_events(win.display) < 0)
				break;
		} else {
			wl_display_cancel_read(win.display);
		}
		was_waiting = win.waiting;
		if (wl_display_dispatch_pending(win.display) < 0)
			break;
		/* the compositor has shown the last frame (look for the next one at once), or it is time to look again */
		look = was_waiting && !win.waiting;
		if (fds[1].revents & POLLIN) {
			uint64_t ticks;

			if (read(timer, &ticks, sizeof(ticks)) < 0)
				ticks = 0;
			look = tick = true;
			t = now();
			if (t - win.interval_start >= 1)
				every_second(t);
		}
		if (nfds > 2 && (fds[2].revents & (POLLIN | POLLHUP | POLLERR)))
			look = true;	/* a frame or a BYE waits: look at the link now */
		if (look && win.running && !win.waiting && !win.pending)
			next_frame();
		/* the dump's interval runs on while nothing is committed: the picture the window shows, which this
		 * tick's look has just found unchanged (no look while a frame callback is outstanding: no row) */
		if (tick && win.frames && !win.waiting && !win.pending)
			dump_present(fr.pixels[win.last]);
	}
	t = now() - win.started;
	release_all();
	if (win.grabs)
		printf("beringia-viewer: %u frames in %.1f s: %.1f fps; per look %.2f ms (%.1f%% of the tiles changed), "
		       "per frame %.2f ms of copying\n", win.frames, t, win.frames / t, win.grab_s * 1000 / win.grabs,
		       win.tiles * 100 / win.grabs / fr.n, win.frames ? win.fill_s * 1000 / win.frames : 0.0);
	if (win.nrates) {
		unsigned int i;

		printf("beringia-viewer: frames in each second:");
		for (i = 0; i < win.nrates; i++)
			printf(" %u", win.rates[i]);
		printf("\n");
	}
	wl_display_disconnect(win.display);
	return 0;
}

/* ---- --bench ---- */

static int bench(unsigned int n)
{
	double t, dt, all = 0, with = 0, without = 0, max = 0, tiles = 0;
	unsigned int i, y, changed = 0, bad = 0;
	int b, k;

	for (b = 0; b < NBUF; b++)
		if (!(fr.pixels[b] = calloc(src.h, src.pitch)))
			die("out of memory");
	for (i = 0; i < n; i++) {
		t = now();
		k = grab();
		if (k < 0)
			return 1;
		fill(i % NBUF);
		memset(fr.damage, 0, fr.n);
		dt = now() - t;
		all += dt;
		max = dt > max ? dt : max;
		if (k) {
			changed++;
			with += dt;
			tiles += k;
		} else {
			without += dt;
		}
	}
	printf("%ux%u from %s (%s%s): %u cycles, %.3f ms each (max %.3f)\n", src.w, src.h, opt.fb,
	       src.map ? "mapped" : "read", src.flush ? ", lines flushed" : "", n, all * 1000 / n, max * 1000);
	if (changed)
		printf("  %u with changes: %.3f ms each, %.1f%% of the tiles changed\n", changed, with * 1000 / changed,
		       tiles * 100 / changed / fr.n);
	if (n > changed)
		printf("  %u without: %.3f ms each\n", n - changed, without * 1000 / (n - changed));
	/* both buffers brought up to date must hold the source as it is now (meaningful when it is still) */
	if (grab() < 0)
		return 1;
	for (b = 0; b < NBUF; b++)
		fill(b);
	if (!src.map && read_frame())
		return 1;
	for (b = 0; b < NBUF; b++)
		for (y = 0; y < src.h; y++)
			bad += memcmp(fr.pixels[b] + (size_t)y * src.pitch,
				      (src.map ? src.map : src.buf) + (size_t)y * src.stride, src.pitch) != 0;
	if (bad)
		printf("check: %u rows of the buffers differ from the source (it was still changing?)\n", bad);
	else
		printf("check: both buffers match the source\n");
	return 0;
}

static void usage(void)
{
	fprintf(stderr, "usage: beringia-viewer [--instance N] [--fb PATH] [--size WxH] [--view-only] [--title TEXT] "
			"[--fps] [--seconds N] [--no-flush] [--read] [--trace-input] [--link PATH] [--no-link] "
			"[--bench N]\n");
	exit(2);
}

int main(int argc, char **argv)
{
	static const struct option longopts[] = {
		{ "fb", required_argument, NULL, 'f' },
		{ "instance", required_argument, NULL, 'i' },
		{ "size", required_argument, NULL, 's' },
		{ "bench", required_argument, NULL, 'b' },
		{ "view-only", no_argument, NULL, 'v' },
		{ "title", required_argument, NULL, 't' },
		{ "fps", no_argument, NULL, 'F' },
		{ "seconds", required_argument, NULL, 'S' },
		{ "no-flush", no_argument, NULL, 'n' },
		{ "read", no_argument, NULL, 'r' },
		{ "trace-input", no_argument, NULL, 'T' },
		{ "link", required_argument, NULL, 'L' },
		{ "no-link", no_argument, NULL, 'N' },
		{ "help", no_argument, NULL, 'h' },
		{ 0 }
	};
	struct sigaction sa = { 0 };
	const char *sfx;
	int c;

	opt.instance = getenv("BERINGIA_INSTANCE");
	while ((c = getopt_long(argc, argv, "", longopts, NULL)) != -1) {
		switch (c) {
		case 'f':
			opt.fb = optarg;
			break;
		case 'i':
			opt.instance = optarg;
			opt.instance_given = true;
			break;
		case 's':
			if (sscanf(optarg, "%ux%u", &opt.w, &opt.h) != 2 || !opt.w || !opt.h)
				usage();
			break;
		case 'b':
			opt.bench = strtoul(optarg, NULL, 0);
			if (!opt.bench)
				usage();
			break;
		case 'v':
			opt.view_only = true;
			break;
		case 't':
			opt.title = optarg;
			break;
		case 'F':
			opt.fps = true;
			break;
		case 'S':
			opt.seconds = strtoul(optarg, NULL, 0);
			break;
		case 'n':
			opt.no_flush = true;
			break;
		case 'r':
			opt.read = true;
			break;
		case 'T':
			opt.trace_input = true;
			break;
		case 'L':
			opt.link = optarg;
			break;
		case 'N':
			opt.no_link = true;
			break;
		default:
			usage();
		}
	}
	if (optind != argc)
		usage();
	/* instance N's devices (docs/adr/0009-two-instances.md): no suffix for instance 0, as before */
	sfx = opt.instance && *opt.instance && strcmp(opt.instance, "0") ? opt.instance : "";
	if (strspn(sfx, "0123456789") != strlen(sfx) || strlen(sfx) > 3)
		die("not an instance number: %s", sfx);
	instance_num = *sfx ? (int)strtol(sfx, NULL, 10) : 0;
	snprintf(instance_sfx, sizeof(instance_sfx), "%s", sfx);
	snprintf(fb_path, sizeof(fb_path), DEFAULT_FB "%s", sfx);
	snprintf(input_path, sizeof(input_path), DEFAULT_INPUT "%s", sfx);
	snprintf(title, sizeof(title), "Beringia%s%s", *sfx ? " " : "", sfx);
	if (!opt.fb)
		opt.fb = fb_path;
	if (!opt.title)
		opt.title = title;
	sa.sa_handler = on_sigbus;
	sigaction(SIGBUS, &sa, NULL);
	sa.sa_handler = on_signal;
	sigaction(SIGINT, &sa, NULL);
	sigaction(SIGTERM, &sa, NULL);
	dump_init();
	open_source();
	alloc_tiles();
	setvbuf(stdout, NULL, _IOLBF, 0);
	return opt.bench ? bench(opt.bench) : run();
}
