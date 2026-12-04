// SPDX-License-Identifier: GPL-2.0-only
/*
 * capture-probe - Route C P1: one-window ScreenCaptureKit stream inside the hosted macOS.
 *
 * Enumerates the shareable windows, picks one (by id, owner or title, else the largest
 * on-screen layer-0 window), starts an SCStream with BGRA output at the requested rate,
 * and for every delivered frame logs the SCFrameStatus, the backing IOSurface (id, seed,
 * geometry, stride), the dirty-rect count and a checksum of two rows read through
 * IOSurfaceLock. It never writes into the surface; the checksum only proves that the
 * frame is CPU-visible before a capture ring would read it.
 *
 * TCC: prints CGPreflightScreenCaptureAccess(), and with --request also asks for access.
 * A LaunchDaemon probe is granted by path with tools/disk/tcc-grant.py; the product path
 * uses the normal prompt. Run for a fixed --seconds so a run harvest has a clean end.
 *
 *   capture-probe [--list] [--window-id ID] [--owner SUBSTR] [--title SUBSTR]
 *                 [--seconds N] [--fps N] [--width W] [--height H] [--request]
 *                 [--verbose] [--delay S]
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

typedef struct {
    long frames, complete, idle, blank, started, stopped, other;
    long bad_checksum, no_surface, lock_failed;
    uint64_t last_seed;
    long seed_changes;
    long last_dirty;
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

    int status = -1;
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    CFDictionaryRef info = NULL;
    if (attachments && CFArrayGetCount(attachments) > 0)
        info = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
    if (info) {
        CFTypeRef v = CFDictionaryGetValue(info, (__bridge CFStringRef)SCStreamFrameInfoStatus);
        if (v && CFGetTypeID(v) == CFNumberGetTypeID())
            CFNumberGetValue((CFNumberRef)v, kCFNumberIntType, &status);
    }

    switch (status) {
    case SCFrameStatusComplete: s->complete++; break;
    case SCFrameStatusIdle: s->idle++; break;
    case SCFrameStatusBlank: s->blank++; break;
    case SCFrameStatusStarted: s->started++; break;
    case SCFrameStatusStopped: s->stopped++; break;
    default: s->other++; break;
    }

    long dirty = -1;
    if (info) {
        CFTypeRef v = CFDictionaryGetValue(info, (__bridge CFStringRef)SCStreamFrameInfoDirtyRects);
        if (v && CFGetTypeID(v) == CFArrayGetTypeID())
            dirty = (long)CFArrayGetCount((CFArrayRef)v);
    }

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
            }
            IOSurfaceUnlock(surface, kIOSurfaceLockReadOnly, NULL);
            locked = 0;
        }
    }

    s->last_dirty = dirty;

    if (self.verbose || s->complete <= 3) {
        printf("capture-probe: frame %ld status=%s ios=%u seed=%u %ux%u bpr=%u rows=%016llx "
               "dirty=%ld lock=%d\n",
               s->frames, status_name(status), sid, seed, width, height, bpr,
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
} Options;

static void print_window(SCWindow *w, int index)
{
    NSString *owner = w.owningApplication.applicationName ?: @"?";
    NSString *bundle = w.owningApplication.bundleIdentifier ?: @"?";
    NSString *title = w.title ?: @"";
    printf("capture-probe:   [%d] id=%u pid=%d layer=%ld onscreen=%d %.0fx%.0f@%.0f,%.0f "
           "owner='%s' bundle='%s' title='%s'\n",
           index, (unsigned)w.windowID, w.owningApplication ? w.owningApplication.processID : -1,
           (long)w.windowLayer, w.onScreen ? 1 : 0, w.frame.size.width, w.frame.size.height,
           w.frame.origin.x, w.frame.origin.y, owner.UTF8String, bundle.UTF8String,
           title.UTF8String);
}

static SCWindow *pick_window(SCShareableContent *content, const Options *o)
{
    NSArray<SCWindow *> *windows = content.windows ?: @[];
    pid_t self = getpid();
    SCWindow *best = nil;
    double best_area = 0;

    printf("capture-probe: shareable windows=%ld displays=%ld applications=%ld\n",
           (long)windows.count, (long)content.displays.count, (long)content.applications.count);

    for (NSUInteger i = 0; i < windows.count; i++) {
        SCWindow *w = windows[i];
        print_window(w, (int)i);
        if (o->window_id && w.windowID != o->window_id)
            continue;
        if (o->owner && !(w.owningApplication.applicationName &&
                          [w.owningApplication.applicationName containsString:[NSString stringWithUTF8String:o->owner]]))
            continue;
        if (o->title && !(w.title && [w.title containsString:[NSString stringWithUTF8String:o->title]]))
            continue;
        if (w.owningApplication && w.owningApplication.processID == self)
            continue;
        if (!w.onScreen || w.windowLayer != 0)
            continue;
        double area = (double)w.frame.size.width * (double)w.frame.size.height;
        if (area <= 0)
            continue;
        if (!best || (o->window_id && w.windowID == o->window_id) || area > best_area) {
            best = w;
            best_area = area;
        }
    }
    return best;
}

int main(int argc, char **argv)
{
    Options o = {0};
    o.seconds = 60;
    o.fps = 60;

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
        } else {
            fprintf(stderr, "capture-probe: unknown argument %s\n", argv[i]);
            return 2;
        }
    }
    if (o.fps <= 0 || o.fps > 240)
        o.fps = 60;
    if (o.seconds <= 0 || o.seconds > 3600)
        o.seconds = 60;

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

    SCWindow *window = pick_window(content, &o);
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

    SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
    float scale = filter.pointPixelScale;
    if (!(scale >= 1.0f))
        scale = 1.0f;
    size_t width = o.width ? o.width : (size_t)llround(window.frame.size.width * scale);
    size_t height = o.height ? o.height : (size_t)llround(window.frame.size.height * scale);
    if (!width)
        width = 640;
    if (!height)
        height = 360;

    SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];
    config.width = width;
    config.height = height;
    config.minimumFrameInterval = CMTimeMake(1, (int32_t)o.fps);
    config.pixelFormat = kCVPixelFormatType_32BGRA;
    config.queueDepth = 2;
    config.showsCursor = NO;
    config.capturesAudio = NO;
    config.scalesToFit = YES;
    config.preservesAspectRatio = YES;
    config.colorSpaceName = kCGColorSpaceSRGB;
    printf("capture-probe: filter scale=%.2f content=%.0fx%.0f output=%zux%zu format=BGRA\n",
           scale, filter.contentRect.size.width, filter.contentRect.size.height, width, height);

    ProbeOutput *output = [[ProbeOutput alloc] init];
    output.verbose = o.verbose;
    dispatch_queue_t queue = dispatch_queue_create("org.beringia.capture-probe", DISPATCH_QUEUE_SERIAL);

    NSError *error = nil;
    SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:output];
    if (!stream) {
        fprintf(stderr, "capture-probe: SCStream init returned nil\n");
        return 5;
    }
    if (![stream addStreamOutput:output type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:&error]) {
        fprintf(stderr, "capture-probe: addStreamOutput failed: %s (%s %ld)\n",
                error.localizedDescription.UTF8String ?: "?", error.domain.UTF8String ?: "?",
                (long)error.code);
        return 5;
    }

    dispatch_semaphore_t started = dispatch_semaphore_create(0);
    __block NSError *start_error = nil;
    [stream startCaptureWithCompletionHandler:^(NSError *e) {
        start_error = e;
        dispatch_semaphore_signal(started);
    }];
    if (dispatch_semaphore_wait(started, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
        fprintf(stderr, "capture-probe: startCapture timed out\n");
        return 5;
    }
    if (start_error) {
        fprintf(stderr, "capture-probe: startCapture failed: %s (%s %ld)\n",
                start_error.localizedDescription.UTF8String ?: "?",
                start_error.domain.UTF8String ?: "?", (long)start_error.code);
        return 5;
    }
    printf("capture-probe: capture started, running %d s\n", o.seconds);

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
