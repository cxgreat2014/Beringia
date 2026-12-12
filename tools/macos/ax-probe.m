// SPDX-License-Identifier: GPL-2.0-only
// ax-probe APP: what the public accessibility API can do to another application's window, for the seamless-windows
// plan (docs/superpowers/plans/2026-12-12-seamless-windows.md, Task 0.3/0.4). A test tool: never in a customer image.
//
// For APP's first window: raise it and time how long until it is the frontmost layer-0 window on screen (the "bring to
// front before the click" of Task 0.4), then move, resize, minimize and restore, and close it. Each step prints its
// AXError and how long it took. Without the Accessibility permission the calls answer kAXErrorAPIDisabled (-25211);
// the first line says whether this process is trusted.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <mach/mach_time.h>

static double ms_since(uint64_t t0)
{
	static mach_timebase_info_data_t tb;
	if (!tb.denom)
		mach_timebase_info(&tb);
	return (double)(mach_absolute_time() - t0) * tb.numer / tb.denom / 1e6;
}

static pid_t front_layer0_pid(void)
{
	CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
	    kCGNullWindowID);
	pid_t pid = -1;

	for (CFIndex i = 0; list && i < CFArrayGetCount(list); i++) {
		NSDictionary *w = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
		if ([w[(id)kCGWindowLayer] intValue] == 0) {
			pid = [w[(id)kCGWindowOwnerPID] intValue];
			break;
		}
	}
	if (list)
		CFRelease(list);
	return pid;
}

static void step(const char *name, AXError e, uint64_t t0)
{
	printf("%-10s AXError %d, %.1f ms\n", name, (int)e, ms_since(t0));
}

int main(int argc, char **argv)
{
	@autoreleasepool {
		if (argc != 2) {
			fprintf(stderr, "usage: ax-probe APP\n");
			return 2;
		}
		NSString *want = @(argv[1]);
		NSRunningApplication *app = nil;
		for (NSRunningApplication *a in NSWorkspace.sharedWorkspace.runningApplications)
			if ([a.localizedName isEqualToString:want])
				app = a;
		printf("trusted (Accessibility) %d\n", (int)AXIsProcessTrusted());
		if (!app) {
			printf("%s is not running\n", argv[1]);
			return 3;
		}
		pid_t pid = app.processIdentifier;
		AXUIElementRef ax = AXUIElementCreateApplication(pid);
		CFArrayRef wins = NULL;
		AXError e = AXUIElementCopyAttributeValue(ax, kAXWindowsAttribute, (CFTypeRef *)&wins);
		printf("%s pid %d: windows AXError %d, %ld windows\n", argv[1], pid, (int)e, wins ? (long)CFArrayGetCount(wins) : 0L);
		if (e != kAXErrorSuccess || !wins || CFArrayGetCount(wins) == 0)
			return 4;
		AXUIElementRef w = (AXUIElementRef)CFArrayGetValueAtIndex(wins, 0);
		CFTypeRef title = NULL;
		AXUIElementCopyAttributeValue(w, kAXTitleAttribute, &title);
		printf("window '%s'\n", title ? [(__bridge NSString *)title UTF8String] : "?");

		uint64_t t0 = mach_absolute_time();
		e = AXUIElementPerformAction(w, kAXRaiseAction);
		[app activateWithOptions:0];
		step("raise", e, t0);
		double front = -1;
		while (ms_since(t0) < 2000) {
			if (front_layer0_pid() == pid) {
				front = ms_since(t0);
				break;
			}
			usleep(1000);
		}
		printf("frontmost  after %.1f ms (-1: not within 2 s)\n", front);

		CGPoint p = CGPointMake(120, 140);
		AXValueRef v = AXValueCreate(kAXValueCGPointType, &p);
		t0 = mach_absolute_time();
		step("move", AXUIElementSetAttributeValue(w, kAXPositionAttribute, v), t0);
		CFRelease(v);
		CGSize s = CGSizeMake(700, 460);
		v = AXValueCreate(kAXValueCGSizeType, &s);
		t0 = mach_absolute_time();
		step("resize", AXUIElementSetAttributeValue(w, kAXSizeAttribute, v), t0);
		CFRelease(v);
		CFTypeRef pos = NULL, size = NULL;
		AXUIElementCopyAttributeValue(w, kAXPositionAttribute, &pos);
		AXUIElementCopyAttributeValue(w, kAXSizeAttribute, &size);
		if (pos && size) {
			AXValueGetValue(pos, kAXValueCGPointType, &p);
			AXValueGetValue(size, kAXValueCGSizeType, &s);
			printf("now at %.0f,%.0f size %.0fx%.0f\n", p.x, p.y, s.width, s.height);
		}
		t0 = mach_absolute_time();
		step("minimize", AXUIElementSetAttributeValue(w, kAXMinimizedAttribute, kCFBooleanTrue), t0);
		usleep(800000);
		t0 = mach_absolute_time();
		step("restore", AXUIElementSetAttributeValue(w, kAXMinimizedAttribute, kCFBooleanFalse), t0);
		usleep(800000);
		CFTypeRef close = NULL;
		e = AXUIElementCopyAttributeValue(w, kAXCloseButtonAttribute, &close);
		t0 = mach_absolute_time();
		step("close", e == kAXErrorSuccess ? AXUIElementPerformAction((AXUIElementRef)close, kAXPressAction) : e, t0);
		usleep(500000);
		CFArrayRef after = NULL;
		AXUIElementCopyAttributeValue(ax, kAXWindowsAttribute, (CFTypeRef *)&after);
		printf("windows after close: %ld\n", after ? (long)CFArrayGetCount(after) : -1L);
		return 0;
	}
}
