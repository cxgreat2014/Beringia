// SPDX-License-Identifier: APSL-2.0
/* The framebuffer class itself lives in BeringiaFramebuffer.cpp (it is never matched by a personality: BeringiaDisplayHost
 * creates it under the virtual PCI device). This is the only interface BeringiaDisplayHost needs. */
#ifndef _BERINGIA_FRAMEBUFFER_FACTORY_H_
#define _BERINGIA_FRAMEBUFFER_FACTORY_H_

class IOService;
class IODeviceMemory;

/* a new, initialised BeringiaFramebuffer (not yet attached or started); NULL on allocation failure.
 * `vramCapacity` is the full reserved aperture length from the /display device-tree node (0 = boot size only). */
IOService *beringia_framebuffer_create(unsigned long long vramCapacity = 0);

/* what the accelerator needs: the aperture it scans out into and the geometry */
struct BeringiaFramebufferInfo {
	IODeviceMemory *vram;
	unsigned int width, height, stride;
};
bool beringia_framebuffer_info(IOService *framebuffer, BeringiaFramebufferInfo *info);

/*
 * One VBL for the handler registered as interruptRef (registerForInterruptType 'vbl '), whether or not its interrupt
 * is enabled: the display pipe asks for it while a transaction is live, so that something asks the pipe again whether
 * the transaction is complete. Takes only a spin lock, so the pipe may call it with its gate held. Returns whether a
 * VBL is coming (false: there is no VBL timer, so nothing will call the handler).
 */
bool beringia_framebuffer_hold_vbl(IOService *framebuffer, void *interruptRef);

#endif /* _BERINGIA_FRAMEBUFFER_FACTORY_H_ */
