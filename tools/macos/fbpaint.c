// SPDX-License-Identifier: GPL-2.0-only
/*
 * fbpaint - bring-up probe that runs inside the hosted macOS (as root, from a LaunchDaemon).
 *
 * Question it answers: does a user-space mapping of the IOFramebuffer's VRAM reach the physical framebuffer the host
 * scans out?  WindowServer's VRAM-mapped display path (CoreDisplay's IOConnectMapMemory(kIOFBVRAMMemory)) depends on
 * it, and so far only kernel writes (the software cursor) are known to reach the screen.
 *
 * It opens each IOFramebuffer with the shared and then the server connection type, maps kIOFBVRAMMemory, paints
 * colour bars into the top-left corner every second for --seconds, and logs every step to stdout.
 * Compare a host screenshot (/dev/beringia-fb) taken while it runs.
 *
 *   fbpaint [--seconds N] [--delay N]
 */
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <IOKit/graphics/IOGraphicsLib.h>
#include <mach/mach.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/* IOGraphics' private memory type for the framebuffer aperture (IOGraphicsTypesPrivate.h; not in the SDK). CoreDisplay
 * maps it with this value (IOConnectMapMemory(.., 0x6e, ..)). */
#ifndef kIOFBVRAMMemory
#define kIOFBVRAMMemory 110
#endif

static void paint(volatile uint32_t *fb, size_t len, uint32_t stride_px, uint32_t round)
{
	static const uint32_t colours[] = {0x00ff0000, 0x0000ff00, 0x000000ff, 0x00ffffff};
	for (uint32_t bar = 0; bar < 4; bar++) {
		uint32_t c = colours[(bar + round) % 4];
		for (uint32_t y = 40 + bar * 40; y < 40 + bar * 40 + 36; y++) {
			for (uint32_t x = 40; x < 440; x++) {
				size_t i = (size_t)y * stride_px + x;
				if ((i + 1) * 4 <= len)
					fb[i] = c;
			}
		}
	}
}

static uint32_t number(io_service_t s, const char *key)
{
	CFStringRef k = CFStringCreateWithCString(NULL, key, kCFStringEncodingUTF8);
	CFTypeRef v = IORegistryEntryCreateCFProperty(s, k, NULL, 0);
	uint32_t n = 0;
	if (v && CFGetTypeID(v) == (CFTypeID)CFNumberGetTypeID())
		CFNumberGetValue((CFNumberRef)v, kCFNumberSInt32Type, &n);
	if (v)
		CFRelease(v);
	CFRelease(k);
	return n;
}

int main(int argc, char **argv)
{
	int seconds = 60, delay = 0;
	for (int i = 1; i + 1 < argc; i += 2) {
		if (!strcmp(argv[i], "--seconds"))
			seconds = atoi(argv[i + 1]);
		else if (!strcmp(argv[i], "--delay"))
			delay = atoi(argv[i + 1]);
	}
	setvbuf(stdout, NULL, _IOLBF, 0);
	if (delay)
		sleep(delay);

	io_iterator_t it;
	kern_return_t kr = IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOFramebuffer"), &it);
	printf("fbpaint: match IOFramebuffer: 0x%x\n", kr);
	if (kr)
		return 1;
	io_service_t s;
	int painted = 0;
	while ((s = IOIteratorNext(it))) {
		io_name_t cls = "";
		IOObjectGetClass(s, cls);
		uint64_t id = 0;
		IORegistryEntryGetRegistryEntryID(s, &id);
		uint32_t stride = number(s, "IOFBBytesPerRow");
		printf("fbpaint: framebuffer %s id 0x%llx IOFBBytesPerRow %u\n", cls, (unsigned long long)id, stride);
		static const uint32_t types[] = {kIOFBSharedConnectType, kIOFBServerConnectType};
		for (unsigned t = 0; t < 2; t++) {
			io_connect_t c = MACH_PORT_NULL;
			kr = IOServiceOpen(s, mach_task_self(), types[t], &c);
			printf("fbpaint:   open type %u: 0x%x\n", types[t], kr);
			if (kr)
				continue;
			mach_vm_address_t addr = 0;
			mach_vm_size_t size = 0;
			kr = IOConnectMapMemory64(c, kIOFBVRAMMemory, mach_task_self(), &addr, &size, kIOMapAnywhere);
			printf("fbpaint:   map kIOFBVRAMMemory: 0x%x addr 0x%llx size 0x%llx\n", kr, (unsigned long long)addr,
			    (unsigned long long)size);
			if (kr == KERN_SUCCESS && size) {
				uint32_t stride_px = stride ? stride / 4 : 1280;
				volatile uint32_t *fb = (volatile uint32_t *)(uintptr_t)addr;
				size_t probe = (size_t)stride_px * 50 + 50;
				printf("fbpaint:   pixel (50,50) before: %08x\n", (probe + 1) * 4 <= size ? fb[probe] : 0);
				for (int r = 0; r < seconds; r++) {
					paint(fb, (size_t)size, stride_px, (uint32_t)r);
					sleep(1);
				}
				printf("fbpaint:   painted %d rounds; pixel (50,50) now %08x\n", seconds,
				    (probe + 1) * 4 <= size ? fb[probe] : 0);
				painted = 1;
				IOConnectUnmapMemory64(c, kIOFBVRAMMemory, mach_task_self(), addr);
			}
			IOServiceClose(c);
			if (painted)
				break;
		}
		IOObjectRelease(s);
		if (painted)
			break;
	}
	IOObjectRelease(it);
	printf("fbpaint: done (%s)\n", painted ? "painted" : "nothing mapped");
	return painted ? 0 : 2;
}
