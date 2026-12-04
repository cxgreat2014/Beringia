// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-capture - Route C V1: the guest capture agent (ScreenCaptureKit -> the capture ring).
 *
 * Enumerates the shareable windows, picks one (by id, owner or title, else the largest on-screen layer-0 window) or,
 * with --all, up to 16 of them by area (the frontmost application's windows at 120 fps, the others at --fps), starts
 * an SCStream per window with BGRA output, and sends every complete frame to beringia-gpud over the capture ring of
 * gpu/remote/capture.h: one ring of its own, opened with BERINGIA_GPU_METHOD_OPEN_FLAGS and
 * BERINGIA_GPU_OPEN_CAPTURE (ABI of A2), never the display ring's. bgr_capture_send (gpu/remote/capture_ring.c,
 * compiled in) splits a frame into chunks because data_size is at most 4 MiB and one 1080p frame is 8.29 MB.
 *
 * The ScreenCaptureKit callback queue only copies the frame (and its metadata) into a bounded queue; one sender
 * thread owns the ring and calls bgr_capture_send with a finite deadline. When the ring is full the wait callback
 * backs off for 200 us, so a slow reader (or a stalled gpud) never blocks WindowServer's delivery of later frames.
 * A frame that cannot be sent is dropped and counted; -EPIPE/-ETIMEDOUT leaves the ring mid-message, so the sender
 * closes it and opens a new one (the protocol requires the caller to close such a ring), and the agent continues.
 *
 * --synthetic writes a patterned frame without ScreenCaptureKit: the same ring, meta and chunking, so a P2 run can
 * tell "ring/agent" from "SCK/TCC" when something fails.
 *
 * TCC: screen recording is checked with CGPreflightScreenCaptureAccess before any stream is created (--request also
 * asks for it); an ungranted agent exits without producing a partial stream. A LaunchDaemon is granted by path with
 * tools/disk/tcc-grant.py. --synthetic needs no TCC.
 *
 *   beringia-capture [--owner SUBSTR | --window-id ID | --title SUBSTR | --all]
 *                    [--fps N] [--seconds N] [--synthetic] [--list] [--request] [--verbose]
 *
 * Exit 0 means at least one frame was delivered to the ring; 2 usage, 3 TCC/shareable content, 4 no window,
 * 5 no stream could start, 6 no frame was sent, 8 the capture ring did not open.
 *
 * The user client's selectors are repeated here rather than included from kexts/BeringiaFramebuffer/
 * BeringiaGPUUserClient.h: that header is the kext side's, and a process does not include it (tools/macos/gpuring.c
 * shows the same sequence: IOServiceOpen, OPEN_FLAGS, IOConnectMapMemory64, then the ring in user space).
 */
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <IOKit/IOKitLib.h>
#import <mach/mach.h>
#import <mach/mach_time.h>
#import <mach/mach_vm.h>
#import <mach-o/dyld.h>
#import <errno.h>
#import <limits.h>
#import <math.h>
#import <pthread.h>
#import <signal.h>
#import <stdio.h>
#import <stdlib.h>
#import <string.h>
#import <time.h>
#import <unistd.h>
#include "capture_ring.h"
#include "ring.h"

#define CAPTURE_SERVICE             "BeringiaMetalAccelerator"
#define CAPTURE_CONNECT_TYPE        0x4247524eu         /* 'BGRN', BERINGIA_GPU_CONNECT_TYPE */
#define CAPTURE_MEMORY_RING         0                   /* BERINGIA_GPU_MEMORY_RING */
#define CAPTURE_OPEN_FLAGS_CAPTURE  2u                  /* BERINGIA_GPU_OPEN_CAPTURE (xnu/include/beringia/abi.h) */

enum capture_method {
	CAPTURE_METHOD_OPEN = 0,
	CAPTURE_METHOD_KICK = 1,
	CAPTURE_METHOD_WAIT = 2,
	CAPTURE_METHOD_OPEN_FLAGS = 3,
};

#define CAPTURE_SEND_DEADLINE_NS    (2ull * 1000000000ull)  /* per frame; a full ring is waited on for this long */
#define CAPTURE_QUEUE_BYTES         (64ull << 20)           /* frames waiting for the sender thread */
#define CAPTURE_MAX_WINDOWS         16
#define CAPTURE_FRAME_MAX           (256ull << 20)
#define CAPTURE_SYNTH_WIDTH         1280u
#define CAPTURE_SYNTH_HEIGHT        720u
#define CAPTURE_SYNTH_SURFACE       0x42470001u
#define CAPTURE_SYNTH_FORMAT        0x42475241u             /* 'BGRA' */

typedef struct {
	CGWindowID window_id;
	const char *owner;
	const char *title;
	int all;
	int seconds;
	int fps;
	int fps_given;
	int synthetic;
	int list_only;
	int request;
	int verbose;
} Options;

static volatile sig_atomic_t g_stop;

static void on_signal(int sig)
{
	(void)sig;
	g_stop = 1;
}

static uint64_t mono_ns(void)
{
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

/* ---- the capture ring (one sender thread owns it while capture runs) ---- */

struct agent_ring {
	io_connect_t conn;
	void *base;
	uint64_t map_size;
	uint64_t ring_size;
	uint64_t data_size;
	uint64_t id;
	struct bgr r;
	int open;
};

struct send_item {
	struct send_item *next;
	int kind;                       /* ITEM_FRAME or ITEM_UNMAP */
	struct capture_frame_meta meta;
	uint32_t max_chunk;
	size_t len;
	unsigned char *pixels;
	uint32_t unmap_surface;
	uint64_t unmap_epoch;
};

enum { ITEM_FRAME, ITEM_UNMAP };

struct sender {
	pthread_mutex_t mu;
	pthread_cond_t cv;
	struct send_item *head, *tail;
	size_t queued_bytes;
	int closed;
	int verbose;
	struct agent_ring *ring;
	/* written by the sender thread (or under mu) and read by the reporting loop with __atomic_load_n */
	volatile uint64_t sent, send_drops, send_errors, reopens, bytes_sent;
	volatile uint64_t queue_drops;
	volatile int ring_dead;
};

static int ring_open(struct agent_ring *ring, int verbose)
{
	io_service_t service;
	io_connect_t conn = 0;
	uint64_t in[2], out[4] = { 0 };
	uint32_t nout = 4;
	mach_vm_address_t addr = 0;
	mach_vm_size_t size = 0;
	kern_return_t kr;

	memset(ring, 0, sizeof(*ring));
	service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(CAPTURE_SERVICE));
	if (!service) {
		fprintf(stderr, "beringia-capture: no %s (a run with the remote device loaded)\n", CAPTURE_SERVICE);
		return -1;
	}
	kr = IOServiceOpen(service, mach_task_self(), CAPTURE_CONNECT_TYPE, &conn);
	IOObjectRelease(service);
	if (kr != KERN_SUCCESS) {
		fprintf(stderr, "beringia-capture: IOServiceOpen(%s): %#x\n", CAPTURE_SERVICE, kr);
		return -1;
	}

	/* want is data_size, not the ring size: the kext answers with the size it allocated (it may halve it when
	 * contiguous memory runs short). flags select the capture ring, which gpud serves itself. */
	in[0] = BGR_DATA_MAX;
	in[1] = CAPTURE_OPEN_FLAGS_CAPTURE;
	kr = IOConnectCallScalarMethod(conn, CAPTURE_METHOD_OPEN_FLAGS, in, 2, out, &nout);
	if (kr != KERN_SUCCESS) {
		if (kr == kIOReturnUnsupported)
			fprintf(stderr, "beringia-capture: capture ring: the host has no remote device (OPEN_FLAGS %#x)\n", kr);
		else if (kr == kIOReturnNotAttached)
			fprintf(stderr, "beringia-capture: capture ring: no beringia-gpud on the host (%#x)\n", kr);
		else
			fprintf(stderr, "beringia-capture: capture ring: OPEN_FLAGS(%llu, %u): %#x\n",
				(unsigned long long)BGR_DATA_MAX, CAPTURE_OPEN_FLAGS_CAPTURE, kr);
		IOServiceClose(conn);
		return -1;
	}
	ring->ring_size = out[2];
	ring->data_size = out[1];
	ring->id = out[0];
	kr = IOConnectMapMemory64(conn, CAPTURE_MEMORY_RING, mach_task_self(), &addr, &size, kIOMapAnywhere);
	if (kr != KERN_SUCCESS || size < ring->ring_size) {
		fprintf(stderr, "beringia-capture: capture ring %llu: mapping: %#x (%llu of %llu bytes)\n",
			(unsigned long long)ring->id, kr, (unsigned long long)size,
			(unsigned long long)ring->ring_size);
		IOServiceClose(conn);
		return -1;
	}
	if (bgr_attach(&ring->r, (void *)(uintptr_t)addr, ring->ring_size, 1)) {
		fprintf(stderr, "beringia-capture: capture ring %llu (%llu bytes): not a version 1 ring\n",
			(unsigned long long)ring->id, (unsigned long long)ring->ring_size);
		mach_vm_deallocate(mach_task_self(), addr, size);
		IOServiceClose(conn);
		return -1;
	}
	ring->conn = conn;
	ring->base = (void *)(uintptr_t)addr;
	ring->map_size = size;
	ring->open = 1;
	if (verbose || ring->data_size != BGR_DATA_MAX)
		printf("beringia-capture: capture ring %llu: data_size=%llu ring_size=%llu flags=%#llx\n",
		       (unsigned long long)ring->id, (unsigned long long)ring->data_size,
		       (unsigned long long)ring->ring_size, (unsigned long long)out[3]);
	return 0;
}

static void ring_close(struct agent_ring *ring)
{
	if (!ring->open)
		return;
	mach_vm_deallocate(mach_task_self(), (mach_vm_address_t)(uintptr_t)ring->base,
			   (mach_vm_size_t)ring->map_size);
	IOServiceClose(ring->conn);
	memset(ring, 0, sizeof(*ring));
}

/* Writes one small capture message (a HELLO or an UNMAP) into the ring, waiting for room as capture_ring.c does. */
static int ring_write_message(struct agent_ring *ring, const void *msg, size_t len, uint64_t deadline_ns)
{
	const unsigned char *p = msg;
	size_t n = len;

	for (;;) {
		uint64_t before = ring->r.out_pos;
		size_t k = bgr_write(&ring->r, p, n);

		if (ring->r.out_pos != before) {
			p += k;
			n -= k;
			bgr_publish(&ring->r);
		}
		if (!n && !bgr_pad_pending(&ring->r))
			return 0;
		if (ring->r.broken)
			return -EPIPE;
		if (mono_ns() >= deadline_ns)
			return -ETIMEDOUT;
		usleep(200);
	}
}

static int ring_hello(struct agent_ring *ring)
{
	struct {
		struct bgr_capture_hdr h;
		struct bgr_capture_hello hello;
	} msg;

	memset(&msg, 0, sizeof(msg));
	msg.h.op = BGR_CAPTURE_OP_HELLO;
	msg.h.version = BGR_CAPTURE_VERSION;
	msg.h.len = sizeof(msg.hello);
	msg.hello.version = BGR_CAPTURE_VERSION;
	msg.hello.max_chunk = BGR_CAPTURE_CHUNK_MAX;
	return ring_write_message(ring, &msg, sizeof(msg), mono_ns() + CAPTURE_SEND_DEADLINE_NS);
}

static int ring_write_unmap(struct agent_ring *ring, uint32_t surface_id, uint64_t epoch)
{
	struct {
		struct bgr_capture_hdr h;
		struct bgr_capture_unmap unmap;
	} msg;

	memset(&msg, 0, sizeof(msg));
	msg.h.op = BGR_CAPTURE_OP_UNMAP;
	msg.h.version = BGR_CAPTURE_VERSION;
	msg.h.len = sizeof(msg.unmap);
	msg.unmap.surface_id = surface_id;
	msg.unmap.epoch = epoch;
	return ring_write_message(ring, &msg, sizeof(msg), mono_ns() + CAPTURE_SEND_DEADLINE_NS);
}

static void queue_init(struct sender *s, struct agent_ring *ring, int verbose)
{
	memset(s, 0, sizeof(*s));
	pthread_mutex_init(&s->mu, NULL);
	pthread_cond_init(&s->cv, NULL);
	s->ring = ring;
	s->verbose = verbose;
}

static void queue_close(struct sender *s)
{
	pthread_mutex_lock(&s->mu);
	s->closed = 1;
	pthread_cond_broadcast(&s->cv);
	pthread_mutex_unlock(&s->mu);
}

/* Takes ownership of pixels (freed here when the frame is refused). 0: queued, -1: dropped (counted). */
static int queue_push(struct sender *s, const struct capture_frame_meta *meta, unsigned char *pixels, size_t len,
		      uint32_t max_chunk)
{
	struct send_item *item = calloc(1, sizeof(*item));

	if (!item) {
		free(pixels);
		__atomic_fetch_add(&s->queue_drops, 1, __ATOMIC_RELAXED);
		return -1;
	}
	item->kind = ITEM_FRAME;
	item->meta = *meta;
	item->pixels = pixels;
	item->len = len;
	item->max_chunk = max_chunk;

	pthread_mutex_lock(&s->mu);
	if (s->closed || s->queued_bytes + len > CAPTURE_QUEUE_BYTES) {
		__atomic_fetch_add(&s->queue_drops, 1, __ATOMIC_RELAXED);
		pthread_mutex_unlock(&s->mu);
		free(pixels);
		free(item);
		return -1;
	}
	s->queued_bytes += len;
	if (s->tail)
		s->tail->next = item;
	else
		s->head = item;
	s->tail = item;
	pthread_cond_signal(&s->cv);
	pthread_mutex_unlock(&s->mu);
	return 0;
}

/* Control messages are small and never dropped for space. */
static void queue_push_unmap(struct sender *s, uint32_t surface_id, uint64_t epoch)
{
	struct send_item *item = calloc(1, sizeof(*item));

	if (!item)
		return;
	item->kind = ITEM_UNMAP;
	item->unmap_surface = surface_id;
	item->unmap_epoch = epoch;
	pthread_mutex_lock(&s->mu);
	if (s->closed) {
		pthread_mutex_unlock(&s->mu);
		free(item);
		return;
	}
	if (s->tail)
		s->tail->next = item;
	else
		s->head = item;
	s->tail = item;
	pthread_cond_signal(&s->cv);
	pthread_mutex_unlock(&s->mu);
}

static struct send_item *queue_pop(struct sender *s)
{
	struct send_item *item;

	pthread_mutex_lock(&s->mu);
	while (!s->head && !s->closed)
		pthread_cond_wait(&s->cv, &s->mu);
	item = s->head;
	if (item) {
		s->head = item->next;
		if (!s->head)
			s->tail = NULL;
		if (item->kind == ITEM_FRAME)
			s->queued_bytes -= item->len;
	}
	pthread_mutex_unlock(&s->mu);
	return item;
}

static void send_wait(void *ctx)
{
	(void)ctx;
	usleep(200);
}

/* The sender thread owns the ring: after -EPIPE/-ETIMEDOUT the ring is mid-message and must be closed, so open a new
 * one and announce it again. Frames of the old ring are gone; gpud forgets its surfaces when the old ring closes. */
static void sender_ring_reopen(struct sender *s)
{
	struct agent_ring *ring = s->ring;
	int closed;

	__atomic_fetch_add(&s->reopens, 1, __ATOMIC_RELAXED);
	ring_close(ring);
	pthread_mutex_lock(&s->mu);
	closed = s->closed;
	pthread_mutex_unlock(&s->mu);
	if (closed)
		return;         /* shutting down: the ring is closed and nothing more will be sent */
	for (int attempt = 0; attempt < 3; attempt++) {
		usleep(100000);
		if (ring_open(ring, s->verbose) == 0) {
			if (ring_hello(ring) == 0) {
				fprintf(stderr, "beringia-capture: capture ring re-opened: id=%llu data_size=%llu\n",
					(unsigned long long)ring->id, (unsigned long long)ring->data_size);
				return;
			}
			ring_close(ring);
		}
	}
	fprintf(stderr, "beringia-capture: capture ring: no new ring after 3 attempts; frames are dropped\n");
	__atomic_store_n(&s->ring_dead, 1, __ATOMIC_RELEASE);
}

static void *sender_main(void *arg)
{
	struct sender *s = arg;

	for (;;) {
		struct send_item *item = queue_pop(s);

		if (!item)
			break;
		if (item->kind == ITEM_UNMAP) {
			if (s->ring->open) {
				int rc = ring_write_unmap(s->ring, item->unmap_surface, item->unmap_epoch);

				if (rc) {
					fprintf(stderr, "beringia-capture: capture ring: UNMAP surface %u: %s\n",
						item->unmap_surface, strerror(-rc));
					/* A message interrupted mid-way leaves the ring unusable, exactly as for a frame. */
					if (rc == -EPIPE || rc == -ETIMEDOUT)
						sender_ring_reopen(s);
				}
			}
			free(item);
			continue;
		}
		if (s->ring->open) {
			uint64_t deadline = mono_ns() + CAPTURE_SEND_DEADLINE_NS;
			int rc = bgr_capture_send(&s->ring->r, &item->meta, item->pixels, item->len, item->max_chunk,
						  deadline, send_wait, NULL);

			if (rc == 0) {
				__atomic_fetch_add(&s->sent, 1, __ATOMIC_RELAXED);
				__atomic_fetch_add(&s->bytes_sent, item->len, __ATOMIC_RELAXED);
			} else {
				__atomic_fetch_add(&s->send_drops, 1, __ATOMIC_RELAXED);
				__atomic_fetch_add(&s->send_errors, 1, __ATOMIC_RELAXED);
				fprintf(stderr,
					"beringia-capture: capture ring %llu: frame %llu of surface %u: %s%s\n",
					(unsigned long long)s->ring->id, (unsigned long long)item->meta.frame,
					item->meta.surface_id, strerror(-rc),
					(rc == -EPIPE || rc == -ETIMEDOUT) ? "; reopening the ring" : "");
				if (rc == -EPIPE || rc == -ETIMEDOUT)
					sender_ring_reopen(s);
			}
		} else {
			__atomic_fetch_add(&s->send_drops, 1, __ATOMIC_RELAXED);
		}
		free(item->pixels);
		free(item);
	}
	return NULL;
}

/* ---- ScreenCaptureKit ---- */

static const char *status_name(int status)
{
	switch (status) {
	case SCFrameStatusComplete: return "complete";
	case SCFrameStatusIdle: return "idle";
	case SCFrameStatusBlank: return "blank";
	case SCFrameStatusSuspended: return "suspended";
	case SCFrameStatusStarted: return "started";
	case SCFrameStatusStopped: return "stopped";
	default: return "other";
	}
}

static int sample_status(CFDictionaryRef info)
{
	CFTypeRef value;
	int status = -1;

	if (!info)
		return -1;
	value = CFDictionaryGetValue(info, (__bridge CFStringRef)SCStreamFrameInfoStatus);
	if (value && CFGetTypeID(value) == CFNumberGetTypeID())
		CFNumberGetValue((CFNumberRef)value, kCFNumberIntType, &status);
	return status;
}

/* The attachment is a mach absolute time (the moment WindowServer displayed the frame); ns from the timebase. */
static uint64_t sample_display_time(CFDictionaryRef info)
{
	static mach_timebase_info_data_t timebase;
	static dispatch_once_t timebase_once;
	CFTypeRef value;
	int64_t ticks = 0;
	uint64_t whole, rem;

	if (!info)
		return 0;
	value = CFDictionaryGetValue(info, (__bridge CFStringRef)SCStreamFrameInfoDisplayTime);
	if (!value || CFGetTypeID(value) != CFNumberGetTypeID())
		return 0;
	if (!CFNumberGetValue((CFNumberRef)value, kCFNumberSInt64Type, &ticks) || ticks <= 0)
		return 0;
	dispatch_once(&timebase_once, ^{
		mach_timebase_info(&timebase);
	});
	whole = (uint64_t)ticks / timebase.denom;
	rem = (uint64_t)ticks % timebase.denom;
	return whole * timebase.numer + rem * timebase.numer / timebase.denom;
}

/* The union of the frame's dirty rectangles, in pixels, clamped to the surface; the whole surface if none came. */
static void sample_dirty_rect(CFDictionaryRef info, uint32_t width, uint32_t height, struct capture_frame_meta *meta)
{
	CFTypeRef value;
	NSArray *rects;
	CGFloat x0 = CGFLOAT_MAX, y0 = CGFLOAT_MAX, x1 = -CGFLOAT_MAX, y1 = -CGFLOAT_MAX;
	BOOL any = NO;
	uint32_t ix0, iy0, ix1, iy1;

	meta->dirty_x = 0;
	meta->dirty_y = 0;
	meta->dirty_w = width;
	meta->dirty_h = height;
	if (!info)
		return;
	value = CFDictionaryGetValue(info, (__bridge CFStringRef)SCStreamFrameInfoDirtyRects);
	if (!value || CFGetTypeID(value) != CFArrayGetTypeID())
		return;
	rects = (__bridge NSArray *)value;
	for (id element in rects) {
		CGRect r;

		if (![element isKindOfClass:[NSValue class]])
			continue;
		r = [(NSValue *)element rectValue];
		if (r.size.width <= 0 || r.size.height <= 0)
			continue;
		any = YES;
		if (CGRectGetMinX(r) < x0)
			x0 = CGRectGetMinX(r);
		if (CGRectGetMinY(r) < y0)
			y0 = CGRectGetMinY(r);
		if (CGRectGetMaxX(r) > x1)
			x1 = CGRectGetMaxX(r);
		if (CGRectGetMaxY(r) > y1)
			y1 = CGRectGetMaxY(r);
	}
	if (!any)
		return;
	if (x0 < 0)
		x0 = 0;
	if (y0 < 0)
		y0 = 0;
	if (x1 > width)
		x1 = width;
	if (y1 > height)
		y1 = height;
	if (x1 <= x0 || y1 <= y0)
		return;
	ix0 = (uint32_t)x0;
	iy0 = (uint32_t)y0;
	ix1 = (uint32_t)x1;
	iy1 = (uint32_t)y1;
	if (x1 > (CGFloat)ix1)
		ix1++;
	if (y1 > (CGFloat)iy1)
		iy1++;
	if (ix1 > width)
		ix1 = width;
	if (iy1 > height)
		iy1 = height;
	if (ix1 <= ix0 || iy1 <= iy0)
		return;
	meta->dirty_x = ix0;
	meta->dirty_y = iy0;
	meta->dirty_w = ix1 - ix0;
	meta->dirty_h = iy1 - iy0;
}

@class CaptureStream;

@interface CaptureStream : NSObject <SCStreamOutput, SCStreamDelegate>
@property (nonatomic, assign) struct sender *sender;
@property (nonatomic, assign) uint32_t window_id;
@property (nonatomic, assign) BOOL verbose;
@property (nonatomic, copy) NSString *label;
@property (atomic) BOOL accepting;
@property (nonatomic, assign) uint32_t surface_id;      /* last surface this stream sent */
@property (nonatomic, assign) uint64_t epoch;           /* increments on a resize or a new surface */
@property (nonatomic, assign) uint64_t frame;           /* per-surface monotonic */
@property (nonatomic, assign) uint32_t last_width, last_height, last_stride;
@property (atomic) uint64_t complete_frames;
@property (atomic) uint64_t other_frames;
@property (atomic) uint64_t bad_frames;
@property (atomic) uint64_t lock_failures;
@property (atomic) uint64_t queued;
@property (atomic) uint64_t queue_drops;
@end

@implementation CaptureStream

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
	  ofType:(SCStreamOutputType)type
{
	(void)stream;
	if (type != SCStreamOutputTypeScreen || !self.accepting)
		return;

	@autoreleasepool {
		CFArrayRef attachments;
		CFDictionaryRef info = NULL;
		CVPixelBufferRef pixels;
		IOSurfaceRef surface;
		const void *base;
		uint32_t surface_id, width, height, stride, format;
		uint64_t total;
		size_t len;
		uint64_t old_epoch = self.epoch;
		uint32_t old_surface = self.surface_id;
		BOOL changed;
		unsigned char *copy;
		struct capture_frame_meta meta;
		int status;

		attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
		if (attachments && CFArrayGetCount(attachments) > 0)
			info = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
		status = sample_status(info);
		if (status != SCFrameStatusComplete) {
			__atomic_fetch_add(&self->_other_frames, 1, __ATOMIC_RELAXED);
			return;
		}

		pixels = CMSampleBufferGetImageBuffer(sampleBuffer);
		surface = pixels ? CVPixelBufferGetIOSurface(pixels) : NULL;
		if (!surface) {
			__atomic_fetch_add(&self->_bad_frames, 1, __ATOMIC_RELAXED);
			return;
		}
		surface_id = IOSurfaceGetID(surface);
		width = (uint32_t)IOSurfaceGetWidth(surface);
		height = (uint32_t)IOSurfaceGetHeight(surface);
		stride = (uint32_t)IOSurfaceGetBytesPerRow(surface);
		format = IOSurfaceGetPixelFormat(surface);
		if (!format)
			format = CAPTURE_SYNTH_FORMAT;
		total = (uint64_t)stride * height;
		len = (size_t)total;
		if (!width || !height || !stride || total > CAPTURE_FRAME_MAX || total != len) {
			__atomic_fetch_add(&self->_bad_frames, 1, __ATOMIC_RELAXED);
			return;
		}

		/* A new IOSurface or a new geometry is a new epoch; frames of the old one must not be mixed with it. */
		changed = self.surface_id && (surface_id != self.surface_id || width != self.last_width ||
					      height != self.last_height || stride != self.last_stride);
		if (changed) {
			self.epoch = old_epoch + 1;
			queue_push_unmap(self.sender, old_surface, old_epoch);
		}
		if (surface_id != self.surface_id) {
			self.surface_id = surface_id;
			self.frame = 0;
		}
		self.frame++;

		copy = malloc(len);
		if (!copy) {
			__atomic_fetch_add(&self->_bad_frames, 1, __ATOMIC_RELAXED);
			return;
		}
		base = IOSurfaceGetBaseAddress(surface);
		if (!base || IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL) != kIOReturnSuccess) {
			free(copy);
			if (base)
				__atomic_fetch_add(&self->_lock_failures, 1, __ATOMIC_RELAXED);
			else
				__atomic_fetch_add(&self->_bad_frames, 1, __ATOMIC_RELAXED);
			return;
		}
		memcpy(copy, base, len);
		IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);

		memset(&meta, 0, sizeof(meta));
		meta.surface_id = surface_id;
		meta.window_id = self.window_id;
		meta.frame = self.frame;
		meta.epoch = self.epoch;
		meta.display_time = sample_display_time(info);
		meta.width = width;
		meta.height = height;
		meta.stride = stride;
		meta.format = format;
		sample_dirty_rect(info, width, height, &meta);

		if (self.verbose || self.complete_frames < 3)
			printf("beringia-capture: %s: frame %llu status=%s ios=%u %ux%u bpr=%u epoch=%llu display=%llu "
			       "dirty=%u,%u %ux%u\n",
			       self.label.UTF8String ?: "?", (unsigned long long)self.frame, status_name(status),
			       surface_id, width, height, stride, (unsigned long long)self.epoch,
			       (unsigned long long)meta.display_time, meta.dirty_x, meta.dirty_y, meta.dirty_w,
			       meta.dirty_h);
		__atomic_fetch_add(&self->_complete_frames, 1, __ATOMIC_RELAXED);
		if (queue_push(self.sender, &meta, copy, len, BGR_CAPTURE_CHUNK_MAX) == 0)
			__atomic_fetch_add(&self->_queued, 1, __ATOMIC_RELAXED);
		else
			__atomic_fetch_add(&self->_queue_drops, 1, __ATOMIC_RELAXED);
		self.last_width = width;
		self.last_height = height;
		self.last_stride = stride;
	}
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error
{
	(void)stream;
	self.accepting = NO;
	fprintf(stderr, "beringia-capture: %s: stream stopped: %s (%s %ld)\n", self.label.UTF8String ?: "?",
		error.localizedDescription.UTF8String ?: "?", error.domain.UTF8String ?: "?", (long)error.code);
}

@end

@interface StreamSlot : NSObject
@property (nonatomic, strong) SCStream *stream;
@property (nonatomic, strong) CaptureStream *output;
@end

@implementation StreamSlot
@end

static void print_window(SCWindow *window, int index)
{
	NSString *owner = window.owningApplication.applicationName ?: @"?";
	NSString *bundle = window.owningApplication.bundleIdentifier ?: @"?";
	NSString *title = window.title ?: @"";

	printf("beringia-capture:   [%d] id=%u pid=%d layer=%ld onscreen=%d %.0fx%.0f@%.0f,%.0f owner='%s' "
	       "bundle='%s' title='%s'\n",
	       index, (unsigned)window.windowID,
	       window.owningApplication ? window.owningApplication.processID : -1, (long)window.windowLayer,
	       window.onScreen ? 1 : 0, window.frame.size.width, window.frame.size.height,
	       window.frame.origin.x, window.frame.origin.y, owner.UTF8String, bundle.UTF8String,
	       title.UTF8String);
}

/* capture-probe's selection, plus --all: on-screen layer-0 windows, not this process's, largest first. */
static NSArray<SCWindow *> *select_windows(SCShareableContent *content, const Options *options)
{
	NSMutableArray<SCWindow *> *selected = [NSMutableArray array];
	NSArray<SCWindow *> *windows = content.windows ?: @[];
	pid_t self = getpid();

	printf("beringia-capture: shareable windows=%ld displays=%ld applications=%ld\n", (long)windows.count,
	       (long)content.displays.count, (long)content.applications.count);
	for (NSUInteger i = 0; i < windows.count; i++) {
		SCWindow *window = windows[i];

		print_window(window, (int)i);
		if (options->window_id && window.windowID != options->window_id)
			continue;
		if (options->owner && !(window.owningApplication.applicationName &&
					[window.owningApplication.applicationName
					    containsString:[NSString stringWithUTF8String:options->owner]]))
			continue;
		if (options->title && !(window.title &&
					[window.title containsString:[NSString stringWithUTF8String:options->title]]))
			continue;
		if (window.owningApplication && window.owningApplication.processID == self)
			continue;
		if (!window.onScreen || window.windowLayer != 0)
			continue;
		if ((double)window.frame.size.width * (double)window.frame.size.height <= 0)
			continue;
		[selected addObject:window];
	}
	[selected sortUsingComparator:^NSComparisonResult(SCWindow *a, SCWindow *b) {
		double area_a = (double)a.frame.size.width * (double)a.frame.size.height;
		double area_b = (double)b.frame.size.width * (double)b.frame.size.height;

		if (area_a < area_b)
			return NSOrderedDescending;
		if (area_a > area_b)
			return NSOrderedAscending;
		return NSOrderedSame;
	}];
	if (!options->all && selected.count > 1)
		[selected removeObjectsInRange:NSMakeRange(1, selected.count - 1)];
	if (selected.count > CAPTURE_MAX_WINDOWS)
		[selected removeObjectsInRange:NSMakeRange(CAPTURE_MAX_WINDOWS, selected.count - CAPTURE_MAX_WINDOWS)];
	return selected;
}

static int fps_for_window(const Options *options, SCWindow *window, pid_t front_pid)
{
	int fps = options->fps;

	/* --all's default: the focused application's windows get 120 fps instead of 60. An explicit --fps is the rate
	 * for every window, so --fps 30 means 30. */
	if (options->all && !options->fps_given && front_pid > 0 && window.owningApplication &&
	    window.owningApplication.processID == front_pid)
		fps = 120;
	return fps;
}

static StreamSlot *start_stream(SCWindow *window, int fps, struct sender *sender, int verbose)
{
	SCContentFilter *filter;
	SCStreamConfiguration *config;
	CaptureStream *output;
	SCStream *stream;
	StreamSlot *slot;
	dispatch_queue_t queue;
	dispatch_semaphore_t started;
	__block NSError *start_error = nil;
	NSError *error = nil;
	float scale;
	size_t width, height;
	NSString *owner = window.owningApplication.applicationName ?: @"?";
	NSString *title = window.title ?: @"";

	filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
	scale = filter.pointPixelScale;
	if (!(scale >= 1.0f))
		scale = 1.0f;
	width = (size_t)llround(window.frame.size.width * scale);
	height = (size_t)llround(window.frame.size.height * scale);
	if (!width)
		width = 640;
	if (!height)
		height = 360;

	config = [[SCStreamConfiguration alloc] init];
	config.width = width;
	config.height = height;
	config.minimumFrameInterval = CMTimeMake(1, (int32_t)fps);
	config.pixelFormat = kCVPixelFormatType_32BGRA;
	config.queueDepth = 2;
	config.showsCursor = NO;
	config.capturesAudio = NO;
	config.scalesToFit = YES;
	config.preservesAspectRatio = YES;
	config.colorSpaceName = kCGColorSpaceSRGB;

	output = [[CaptureStream alloc] init];
	output.sender = sender;
	output.window_id = (uint32_t)window.windowID;
	output.verbose = verbose ? YES : NO;
	output.accepting = YES;
	output.epoch = 1;
	output.label = [NSString stringWithFormat:@"window %u ('%@': '%@')", (unsigned)window.windowID, owner, title];

	stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:output];
	if (!stream) {
		fprintf(stderr, "beringia-capture: %s: SCStream init returned nil\n", output.label.UTF8String);
		return nil;
	}
	queue = dispatch_queue_create("org.beringia.capture.stream", DISPATCH_QUEUE_SERIAL);
	if (![stream addStreamOutput:output type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&error]) {
		fprintf(stderr, "beringia-capture: %s: addStreamOutput: %s (%s %ld)\n", output.label.UTF8String,
			error.localizedDescription.UTF8String ?: "?", error.domain.UTF8String ?: "?", (long)error.code);
		return nil;
	}
	started = dispatch_semaphore_create(0);
	[stream startCaptureWithCompletionHandler:^(NSError *e) {
		start_error = e;
		dispatch_semaphore_signal(started);
	}];
	if (dispatch_semaphore_wait(started, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
		fprintf(stderr, "beringia-capture: %s: startCapture timed out\n", output.label.UTF8String);
		[stream stopCaptureWithCompletionHandler:nil];
		return nil;
	}
	if (start_error) {
		fprintf(stderr, "beringia-capture: %s: startCapture: %s (%s %ld)\n", output.label.UTF8String,
			start_error.localizedDescription.UTF8String ?: "?", start_error.domain.UTF8String ?: "?",
			(long)start_error.code);
		[stream stopCaptureWithCompletionHandler:nil];
		return nil;
	}

	printf("beringia-capture: %s started: %zux%zu @ %d fps (filter scale %.2f)\n",
	       output.label.UTF8String, width, height, fps, scale);
	slot = [[StreamSlot alloc] init];
	slot.stream = stream;
	slot.output = output;
	return slot;
}

static void stop_stream(StreamSlot *slot)
{
	dispatch_semaphore_t stopped = dispatch_semaphore_create(0);
	__block NSError *stop_error = nil;

	slot.output.accepting = NO;
	[slot.stream stopCaptureWithCompletionHandler:^(NSError *e) {
		stop_error = e;
		dispatch_semaphore_signal(stopped);
	}];
	if (dispatch_semaphore_wait(stopped, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) != 0) {
		fprintf(stderr, "beringia-capture: %s: stopCapture timed out\n", slot.output.label.UTF8String);
		return;
	}
	if (stop_error)
		fprintf(stderr, "beringia-capture: %s: stopCapture: %s\n", slot.output.label.UTF8String,
			stop_error.localizedDescription.UTF8String ?: "?");
}

/* ---- --synthetic ---- */

static void synth_fill(unsigned char *pixels, uint32_t width, uint32_t height, uint32_t stride, uint64_t frame)
{
	for (uint32_t y = 0; y < height; y++) {
		uint32_t *row = (uint32_t *)(void *)(pixels + (size_t)y * stride);

		for (uint32_t x = 0; x < width; x++) {
			uint32_t red = (x + (uint32_t)(frame * 3)) & 0xff;
			uint32_t green = (y + (uint32_t)(frame * 5)) & 0xff;
			uint32_t blue = (x + y + (uint32_t)(frame * 7)) & 0xff;

			row[x] = 0xff000000u | (red << 16) | (green << 8) | blue;
		}
		if (((y + (uint32_t)frame) % 32) < 4)
			memset(row, 0xff, (size_t)width * 4);
	}
}

static uint64_t synthetic_run(struct sender *sender, const Options *options)
{
	const uint32_t width = CAPTURE_SYNTH_WIDTH, height = CAPTURE_SYNTH_HEIGHT;
	const uint32_t stride = width * 4;
	const size_t len = (size_t)stride * height;
	uint64_t frame = 0;
	uint64_t period = 1000000000ull / (uint64_t)options->fps;
	uint64_t deadline = mono_ns() + (uint64_t)options->seconds * 1000000000ull;
	uint64_t next;
	double last_report = CFAbsoluteTimeGetCurrent();

	printf("beringia-capture: synthetic %ux%u BGRA surface=%u for %d s at %d fps\n", width, height,
	       CAPTURE_SYNTH_SURFACE, options->seconds, options->fps);
	next = mono_ns();
	while (!g_stop && mono_ns() < deadline &&
	       !__atomic_load_n(&sender->ring_dead, __ATOMIC_ACQUIRE)) {
		unsigned char *pixels = malloc(len);
		struct capture_frame_meta meta;
		uint64_t now;
		double report;

		if (!pixels) {
			__atomic_fetch_add(&sender->queue_drops, 1, __ATOMIC_RELAXED);
			break;
		}
		frame++;
		synth_fill(pixels, width, height, stride, frame);
		memset(&meta, 0, sizeof(meta));
		meta.surface_id = CAPTURE_SYNTH_SURFACE;
		meta.window_id = 0;
		meta.frame = frame;
		meta.epoch = 1;
		meta.display_time = 0;
		meta.width = width;
		meta.height = height;
		meta.stride = stride;
		meta.format = CAPTURE_SYNTH_FORMAT;
		meta.dirty_x = 0;
		meta.dirty_y = 0;
		meta.dirty_w = width;
		meta.dirty_h = height;
		queue_push(sender, &meta, pixels, len, BGR_CAPTURE_CHUNK_MAX);

		next += period;
		now = mono_ns();
		if (next > now) {
			struct timespec ts;

			ts.tv_sec = (time_t)((next - now) / 1000000000ull);
			ts.tv_nsec = (long)((next - now) % 1000000000ull);
			nanosleep(&ts, NULL);
		} else {
			next = now;
		}
		report = CFAbsoluteTimeGetCurrent();
		if (report - last_report >= 1.0) {
			printf("beringia-capture: synthetic: frame=%llu sent=%llu queue_drops=%llu send_drops=%llu\n",
			       (unsigned long long)frame,
			       (unsigned long long)__atomic_load_n(&sender->sent, __ATOMIC_RELAXED),
			       (unsigned long long)__atomic_load_n(&sender->queue_drops, __ATOMIC_RELAXED),
			       (unsigned long long)__atomic_load_n(&sender->send_drops, __ATOMIC_RELAXED));
			last_report = report;
		}
	}
	queue_push_unmap(sender, CAPTURE_SYNTH_SURFACE, 1);
	return frame;
}

static void usage(FILE *out)
{
	fprintf(out,
		"usage: beringia-capture [--owner SUBSTR | --window-id ID | --title SUBSTR | --all]\n"
		"                        [--fps N] [--seconds N] [--synthetic] [--list] [--request] [--verbose]\n"
		"  --all       one stream per on-screen layer-0 window (up to 16 by area); with no --fps the focused\n"
		"              application's windows run at 120 fps and the rest at 60\n"
		"  --synthetic patterned frames without ScreenCaptureKit (the ring and the agent only)\n"
		"  exit 0 when at least one frame reached the capture ring\n");
}

/* ---- main ---- */

int main(int argc, char **argv)
{
	Options options = { 0 };
	struct agent_ring ring;
	struct sender sender;
	NSMutableArray<StreamSlot *> *slots;
	NSMutableArray<CaptureStream *> *outputs;
	__block SCShareableContent *content = nil;
	__block NSError *content_error = nil;
	pid_t front_pid = -1;
	int stream_failures = 0;
	int rc = 6;

	options.fps = 60;
	options.seconds = 60;
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--all")) {
			options.all = 1;
		} else if (!strcmp(argv[i], "--synthetic")) {
			options.synthetic = 1;
		} else if (!strcmp(argv[i], "--list")) {
			options.list_only = 1;
		} else if (!strcmp(argv[i], "--request")) {
			options.request = 1;
		} else if (!strcmp(argv[i], "--verbose")) {
			options.verbose = 1;
		} else if (!strcmp(argv[i], "--help")) {
			usage(stdout);
			return 0;
		} else if (i + 1 < argc && !strcmp(argv[i], "--window-id")) {
			options.window_id = (CGWindowID)strtoul(argv[++i], NULL, 0);
		} else if (i + 1 < argc && !strcmp(argv[i], "--owner")) {
			options.owner = argv[++i];
		} else if (i + 1 < argc && !strcmp(argv[i], "--title")) {
			options.title = argv[++i];
		} else if (i + 1 < argc && !strcmp(argv[i], "--seconds")) {
			options.seconds = atoi(argv[++i]);
		} else if (i + 1 < argc && !strcmp(argv[i], "--fps")) {
			options.fps = atoi(argv[++i]);
			options.fps_given = 1;
		} else {
			fprintf(stderr, "beringia-capture: unknown argument %s\n", argv[i]);
			usage(stderr);
			return 2;
		}
	}
	if (options.fps <= 0 || options.fps > 240)
		options.fps = 60;
	if (options.seconds <= 0 || options.seconds > 3600)
		options.seconds = 60;

	setvbuf(stdout, NULL, _IOLBF, 0);
	signal(SIGINT, on_signal);
	signal(SIGTERM, on_signal);
	signal(SIGPIPE, SIG_IGN);

	{
		char path[PATH_MAX];
		uint32_t path_len = sizeof(path);

		if (_NSGetExecutablePath(path, &path_len) != 0)
			snprintf(path, sizeof(path), "?");
		printf("beringia-capture: pid=%d user=%d exe=%s seconds=%d fps=%d mode=%s\n", getpid(), geteuid(),
		       path, options.seconds, options.fps,
		       options.synthetic ? "synthetic" : options.all ? "all-windows" : "one-window");
	}

	if (options.synthetic) {
		pthread_t thread;
		uint64_t produced;
		uint64_t sent;

		if (ring_open(&ring, options.verbose)) {
			fprintf(stderr, "beringia-capture: no capture ring; --synthetic has nothing to send to\n");
			return 8;
		}
		if (ring_hello(&ring)) {
			fprintf(stderr, "beringia-capture: capture ring %llu: HELLO failed\n",
				(unsigned long long)ring.id);
			ring_close(&ring);
			return 8;
		}
		queue_init(&sender, &ring, options.verbose);
		if (pthread_create(&thread, NULL, sender_main, &sender)) {
			fprintf(stderr, "beringia-capture: no sender thread\n");
			ring_close(&ring);
			return 8;
		}
		produced = synthetic_run(&sender, &options);
		queue_close(&sender);
		pthread_join(thread, NULL);
		sent = __atomic_load_n(&sender.sent, __ATOMIC_RELAXED);
		printf("beringia-capture: SUMMARY synthetic frames=%llu sent=%llu bytes=%llu queue_drops=%llu "
		       "send_drops=%llu send_errors=%llu reopens=%llu\n",
		       (unsigned long long)produced, (unsigned long long)sent,
		       (unsigned long long)__atomic_load_n(&sender.bytes_sent, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.queue_drops, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.send_drops, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.send_errors, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.reopens, __ATOMIC_RELAXED));
		ring_close(&ring);
		pthread_mutex_destroy(&sender.mu);
		pthread_cond_destroy(&sender.cv);
		return sent > 0 ? 0 : 6;
	}

	{
		int preflight = CGPreflightScreenCaptureAccess() ? 1 : 0;
		int request = -1;

		if (options.request && !preflight)
			request = CGRequestScreenCaptureAccess() ? 1 : 0;
		printf("beringia-capture: TCC preflight=%d request=%d\n", preflight, request);
		if (!preflight && request != 1) {
			fprintf(stderr,
				"beringia-capture: no screen recording permission: grant it by path (tools/disk/tcc-grant.py "
				"kTCCServiceScreenCapture ...) or run once with --request\n");
			return 3;
		}
	}

	{
		dispatch_semaphore_t got = dispatch_semaphore_create(0);

		[SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *c, NSError *e) {
			content = c;
			content_error = e;
			dispatch_semaphore_signal(got);
		}];
		if (dispatch_semaphore_wait(got, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
			fprintf(stderr, "beringia-capture: shareable content timed out\n");
			return 3;
		}
	}
	if (!content) {
		fprintf(stderr, "beringia-capture: shareable content failed: %s (%s %ld)\n",
			content_error.localizedDescription.UTF8String ?: "?",
			content_error.domain.UTF8String ?: "?", (long)content_error.code);
		return 3;
	}

	{
		NSArray<SCWindow *> *windows = select_windows(content, &options);

		if (options.list_only)
			return 0;
		if (windows.count == 0) {
			fprintf(stderr, "beringia-capture: no matching on-screen layer-0 window\n");
			return 4;
		}

		if (ring_open(&ring, options.verbose)) {
			fprintf(stderr, "beringia-capture: no capture ring; the window surfaces cannot be shown\n");
			return 8;
		}
		if (ring_hello(&ring)) {
			fprintf(stderr, "beringia-capture: capture ring %llu: HELLO failed\n",
				(unsigned long long)ring.id);
			ring_close(&ring);
			return 8;
		}
		queue_init(&sender, &ring, options.verbose);

		{
			NSRunningApplication *front = [[NSWorkspace sharedWorkspace] frontmostApplication];

			if (front)
				front_pid = front.processIdentifier;
		}
		slots = [NSMutableArray array];
		outputs = [NSMutableArray array];
		for (SCWindow *window in windows) {
			int fps = fps_for_window(&options, window, front_pid);
			StreamSlot *slot = start_stream(window, fps, &sender, options.verbose);

			if (!slot) {
				stream_failures++;
				continue;
			}
			[slots addObject:slot];
			[outputs addObject:slot.output];
		}
		if (slots.count == 0) {
			fprintf(stderr, "beringia-capture: no stream could start\n");
			queue_close(&sender);
			ring_close(&ring);
			pthread_mutex_destroy(&sender.mu);
			pthread_cond_destroy(&sender.cv);
			return 5;
		}

		{
			pthread_t thread;
			double started = CFAbsoluteTimeGetCurrent();
			double deadline = started + (double)options.seconds;
			double last_report = started;

			if (pthread_create(&thread, NULL, sender_main, &sender)) {
				fprintf(stderr, "beringia-capture: no sender thread\n");
				for (StreamSlot *slot in slots)
					stop_stream(slot);
				queue_close(&sender);
				ring_close(&ring);
				pthread_mutex_destroy(&sender.mu);
				pthread_cond_destroy(&sender.cv);
				return 8;
			}
			printf("beringia-capture: capturing %lu window(s) for %d s\n", (unsigned long)slots.count,
			       options.seconds);
			while (!g_stop && CFAbsoluteTimeGetCurrent() < deadline &&
			       !__atomic_load_n(&sender.ring_dead, __ATOMIC_ACQUIRE)) {
				NSDate *until = [NSDate dateWithTimeIntervalSinceNow:0.25];

				[[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:until];
				if (CFAbsoluteTimeGetCurrent() - last_report >= 1.0) {
					unsigned long long complete = 0, other = 0, bad = 0;

					for (CaptureStream *output in outputs) {
						complete += output.complete_frames;
						other += output.other_frames;
						bad += output.bad_frames;
					}
					printf("beringia-capture: t=%.0fs sent=%llu queue_drops=%llu send_drops=%llu "
					       "complete=%llu other=%llu bad=%llu\n",
					       CFAbsoluteTimeGetCurrent() - started,
					       (unsigned long long)__atomic_load_n(&sender.sent, __ATOMIC_RELAXED),
					       (unsigned long long)__atomic_load_n(&sender.queue_drops, __ATOMIC_RELAXED),
					       (unsigned long long)__atomic_load_n(&sender.send_drops, __ATOMIC_RELAXED),
					       complete, other, bad);
					last_report = CFAbsoluteTimeGetCurrent();
				}
			}
			for (StreamSlot *slot in slots)
				stop_stream(slot);
			for (CaptureStream *output in outputs)
				if (output.surface_id)
					queue_push_unmap(&sender, output.surface_id, output.epoch);
			queue_close(&sender);
			pthread_join(thread, NULL);
			{
				double elapsed = CFAbsoluteTimeGetCurrent() - started;
				uint64_t sent = __atomic_load_n(&sender.sent, __ATOMIC_RELAXED);

				if (elapsed < 0.001)
					elapsed = 0.001;
				printf("beringia-capture: SUMMARY windows=%lu sent=%llu bytes=%llu queue_drops=%llu "
				       "send_drops=%llu send_errors=%llu reopens=%llu stream_failures=%d elapsed=%.1fs "
				       "avg_fps=%.1f\n",
				       (unsigned long)slots.count, (unsigned long long)sent,
				       (unsigned long long)__atomic_load_n(&sender.bytes_sent, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.queue_drops, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.send_drops, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.send_errors, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.reopens, __ATOMIC_RELAXED),
				       stream_failures, elapsed, (double)sent / elapsed);
				rc = sent > 0 ? 0 : 6;
			}
			for (CaptureStream *output in outputs)
				printf("beringia-capture: %s: complete=%llu other=%llu bad=%llu lock_failed=%llu "
				       "queued=%llu queue_drops=%llu\n",
				       output.label.UTF8String ?: "?",
				       (unsigned long long)output.complete_frames,
				       (unsigned long long)output.other_frames,
				       (unsigned long long)output.bad_frames,
				       (unsigned long long)output.lock_failures, (unsigned long long)output.queued,
				       (unsigned long long)output.queue_drops);
			ring_close(&ring);
			pthread_mutex_destroy(&sender.mu);
			pthread_cond_destroy(&sender.cv);
		}
	}
	return rc;
}
