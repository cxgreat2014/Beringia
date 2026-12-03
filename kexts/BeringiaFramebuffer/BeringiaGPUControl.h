// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaGPUControl: the AppleGraphicsDeviceControl service of the virtual GPU.
 *
 * GPUWrangler identifies an AGDC by class and stores its registry ID in the GPU record (`agdc`); IOPresentment opens
 * its user client (type 2), asks kAGDCVendorInfo (selector 1) for the platform identity and kAGDCGPUCapability
 * (selector 0x980) for the list of framebuffers, and only then builds the device map that CoreDisplay's DisplayPipe
 * needs. The base class consumes the generic selectors; ours answers the vendor ones. See
 * AppleGraphicsDeviceControl.h (reconstructed from the KDK binary) for the layouts and the attribute protocol.
 *
 * T13: IOPresentment's capabilities (IOPresentmentCapabilities::__gatherCapabilities, 25A353) come from two more:
 * 0x921, the logical device (0xb0 bytes), and 0x711, the display pipeline, asked once per block type (0x196c bytes
 * in and out; the input names the framebuffer, +0 its index, and the type at +4). Without them CoreDisplay's
 * LoadCapabilities finds "no devices" and, with a DisplayPipe in hand, never begins a transaction on it (runs
 * 20261202-135401, 20261202-172253). With both answered, run 20261202-181340 does not log that and the device
 * array is built. The answers are those AppleParavirtGPU gives for one display: its AGDC fills 0x921 itself and
 * hands 0x711 to its framebuffer (AppleParavirtFramebuffer::doDeviceAttribute), whose blocks are constants plus
 * the mode's size. Types it does not answer (0x40) stay unanswered here too.
 *
 * 0x3 (kAGDCFramebufferInfo) is the one vendor selector AppleParavirtGPUControl answers and this one did not: a GET
 * (p2 == 0) with *p4 == 4 returns the flags mask, whose bits 0 and 1 GPUWrangler requires (framebuffer and
 * accelerator); a SET (p2 == 4) carries the mask it may create them with. Both objects already exist here (the
 * display host and BeringiaAccelerator build them at start), so SET only acknowledges. Run 20261202-181340 logged
 * "attribute 0x3 unanswered (in 0, out 4)" from GPUWrangler.
 *
 * 0x2001 (kAGDCGPUDeviceInfo) is left unsupported because AppleParavirtGPUControl does the same (its dispatcher at
 * 0x1255 returns kIOReturnUnsupported for it). 0x925 is a framebuffer-level selector (AppleParavirtFramebuffer
 * 0x6909, 12 bytes in and out, out +8 bit 0) that IOPresentment asks only after 0x921 says a link is present; our
 * 0x921 reports none, and IOPresentment skips it on failure, so it stays unanswered.
 */
#ifndef _BERINGIA_GPU_CONTROL_H_
#define _BERINGIA_GPU_CONTROL_H_

#include "AppleGraphicsDeviceControl.h"

class BeringiaGPUControl : public AppleGraphicsDeviceControl
{
	OSDeclareDefaultStructors(BeringiaGPUControl)

	/* the framebuffer service itself: the base class turns the objects in AGDCGPUCapability into the registry IDs
	 * the user client (IOPresentment) reads */
	IOService *fFramebuffer;

	IOReturn displayInfo(unsigned long *p3, unsigned long *p4);
	IOReturn framebufferInfo(unsigned long *p1, unsigned long p2, unsigned long *p3, unsigned long *p4);
	IOReturn pipelineCapability(unsigned long *p1, unsigned long p2, unsigned long *p3, unsigned long *p4);

public:
	void setFramebuffer(IOService *framebuffer);

	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual IOReturn vendor_doDeviceAttribute(unsigned int selector, unsigned long *p1, unsigned long p2,
	    unsigned long *p3, unsigned long *p4, IOExternalMethodArguments *args) APPLE_KEXT_OVERRIDE;
};

#endif /* _BERINGIA_GPU_CONTROL_H_ */
