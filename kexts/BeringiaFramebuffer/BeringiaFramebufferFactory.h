// SPDX-License-Identifier: APSL-2.0
/* The framebuffer class itself lives in BeringiaFramebuffer.cpp (it is never matched by a personality: BeringiaDisplayHost
 * creates it under the virtual PCI device). This is the only interface BeringiaDisplayHost needs. */
#ifndef _BERINGIA_FRAMEBUFFER_FACTORY_H_
#define _BERINGIA_FRAMEBUFFER_FACTORY_H_

class IOService;
class IODeviceMemory;

/* a new, initialised BeringiaFramebuffer (not yet attached or started); NULL on allocation failure */
IOService *beringia_framebuffer_create(void);

/* what the accelerator needs: the aperture it scans out into and the geometry */
struct BeringiaFramebufferInfo {
	IODeviceMemory *vram;
	unsigned int width, height, stride;
};
bool beringia_framebuffer_info(IOService *framebuffer, BeringiaFramebufferInfo *info);

#endif /* _BERINGIA_FRAMEBUFFER_FACTORY_H_ */
