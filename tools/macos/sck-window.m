// SPDX-License-Identifier: GPL-2.0-only
/* The shared ScreenCaptureKit helpers of sck-window.h. */
#import "sck-window.h"
#include <mach/mach_time.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static void print_window(SCWindow *window, int index, const char *tag)
{
	NSString *owner = window.owningApplication.applicationName ?: @"?";
	NSString *bundle = window.owningApplication.bundleIdentifier ?: @"?";
	NSString *title = window.title ?: @"";

	printf("%s:   [%d] id=%u pid=%d layer=%ld onscreen=%d %.0fx%.0f@%.0f,%.0f owner='%s' bundle='%s' title='%s'\n",
	       tag, index, (unsigned)window.windowID,
	       window.owningApplication ? window.owningApplication.processID : -1, (long)window.windowLayer,
	       window.onScreen ? 1 : 0, window.frame.size.width, window.frame.size.height,
	       window.frame.origin.x, window.frame.origin.y, owner.UTF8String, bundle.UTF8String,
	       title.UTF8String);
}

NSArray<SCWindow *> *sck_select_windows(SCShareableContent *content, const struct sck_select_options *options,
					const char *tag)
{
	NSMutableArray<SCWindow *> *selected = [NSMutableArray array];
	NSArray<SCWindow *> *windows = content.windows ?: @[];
	pid_t self = getpid();
	NSUInteger cap;

	if (!options)
		return selected;

	printf("%s: shareable windows=%ld displays=%ld applications=%ld\n", tag, (long)windows.count,
	       (long)content.displays.count, (long)content.applications.count);
	for (NSUInteger i = 0; i < windows.count; i++) {
		SCWindow *window = windows[i];

		print_window(window, (int)i, tag);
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
	cap = options->all ? options->cap : 1;
	if (!cap)
		cap = 1;
	if (selected.count > cap)
		[selected removeObjectsInRange:NSMakeRange(cap, selected.count - cap)];
	return selected;
}

SCStreamConfiguration *sck_stream_configuration(int fps, size_t width, size_t height)
{
	SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];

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
	return config;
}

int sck_stream_setup(SCWindow *window, int fps, size_t width_override, size_t height_override,
		     SCContentFilter *__strong *filter, SCStreamConfiguration *__strong *config,
		     size_t *width, size_t *height, float *scale)
{
	SCContentFilter *content_filter;
	float point_scale;
	size_t output_width, output_height;

	if (!window || !filter || !config)
		return -1;
	/* A desktop-independent SCContentFilter asks SkyLight which displays intersect the window
	 * (SLSGetDisplaysWithRect), and that function asserts (CGS_REQUIRE_INIT, CGInitialization.c) unless this
	 * process has a WindowServer connection. A plain command-line tool has none until a CGS call makes one;
	 * SCK's shareable-content XPC does not. One window-list call initializes it (SLWindowListCopyWindowInfo ->
	 * SLSMainConnection). Without this, capture-probe aborted right after selecting its window on the
	 * 2026-12-05 display acceptance run. */
	CFArrayRef cgs_init = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID);
	if (cgs_init)
		CFRelease(cgs_init);
	content_filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
	if (!content_filter)
		return -1;
	point_scale = content_filter.pointPixelScale;
	if (!(point_scale >= 1.0f))
		point_scale = 1.0f;
	output_width = width_override ? width_override :
					 (size_t)llround(window.frame.size.width * point_scale);
	output_height = height_override ? height_override :
					  (size_t)llround(window.frame.size.height * point_scale);
	if (!output_width)
		output_width = 640;
	if (!output_height)
		output_height = 360;

	*filter = content_filter;
	*config = sck_stream_configuration(fps, output_width, output_height);
	if (width)
		*width = output_width;
	if (height)
		*height = output_height;
	if (scale)
		*scale = point_scale;
	return 0;
}

int sck_sample_status(CFDictionaryRef info)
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

const char *sck_status_name(int status)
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

long sck_sample_dirty_rect_count(CFDictionaryRef info)
{
	CFTypeRef value;

	if (!info)
		return -1;
	value = CFDictionaryGetValue(info, (__bridge CFStringRef)SCStreamFrameInfoDirtyRects);
	if (!value || CFGetTypeID(value) != CFArrayGetTypeID())
		return -1;
	return (long)CFArrayGetCount((CFArrayRef)value);
}

void sck_sample_dirty_rect(CFDictionaryRef info, uint32_t width, uint32_t height, struct sck_rect *rect)
{
	CFTypeRef value;
	NSArray *rects;
	CGFloat x0 = CGFLOAT_MAX, y0 = CGFLOAT_MAX, x1 = -CGFLOAT_MAX, y1 = -CGFLOAT_MAX;
	BOOL any = NO;
	uint32_t ix0, iy0, ix1, iy1;

	rect->x = 0;
	rect->y = 0;
	rect->width = width;
	rect->height = height;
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
	rect->x = ix0;
	rect->y = iy0;
	rect->width = ix1 - ix0;
	rect->height = iy1 - iy0;
}

uint64_t sck_sample_display_time(CFDictionaryRef info)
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

