// SPDX-License-Identifier: GPL-2.0-only
// ax-agent: an Aqua LaunchAgent that moves other applications' windows by the accessibility API when told, for
// interactive tests of the seamless-windows plan. It reads /var/tmp/ax-cmd every half second: a line "move APP X Y"
// moves APP's first window there; it renames the file to /var/tmp/ax-cmd.done and prints what happened (its log).
// Started by launchd in the user's session it is its own responsible process, so the Accessibility grant for its path
// applies (docs/research/2026-12-13-seamless-windows-phase0.md, Task 0.3). A test tool: never in a customer image.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <unistd.h>

static void run(NSString *line)
{
	NSArray *w = [line componentsSeparatedByCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
	if (w.count != 4 || ![w[0] isEqualToString:@"move"]) {
		printf("ax-agent: what is \"%s\"?\n", line.UTF8String);
		return;
	}
	pid_t pid = 0;
	for (NSRunningApplication *a in NSWorkspace.sharedWorkspace.runningApplications)
		if ([a.localizedName isEqualToString:w[1]])
			pid = a.processIdentifier;
	if (!pid) {
		printf("ax-agent: %s is not running\n", [w[1] UTF8String]);
		return;
	}
	AXUIElementRef app = AXUIElementCreateApplication(pid);
	CFArrayRef wins = NULL;
	AXError e = AXUIElementCopyAttributeValue(app, kAXWindowsAttribute, (CFTypeRef *)&wins);
	if (e || !wins || !CFArrayGetCount(wins)) {
		printf("ax-agent: %s: windows AXError %d\n", [w[1] UTF8String], (int)e);
		return;
	}
	CGPoint p = CGPointMake([w[2] doubleValue], [w[3] doubleValue]);
	AXValueRef v = AXValueCreate(kAXValueCGPointType, &p);
	e = AXUIElementSetAttributeValue((AXUIElementRef)CFArrayGetValueAtIndex(wins, 0), kAXPositionAttribute, v);
	printf("ax-agent: move %s to %g,%g: AXError %d\n", [w[1] UTF8String], p.x, p.y, (int)e);
	CFRelease(v);
	CFRelease(wins);
	CFRelease(app);
}

int main(void)
{
	@autoreleasepool {
		printf("ax-agent: trusted %d\n", (int)AXIsProcessTrusted());
		fflush(stdout);
		for (;;) {
			NSString *s = [NSString stringWithContentsOfFile:@"/var/tmp/ax-cmd" encoding:NSUTF8StringEncoding error:nil];
			if (s) {
				rename("/var/tmp/ax-cmd", "/var/tmp/ax-cmd.done");
				for (NSString *l in [s componentsSeparatedByString:@"\n"])
					if (l.length)
						run(l);
				fflush(stdout);
			}
			usleep(500000);
		}
	}
}
