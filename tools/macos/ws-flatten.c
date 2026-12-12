// SPDX-License-Identifier: GPL-2.0-only
// ws-flatten [on|off|reset]: turn WindowServer's window flattening to always, never, or back to its own policy, for the
// seamless-windows plan's item 6a (docs/superpowers/plans/2026-12-13-work-order.md). A test tool: never in a customer
// image as it is.
//
// SkyLight's WSFlatteningSetDebugOptions (macOS 25A353, ghidra-dump SkyLight/_WSFlatteningSetDebugOptions.c) takes
// WindowServer debug options: 0x80000083 sets the flag WSCAWindowBacking::UpdateFlatteningIfNeeded flattens a window on
// (and clears the two that keep it from flattening), 0x800000a0 sets the flag that never flattens, 0x800000a3 clears them
// all and the delay override. A client sends one with SLSSetDebugOptions(uint32_t): an option with the high bit set
// goes to the server (SkyLight/_SLSSetDebugOptions.c). With every window flattened, each window is one surface that
// WindowServer draws where the window is, which the remote Metal device can see.
// The function is looked up at run time (SkyLight is a private framework). Prints the CGError it returned.
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv)
{
	uint32_t opt;
	if (argc != 2)
		goto usage;
	if (!strcmp(argv[1], "on"))
		opt = 0x80000083u;
	else if (!strcmp(argv[1], "off"))
		opt = 0x800000a0u;
	else if (!strcmp(argv[1], "reset"))
		opt = 0x800000a3u;
	else
		goto usage;
	void *sl = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY);
	int (*set)(uint32_t) = sl ? (int (*)(uint32_t))dlsym(sl, "SLSSetDebugOptions") : NULL;
	if (!set) {
		fprintf(stderr, "ws-flatten: no SLSSetDebugOptions: %s\n", dlerror());
		return 1;
	}
	/* the option goes to the server over this process's main connection, which a process that never talked to the
	 * window server does not have yet: without it the call answers kCGErrorInvalidConnection (1002, run
	 * 20261213-052501) */
	int (*cid)(void) = (int (*)(void))dlsym(sl, "SLSMainConnectionID");
	int c = cid ? cid() : 0;
	int err = set(opt);
	printf("ws-flatten %s: connection %d, SLSSetDebugOptions(0x%08x) = %d\n", argv[1], c, opt, err);
	return err ? 1 : 0;
usage:
	fprintf(stderr, "usage: ws-flatten on|off|reset\n");
	return 2;
}
