// SPDX-License-Identifier: GPL-2.0-or-later
// The ring transport of ADR 0008 stage 1 for xnulinux's client.c (gpu/xnu-m2v-remote, GPL-2.0-or-later): the byte
// stream that went over TCP goes through the ring BeringiaMetalAccelerator's AGXDeviceUserClient maps into the process,
// by native/include/beringia/ring.h's rules. patches/xnulinux/ makes client.c and switch.c call these;
// build-remote-client.sh builds them into the bundle's libxnu_m2v.dylib. macOS only.
#ifndef XR_RING_H
#define XR_RING_H
#include <stdbool.h>
#include <stddef.h>

#pragma GCC visibility push(hidden)
// Opens the remote device: the user client, its ring, the mapping. 0, or -1 with the reason in err (the caller then
// takes the CPU device). Once open, it stays open for the life of the process.
int xr_ring_open(char *err, size_t errlen);
bool xr_ring_is_open(void);
bool xr_ring_is_dead(void);
// Tears down a dead or closed ring so xr_ring_open() can reconnect a fresh ring in the same process.
void xr_ring_close(void);
// All n bytes of the message stream (client.c's TCP stream: the padding in the ring is ring.h's business), or false
// once the ring is dead, closed or broken (xr_ring_error() says how). One writer at a time, and one reader.
bool xr_ring_write(const void *p, size_t n);
bool xr_ring_read(void *p, size_t n);
const char *xr_ring_error(void);
// What the transport did, for statistics: host calls made to ring the daemon, and sleeps in the kernel.
extern unsigned long xr_ring_kicks, xr_ring_sleeps;
#pragma GCC visibility pop
#endif
