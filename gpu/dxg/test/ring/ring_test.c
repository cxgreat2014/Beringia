// SPDX-License-Identifier: GPL-2.0-or-later
// A loopback test of gpu/dxg/src/xr_ring.c on Linux: the transport as the macOS client library uses it, against a
// stand-in for AGXDeviceUserClient (the IOKit calls of fake_iokit.h, its WAIT as the kext does it) and a stand-in
// daemon thread on the host's side of native/include/beringia/ring.h. Messages are proto.h's framing (xr_hdr {op, pad, len, req},
// answers xr_ans {req, len}); ring.h pads them to 8 bytes in the ring. Lengths go up to three times the ring, so they
// wrap and stream, both ways.
//
//   ring_test [MESSAGES]        RING_DATA=bytes (default 65536), FAKE_ENOSYS=1 or FAKE_ENODEV=1: OPEN answers as an
//                               older loader or a host without beringia-gpud does
//
// Checks: every byte arrives in order both ways, every answer comes back, the ring holds each message 8-byte aligned,
// a side rings only for what the other sleeps for, an idle second rings nobody, a broken counter stops the transport.
// Exit 0 when all hold.
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include "fake_iokit.h"
#include "xr_ring.h"
#include "beringia/abi.h"
#include "BeringiaGPUUserClient.h"
#include "beringia/ring.h"

struct hdr { uint32_t op, pad; uint64_t len, req; };
struct ans { uint64_t req, len; };

static struct beringia_gpu_ring_hdr *H;
static uint64_t D;
static struct bgr host;	// the stand-in daemon's side
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t guest_cv = PTHREAD_COND_INITIALIZER, host_cv = PTHREAD_COND_INITIALIZER;
static unsigned guest_waiting[2];
static atomic_ulong kicks, kicks_unasked, events, events_unasked, host_sleeps, errors;
static atomic_bool stop_daemon;

static uint64_t now_ns(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000ull + t.tv_nsec; }
static void deadline(struct timespec *t, uint64_t us) {
    clock_gettime(CLOCK_REALTIME, t);
    uint64_t ns = t->tv_nsec + us * 1000; t->tv_sec += ns / 1000000000ull; t->tv_nsec = ns % 1000000000ull;
}
#define FAIL(...) do { fprintf(stderr, "ring_test: FAIL: " __VA_ARGS__); fputc('\n', stderr); errors++; } while (0)

/* ---- the stand-in kext ---- */
/* The display's BeringiaAccelerator and the older IOResources BeringiaMetalAccelerator are different classes.
 * Only the shared BeringiaRingDevice property is a stable match; this stand-in rejects the old class-only lookup. */
struct FakeIOMatch { const char *class_name; bool ring_device; };
static struct FakeIOMatch fake_match;
const int fake_iokit_true;
CFMutableDictionaryRef IOServiceMatching(const char *name) {
    fake_match = (struct FakeIOMatch){ .class_name = name, .ring_device = false };
    return &fake_match;
}
void CFDictionarySetValue(CFMutableDictionaryRef m, const void *key, const void *value) {
    if (m && !strcmp(key, BERINGIA_RING_DEVICE_KEY) && value == kCFBooleanTrue) m->ring_device = true;
}
io_service_t IOServiceGetMatchingService(mach_port_t port, CFMutableDictionaryRef m) {
    (void)port; return m && !strcmp(m->class_name, "IOAccelerator") && m->ring_device;
}
kern_return_t IOObjectRelease(io_service_t o) { (void)o; return 0; }
kern_return_t IOServiceOpen(io_service_t s, mach_port_t t, uint32_t type, io_connect_t *c) {
    (void)s; (void)t; if (type != BERINGIA_GPU_CONNECT_TYPE) return kIOReturnUnsupported; *c = 7; return 0;
}
kern_return_t IOServiceClose(io_connect_t c) { (void)c; return 0; }
mach_port_t mach_task_self(void) { return 1; }
uint64_t mach_absolute_time(void) { return now_ns(); }
kern_return_t mach_timebase_info(mach_timebase_info_data_t *i) { i->numer = i->denom = 1; return 0; }

kern_return_t IOConnectMapMemory64(io_connect_t c, uint32_t type, mach_port_t t, mach_vm_address_t *a, mach_vm_size_t *s, uint32_t o) {
    (void)c; (void)t; (void)o;
    if (type != BERINGIA_GPU_MEMORY_RING || !H) return kIOReturnBadArgument;
    *a = (uintptr_t)H; *s = BGR_HDR_PAGE + 2 * D; return 0;
}

static bool moved(uint32_t which, uint64_t seen) {
    return H->state != BERINGIA_GPU_OPEN_STATE || (which == BERINGIA_GPU_WAIT_RX ? H->rx_head : H->tx_tail) != seen;
}

kern_return_t IOConnectCallScalarMethod(io_connect_t c, uint32_t sel, const uint64_t *in, uint32_t nin, uint64_t *out, uint32_t *nout) {
    (void)c;
    if (sel == BERINGIA_GPU_METHOD_OPEN) {
        if (getenv("FAKE_ENOSYS")) return kIOReturnUnsupported;
        if (getenv("FAKE_ENODEV")) return kIOReturnNotAttached;
        if (nin != 1 || *nout != 4) return kIOReturnBadArgument;
        H = aligned_alloc(4096, BGR_HDR_PAGE + 2 * D);
        bgr_init_header(H, D);	// as the kext does
        if (bgr_attach(&host, H, BGR_HDR_PAGE + 2 * D, 0)) return kIOReturnError;
        out[0] = 1; out[1] = D; out[2] = BGR_HDR_PAGE + 2 * D; out[3] = BERINGIA_GPU_FLAG_EVENTS;
        return 0;
    }
    if (sel == BERINGIA_GPU_METHOD_KICK) {
        kicks++;
        if (!H->host_sleeping) kicks_unasked++;	// the daemon woke meanwhile: not wrong, only counted
        pthread_mutex_lock(&mu); pthread_cond_broadcast(&host_cv); pthread_mutex_unlock(&mu);
        return H->state == BERINGIA_GPU_DEAD ? kIOReturnNotAttached : 0;
    }
    if (sel == BERINGIA_GPU_METHOD_WAIT) {	// as AGXDeviceUserClient::wait does it, with ring.h's sleeping bits
        uint32_t which = (uint32_t)in[0]; uint64_t seen = in[1], us = in[2] ? in[2] : 10000000;
        unsigned what = which == BERINGIA_GPU_WAIT_RX ? BGR_WAIT_DATA : BGR_WAIT_SPACE;
        struct bgr guest;
        kern_return_t r = 0;
        struct timespec dl; deadline(&dl, us);
        bgr_attach(&guest, H, BGR_HDR_PAGE + 2 * D, 1);	// the kext's own view: the sleeping word only
        pthread_mutex_lock(&mu);
        if (guest_waiting[which]++ == 0) bgr_sleep_begin(&guest, what);
        while (!moved(which, seen))
            if (pthread_cond_timedwait(&guest_cv, &mu, &dl)) { r = moved(which, seen) ? 0 : kIOReturnTimeout; break; }
        if (--guest_waiting[which] == 0) bgr_sleep_end(&guest, what);
        pthread_mutex_unlock(&mu);
        if (!r && H->state != BERINGIA_GPU_OPEN_STATE) r = kIOReturnNotAttached;
        return r;
    }
    return kIOReturnUnsupported;
}

/* ---- the stand-in daemon: the host's side of ring.h, sleeping as beringia-gpud does (spin, then the word) ---- */
static void d_event(unsigned what) {	// device event bit 0, when ring.h says the guest sleeps for `what`
    events++;
    if (!(H->guest_sleeping & what)) events_unasked++;
    pthread_mutex_lock(&mu); pthread_cond_broadcast(&guest_cv); pthread_mutex_unlock(&mu);
}
static bool d_wait(unsigned what) {
    int (*ready)(const struct bgr *) = what == BGR_WAIT_DATA ? bgr_peek_data : bgr_peek_room;
    uint64_t t0 = now_ns();
    while (!ready(&host)) {
        if (stop_daemon) return false;
        if (now_ns() - t0 < 30000) continue;
        pthread_mutex_lock(&mu);
        bgr_sleep_begin(&host, what);
        if (!ready(&host) && !stop_daemon) {
            struct timespec dl; deadline(&dl, 20000);
            host_sleeps++;
            pthread_cond_timedwait(&host_cv, &mu, &dl);
        }
        bgr_sleep_end(&host, what);
        pthread_mutex_unlock(&mu);
        t0 = now_ns();
    }
    return true;
}
static bool d_read(void *p, uint64_t n) {
    uint8_t *d = p;
    while (n) {
        size_t k = bgr_read(&host, d, n);
        if (host.broken) { FAIL("daemon: the guest's tx_head is out of range"); return false; }
        d += k; n -= k;
        if (bgr_consumed(&host)) d_event(BGR_WAIT_SPACE);
        if (n && !d_wait(BGR_WAIT_DATA)) return false;
    }
    return true;
}
static bool d_write(const void *p, uint64_t n) {
    const uint8_t *s = p;
    for (;;) {
        size_t k = bgr_write(&host, s, n);
        if (host.broken) { FAIL("daemon: the guest's rx_tail is out of range"); return false; }
        s += k; n -= k;
        if (bgr_publish(&host)) d_event(BGR_WAIT_DATA);
        if (!n && !bgr_pad_pending(&host)) return true;
        if (!d_wait(BGR_WAIT_SPACE)) return false;
    }
}
static uint64_t alen_of(uint64_t req) { return req % 7 == 0 ? 3 * D / 2 + req % 13 : req % 97; }
static void *daemon_thread(void *u) {
    (void)u;
    uint8_t *buf = malloc(4 * D + 64);
    for (uint64_t seq = 1;; seq++) {
        struct hdr h;
        uint64_t at = host.in_pos;
        if (!d_read(&h, sizeof h)) break;
        if (at & 7) FAIL("daemon: message %llu starts at %llu, not 8-byte aligned", (unsigned long long)seq, (unsigned long long)at);
        if (h.op != seq) { FAIL("daemon: message %u where %llu was due", h.op, (unsigned long long)seq); break; }
        if (h.len > 4 * D) { FAIL("daemon: message %llu says %llu bytes", (unsigned long long)seq, (unsigned long long)h.len); break; }
        if (!d_read(buf, h.len)) break;
        for (uint64_t i = 0; i < h.len; i++)
            if (buf[i] != (uint8_t)(seq * 131 + i)) { FAIL("daemon: message %llu byte %llu", (unsigned long long)seq, (unsigned long long)i); break; }
        if (!h.req) continue;
        struct ans a = { h.req, alen_of(h.req) };
        memcpy(buf, &a, sizeof a);
        for (uint64_t i = 0; i < a.len; i++) buf[sizeof a + i] = (uint8_t)(h.req * 7 + i);
        if (!d_write(buf, sizeof a + a.len)) break;
    }
    free(buf);
    return 0;
}

/* ---- the guest: the client library's side ---- */
static atomic_ulong answers_got, last_req;
static void *reader_thread(void *u) {
    (void)u;
    uint8_t *buf = malloc(4 * D + 64);
    for (;;) {
        struct ans a;
        if (!xr_ring_read(&a, sizeof a)) break;
        if (a.len > 4 * D) { FAIL("guest: answer of %llu bytes", (unsigned long long)a.len); break; }
        if (!xr_ring_read(buf, a.len)) break;
        if (a.len != alen_of(a.req) || a.req <= last_req) FAIL("guest: answer %llu out of order or of the wrong size", (unsigned long long)a.req);
        for (uint64_t i = 0; i < a.len; i++)
            if (buf[i] != (uint8_t)(a.req * 7 + i)) { FAIL("guest: answer %llu byte %llu", (unsigned long long)a.req, (unsigned long long)i); break; }
        last_req = a.req;
        answers_got++;
    }
    free(buf);
    return 0;
}

int main(int argc, char **argv) {
    unsigned long n = argc > 1 ? strtoul(argv[1], 0, 0) : 2000;
    D = getenv("RING_DATA") ? strtoull(getenv("RING_DATA"), 0, 0) : 65536;
    char why[256];
    if (getenv("FAKE_ENOSYS") || getenv("FAKE_ENODEV")) {
        int r = xr_ring_open(why, sizeof why);
        printf("ring_test: OPEN refused: xr_ring_open %d (%s)\n", r, why);
        return r == -1 ? 0 : 1;
    }
    if (xr_ring_open(why, sizeof why)) { printf("ring_test: FAIL: open: %s\n", why); return 1; }
    pthread_t dt, rt;
    pthread_create(&dt, 0, daemon_thread, 0);
    pthread_create(&rt, 0, reader_thread, 0);
    uint8_t *msg = malloc(4 * D + 64);
    uint64_t asked = 0, bytes = 0, t0 = now_ns();
    srand(1);
    for (uint64_t seq = 1; seq <= n; seq++) {
        uint64_t len = seq % 50 == 0 ? (uint64_t)rand() % (3 * D) : (uint64_t)rand() % 300;
        struct hdr h = { (uint32_t)seq, 0, len, seq % 3 == 0 || seq == n ? seq : 0 };
        asked += h.req != 0;
        memcpy(msg, &h, sizeof h);
        for (uint64_t i = 0; i < len; i++) msg[sizeof h + i] = (uint8_t)(seq * 131 + i);
        uint64_t total = sizeof h + len, off = 0;
        while (off < total) {	// in pieces, as client.c's flushes and raw tails come
            uint64_t k = 1 + (uint64_t)rand() % (total - off);
            if (!xr_ring_write(msg + off, k)) { printf("ring_test: FAIL: write: %s\n", xr_ring_error()); return 1; }
            off += k;
        }
        bytes += total;
        if (seq % 400 == 0) usleep(5000);	// now and then idle, so both sides go to sleep
        if (seq % 3 == 0 && seq % 4 == 0) while (answers_got < asked && !errors) ;	// a round trip waited for
    }
    for (uint64_t t = now_ns(); answers_got < asked && now_ns() - t < 5000000000ull;) usleep(1000);
    free(msg);
    double ms = (now_ns() - t0) / 1e6;
    printf("ring_test: %lu messages (%llu bytes) and %lu of %llu answers through %llu-byte rings in %.0f ms; kicks %lu "
        "(%lu after the daemon woke), guest sleeps %lu, device events %lu (%lu after the guest woke), daemon sleeps %lu\n",
        n, (unsigned long long)bytes, (unsigned long)answers_got, (unsigned long long)asked, (unsigned long long)D, ms,
        xr_ring_kicks, (unsigned long)kicks_unasked, xr_ring_sleeps, (unsigned long)events, (unsigned long)events_unasked,
        (unsigned long)host_sleeps);
    if (answers_got != asked) FAIL("%lu answers of %llu", (unsigned long)answers_got, (unsigned long long)asked);

    // An idle second: no doorbells either way (both sides sleep)
    unsigned long k0 = kicks, e0 = events;
    sleep(1);
    if (kicks != k0 || events != e0) FAIL("idle, yet %lu kicks and %lu events", kicks - k0, events - e0);

    // A broken counter: the host's rx_head past the ring stops the reader, and every later write
    stop_daemon = true;
    pthread_mutex_lock(&mu); pthread_cond_broadcast(&host_cv); pthread_mutex_unlock(&mu);
    pthread_join(dt, 0);
    __atomic_store_n(&H->rx_head, H->rx_tail + D + 8, __ATOMIC_RELEASE);
    d_event(BGR_WAIT_DATA);
    pthread_join(rt, 0);
    if (!strstr(xr_ring_error(), "broken")) FAIL("a broken rx_head was not seen: %s", xr_ring_error());
    if (xr_ring_write("x", 1)) FAIL("a write went through a broken ring");
    printf("ring_test: after a broken counter: %s\n", xr_ring_error());
    printf("ring_test: %s\n", errors ? "FAIL" : "PASS");
    return errors != 0;
}
