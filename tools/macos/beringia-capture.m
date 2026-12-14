// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-capture - Route C V1: the guest capture agent (ScreenCaptureKit -> the capture ring).
 *
 * Enumerates the shareable windows, picks one (by id, owner or title, else the largest on-screen layer-0 window) or,
 * with --all, up to 16 of them by area (the frontmost application's windows at 120 fps, the others at --fps), starts
 * an SCStream per window with BGRA output, and sends every complete frame to beringia-gpud over the capture ring of
 * native/include/beringia/capture.h: one ring of its own, opened with BERINGIA_GPU_METHOD_OPEN_FLAGS and
 * BERINGIA_GPU_OPEN_CAPTURE (ABI of A2), never the display ring's. bgr_capture_send (tools/macos/capture_ring.c,
 * compiled in) splits a frame into chunks because data_size is at most 4 MiB and one 1080p frame is 8.29 MB.
 *
 * The ScreenCaptureKit callback queue only copies the frame (and its metadata) into a bounded queue; one sender
 * thread owns the ring and calls bgr_capture_send with a finite deadline. When the ring is full the wait callback
 * backs off for 200 us, so a slow reader (or a stalled gpud) never blocks WindowServer's delivery of later frames.
 * The kick callback is wired, but gpud does not announce BGR_WAIT_DATA for capture rings, so bgr_publish never
 * reports a waiting consumer there and the sender's doorbell is not armed: gpud's 1 ms drain is the working
 * mechanism and the agent's `kicks=` stays 0. The callback is reserved/defensive plumbing. A frame that cannot be
 * sent is dropped and counted; -EPIPE/-ETIMEDOUT leaves the ring mid-message, so the sender closes it and opens a
 * new one (the protocol requires the caller to close such a ring), and the agent continues.
 *
 * --synthetic writes a patterned frame without ScreenCaptureKit: the same ring, meta and chunking, so a capture-agent run can
 * tell "ring/agent" from "SCK/TCC" when something fails.
 *
 * --delay SECONDS sleeps before enumerating the shareable windows, so a RunAtLoad agent installed beside its test
 * windows does not enumerate before they exist (exit 4). --seconds 0 runs until SIGINT/SIGTERM; other out-of-range
 * values are clamped to the defaults (fps 60, seconds 60) as before, and only --seconds 0 has this meaning.
 *
 * TCC: screen recording is checked with CGPreflightScreenCaptureAccess before any stream is created (--request also
 * asks for it); an ungranted agent exits without producing a partial stream. A LaunchDaemon is granted by path with
 * beringia image patch tcc-grant. --synthetic needs no TCC.
 *
 *   beringia-capture [--owner SUBSTR | --window-id ID | --title SUBSTR | --all]
 *                    [--fps N] [--seconds N | --seconds 0] [--delay N] [--synthetic] [--list] [--request] [--verbose]
 *
 * Exit 0 means at least one frame was delivered to the ring; 2 usage, 3 TCC/shareable content, 4 no window,
 * 5 no stream could start, 6 no frame was sent, 8 the capture ring did not open.
 *
 * The user client's selectors are repeated here rather than included from native/macos/kexts/BeringiaFramebuffer/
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
#include "beringia/ring.h"
#import "sck-window.h"

/* The IOAccelerator that serves the remote device's rings carries this property: BeringiaAccelerator on the display
 * when Metal is on the display (beringia_metal with beringia_present, the customer's boot), else BeringiaMetalAccelerator
 * on IOResources (native/macos/kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h, BERINGIA_RING_DEVICE_KEY). The Metal client finds
 * it the same way (gpu/dxg/src/xr_ring.c). Matching the class BeringiaMetalAccelerator found nothing on the customer's
 * boot (run 20261213-023832: "no BeringiaMetalAccelerator"). */
#define CAPTURE_RING_DEVICE_KEY     "BeringiaRingDevice"
#define CAPTURE_CONNECT_TYPE        0x4247524eu         /* 'BGRN', BERINGIA_GPU_CONNECT_TYPE */
#define CAPTURE_MEMORY_RING         0                   /* BERINGIA_GPU_MEMORY_RING */
#define CAPTURE_OPEN_FLAGS_CAPTURE  2u                  /* BERINGIA_GPU_OPEN_CAPTURE (native/include/beringia/abi.h) */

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
	int delay;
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
	volatile uint64_t queue_drops, kicks;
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
	CFMutableDictionaryRef match = IOServiceMatching("IOAccelerator");
	if (match)
		CFDictionarySetValue(match, CFSTR(CAPTURE_RING_DEVICE_KEY), kCFBooleanTrue);
	service = match ? IOServiceGetMatchingService(kIOMainPortDefault, match) : 0;
	if (!service) {
		fprintf(stderr, "beringia-capture: no IOAccelerator with %s (a run with the remote device loaded)\n",
			CAPTURE_RING_DEVICE_KEY);
		return -1;
	}
	kr = IOServiceOpen(service, mach_task_self(), CAPTURE_CONNECT_TYPE, &conn);
	IOObjectRelease(service);
	if (kr != KERN_SUCCESS) {
		fprintf(stderr, "beringia-capture: IOServiceOpen(the ring device): %#x\n", kr);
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

/*
 * The guest's doorbell: BERINGIA_CALL_GPU_KICK for this ring, exactly as the loader's ring library kicks after a
 * produce or consume. It is kept as reserved/defensive plumbing: gpud does not announce BGR_WAIT_DATA for capture
 * rings, so bgr_publish never answers "waiting" and this is not called on the capture path; gpud's 1 ms drain is
 * what reads the ring, and the agent's `kicks=` therefore stays 0.
 */
static kern_return_t ring_kick(struct agent_ring *ring)
{
	if (!ring->open)
		return kIOReturnNotOpen;
	return IOConnectCallScalarMethod(ring->conn, CAPTURE_METHOD_KICK, NULL, 0, NULL, NULL);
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
			if (bgr_publish(&ring->r))
				ring_kick(ring);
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

static void sender_kick(void *ctx)
{
	struct sender *s = ctx;

	if (ring_kick(s->ring) == KERN_SUCCESS)
		__atomic_fetch_add(&s->kicks, 1, __ATOMIC_RELAXED);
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
			const struct bgr_capture_callbacks cb = { send_wait, sender_kick, s };
			int rc = bgr_capture_send(&s->ring->r, &item->meta, item->pixels, item->len, item->max_chunk,
						  deadline, &cb);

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

/* The window selection, filter/configuration and the frame attachments (status, dirty rectangle union, display
 * time) are sck-window.h's, shared with capture-probe. */

@class CaptureStream;

@interface CaptureStream : NSObject <SCStreamOutput, SCStreamDelegate>
@property (nonatomic, assign) struct sender *sender;
@property (nonatomic, assign) uint32_t window_id;
@property (nonatomic, assign) int32_t window_x;         /* the window's screen origin, guest points */
@property (nonatomic, assign) int32_t window_y;
@property (nonatomic, assign) int fps;
@property (nonatomic, assign) float scale;
@property (nonatomic, assign) BOOL verbose;
@property (nonatomic, copy) NSString *label;
@property (atomic) BOOL accepting;
@property (atomic) BOOL closed;                         /* the window is gone: stop observing it */
@property (atomic) size_t configured_width, configured_height;
@property (nonatomic, assign) uint32_t surface_id;      /* last surface this stream sent */
@property (nonatomic, assign) uint64_t epoch;           /* increments on a resize or a new surface */
@property (nonatomic, assign) uint64_t frame;           /* per-surface monotonic */
@property (nonatomic, assign) uint32_t last_width, last_height, last_stride;
@property (nonatomic, assign) int last_status;
@property (atomic) uint64_t complete_frames;
@property (atomic) uint64_t other_frames;
@property (atomic) uint64_t bad_frames;
@property (atomic) uint64_t lock_failures;
@property (atomic) uint64_t queued;
@property (atomic) uint64_t queue_drops;
- (void)unmapSurface;          /* withdraw {surface_id, epoch}, keep accepting a later Complete frame */
- (void)stopAndUnmap;          /* withdraw and stop accepting: close or stream error */
@end

@implementation CaptureStream

/* Withdraw the current surface from the host. The epoch moves on, so a Complete frame after a blank/minimize is a
 * new stream to gpud and cannot be confused with the frames the host was told to forget. */
- (void)unmapSurface
{
	@synchronized (self) {
		uint32_t surface = self.surface_id;
		uint64_t epoch = self.epoch;

		if (!surface)
			return;
		queue_push_unmap(self.sender, surface, epoch);
		self.epoch = epoch + 1;
		self.surface_id = 0;
		self.frame = 0;
	}
}

- (void)stopAndUnmap
{
	self.accepting = NO;
	[self unmapSurface];
}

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
		BOOL log_frame;
		unsigned char *copy;
		struct capture_frame_meta meta;
		struct sck_rect dirty;
		uint64_t frame_now = 0, epoch_now = 0;
		int status;

		attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
		if (attachments && CFArrayGetCount(attachments) > 0)
			info = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
		status = sck_sample_status(info);

		/* Blank: the window is hidden or minimized; Stopped: the stream is over. Neither may leave the host's surface
		 * published (and ACKable by a presenter), so withdraw it. Stopped also ends this stream's output. */
		if (status == SCFrameStatusStopped) {
			self.last_status = status;
			self.closed = YES;
			[self stopAndUnmap];
			return;
		}
		if (status == SCFrameStatusBlank) {
			if (self.last_status != SCFrameStatusBlank)
				[self unmapSurface];
			self.last_status = status;
			return;
		}
		self.last_status = status;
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
		meta.window_id = self.window_id;
		meta.window_x = self.window_x;
		meta.window_y = self.window_y;
		meta.display_time = sck_sample_display_time(info);
		meta.width = width;
		meta.height = height;
		meta.stride = stride;
		meta.format = format;
		sck_sample_dirty_rect(info, width, height, &dirty);
		meta.dirty_x = dirty.x;
		meta.dirty_y = dirty.y;
		meta.dirty_w = dirty.width;
		meta.dirty_h = dirty.height;

		log_frame = self.verbose || self.complete_frames < 3;
		__atomic_fetch_add(&self->_complete_frames, 1, __ATOMIC_RELAXED);
		@synchronized (self) {
			uint64_t old_epoch, old_epoch_next;
			uint32_t old_surface;
			BOOL changed;

			/* stopAndUnmap may have run while the frame was being copied: never republish a closed surface. */
			if (!self.accepting) {
				__atomic_fetch_add(&self->_queue_drops, 1, __ATOMIC_RELAXED);
				free(copy);
				return;
			}
			/* A new IOSurface or a new geometry is a new epoch; frames of the old one must not be mixed with it. */
			old_epoch = self.epoch;
			old_epoch_next = old_epoch + 1;
			old_surface = self.surface_id;
			changed = self.surface_id && (surface_id != self.surface_id || width != self.last_width ||
						      height != self.last_height || stride != self.last_stride);
			if (changed) {
				self.epoch = old_epoch_next;
				queue_push_unmap(self.sender, old_surface, old_epoch);
			}
			if (surface_id != self.surface_id) {
				self.surface_id = surface_id;
				self.frame = 0;
			}
			self.frame++;
			meta.surface_id = surface_id;
			meta.frame = self.frame;
			meta.epoch = self.epoch;
			frame_now = self.frame;
			epoch_now = self.epoch;
			if (queue_push(self.sender, &meta, copy, len, BGR_CAPTURE_CHUNK_MAX) == 0)
				__atomic_fetch_add(&self->_queued, 1, __ATOMIC_RELAXED);
			else
				__atomic_fetch_add(&self->_queue_drops, 1, __ATOMIC_RELAXED);
			self.last_width = width;
			self.last_height = height;
			self.last_stride = stride;
		}
		if (log_frame)
			printf("beringia-capture: %s: frame %llu status=%s ios=%u %ux%u bpr=%u epoch=%llu display=%llu "
			       "dirty=%u,%u %ux%u origin=%d,%d\n",
			       self.label.UTF8String ?: "?", (unsigned long long)frame_now,
			       sck_status_name(status), surface_id, width, height, stride,
			       (unsigned long long)epoch_now, (unsigned long long)meta.display_time, meta.dirty_x,
			       meta.dirty_y, meta.dirty_w, meta.dirty_h, meta.window_x, meta.window_y);
	}
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error
{
	(void)stream;
	self.closed = YES;
	[self stopAndUnmap];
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

static int fps_for_window(const Options *options, SCWindow *window, pid_t front_pid)
{
	int fps = options->fps;

	/* --all's default: every window of the frontmost application gets 120 fps instead of 60. An explicit --fps is
	 * the rate for every window, so --fps 30 means 30. */
	if (options->all && !options->fps_given && front_pid > 0 && window.owningApplication &&
	    window.owningApplication.processID == front_pid)
		fps = 120;
	return fps;
}

static StreamSlot *start_stream(SCWindow *window, int fps, struct sender *sender, int verbose)
{
	SCContentFilter *filter = nil;
	SCStreamConfiguration *config = nil;
	CaptureStream *output;
	SCStream *stream;
	StreamSlot *slot;
	dispatch_queue_t queue;
	dispatch_semaphore_t started;
	__block NSError *start_error = nil;
	NSError *error = nil;
	float scale = 1.0f;
	size_t width = 0, height = 0;
	NSString *owner = window.owningApplication.applicationName ?: @"?";
	NSString *title = window.title ?: @"";

	if (sck_stream_setup(window, fps, 0, 0, &filter, &config, &width, &height, &scale)) {
		fprintf(stderr, "beringia-capture: window %u: cannot build the stream setup\n",
			(unsigned)window.windowID);
		return nil;
	}

	output = [[CaptureStream alloc] init];
	output.sender = sender;
	output.window_id = (uint32_t)window.windowID;
	/* V1 assumes pointPixelScale == 1 (1920x1080 VM): the origin stays in points, unscaled. capture-agent records the
	 * actual scale; if it is not 1, C2's mapping scales the origin by point_width/width instead. */
	output.window_x = (int32_t)llround(window.frame.origin.x);
	output.window_y = (int32_t)llround(window.frame.origin.y);
	output.fps = fps;
	output.scale = scale;
	output.configured_width = width;
	output.configured_height = height;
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

	printf("beringia-capture: %s started: %zux%zu @ %d fps (pointPixelScale %.2f, origin %d,%d)\n",
	       output.label.UTF8String, width, height, fps, scale, output.window_x, output.window_y);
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

/* Follow a guest window resize: SCStreamConfiguration fixes the output size at creation, so without this an enlarged
 * window is only scaled into the old surface and the epoch would never move. The new geometry makes the next
 * Complete frame a new epoch in the callback (which also withdraws the old one). */
static int update_stream_size(StreamSlot *slot, size_t width, size_t height)
{
	SCStreamConfiguration *config = sck_stream_configuration(slot.output.fps, width, height);
	dispatch_semaphore_t done = dispatch_semaphore_create(0);
	__block NSError *error = nil;

	[slot.stream updateConfiguration:config completionHandler:^(NSError *e) {
		error = e;
		dispatch_semaphore_signal(done);
	}];
	if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) != 0) {
		fprintf(stderr, "beringia-capture: %s: updateConfiguration(%zux%zu) timed out\n",
			slot.output.label.UTF8String, width, height);
		return -1;
	}
	if (error) {
		fprintf(stderr, "beringia-capture: %s: updateConfiguration(%zux%zu): %s (%s %ld)\n",
			slot.output.label.UTF8String, width, height,
			error.localizedDescription.UTF8String ?: "?", error.domain.UTF8String ?: "?",
			(long)error.code);
		return -1;
	}
	slot.output.configured_width = width;
	slot.output.configured_height = height;
	printf("beringia-capture: %s: resized to %zux%zu; the next frame starts a new epoch\n",
	       slot.output.label.UTF8String, width, height);
	return 0;
}

/* The same enumeration that selected the windows, asked again: SCShareableContent sees the session the capture
 * lives in (a CGWindowList lookup from a launchd context need not), and includes minimized/off-screen windows. */
static NSArray<SCWindow *> *current_windows(void)
{
	dispatch_semaphore_t got = dispatch_semaphore_create(0);
	__block SCShareableContent *content = nil;
	__block NSError *error = nil;

	[SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *c, NSError *e) {
		content = c;
		error = e;
		dispatch_semaphore_signal(got);
	}];
	if (dispatch_semaphore_wait(got, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) != 0) {
		fprintf(stderr, "beringia-capture: window watch: shareable content timed out\n");
		return nil;
	}
	if (!content) {
		fprintf(stderr, "beringia-capture: window watch: shareable content failed: %s (%s %ld)\n",
			error.localizedDescription.UTF8String ?: "?", error.domain.UTF8String ?: "?",
			(long)error.code);
		return nil;
	}
	return content.windows ?: @[];
}

/* Closed windows do not reliably reach the SCStream delegate, so main looks each one up once a second: a closed
 * window is withdrawn and its stream stopped at once; a resized on-screen window gets an updateConfiguration so the
 * epoch path actually fires. A minimized window keeps its stream (SCK sends Blank, which withdraws the surface) and
 * resumes with a new epoch when it comes back. */
static void watch_windows(NSArray<StreamSlot *> *slots)
{
	NSArray<SCWindow *> *windows = current_windows();

	if (!windows)
		return;
	for (StreamSlot *slot in slots) {
		CaptureStream *output = slot.output;
		SCWindow *window = nil;
		size_t width, height;

		if (output.closed)
			continue;
		for (SCWindow *candidate in windows)
			if (candidate.windowID == output.window_id) {
				window = candidate;
				break;
			}
		if (!window) {
			printf("beringia-capture: %s: the window is gone; withdrawing its surface and stopping the stream\n",
			       output.label.UTF8String);
			[output stopAndUnmap];
			stop_stream(slot);
			output.closed = YES;
			continue;
		}
		/* the window may have moved; the origin stays in points (V1: pointPixelScale == 1) */
		output.window_x = (int32_t)llround(window.frame.origin.x);
		output.window_y = (int32_t)llround(window.frame.origin.y);
		if (!window.onScreen || window.frame.size.width <= 0 || window.frame.size.height <= 0)
			continue;
		width = (size_t)llround(window.frame.size.width * output.scale);
		height = (size_t)llround(window.frame.size.height * output.scale);
		if (!width)
			width = 640;
		if (!height)
			height = 360;
		if (width != output.configured_width || height != output.configured_height)
			update_stream_size(slot, width, height);
	}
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
	uint64_t deadline = options->seconds > 0 ?
		mono_ns() + (uint64_t)options->seconds * 1000000000ull : 0;
	uint64_t next;
	double last_report = CFAbsoluteTimeGetCurrent();

	printf("beringia-capture: synthetic %ux%u BGRA surface=%u for %s at %d fps\n", width, height,
	       CAPTURE_SYNTH_SURFACE, options->seconds > 0 ? "the requested time" : "until a signal",
	       options->fps);
	next = mono_ns();
	while (!g_stop && (options->seconds == 0 || mono_ns() < deadline) &&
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
		"                        [--fps N] [--seconds N] [--delay N] [--synthetic] [--list] [--request]\n"
		"                        [--verbose]\n"
		"  --all       one stream per on-screen layer-0 window (up to 16 by area); with no --fps the frontmost\n"
		"              application's windows run at 120 fps and the rest at 60\n"
		"  --seconds 0 keep capturing until SIGINT/SIGTERM (the product mode); N > 0 runs N seconds\n"
		"  --delay N   wait N seconds before enumerating windows (a RunAtLoad agent beside its test windows)\n"
		"  --synthetic patterned frames without ScreenCaptureKit (the ring and the agent only)\n"
		"  Values outside fps 1..240 or seconds 1..3600 (except 0) fall back to 60.\n"
		"  exit 0 when at least one frame reached the capture ring\n");
}

/* ---- main ---- */

int main(int argc, char **argv)
{
	Options options = { 0 };
	/* Static: an SCStream delegate may still call back while the process tears down after main returns, and it must
	 * find a live sender (its queue is closed, so a late frame is dropped). The mutex/cond are never destroyed. */
	static struct agent_ring ring;
	static struct sender sender;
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
		} else if (i + 1 < argc && !strcmp(argv[i], "--delay")) {
			options.delay = atoi(argv[++i]);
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
	if (options.seconds < 0 || options.seconds > 3600)
		options.seconds = 60;
	if (options.delay < 0 || options.delay > 600)
		options.delay = 0;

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
		       "send_drops=%llu send_errors=%llu reopens=%llu kicks=%llu\n",
		       (unsigned long long)produced, (unsigned long long)sent,
		       (unsigned long long)__atomic_load_n(&sender.bytes_sent, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.queue_drops, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.send_drops, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.send_errors, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.reopens, __ATOMIC_RELAXED),
		       (unsigned long long)__atomic_load_n(&sender.kicks, __ATOMIC_RELAXED));
		ring_close(&ring);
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
				"beringia-capture: no screen recording permission: grant it by path (beringia image patch tcc-grant "
				"kTCCServiceScreenCapture ...) or run once with --request\n");
			return 3;
		}
	}

	/* RunAtLoad starts the agent and its test windows together: wait before enumerating, or --all/--owner finds
	 * nothing and exits 4. The run loop keeps the process responsive to SIGINT/SIGTERM during the delay. */
	if (options.delay > 0) {
		double until = CFAbsoluteTimeGetCurrent() + (double)options.delay;

		printf("beringia-capture: delaying %d s before enumerating windows\n", options.delay);
		while (!g_stop && CFAbsoluteTimeGetCurrent() < until) {
			NSDate *slice = [NSDate dateWithTimeIntervalSinceNow:0.25];

			[[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:slice];
		}
		if (g_stop)
			return 0;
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
		struct sck_select_options select = {
			.window_id = options.window_id,
			.owner = options.owner,
			.title = options.title,
			.all = options.all,
			.cap = CAPTURE_MAX_WINDOWS,
		};
		NSArray<SCWindow *> *windows = sck_select_windows(content, &select, "beringia-capture");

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
					if (!slot.output.closed)
						stop_stream(slot);
				queue_close(&sender);
				ring_close(&ring);
				return 8;
			}
			printf("beringia-capture: capturing %lu window(s) %s\n", (unsigned long)slots.count,
			       options.seconds > 0 ? "for the requested time" : "until a signal");
			while (!g_stop && (options.seconds == 0 || CFAbsoluteTimeGetCurrent() < deadline) &&
			       !__atomic_load_n(&sender.ring_dead, __ATOMIC_ACQUIRE)) {
				NSDate *until = [NSDate dateWithTimeIntervalSinceNow:0.25];

				[[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:until];
				if (CFAbsoluteTimeGetCurrent() - last_report >= 1.0) {
					unsigned long long complete = 0, other = 0, bad = 0;

					watch_windows(slots);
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
				if (!slot.output.closed)
					stop_stream(slot);
			for (CaptureStream *output in outputs)
				[output unmapSurface];
			queue_close(&sender);
			pthread_join(thread, NULL);
			{
				double elapsed = CFAbsoluteTimeGetCurrent() - started;
				uint64_t sent = __atomic_load_n(&sender.sent, __ATOMIC_RELAXED);

				if (elapsed < 0.001)
					elapsed = 0.001;
				printf("beringia-capture: SUMMARY windows=%lu sent=%llu bytes=%llu queue_drops=%llu "
				       "send_drops=%llu send_errors=%llu reopens=%llu kicks=%llu stream_failures=%d "
				       "elapsed=%.1fs avg_fps=%.1f\n",
				       (unsigned long)slots.count, (unsigned long long)sent,
				       (unsigned long long)__atomic_load_n(&sender.bytes_sent, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.queue_drops, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.send_drops, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.send_errors, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.reopens, __ATOMIC_RELAXED),
				       (unsigned long long)__atomic_load_n(&sender.kicks, __ATOMIC_RELAXED),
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
		}
	}
	return rc;
}
