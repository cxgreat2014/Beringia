// SPDX-License-Identifier: GPL-2.0-only
/*
 * inputprobe - bring-up probe that runs inside the hosted macOS as a LaunchAgent in the loginwindow GUI session.
 *
 * Question it answers: do keystrokes and clicks from the host (tools/input/inject.py -> BeringiaInput) reach an app?
 * It opens a 640x300 window at the top centre of the screen with a large editable text field, activates itself, and
 * logs every key-down (characters, key code) and mouse-down (window location) it receives; the field shows what was
 * typed, so a host screenshot shows it too.
 *
 *   inputprobe [--seconds N] [--delay N]
 */
#import <AppKit/AppKit.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

@interface BRGKeyWindow : NSWindow
@end

@implementation BRGKeyWindow
- (BOOL)canBecomeKeyWindow
{
	return YES;
}
- (BOOL)canBecomeMainWindow
{
	return YES;
}
@end

int main(int argc, char **argv)
{
	int seconds = 180, delay = 0;
	for (int i = 1; i + 1 < argc; i += 2) {
		if (!strcmp(argv[i], "--seconds"))
			seconds = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--delay"))
			delay = atoi(argv[i + 1]);
	}
	setvbuf(stdout, NULL, _IOLBF, 0);
	sleep((unsigned)delay);
	@autoreleasepool {
		NSApplication *app = [NSApplication sharedApplication];
		[app setActivationPolicy:NSApplicationActivationPolicyRegular];
		NSRect screen = [NSScreen mainScreen] ? [NSScreen mainScreen].frame : NSMakeRect(0, 0, 1280, 800);
		NSRect r = NSMakeRect(NSMidX(screen) - 320, NSMaxY(screen) - 340, 640, 300);
		BRGKeyWindow *w = [[BRGKeyWindow alloc] initWithContentRect:r styleMask:NSWindowStyleMaskBorderless
		    backing:NSBackingStoreBuffered defer:NO];
		w.level = NSScreenSaverWindowLevel;
		w.backgroundColor = [NSColor colorWithSRGBRed:0.1 green:0.3 blue:0.8 alpha:1];
		NSTextField *field = [[NSTextField alloc] initWithFrame:NSMakeRect(40, 110, 560, 80)];
		field.font = [NSFont systemFontOfSize:48];
		field.editable = YES;
		field.placeholderString = @"type here";
		[w.contentView addSubview:field];
		[w makeKeyAndOrderFront:nil];
		[w makeFirstResponder:field];
		[app activateIgnoringOtherApps:YES];
		printf("inputprobe: window %ld at %.0f,%.0f key %d active %d\n", (long)w.windowNumber, r.origin.x,
		    r.origin.y, w.keyWindow, app.active);

		[NSEvent addLocalMonitorForEventsMatchingMask:(NSEventMaskKeyDown | NSEventMaskLeftMouseDown |
		    NSEventMaskRightMouseDown) handler:^NSEvent *(NSEvent *e) {
			if (e.type == NSEventTypeKeyDown)
				printf("inputprobe: keyDown '%s' keyCode %u\n", e.characters.UTF8String ?: "", e.keyCode);
			else
				printf("inputprobe: mouseDown %s at %.0f,%.0f (window %ld)\n",
				    e.type == NSEventTypeRightMouseDown ? "right" : "left", e.locationInWindow.x,
				    e.locationInWindow.y, (long)e.windowNumber);
			return e;
		}];
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)seconds * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
			printf("inputprobe: field text '%s'; key %d active %d; done\n", field.stringValue.UTF8String ?: "",
			    w.keyWindow, app.active);
			exit(0);
		});
		[app run];
	}
	return 0;
}
