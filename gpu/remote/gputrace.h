// SPDX-License-Identifier: GPL-2.0-or-later
// beringia-gpud's debugging aids (gputrace.c): the bridge calls of a serving process, noted.
#ifndef BERINGIA_GPUTRACE_H
#define BERINGIA_GPUTRACE_H

#include <stdint.h>

// In a serving process, before it serves ring ring_id (-1: a TCP connection): opens its trace where
// BERINGIA_GPUD_TRACE asks for one.
void gputrace_begin(int ring_id);

// gpud.c's warm device (beringia-gpud's warm process opened it before its ring was known), once; else NULL.
struct Xm2vDevice;
struct Xm2vDevice *gpud_warm_take(void);
// The bridge's own device open, for the warm process (gpud.c's xm2v_device_open is gpud_device_open): no ring, no trace.
struct Xm2vDevice *gpud_bridge_device_open(const char *loader, const char *icd, const char *cache);
void gputrace_flush(void);

// gpud.c's budget for the plain xm2v_texture_get_bytes call (the display readback path).
void gpud_budget_readback(uint64_t ns);

// gpud.c's budget for the bridge's wait for a command buffer (server.c's wait, on a thread of its own): the GPU's
// share of what the guest sees as waitUntilCompleted.
void gpud_budget_wait(uint64_t ns);

// gpud.c's budgets for the two bridge calls the serving loop makes in line that can be long: a command buffer's
// commit and a texture upload (xm2v_texture_replace_region).
void gpud_budget_commit(uint64_t ns);
void gpud_budget_upload(uint64_t ns);

#endif
