// SPDX-License-Identifier: GPL-2.0-only
/*
 * cgprobe - bring-up probe that runs inside the hosted macOS (as root, from a LaunchDaemon).
 *
 * Asks WindowServer, through public CoreGraphics, what it thinks is on screen: the active displays (online, active,
 * asleep, main, mode, vendor/model) and the on-screen windows (owner, layer, bounds, alpha). Then it tries
 * CGDisplayCreateImage and writes /var/tmp/cgprobe-<round>.png if WindowServer hands out an image (it needs the
 * screen-capture TCC permission: beringia image patch tcc-grant).
 *
 *   cgprobe [--rounds N] [--interval S] [--delay S]
 */
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <ImageIO/ImageIO.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void str(CFDictionaryRef d, CFStringRef key, char *buf, size_t len)
{
	CFTypeRef v = CFDictionaryGetValue(d, key);
	buf[0] = 0;
	if (v && CFGetTypeID(v) == CFStringGetTypeID())
		CFStringGetCString((CFStringRef)v, buf, (CFIndex)len, kCFStringEncodingUTF8);
}

static double num(CFDictionaryRef d, CFStringRef key)
{
	CFTypeRef v = CFDictionaryGetValue(d, key);
	double n = -1;
	if (v && CFGetTypeID(v) == CFNumberGetTypeID())
		CFNumberGetValue((CFNumberRef)v, kCFNumberDoubleType, &n);
	return n;
}

static void displays(void)
{
	CGDirectDisplayID ids[8];
	uint32_t n = 0;
	CGError e = CGGetActiveDisplayList(8, ids, &n);
	printf("cgprobe: active displays: err %d count %u (online list:", e, n);
	CGDirectDisplayID on[8];
	uint32_t m = 0;
	CGGetOnlineDisplayList(8, on, &m);
	for (uint32_t i = 0; i < m; i++)
		printf(" 0x%x", on[i]);
	printf(")\n");
	for (uint32_t i = 0; i < n; i++) {
		CGRect b = CGDisplayBounds(ids[i]);
		CGDisplayModeRef mode = CGDisplayCopyDisplayMode(ids[i]);
		printf("cgprobe:   display 0x%x main %d online %d active %d asleep %d builtin %d bounds %.0fx%.0f@%.0f,%.0f "
		    "mode %zux%zu vendor 0x%x model 0x%x\n", ids[i], CGDisplayIsMain(ids[i]), CGDisplayIsOnline(ids[i]),
		    CGDisplayIsActive(ids[i]), CGDisplayIsAsleep(ids[i]), CGDisplayIsBuiltin(ids[i]), b.size.width,
		    b.size.height, b.origin.x, b.origin.y, mode ? CGDisplayModeGetWidth(mode) : 0,
		    mode ? CGDisplayModeGetHeight(mode) : 0, CGDisplayVendorNumber(ids[i]), CGDisplayModelNumber(ids[i]));
		if (mode)
			CGDisplayModeRelease(mode);
	}
}

static void windows(void)
{
	CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID);
	CFIndex n = list ? CFArrayGetCount(list) : -1;
	printf("cgprobe: on-screen windows: %ld\n", (long)n);
	for (CFIndex i = 0; i < n && i < 40; i++) {
		CFDictionaryRef w = (CFDictionaryRef)CFArrayGetValueAtIndex(list, i);
		char owner[128], name[128];
		str(w, kCGWindowOwnerName, owner, sizeof(owner));
		str(w, kCGWindowName, name, sizeof(name));
		CGRect r = CGRectZero;
		CFDictionaryRef bounds = (CFDictionaryRef)CFDictionaryGetValue(w, kCGWindowBounds);
		if (bounds)
			CGRectMakeWithDictionaryRepresentation(bounds, &r);
		printf("cgprobe:   win %.0f owner '%s' name '%s' layer %.0f alpha %.2f bounds %.0fx%.0f@%.0f,%.0f\n",
		    num(w, kCGWindowNumber), owner, name, num(w, kCGWindowLayer), num(w, kCGWindowAlpha), r.size.width,
		    r.size.height, r.origin.x, r.origin.y);
	}
	if (list)
		CFRelease(list);
}

static void capture(int round)
{
	/* unavailable in the macOS 26 SDK headers (ScreenCaptureKit replaces it) but still exported by CoreGraphics */
	CGImageRef (*create_image)(CGDirectDisplayID) =
	    (CGImageRef(*)(CGDirectDisplayID))dlsym(RTLD_DEFAULT, "CGDisplayCreateImage");
	CGImageRef img = create_image ? create_image(CGMainDisplayID()) : NULL;
	if (!img) {
		printf("cgprobe: CGDisplayCreateImage: NULL\n");
		return;
	}
	size_t w = CGImageGetWidth(img), h = CGImageGetHeight(img);
	char path[64];
	snprintf(path, sizeof(path), "/var/tmp/cgprobe-%d.png", round);
	CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)path, (CFIndex)strlen(path), false);
	CGImageDestinationRef dst = url ? CGImageDestinationCreateWithURL(url, CFSTR("public.png"), 1, NULL) : NULL;
	bool ok = false;
	if (dst) {
		CGImageDestinationAddImage(dst, img, NULL);
		ok = CGImageDestinationFinalize(dst);
		CFRelease(dst);
	}
	if (url)
		CFRelease(url);
	printf("cgprobe: CGDisplayCreateImage: %zux%zu -> %s %s\n", w, h, path, ok ? "written" : "NOT written");
	CGImageRelease(img);
}

int main(int argc, char **argv)
{
	int rounds = 3, interval = 20, delay = 0;
	for (int i = 1; i + 1 < argc; i += 2) {
		if (!strcmp(argv[i], "--rounds"))
			rounds = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--interval"))
			interval = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--delay"))
			delay = atoi(argv[i + 1]);
	}
	setvbuf(stdout, NULL, _IOLBF, 0);
	sleep((unsigned)delay);
	for (int r = 0; r < rounds; r++) {
		printf("cgprobe: ---- round %d\n", r);
		displays();
		windows();
		capture(r);
		if (r + 1 < rounds)
			sleep((unsigned)interval);
	}
	return 0;
}
