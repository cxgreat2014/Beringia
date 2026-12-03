// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaFbProbe - what the framebuffer's IOFramebufferUserClient sees at selector 0.
 *
 * beringia_fbprobe=1 (boot argument, off by default) interposes the externalMethod of every
 * IOFramebufferUserClient that BeringiaFramebuffer::newUserClient(type 0) returns, per instance
 * (the same shape as BeringiaType4Probe). At selector 0 - CoreDisplay's IOFBCreateSharedCursor
 * call - it logs:
 *   - the framebuffer the client is bound to (client+0xd8, IOFramebufferUserClient::start) and
 *     the registry ID of the service IOConnectGetService would return for this connect,
 *   - IOFBDependentID / IOFBDependentIndex as the CoreDisplay open would read them,
 *   - how many IODisplay-conforming descendants the service currently has (the same two-level
 *     IOService-plane walk as BeringiaFramebuffer.cpp's beringiaFBDisplayPresent / CoreDisplay's
 *     IODisplayForFramebuffer),
 *   - the three scalar inputs and, crucially, how many external methods arrived on this client
 *     before selector 0.  IOFBCreateSharedCursor only issues the pass-2 mode calls when the
 *     connect's +0x9c bit 0 (online) is set, so "any selector before selector 0" is a kernel-side
 *     proxy for "the online byte was 1 when IOFBUpdateConnectState ran".
 *
 * Why an interposer and not a subclass: IOFramebuffer::newUserClient (IOGraphicsFamily 0x1014c)
 * allocates IOFramebufferUserClient itself via withTask(), so a subclass declared here would never
 * be constructed. Its vtable is exported (__ZTV23IOFramebufferUserClient at 0x373c0, address point
 * 0x373d0) and externalMethod is at address point +0x850 (slot 266), proven by the pointer scan of
 * 0x242ca in IOGraphicsFamily; the per-instance copy is the same mechanism BeringiaType4Probe uses.
 * These offsets are measured for KDK 25A353 x86_64 (commands in BeringiaFbProbe.cpp); the interposer
 * requires the exact IOFramebufferUserClient class name, so a subclass or a shorter/alternate vtable
 * is skipped rather than copied with the 301-entry length.
 */
#ifndef _BERINGIA_FB_PROBE_H_
#define _BERINGIA_FB_PROBE_H_

#include <IOKit/IOTypes.h>

class IOUserClient;
class IOService;
class IORegistryEntry;

/* True when beringia_fbprobe is set. */
bool beringiaFbProbeOn(void);
/* Call after IOFramebuffer::newUserClient() succeeds; interposes a type-0 client. */
void beringiaFbProbeOpen(UInt32 type, IOReturn ret, IOUserClient *client);
/* Call from BeringiaFramebuffer::displayAppeared for the attach timeline (timestamps matter). */
void beringiaFbProbeDisplayAttached(IOService *display);
/* Count IODisplay-conforming descendants of root on the IOService plane (two levels, as CoreDisplay). */
unsigned beringiaFbProbeCountDisplays(IORegistryEntry *root);
/* Log presence/counters from BeringiaFramebuffer::open before and after IOFramebuffer::open. */
void beringiaFbProbeOpenState(const char *when, IOService *fb);

#endif /* _BERINGIA_FB_PROBE_H_ */
