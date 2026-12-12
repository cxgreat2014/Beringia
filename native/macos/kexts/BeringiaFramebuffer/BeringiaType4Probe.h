// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaType4Probe - per-selector logging for the display pipe's type-4 user client.
 *
 * beringia_t4probe=1 (boot argument, off by default) wraps the IOAccelDisplayPipeUserClient2 that
 * IOAcceleratorFamily2 creates for an IOServiceOpen(type 4) on the accelerator: its externalMethod
 * is replaced, per instance, with a thunk that logs the selector and the scalar/struct sizes, then
 * calls the real method unchanged. The pipe's own begin/end/validate/perform/submit counters (the
 * 10 s line) still say how far a transaction gets; this probe says which selectors CoreDisplay and
 * IOPresentment actually send, and with what arguments.
 *
 * Why not a subclass: no header for IOAccelDisplayPipeUserClient2 exists in the KDK or the tree, and
 * IOAF2's IOGraphicsAccelerator2::newUserClient allocates the concrete class itself, so a subclass
 * declared here would never be constructed. Why not a replacement IOUserClient: it would have to
 * reimplement selectors 0/2/4/8/9 and the pipe ownership protocol, which changes the behaviour being
 * measured. The vtable interposer is the wrapper that is possible (see BeringiaType4Probe.cpp).
 *
 * The vtable address point, slot and ivar offsets are measured for KDK 25A353 x86_64; the .cpp
 * file records the nm/objdump commands, and the interposer only wraps the exact class whose
 * 301-entry table was measured (and refuses a null/truncated externalMethod slot).
 */
#ifndef _BERINGIA_TYPE4_PROBE_H_
#define _BERINGIA_TYPE4_PROBE_H_

#include <IOKit/IOTypes.h>

class IOUserClient;

/* True when beringia_t4probe is set. */
bool beringiaType4ProbeOn(void);
/* Parse the boot argument once; call from BeringiaAccelerator::start() (logging is cheap otherwise). */
void beringiaType4ProbeInit(void);
/* Call with the result of IOAcceleratorFamily2's newUserClient: wraps a successful type-4 client. */
void beringiaType4ProbeOpen(UInt32 type, IOReturn ret, IOUserClient *client);
/* No-patch fallback, from BeringiaDisplayPipe::statsTimer: logs pipe+0xe8 (the bound type-4 client)
 * when it changes, without dereferencing the client (clientClose may free it at any time). */
void beringiaType4ProbeSample(const void *pipe);

#endif /* _BERINGIA_TYPE4_PROBE_H_ */
