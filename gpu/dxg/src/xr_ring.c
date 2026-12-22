// SPDX-License-Identifier: GPL-2.0-or-later
// The ring transport of ADR 0008 stage 1 (xr_ring.h). The process finds an IOAccelerator with BeringiaRingDevice and
// opens AGXDeviceUserClient on it (native/macos/kexts/BeringiaFramebuffer/BeringiaGPUUserClient.h), which allocates a ring of wired XNU memory and registers it with
// the host; beringia-gpud maps the same pages on Linux. The ring itself is native/include/beringia/ring.h, the guest's side of it,
// shared with the daemon and the kext: the counters and their order, the 8-byte padding of every message (so the bytes
// client.c writes and reads are exactly its TCP stream), and when to ring. This file adds what ring.h leaves to its
// user: spinning, sleeping in the kernel, and the doorbell (KICK, which makes BERINGIA_CALL_GPU_KICK).
// - A write copies what fits, publishes, and rings only if the daemon sleeps for data; a full ring makes it ring for
//   what it has published, spin, then sleep for room (WAIT_TX: guest_sleeping gets BGR_WAIT_SPACE).
// - A read takes what is there and stores the tail, ringing only if the daemon sleeps for room; an empty ring makes it
//   spin, then sleep for data (WAIT_RX: BGR_WAIT_DATA).
// So an idle device makes no host calls, and a busy one few.
#include "xr_ring.h"
#if defined(__APPLE__) || defined(XR_RING_FAKE)
#ifdef XR_RING_FAKE
#include "fake_iokit.h"	// gpu/dxg/test/ring: the loopback test on Linux, against a stand-in kext and daemon
#else
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOKitLib.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#endif
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "beringia/abi.h"
#include "BeringiaGPUUserClient.h"
#include "beringia/ring.h"

enum {
	RG_SPIN_NS = 50000,     // spinning before sleeping (beringia-gpud's default too): an answer within it costs no system call
	RG_RX_WAIT_US = 1000000,    // a sleep for an answer looks at the ring's state at least this often
	RG_TX_WAIT_US = 10000,      // a writer waiting for room looks again this often, should a doorbell be lost
};

unsigned long xr_ring_kicks, xr_ring_sleeps;

static io_connect_t rg_conn;
static struct bgr rg;
static bool rg_open;
static uint64_t rg_spin;        // RG_SPIN_NS in mach_absolute_time units
static volatile bool rg_dead;
static char rg_err[256] = "the ring is not open";
#ifndef XR_RING_FAKE
static mach_vm_address_t rg_map_addr;
#endif

static bool rg_fail(const char *what, kern_return_t kr) {
    if (!rg_dead) {
        if (kr) snprintf(rg_err, sizeof rg_err, "%s (%#x)", what, kr);
        else snprintf(rg_err, sizeof rg_err, "%s", what);
        fprintf(stderr, "xm2v ring: %s\n", rg_err);
    }
    rg_dead = true;
    return false;
}

int xr_ring_open(char *err, size_t errlen) {
    if (rg_open) return 0;
    CFMutableDictionaryRef match = IOServiceMatching("IOAccelerator");
    if (match) CFDictionarySetValue(match, CFSTR(BERINGIA_RING_DEVICE_KEY), kCFBooleanTrue);
    io_service_t sv = match ? IOServiceGetMatchingService(kIOMainPortDefault, match) : 0;
    if (!sv) { snprintf(err, errlen, "no IOAccelerator with BeringiaRingDevice (boot argument beringia_metal)"); return -1; }
    kern_return_t kr = IOServiceOpen(sv, mach_task_self(), BERINGIA_GPU_CONNECT_TYPE, &rg_conn);
    IOObjectRelease(sv);
    if (kr != KERN_SUCCESS) { rg_conn = 0; snprintf(err, errlen, "its user client did not open (%#x)", kr); return -1; }
    uint64_t in = 0, out[4] = { 0 };
    uint32_t nout = 4;
    kr = IOConnectCallScalarMethod(rg_conn, BERINGIA_GPU_METHOD_OPEN, &in, 1, out, &nout);
    if (kr != KERN_SUCCESS) {	// -ENOSYS (an older loader) and -ENODEV (no daemon) alike: the CPU device
        snprintf(err, errlen, "%s (%#x)", kr == kIOReturnUnsupported ? "the host has no remote device" :
            kr == kIOReturnNotAttached ? "the host has no beringia-gpud" : kr == kIOReturnNoMemory ?
            "no contiguous memory for a ring" : "the ring did not open", kr);
        IOServiceClose(rg_conn); rg_conn = 0;
        return -1;
    }
    mach_vm_address_t addr = 0;
    mach_vm_size_t size = 0;
    kr = IOConnectMapMemory64(rg_conn, BERINGIA_GPU_MEMORY_RING, mach_task_self(), &addr, &size, kIOMapAnywhere);
    if (kr != KERN_SUCCESS || nout != 4 || size < out[2] || bgr_data_size(out[2]) != out[1] ||
        bgr_attach(&rg, (void *)(uintptr_t)addr, out[2], 1)) {
        snprintf(err, errlen, "the ring did not map (%#x, %llu bytes)", kr, (unsigned long long)size);
        IOServiceClose(rg_conn); rg_conn = 0;	// the kext closes the ring
        return -1;
    }
    mach_timebase_info_data_t tb;
    mach_timebase_info(&tb);
    rg_spin = (uint64_t)RG_SPIN_NS * tb.denom / tb.numer;
#ifndef XR_RING_FAKE
    rg_map_addr = addr;
#endif
    rg_open = true;
    rg_dead = false;
    if (getenv("XM2V_STATS"))
        fprintf(stderr, "xm2v ring: device %llu, %llu-byte rings, device events %s\n", (unsigned long long)out[0],
            (unsigned long long)out[1], out[3] & BERINGIA_GPU_FLAG_EVENTS ? "on" : "off (the kernel polls)");
    return 0;
}

bool xr_ring_is_open(void) { return rg_open; }
bool xr_ring_is_dead(void) {
    if (rg_dead) return true;
    if (!rg_open) return false;
    return rg.broken || bgr_state(&rg) != BERINGIA_GPU_OPEN_STATE;
}
void xr_ring_close(void) {
#ifndef XR_RING_FAKE
    if (rg_conn && rg_map_addr) {
        IOConnectUnmapMemory64(rg_conn, BERINGIA_GPU_MEMORY_RING, mach_task_self(), rg_map_addr);
        rg_map_addr = 0;
    }
#endif
    if (rg_conn) {
        IOServiceClose(rg_conn);
        rg_conn = 0;
    }
    memset(&rg, 0, sizeof rg);
    rg_open = false;
    rg_dead = false;
}
const char *xr_ring_error(void) { return rg_err; }

static bool rg_alive(void) {
    if (rg_dead) return false;
    if (rg.broken) return rg_fail("the ring is broken (the daemon's counter is out of range)", 0);
    unsigned int state = bgr_state(&rg);
    if (state != BERINGIA_GPU_OPEN_STATE)
        return rg_fail(state == BERINGIA_GPU_DEAD ? "the ring is dead (the daemon died or the ring broke)" :
            "the ring was closed", 0);
    return true;
}

static void rg_kick(void) {
    kern_return_t kr = IOConnectCallScalarMethod(rg_conn, BERINGIA_GPU_METHOD_KICK, 0, 0, 0, 0);
    xr_ring_kicks++;
    if (kr == kIOReturnNotAttached) rg_fail("the ring is dead (GPU_KICK)", 0);
    else if (kr != KERN_SUCCESS) rg_fail("GPU_KICK failed", kr);
}

// Until there is data (WAIT_RX) or room (WAIT_TX): spin, then sleep in the kernel, which sets the sleeping bit.
static bool rg_wait(uint32_t which) {
    int (*ready)(const struct bgr *) = which == BERINGIA_GPU_WAIT_RX ? bgr_peek_data : bgr_peek_room;
    uint64_t start = mach_absolute_time();
    while (!ready(&rg)) {
        if (!rg_alive()) return false;
        if (mach_absolute_time() - start > rg_spin) break;
        __builtin_ia32_pause();
    }
    while (!ready(&rg)) {
        if (!rg_alive()) return false;
        // the counter the kernel watches: the daemon's head when there is no data, its tail when there is no room
        uint64_t seen = which == BERINGIA_GPU_WAIT_RX ? rg.in_pos : __atomic_load_n(rg.out_tail, __ATOMIC_ACQUIRE);
        if (which == BERINGIA_GPU_WAIT_TX && rg.out_pos - seen != rg.size) continue;	// room came meanwhile
        uint64_t in[3] = { which, seen, which == BERINGIA_GPU_WAIT_RX ? RG_RX_WAIT_US : RG_TX_WAIT_US };
        kern_return_t kr = IOConnectCallScalarMethod(rg_conn, BERINGIA_GPU_METHOD_WAIT, in, 3, 0, 0);
        xr_ring_sleeps++;
        if (kr == KERN_SUCCESS || kr == kIOReturnTimeout || kr == kIOReturnAborted) continue;
        if (kr == kIOReturnNotAttached) { rg_alive(); return rg_fail("the ring was closed", 0); }
        return rg_fail("waiting on the ring failed", kr);
    }
    return rg_alive();
}

bool xr_ring_write(const void *p, size_t n) {
    const uint8_t *s = p;
    if (!rg_open) return rg_fail("the ring is not open", 0);
    for (;;) {
        if (!rg_alive()) return false;
        size_t k = bgr_write(&rg, s, n);	// with each message's padding: ring.h finds the messages in the stream
        if (rg.broken) return rg_alive();
        s += k; n -= k;
        if (bgr_publish(&rg)) rg_kick();	// the daemon sleeps for data
        if (!n && !bgr_pad_pending(&rg)) return !rg_dead;
        if (!rg_wait(BERINGIA_GPU_WAIT_TX)) return false;	// full: a message longer than the ring streams through it
    }
}

bool xr_ring_read(void *p, size_t n) {
    uint8_t *d = p;
    if (!rg_open) return rg_fail("the ring is not open", 0);
    while (n) {
        if (!rg_alive()) return false;
        size_t k = bgr_read(&rg, d, n);	// without the padding
        if (rg.broken) return rg_alive();
        d += k; n -= k;
        if (bgr_consumed(&rg)) rg_kick();	// the daemon sleeps for room
        if (n && !rg_wait(BERINGIA_GPU_WAIT_RX)) return false;
    }
    return true;
}
#endif
