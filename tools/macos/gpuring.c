// SPDX-License-Identifier: GPL-2.0-only
// gpuring: the remote Metal device's user client from a process (ADR 0008, stage 1), without Metal.
//
//   gpuring [--expect-open | --expect-unsupported | --expect-denied | --forge-close]
//
// Opens AGXDeviceUserClient on the IOAccelerator with BeringiaRingDevice (native/macos/kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h) and checks
// what a process can do with it: another connect type gets no client; before OPEN, KICK, WAIT and the mapping are
// refused; OPEN either opens a ring (then the mapping, the header, a WAIT that times out, KICK, and a second OPEN that is
// refused) or answers kIOReturnUnsupported, as against a loader without calls 39-41; a bad selector is refused; closing
// the connection closes the ring. Each check prints "gpuring: ok ..." or "gpuring: FAIL ...", and the last line
// "gpuring: PASS" or "gpuring: FAIL". The option says which OPEN answer is expected (default: either), or that the
// user client must not open at all (a sandbox that denies it).
//
// --forge-close: what a hostile process may try. A child opens a ring, and while it closes the connection a thread
// keeps writing BERINGIA_GPU_CLOSED into the ring's header, over the CLOSING the host writes there. The kext must not
// free the pages on that: only on its host's state word. The verdict is the kernel's ("AGXDeviceUserClient: ring N: its
// header says CLOSED and its host does not: the pages stay", later "ring N freed ... once its host said CLOSED"); here
// only how the child ended.
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <mach/mach.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "beringia/abi.h"
#include "BeringiaGPUUserClient.h"

/* The IOAccelerator serving the remote device's rings: the one with BeringiaRingDevice (BeringiaAccelerator on the display
 * with Metal on it, else BeringiaMetalAccelerator; native/macos/kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h). */
static io_service_t ring_device(void)
{
	CFMutableDictionaryRef match = IOServiceMatching("IOAccelerator");

	if (!match)
		return 0;
	CFDictionarySetValue(match, CFSTR("BeringiaRingDevice"), kCFBooleanTrue);
	return IOServiceGetMatchingService(kIOMainPortDefault, match);
}

static int failures;

static void check(int ok, const char *what, kern_return_t kr) {
	printf("gpuring: %s %s (%#x)\n", ok ? "ok" : "FAIL", what, kr);
	failures += !ok;
}

static double ms_since(const struct timespec *t0) {
	struct timespec t;

	clock_gettime(CLOCK_MONOTONIC, &t);
	return (t.tv_sec - t0->tv_sec) * 1e3 + (t.tv_nsec - t0->tv_nsec) / 1e6;
}

static volatile int forging;

static void *forge_writer(void *hdr) {
	volatile struct beringia_gpu_ring_hdr *h = hdr;

	while (forging)
		h->state = BERINGIA_GPU_CLOSED;
	return NULL;
}

/* The child of --forge-close: 0 once it closed while forging, 2 if the ring did not open or map. */
static int forge_child(void) {
	io_service_t sv = ring_device();
	io_connect_t conn = 0;
	uint64_t in = 0, out[4] = { 0 };
	uint32_t nout = 4;
	mach_vm_address_t addr = 0;
	mach_vm_size_t size = 0;
	pthread_t t;
	kern_return_t kr;

	kr = sv ? IOServiceOpen(sv, mach_task_self(), BERINGIA_GPU_CONNECT_TYPE, &conn) : KERN_FAILURE;
	if (kr == KERN_SUCCESS)
		kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_OPEN, &in, 1, out, &nout);
	if (kr == KERN_SUCCESS)
		kr = IOConnectMapMemory64(conn, BERINGIA_GPU_MEMORY_RING, mach_task_self(), &addr, &size, kIOMapAnywhere);
	if (kr != KERN_SUCCESS) {
		printf("gpuring: forge: no ring (%#x)\n", kr);
		return 2;
	}
	printf("gpuring: forge: ring %llu open; closing it while a thread writes CLOSED into its header\n",
	    (unsigned long long)out[0]);
	fflush(stdout);
	forging = 1;
	pthread_create(&t, NULL, forge_writer, (void *)(uintptr_t)addr);
	usleep(2000);
	kr = IOServiceClose(conn);
	usleep(300 * 1000);     /* the host's CLOSE goes to the daemon and back meanwhile */
	forging = 0;
	pthread_join(t, NULL);
	printf("gpuring: forge: closed (%#x), forged for 300 ms after it\n", kr);
	return 0;
}

static int forge(void) {
	int status = 0;
	pid_t pid;

	fflush(stdout);
	pid = fork();
	if (pid == 0)
		_exit(forge_child());
	if (pid < 0 || waitpid(pid, &status, 0) != pid) {
		printf("gpuring: FAIL forge: no child\ngpuring: FAIL\n");
		return 1;
	}
	if (WIFSIGNALED(status))
		printf("gpuring: forge: the child died of signal %d (its mapping went away while it wrote)\n", WTERMSIG(status));
	else
		printf("gpuring: forge: the child exited %d\n", WEXITSTATUS(status));
	printf("gpuring: %s (the verdict is in the kernel log)\n",
	    WIFEXITED(status) && WEXITSTATUS(status) == 2 ? "FAIL" : "DONE");
	return WIFEXITED(status) && WEXITSTATUS(status) == 2;
}

int main(int argc, char **argv) {
	const char *expect = argc > 1 ? argv[1] : "";

	if (!strcmp(expect, "--forge-close"))
		return forge();
	io_service_t sv = ring_device();
	io_connect_t conn = 0, other = 0;
	kern_return_t kr;
	uint64_t in[3] = { 0 }, out[4] = { 0 };
	uint32_t nout = 4;
	mach_vm_address_t addr = 0;
	mach_vm_size_t size = 0;

	if (!sv) {
		printf("gpuring: FAIL no IOAccelerator with BeringiaRingDevice (boot argument beringia_metal)\ngpuring: FAIL\n");
		return 1;
	}
	kr = IOServiceOpen(sv, mach_task_self(), 0, &other);
	check(kr != KERN_SUCCESS, "connect type 0 gets no client", kr);
	if (kr == KERN_SUCCESS)
		IOServiceClose(other);
	kr = IOServiceOpen(sv, mach_task_self(), BERINGIA_GPU_CONNECT_TYPE, &conn);
	IOObjectRelease(sv);
	if (!strcmp(expect, "--expect-denied")) {
		check(kr != KERN_SUCCESS, "AGXDeviceUserClient is denied", kr);
		if (kr == KERN_SUCCESS)
			IOServiceClose(conn);
		printf("gpuring: %s\n", failures ? "FAIL" : "PASS");
		return failures != 0;
	}
	check(kr == KERN_SUCCESS, "AGXDeviceUserClient opens", kr);
	if (kr != KERN_SUCCESS) {
		printf("gpuring: FAIL\n");
		return 1;
	}
	kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_KICK, 0, 0, 0, 0);
	check(kr == kIOReturnNotOpen, "KICK before OPEN is refused", kr);
	in[0] = BERINGIA_GPU_WAIT_RX;
	kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_WAIT, in, 3, 0, 0);
	check(kr == kIOReturnNotOpen, "WAIT before OPEN is refused", kr);
	kr = IOConnectMapMemory64(conn, BERINGIA_GPU_MEMORY_RING, mach_task_self(), &addr, &size, kIOMapAnywhere);
	check(kr != KERN_SUCCESS, "no mapping before OPEN", kr);
	kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_COUNT, 0, 0, 0, 0);
	check(kr == kIOReturnUnsupported, "an unknown selector is refused", kr);
	in[0] = 12345;
	kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_OPEN, in, 1, out, &nout);
	check(kr == kIOReturnBadArgument, "OPEN with a data size that is not a power of two is refused", kr);

	in[0] = 0;
	nout = 4;
	{
		struct timespec t0;

		clock_gettime(CLOCK_MONOTONIC, &t0);
		kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_OPEN, in, 1, out, &nout);
		printf("gpuring: OPEN took %.2f ms\n", ms_since(&t0));
	}
	if (kr == kIOReturnUnsupported) {
		check(strcmp(expect, "--expect-open") != 0, "OPEN: no remote device on this host (kIOReturnUnsupported)", kr);
	} else if (kr != KERN_SUCCESS) {
		check(0, "OPEN failed otherwise", kr);
	} else {
		volatile struct beringia_gpu_ring_hdr *h;
		struct timespec t0;

		check(strcmp(expect, "--expect-unsupported") != 0, "OPEN opened a ring", kr);
		printf("gpuring: ring id %llu, data_size %llu, size %llu, flags %#llx\n", (unsigned long long)out[0],
		    (unsigned long long)out[1], (unsigned long long)out[2], (unsigned long long)out[3]);
		kr = IOConnectMapMemory64(conn, BERINGIA_GPU_MEMORY_RING, mach_task_self(), &addr, &size, kIOMapAnywhere);
		check(kr == KERN_SUCCESS && size >= out[2], "the ring maps", kr);
		if (kr == KERN_SUCCESS) {
			h = (volatile struct beringia_gpu_ring_hdr *)(uintptr_t)addr;
			check(h->magic == BERINGIA_GPU_RING_MAGIC && h->version == BERINGIA_GPU_RING_VERSION &&
			    h->data_size == out[1] && h->state == BERINGIA_GPU_OPEN_STATE, "the header is filled in", 0);
			in[0] = BERINGIA_GPU_WAIT_RX;
			in[1] = h->rx_head;
			in[2] = 20000;
			clock_gettime(CLOCK_MONOTONIC, &t0);
			kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_WAIT, in, 3, 0, 0);
			printf("gpuring: WAIT for an answer nobody sends took %.1f ms\n", ms_since(&t0));
			check(kr == kIOReturnTimeout && !h->guest_sleeping, "WAIT times out and clears guest_sleeping", kr);
		}
		kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_KICK, 0, 0, 0, 0);
		check(kr == KERN_SUCCESS, "KICK", kr);
		nout = 4;
		kr = IOConnectCallScalarMethod(conn, BERINGIA_GPU_METHOD_OPEN, in, 1, out, &nout);
		check(kr == kIOReturnExclusiveAccess, "a second OPEN on the connection is refused", kr);
	}
	kr = IOServiceClose(conn);
	check(kr == KERN_SUCCESS, "the connection closes", kr);
	printf("gpuring: %s\n", failures ? "FAIL" : "PASS");
	return failures != 0;
}
