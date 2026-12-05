// SPDX-License-Identifier: GPL-2.0-only
/*
 * redwindow - bring-up probe that runs inside the hosted macOS as a LaunchAgent in the loginwindow GUI session.
 *
 * Question it answers: does WindowServer composite a window's content into the framebuffer the host scans out?
 * It opens a borderless 640x400 window at screen-saver level in the centre of the main screen, filled red with a
 * green inner rectangle, and keeps it up for --seconds; it logs the window number and what CoreGraphics reports
 * for it. A host screenshot taken meanwhile shows either the rectangle (compositing works) or not.
 *
 * The level defaults to NSScreenSaverWindowLevel (the bring-up behaviour). ScreenCaptureKit window selection drops
 * every window whose windowLayer != 0 (sck-window.m), so probes that must be selectable pass --level 0.
 *
 *   redwindow [--seconds N] [--delay N] [--level N] [--resize N] [--hide N] [--show N] [--close N] [--animate FPS]
 *
 * The optional events are seconds after the window is shown: --resize sets it to 800x500, --hide orders it out (the
 * minimize equivalent for a borderless window), --show orders it back, --close closes it. They let a capture probe
 * observe a geometry change, the window leaving and returning, and the window going away, without a second process.
 * --animate re-draws a small moving square at FPS and logs the tick rate: ScreenCaptureKit delivers a real frame
 * only when the window's content changes, so a capture-rate test needs an animating window (a static one gives one
 * frame with an IOSurface and then idle frames). The damage is kept small on purpose: a full-window pulse measured
 * ~20 frames/s on the CPU Metal renderer, limiting what the test could observe.
 */
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void brg_after(int at, dispatch_block_t block)
{
	dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)at * NSEC_PER_SEC), dispatch_get_main_queue(), block);
}

@interface BRGView : NSView
@property(nonatomic) NSRect square;
@end

@implementation BRGView
- (void)drawRect:(NSRect)dirty
{
	(void)dirty;
	[[NSColor colorWithSRGBRed:1 green:0 blue:0 alpha:1] setFill];
	NSRectFill(self.bounds);
	[[NSColor colorWithSRGBRed:0 green:1 blue:0 alpha:1] setFill];
	NSRectFill(NSInsetRect(self.bounds, 80, 80));
	[[NSColor colorWithSRGBRed:1 green:1 blue:1 alpha:1] setFill];
	NSRectFill(self.square);
}
@end

int main(int argc, char **argv)
{
	int seconds = 120, delay = 0;
	int at_resize = -1, at_hide = -1, at_show = -1, at_close = -1, animate_fps = 0;
	NSInteger level = NSScreenSaverWindowLevel;
	for (int i = 1; i + 1 < argc; i += 2) {
		if (!strcmp(argv[i], "--seconds"))
			seconds = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--delay"))
			delay = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--level"))
			level = (NSInteger)strtol(argv[i + 1], NULL, 0);
		else if (!strcmp(argv[i], "--resize"))
			at_resize = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--hide"))
			at_hide = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--show"))
			at_show = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--close"))
			at_close = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--animate"))
			animate_fps = atoi(argv[i + 1]);
	}
	if (animate_fps > 240)
		animate_fps = 240;
	setvbuf(stdout, NULL, _IOLBF, 0);
	sleep((unsigned)delay);
	@autoreleasepool {
		NSApplication *app = [NSApplication sharedApplication];
		[app setActivationPolicy:NSApplicationActivationPolicyAccessory];
		NSScreen *screen = [NSScreen mainScreen];
		NSRect frame = screen ? screen.frame : NSMakeRect(0, 0, 1280, 800);
		printf("redwindow: main screen %.0fx%.0f, %lu screens\n", frame.size.width, frame.size.height,
		    (unsigned long)[NSScreen screens].count);
		NSRect r = NSMakeRect(NSMidX(frame) - 320, NSMidY(frame) - 200, 640, 400);
		NSWindow *w = [[NSWindow alloc] initWithContentRect:r styleMask:NSWindowStyleMaskBorderless
		    backing:NSBackingStoreBuffered defer:NO];
		w.level = (NSWindowLevel)level;
		w.opaque = YES;
		BRGView *view = [[BRGView alloc] initWithFrame:NSMakeRect(0, 0, 640, 400)];
		view.square = NSMakeRect(0, 40, 64, 64);
		w.contentView = view;
		[w orderFrontRegardless];
		[w display];
		printf("redwindow: window %ld ordered front at %.0f,%.0f (visible %d, onActiveSpace %d)\n",
		    (long)w.windowNumber, r.origin.x, r.origin.y, w.visible, w.onActiveSpace);
		if (animate_fps > 0) {
			/* App Nap tames timers of an accessory with no user input; keep this one at its rate. */
			id activity = [[NSProcessInfo processInfo] beginActivityWithOptions:
			    NSActivityUserInitiated | NSActivityLatencyCritical reason:@"redwindow animation"];
			(void)activity;
			__block unsigned long ticks = 0, last_ticks = 0;
			/* A small moving square: the damage (old and new square) is what WindowServer must
			 * composite each tick, so its size does not cap the rate the way a full-window redraw
			 * did (a 640x400 pulse measured ~20 frames/s on the CPU Metal renderer). */
			NSTimer *timer = [NSTimer timerWithTimeInterval:1.0 / (double)animate_fps
			    repeats:YES block:^(NSTimer *t) {
				    (void)t;
				    NSRect old = view.square;
				    view.square = NSMakeRect(fmod(old.origin.x + 8.0, 560.0), 40, 64, 64);
				    [view setNeedsDisplayInRect:NSInsetRect(old, -2, -2)];
				    [view setNeedsDisplayInRect:NSInsetRect(view.square, -2, -2)];
				    ticks++;
			    }];
			timer.tolerance = 0;
			[[NSRunLoop mainRunLoop] addTimer:timer forMode:NSRunLoopCommonModes];
			NSTimer *log = [NSTimer scheduledTimerWithTimeInterval:1.0 repeats:YES block:^(NSTimer *t) {
				(void)t;
				printf("redwindow: ticks=%lu/s\n", ticks - last_ticks);
				last_ticks = ticks;
			}];
			(void)log;
			printf("redwindow: animating at %d fps\n", animate_fps);
		}
		if (at_resize >= 0)
			brg_after(at_resize, ^{
				NSRect f = w.frame;
				[w setFrame:NSMakeRect(NSMidX(f) - 400, NSMidY(f) - 250, 800, 500) display:YES];
				printf("redwindow: resized to 800x500 at %ds\n", at_resize);
			});
		if (at_hide >= 0)
			brg_after(at_hide, ^{
				[w orderOut:nil];
				printf("redwindow: hidden (ordered out) at %ds\n", at_hide);
			});
		if (at_show >= 0)
			brg_after(at_show, ^{
				[w orderFrontRegardless];
				printf("redwindow: shown (ordered front) at %ds\n", at_show);
			});
		if (at_close >= 0)
			brg_after(at_close, ^{
				[w close];
				printf("redwindow: closed at %ds\n", at_close);
			});
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)seconds * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
			CFArrayRef info = CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow,
			    (CGWindowID)w.windowNumber);
			printf("redwindow: CG knows %ld entr%s for it; done\n", info ? (long)CFArrayGetCount(info) : -1L,
			    info && CFArrayGetCount(info) == 1 ? "y" : "ies");
			if (info)
				CFRelease(info);
			exit(0);
		});
		[app run];
	}
	return 0;
}
