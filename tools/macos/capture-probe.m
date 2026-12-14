// SPDX-License-Identifier: GPL-2.0-only
/*
 * capture-probe - Route C's first gate: one-window ScreenCaptureKit stream inside the hosted macOS.
 *
 * Enumerates the shareable windows, picks one (by id, owner or title, else the largest
 * on-screen layer-0 window), starts an SCStream with BGRA output at the requested rate,
 * and for every delivered frame logs the SCFrameStatus, the backing IOSurface (id, seed,
 * geometry, stride), the dirty-rect count and a checksum of two rows read through
 * IOSurfaceLock. It never writes into the surface; the checksum only proves that the
 * frame is CPU-visible before a capture ring would read it.
 *
 * TCC: prints CGPreflightScreenCaptureAccess(), and with --request also asks for access.
 * A LaunchDaemon probe is granted by path with beringia image patch tcc-grant; the product path
 * uses the normal prompt. Run for a fixed --seconds so a run harvest has a clean end.
 *
 *   capture-probe [--list] [--window-id ID] [--owner SUBSTR] [--title SUBSTR]
 *                 [--seconds N] [--fps N] [--width W] [--height H] [--request]
 *                 [--verbose] [--delay S] [--start-timeout S] [--start-attempts N]
 */
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <mach-o/dyld.h>
#import <mach/mach_time.h>
#import <limits.h>
#import <math.h>
#import <stdio.h>
#import <stdlib.h>
#import <string.h>
#import <unistd.h>
#import "capture-start.h"
#import "sck-window.h"

typedef struct {
    long frames, complete, idle, blank, started, stopped, other;
    long bad_checksum, no_surface, lock_failed;
    uint64_t last_seed;
    long seed_changes;
    long last_dirty;
    long sampled;
    CFAbsoluteTime last_report;
    long last_report_frames;
    double best_fps;
} ProbeStats;

static double now_sec(void)
{
    return CFAbsoluteTimeGetCurrent();
}

static uint64_t fnv1a(const uint8_t *p, size_t n)
{
    uint64_t h = 1469598103934665603ull;
    for (size_t i = 0; i < n; i++) {
        h ^= p[i];
        h *= 1099511628211ull;
    }
    return h;
}

@class ProbeOutput;

@interface ProbeOutput : NSObject <SCStreamOutput, SCStreamDelegate>
@property(nonatomic) ProbeStats stats;
@property(nonatomic) BOOL verbose;
@property(nonatomic) BOOL stoppedWithError;
@end

@implementation ProbeOutput

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error
{
    (void)stream;
    self.stoppedWithError = YES;
    fprintf(stderr, "capture-probe: stream stopped: %s (%s %ld)\n",
            error.localizedDescription.UTF8String ?: "?",
            error.domain.UTF8String ?: "?", (long)error.code);
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
          ofType:(SCStreamOutputType)type
{
    (void)stream;
    if (type != SCStreamOutputTypeScreen)
        return;

    ProbeStats *s = &self->_stats;
    s->frames++;

    int status;
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    CFDictionaryRef info = NULL;
    if (attachments && CFArrayGetCount(attachments) > 0)
        info = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
    status = sck_sample_status(info);

    switch (status) {
    case SCFrameStatusComplete: s->complete++; break;
    case SCFrameStatusIdle: s->idle++; break;
    case SCFrameStatusBlank: s->blank++; break;
    case SCFrameStatusStarted: s->started++; break;
    case SCFrameStatusStopped: s->stopped++; break;
    default: s->other++; break;
    }

    long dirty = sck_sample_dirty_rect_count(info);

    CVPixelBufferRef pixels = CMSampleBufferGetImageBuffer(sampleBuffer);
    IOSurfaceRef surface = pixels ? CVPixelBufferGetIOSurface(pixels) : NULL;
    uint32_t width = 0, height = 0, bpr = 0, seed = 0;
    IOSurfaceID sid = 0;
    uint64_t row_hash = 0;
    int locked = -1;

    if (!surface) {
        s->no_surface++;
    } else {
        sid = IOSurfaceGetID(surface);
        seed = IOSurfaceGetSeed(surface);
        width = (uint32_t)IOSurfaceGetWidth(surface);
        height = (uint32_t)IOSurfaceGetHeight(surface);
        bpr = (uint32_t)IOSurfaceGetBytesPerRow(surface);
        if (seed != s->last_seed) {
            s->seed_changes++;
            s->last_seed = seed;
        }
        IOReturn r = IOSurfaceLock(surface, kIOSurfaceLockReadOnly, NULL);
        if (r != kIOReturnSuccess) {
            s->lock_failed++;
            locked = (int)r;
        } else {
            const uint8_t *base = IOSurfaceGetBaseAddress(surface);
            size_t span = bpr < 256 ? bpr : 256;
            if (base && span && height) {
                uint64_t h0 = fnv1a(base, span);
                uint64_t h1 = fnv1a(base + (size_t)(height / 2) * bpr, span);
                row_hash = h0 ^ (h1 * 31);
                /* The first complete frame's pixels, so the log alone shows the captured content (BGRA). */
                if (status == SCFrameStatusComplete && !s->sampled && width >= 16) {
                    const uint8_t *a = base;
                    const uint8_t *b = base + 40;
                    const uint8_t *m = base + (size_t)(height / 2) * bpr + (size_t)(width / 2) * 4;
                    printf("capture-probe: sample (0,0)=%02x%02x%02x%02x (10,0)=%02x%02x%02x%02x "
                           "mid=%02x%02x%02x%02x mid+1=%02x%02x%02x%02x\n",
                           a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3],
                           m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7]);
                    s->sampled = 1;
                }
            }
            IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);
            locked = 0;
        }
    }

    s->last_dirty = dirty;

    if (self.verbose || s->complete <= 3) {
        printf("capture-probe: frame %ld status=%s ios=%u seed=%u %ux%u bpr=%u rows=%016llx "
               "dirty=%ld lock=%d\n",
               s->frames, sck_status_name(status), sid, seed, width, height, bpr,
               (unsigned long long)row_hash, dirty, locked);
    }

    double t = now_sec();
    if (s->last_report == 0)
        s->last_report = t;
    if (t - s->last_report >= 1.0) {
        double fps = (double)(s->frames - s->last_report_frames) / (t - s->last_report);
        if (fps > s->best_fps)
            s->best_fps = fps;
        printf("capture-probe: t=%.0fs fps=%.1f frames=%ld complete=%ld idle=%ld blank=%ld "
               "started=%ld stopped=%ld other=%ld seed_changes=%ld\n",
               t, fps, s->frames, s->complete, s->idle, s->blank, s->started, s->stopped,
               s->other, s->seed_changes);
        s->last_report = t;
        s->last_report_frames = s->frames;
    }
}

@end

/*
 * One probe run's capture objects. A cold startCapture can time out once, so a TIMEOUT is retried with a fresh
 * SCStream; these strong references give the C retry helper (capture-start.h) a single ctx to work from.
 * Each attempt builds its own ProbeOutput, so a discarded attempt's late didStopWithError: cannot touch the
 * successful attempt's stats; output is that successful attempt's delegate, assigned on OK.
 */
@interface ProbeStart : NSObject
@property(nonatomic, strong) SCContentFilter *filter;
@property(nonatomic, strong) SCStreamConfiguration *configuration;
@property(nonatomic, strong) ProbeOutput *output;
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic, strong) SCStream *stream;
@property(nonatomic) BOOL verbose;
@property(nonatomic) int timeout;
@property(nonatomic) int attempts;
@property(nonatomic) int last_attempt;
@end

@implementation ProbeStart
@end

/* One startCapture attempt: a fresh SCStream and a fresh delegate each time, stopped and discarded on timeout. */
static capture_start_result probe_start_once(void *vctx)
{
    ProbeStart *start = (__bridge ProbeStart *)vctx;
    ProbeOutput *output = [[ProbeOutput alloc] init];
    output.verbose = start.verbose;

    SCStream *stream = [[SCStream alloc] initWithFilter:start.filter
                                          configuration:start.configuration
                                               delegate:output];
    if (!stream) {
        fprintf(stderr, "capture-probe: SCStream init returned nil\n");
        return CAPTURE_START_ERROR;
    }

    NSError *error = nil;
    if (![stream addStreamOutput:output type:SCStreamOutputTypeScreen
              sampleHandlerQueue:start.queue error:&error]) {
        fprintf(stderr, "capture-probe: addStreamOutput failed: %s (%s %ld)\n",
                error.localizedDescription.UTF8String ?: "?", error.domain.UTF8String ?: "?",
                (long)error.code);
        return CAPTURE_START_ERROR;
    }

    dispatch_semaphore_t started = dispatch_semaphore_create(0);
    __block NSError *start_error = nil;
    [stream startCaptureWithCompletionHandler:^(NSError *e) {
        start_error = e;
        dispatch_semaphore_signal(started);
    }];
    if (dispatch_semaphore_wait(started,
                                dispatch_time(DISPATCH_TIME_NOW,
                                              (int64_t)start.timeout * NSEC_PER_SEC)) != 0) {
        /* Discard this attempt's stream before the retry creates another one. */
        dispatch_semaphore_t stopped = dispatch_semaphore_create(0);
        [stream stopCaptureWithCompletionHandler:^(NSError *e) {
            (void)e;
            dispatch_semaphore_signal(stopped);
        }];
        dispatch_semaphore_wait(stopped, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        return CAPTURE_START_TIMEOUT;
    }
    if (start_error) {
        fprintf(stderr, "capture-probe: startCapture failed: %s (%s %ld)\n",
                start_error.localizedDescription.UTF8String ?: "?",
                start_error.domain.UTF8String ?: "?", (long)start_error.code);
        return CAPTURE_START_ERROR;
    }
    start.stream = stream;
    start.output = output;
    return CAPTURE_START_OK;
}

static void probe_start_report(void *vctx, int attempt, capture_start_result result)
{
    ProbeStart *start = (__bridge ProbeStart *)vctx;
    const char *name = result == CAPTURE_START_OK ? "started"
                     : result == CAPTURE_START_TIMEOUT ? "timed out" : "failed";

    start.last_attempt = attempt;
    printf("capture-probe: start attempt %d/%d: %s (%ds)\n",
           attempt, start.attempts, name, start.timeout);
}

typedef struct {
    CGWindowID window_id;
    const char *owner;
    const char *title;
    int seconds;
    int fps;
    size_t width, height;
    int list_only;
    int request;
    int verbose;
    int delay;
    int start_timeout;
    int start_attempts;
} Options;

int main(int argc, char **argv)
{
    Options o = {0};
    o.seconds = 60;
    o.fps = 60;
    o.start_timeout = 45;
    o.start_attempts = 2;

    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--list")) {
            o.list_only = 1;
        } else if (!strcmp(argv[i], "--request")) {
            o.request = 1;
        } else if (!strcmp(argv[i], "--verbose")) {
            o.verbose = 1;
        } else if (i + 1 < argc && !strcmp(argv[i], "--window-id")) {
            o.window_id = (CGWindowID)strtoul(argv[++i], NULL, 0);
        } else if (i + 1 < argc && !strcmp(argv[i], "--owner")) {
            o.owner = argv[++i];
        } else if (i + 1 < argc && !strcmp(argv[i], "--title")) {
            o.title = argv[++i];
        } else if (i + 1 < argc && !strcmp(argv[i], "--seconds")) {
            o.seconds = atoi(argv[++i]);
        } else if (i + 1 < argc && !strcmp(argv[i], "--fps")) {
            o.fps = atoi(argv[++i]);
        } else if (i + 1 < argc && !strcmp(argv[i], "--width")) {
            o.width = (size_t)strtoul(argv[++i], NULL, 0);
        } else if (i + 1 < argc && !strcmp(argv[i], "--height")) {
            o.height = (size_t)strtoul(argv[++i], NULL, 0);
        } else if (i + 1 < argc && !strcmp(argv[i], "--delay")) {
            o.delay = atoi(argv[++i]);
        } else if (i + 1 < argc && !strcmp(argv[i], "--start-timeout")) {
            o.start_timeout = atoi(argv[++i]);
        } else if (i + 1 < argc && !strcmp(argv[i], "--start-attempts")) {
            o.start_attempts = atoi(argv[++i]);
        } else {
            fprintf(stderr, "capture-probe: unknown argument %s\n", argv[i]);
            return 2;
        }
    }
    if (o.fps <= 0 || o.fps > 240)
        o.fps = 60;
    if (o.seconds <= 0 || o.seconds > 3600)
        o.seconds = 60;
    if (o.start_timeout < 1 || o.start_timeout > 300)
        o.start_timeout = 45;
    if (o.start_attempts < 1 || o.start_attempts > 5)
        o.start_attempts = 2;

    setvbuf(stdout, NULL, _IOLBF, 0);
    char path[PATH_MAX];
    uint32_t path_len = sizeof(path);
    if (_NSGetExecutablePath(path, &path_len) != 0)
        snprintf(path, sizeof(path), "?");
    printf("capture-probe: pid=%d user=%d exe=%s seconds=%d fps=%d\n",
           getpid(), geteuid(), path, o.seconds, o.fps);
    printf("capture-probe: TCC preflight=%d request=%d\n",
           CGPreflightScreenCaptureAccess() ? 1 : 0,
           o.request ? (CGRequestScreenCaptureAccess() ? 1 : 0) : -1);

    if (o.delay > 0) {
        printf("capture-probe: delay %d s\n", o.delay);
        sleep((unsigned)o.delay);
    }

    dispatch_semaphore_t got = dispatch_semaphore_create(0);
    __block SCShareableContent *content = nil;
    __block NSError *content_error = nil;
    [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *c, NSError *e) {
        content = c;
        content_error = e;
        dispatch_semaphore_signal(got);
    }];
    if (dispatch_semaphore_wait(got, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
        fprintf(stderr, "capture-probe: shareable content timed out\n");
        return 3;
    }
    if (!content) {
        fprintf(stderr, "capture-probe: shareable content failed: %s (%s %ld)\n",
                content_error.localizedDescription.UTF8String ?: "?",
                content_error.domain.UTF8String ?: "?", (long)content_error.code);
        return 3;
    }

    struct sck_select_options select = {
        .window_id = o.window_id,
        .owner = o.owner,
        .title = o.title,
        .all = 0,
        .cap = 1,
    };
    NSArray<SCWindow *> *matches = sck_select_windows(content, &select, "capture-probe");
    SCWindow *window = matches.count ? matches.firstObject : nil;
    if (o.list_only)
        return 0;
    if (!window) {
        fprintf(stderr, "capture-probe: no matching window\n");
        return 4;
    }
    printf("capture-probe: selected id=%u owner='%s' title='%s' %.0fx%.0f\n",
           (unsigned)window.windowID,
           (window.owningApplication.applicationName ?: @"?").UTF8String,
           (window.title ?: @"").UTF8String, window.frame.size.width, window.frame.size.height);

    SCContentFilter *filter = nil;
    SCStreamConfiguration *config = nil;
    size_t width = 0, height = 0;
    float scale = 1.0f;
    if (sck_stream_setup(window, o.fps, o.width, o.height, &filter, &config, &width, &height, &scale)) {
        fprintf(stderr, "capture-probe: cannot build the stream setup\n");
        return 5;
    }
    printf("capture-probe: filter scale=%.2f content=%.0fx%.0f output=%zux%zu format=BGRA\n",
           scale, filter.contentRect.size.width, filter.contentRect.size.height, width, height);

    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(kCGDirectMainDisplay);
    if (mode) {
        printf("capture-probe: display %zux%zu refresh=%.2f Hz\n",
               CGDisplayModeGetWidth(mode), CGDisplayModeGetHeight(mode), CGDisplayModeGetRefreshRate(mode));
        CFRelease(mode);
    }

    dispatch_queue_t queue = dispatch_queue_create("org.beringia.capture-probe", DISPATCH_QUEUE_SERIAL);

    ProbeStart *start = [[ProbeStart alloc] init];
    start.filter = filter;
    start.configuration = config;
    start.queue = queue;
    start.verbose = o.verbose;
    start.timeout = o.start_timeout;
    start.attempts = o.start_attempts;

    capture_start_result start_result = capture_start_with_retries(
        probe_start_once, probe_start_report, (__bridge void *)start, o.start_attempts);
    if (start_result == CAPTURE_START_TIMEOUT) {
        fprintf(stderr, "capture-probe: startCapture failed: timed out after %d attempts\n",
                o.start_attempts);
        return 5;
    }
    if (start_result != CAPTURE_START_OK) {
        /* probe_start_once already printed the startCapture failed line for the refusal. */
        return 5;
    }
    /* The successful attempt's own stream, delegate and stats, so a discarded attempt cannot affect them. */
    SCStream *stream = start.stream;
    ProbeOutput *output = start.output;
    printf("capture-probe: capture started (attempt %d), running %d s\n", start.last_attempt, o.seconds);

    CFAbsoluteTime run_started = now_sec();
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:o.seconds];
    while ([deadline timeIntervalSinceNow] > 0 && !output.stoppedWithError)
        [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.25]];

    dispatch_semaphore_t stopped = dispatch_semaphore_create(0);
    [stream stopCaptureWithCompletionHandler:^(NSError *e) {
        if (e)
            fprintf(stderr, "capture-probe: stopCapture: %s\n", e.localizedDescription.UTF8String ?: "?");
        dispatch_semaphore_signal(stopped);
    }];
    if (dispatch_semaphore_wait(stopped, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0)
        fprintf(stderr, "capture-probe: stopCapture timed out\n");

    ProbeStats s = output.stats;
    double elapsed = now_sec() - run_started;
    if (elapsed < 0.001)
        elapsed = 0.001;
    printf("capture-probe: SUMMARY frames=%ld complete=%ld idle=%ld blank=%ld started=%ld "
           "stopped=%ld other=%ld seed_changes=%ld no_surface=%ld lock_failed=%ld "
           "avg_fps=%.1f best_fps=%.1f last_dirty=%ld stoppedWithError=%d\n",
           s.frames, s.complete, s.idle, s.blank, s.started, s.stopped, s.other,
           s.seed_changes, s.no_surface, s.lock_failed, (double)s.frames / elapsed,
           s.best_fps, s.last_dirty, output.stoppedWithError ? 1 : 0);
    return s.frames > 0 ? 0 : 6;
}
