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
 *   redwindow [--seconds N] [--delay N] [--level N]
 */
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

@interface BRGView : NSView
@end

@implementation BRGView
- (void)drawRect:(NSRect)dirty
{
	(void)dirty;
	[[NSColor colorWithSRGBRed:1 green:0 blue:0 alpha:1] setFill];
	NSRectFill(self.bounds);
	[[NSColor colorWithSRGBRed:0 green:1 blue:0 alpha:1] setFill];
	NSRectFill(NSInsetRect(self.bounds, 80, 80));
}
@end

int main(int argc, char **argv)
{
	int seconds = 120, delay = 0;
	NSInteger level = NSScreenSaverWindowLevel;
	for (int i = 1; i + 1 < argc; i += 2) {
		if (!strcmp(argv[i], "--seconds"))
			seconds = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--delay"))
			delay = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--level"))
			level = (NSInteger)strtol(argv[i + 1], NULL, 0);
	}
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
		w.contentView = [[BRGView alloc] initWithFrame:NSMakeRect(0, 0, 640, 400)];
		[w orderFrontRegardless];
		[w display];
		printf("redwindow: window %ld ordered front at %.0f,%.0f (visible %d, onActiveSpace %d)\n",
		    (long)w.windowNumber, r.origin.x, r.origin.y, w.visible, w.onActiveSpace);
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
