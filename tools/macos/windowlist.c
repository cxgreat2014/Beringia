// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia-windowlist: a read-only snapshot of the GUI session's display set and window list.
 *
 * Used for the boot UI question (does InstallerProgress still have a window when the presented
 * surface goes black, and which display set is online). It must run inside a GUI session as a
 * launch agent, not from a root ssh session, which is a different login context and sees a
 * different window server. beringia image patch probe-daemon installs it as one of two agents:
 *   --session LoginWindow --interval 2 org.beringia.windowlist-lw: in the login window's session,
 *     before a login (as root), a snapshot every 2 s into /var/tmp/org.beringia.windowlist-lw.log;
 *   --aqua org.beringia.windowlist: in the user's session (gui/501) after the login, a snapshot at
 *     load and at each launchctl kickstart into /var/tmp/org.beringia.windowlist.log.
 *
 * Output (stdout, which the agent redirects to its log):
 *   == windowlist <epoch> pid=N
 *   == displays
 *   display 0x... online=1 asleep=0 active=1 builtin=1 1280x800
 *   main display 0x... online=1
 *   == windows
 *   win 42 owner=143(WindowServer) layer=0 alpha=1.00 onscreen=1 bounds=1280x800@0,0
 *   (with --verbose: the full CFShow of each window dictionary)
 * onscreen is 1 or 0: CGWindow.h makes kCGWindowIsOnscreen an optional key, absent when the window
 * is not ordered on screen.
 */
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static int num(CFDictionaryRef d, CFStringRef key, long *out)
{
	CFNumberRef n = d ? CFDictionaryGetValue(d, key) : NULL;

	if (!n)
		return 0;
	return CFNumberGetValue(n, kCFNumberLongType, out);
}

static void print_window(CFDictionaryRef d)
{
	long id = 0, pid = 0, layer = 0;
	CGRect r = CGRectZero;
	CFDictionaryRef b;
	CFStringRef owner;
	CFNumberRef a;
	CFBooleanRef on;
	char name[256] = "?";
	double alpha = 0.0;
	int onscreen = 0;

	num(d, kCGWindowNumber, &id);
	num(d, kCGWindowOwnerPID, &pid);
	num(d, kCGWindowLayer, &layer);
	owner = d ? CFDictionaryGetValue(d, kCGWindowOwnerName) : NULL;
	if (owner)
		CFStringGetCString(owner, name, sizeof name, kCFStringEncodingUTF8);
	b = d ? CFDictionaryGetValue(d, kCGWindowBounds) : NULL;
	if (b)
		CGRectMakeWithDictionaryRepresentation(b, &r);
	a = d ? CFDictionaryGetValue(d, kCGWindowAlpha) : NULL;
	if (a)
		CFNumberGetValue(a, kCFNumberDoubleType, &alpha);
	on = d ? CFDictionaryGetValue(d, kCGWindowIsOnscreen) : NULL;
	if (on)
		onscreen = CFBooleanGetValue(on);
	printf("  win %ld owner=%ld(%s) layer=%ld alpha=%.2f onscreen=%d bounds=%.0fx%.0f@%.0f,%.0f\n",
	       id, pid, name, layer, alpha, onscreen, r.size.width, r.size.height, r.origin.x, r.origin.y);
}

int main(int argc, char **argv)
{
	uint32_t actual = 0, i;
	CGDirectDisplayID *ids;
	CFArrayRef wins;
	CFIndex n, j;

	printf("== windowlist %ld pid=%d\n", (long)time(NULL), getpid());

	CGGetActiveDisplayList(0, NULL, &actual);
	ids = calloc(actual ? actual : 1, sizeof *ids);
	CGGetActiveDisplayList(actual, ids, &actual);
	printf("== displays (%u active)\n", actual);
	for (i = 0; i < actual; i++) {
		CGDirectDisplayID id = ids[i];
		CGRect r = CGDisplayBounds(id);

		printf("  display 0x%x online=%d asleep=%d active=%d builtin=%d %.0fx%.0f@%.0f,%.0f\n",
		       id, CGDisplayIsOnline(id), CGDisplayIsAsleep(id), CGDisplayIsActive(id),
		       CGDisplayIsBuiltin(id), r.size.width, r.size.height, r.origin.x, r.origin.y);
	}
	printf("  main display 0x%x online=%d\n", CGMainDisplayID(), CGDisplayIsOnline(CGMainDisplayID()));
	free(ids);

	wins = CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID);
	n = wins ? CFArrayGetCount(wins) : 0;
	printf("== windows (%ld)\n", (long)n);
	for (j = 0; j < n; j++) {
		CFDictionaryRef d = CFArrayGetValueAtIndex(wins, j);

		print_window(d);
		if (argc > 1 && strcmp(argv[1], "--verbose") == 0)
			CFShow(d);
	}
	if (wins)
		CFRelease(wins);
	return 0;
}
