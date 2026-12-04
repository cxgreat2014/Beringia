// SPDX-License-Identifier: GPL-2.0-only
/*
 * The ScreenCaptureKit work capture-probe and beringia-capture share: enumerating and selecting the shareable
 * windows, the per-window SCContentFilter/SCStreamConfiguration, reading a frame's attachments (status, dirty
 * rectangles, display time), and looking a window up again while it may have been closed or resized.
 *
 * Both tools are Objective-C with ARC (tools/macos/build.sh -fobjc-arc); a caller passes its log tag (e.g.
 * "capture-probe") so the common lines keep the tool's prefix. Nothing here writes a stream or owns a ring.
 */
#ifndef BERINGIA_TOOLS_MACOS_SCK_WINDOW_H
#define BERINGIA_TOOLS_MACOS_SCK_WINDOW_H

#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <stddef.h>
#include <stdint.h>

/* sck_select_windows: what a caller wants. window_id 0, owner NULL and title NULL mean any window. all == 0 keeps
 * the single largest match; all != 0 keeps up to cap matches, largest area first. */
struct sck_select_options {
	CGWindowID window_id;
	const char *owner;
	const char *title;
	int all;
	NSUInteger cap;
};

/* A frame's dirty rectangle union, in pixels. */
struct sck_rect {
	uint32_t x, y, width, height;
};

/* Prints every shareable window with "TAG:" and returns the matches, largest area first. Never nil. */
NSArray<SCWindow *> *sck_select_windows(SCShareableContent *content, const struct sck_select_options *options,
					const char *tag);

/* The SCStreamConfiguration both tools use at fps and the given output pixels. +1 under ARC. */
SCStreamConfiguration *sck_stream_configuration(int fps, size_t width, size_t height);

/* The desktop-independent filter and configuration for window. width_override/height_override 0: the window's size
 * in pixels (pointPixelScale). Returns 0, or -1 when the filter cannot be built. */
int sck_stream_setup(SCWindow *window, int fps, size_t width_override, size_t height_override,
		     SCContentFilter *__strong *filter, SCStreamConfiguration *__strong *config,
		     size_t *width, size_t *height, float *scale);

/* The CMSampleBuffer attachments. sck_sample_status returns -1 when the buffer carries none. */
int sck_sample_status(CFDictionaryRef info);
const char *sck_status_name(int status);
long sck_sample_dirty_rect_count(CFDictionaryRef info);
/* The union of the dirty rectangles clamped to width x height, or the whole surface when there is none. */
void sck_sample_dirty_rect(CFDictionaryRef info, uint32_t width, uint32_t height, struct sck_rect *rect);
/* SCStreamFrameInfoDisplayTime (a mach absolute time when WindowServer displayed the frame) in nanoseconds; 0 when
 * the attachment is absent. */
uint64_t sck_sample_display_time(CFDictionaryRef info);

#endif /* BERINGIA_TOOLS_MACOS_SCK_WINDOW_H */
