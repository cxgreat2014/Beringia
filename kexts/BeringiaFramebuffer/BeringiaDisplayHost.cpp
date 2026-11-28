// SPDX-License-Identifier: APSL-2.0
/*
 * Builds, under the device-tree node: the virtual PCI bridge and device (GPUWrangler lists a GPU only with an
 * IOPCIDevice ancestor), the AGDC service (IOPresentment's device map) and the framebuffer under the device. See
 * BeringiaPCI.h, BeringiaGPUControl.h and README.md.
 */
#include <IOKit/IOLib.h>
#include <pexpert/pexpert.h>
#include "BeringiaDisplayHost.h"
#include "BeringiaFramebufferFactory.h"
#include "BeringiaAccelerator.h"

OSDefineMetaClassAndStructors(BeringiaDisplayHost, IOService);

bool
BeringiaDisplayHost::start(IOService *provider)
{
	IOService *fb;

	/* without beringia_pci this host is the plain node framebuffer the old personality published: IONDRVFramebuffer
	 * must not take the node instead (same IOMatchCategory), and without a PCI parent the display stays offline in
	 * CoreDisplay, which is what the default boot has always shown */
	uint32_t pci = 0;
	if (!PE_parse_boot_argn("beringia_pci", &pci, sizeof(pci)) || !pci) {
		fb = beringia_framebuffer_create();
		if (!fb) {
			return false;
		}
		if (!fb->attach(provider) || !fb->start(provider)) {
			IOLog("BeringiaDisplayHost: the node framebuffer did not start\n");
			fb->release();
			return false;
		}
		fb->registerService();
		fb->release();
		IOLog("BeringiaDisplayHost: framebuffer on the device-tree node (no beringia_pci)\n");
		return true;
	}
	/*
	 * The device must be an ordinary IOPCIDevice with an IOPCIBridge provider: GPUWrangler stores
	 * safeMetaCast(device->getProvider(), IOPCIBridge) and dereferences it, and IOPCIDevice's configAccess
	 * dereferences the bridge's ExpansionData. Neither is registered or probed; the bridge enumerates nothing and the
	 * device is created here and published once.
	 */
	fPCIBridge = new BeringiaPCIBridge;
	if (!fPCIBridge || !fPCIBridge->init(NULL) || !fPCIBridge->IOService::attach(provider)) {
		IOLog("BeringiaDisplayHost: no PCI bridge under %s\n", provider->getName());
		return false;
	}
	fPCI = new BeringiaPCIDevice;
	if (!fPCI || !fPCI->init(NULL)) {
		IOLog("BeringiaDisplayHost: no virtual PCI device\n");
		return false;
	}
	fPCI->setPCIBridge(fPCIBridge);
	fPCI->space.bits = 0;           /* bus 0, device 0, function 0 */
	if (!fPCI->IOService::attach(fPCIBridge) || !fPCI->start(fPCIBridge)) {
		IOLog("BeringiaDisplayHost: the PCI device did not start\n");
		return false;
	}
	IOLog("BeringiaDisplayHost: PCI %04x:%04x config %08x class %08x\n", BERINGIA_PCI_VENDOR, BERINGIA_PCI_DEVICE,
	    fPCI->extendedConfigRead32(0), fPCI->extendedConfigRead32(8));
	fPCI->registerService(0);

	/* the AGDC service: GPUWrangler keeps its registry ID and IOPresentment asks it for the framebuffer list */
	fGPUControl = new BeringiaGPUControl;
	if (!fGPUControl || !fGPUControl->init(NULL) || !fGPUControl->IOService::attach(fPCI) ||
	    !fGPUControl->start(fPCI)) {
		IOLog("BeringiaDisplayHost: the AGDC service did not start\n");
		return false;
	}
	fGPUControl->registerService(0);

	fb = beringia_framebuffer_create();
	if (!fb) {
		return false;
	}
	if (!fb->attach(fPCI) || !fb->start(fPCI)) {
		IOLog("BeringiaDisplayHost: the framebuffer did not start\n");
		fb->release();
		return false;
	}
	fb->registerService();
	fb->release();                  /* the provider's child link holds it now */
	fGPUControl->setFramebuffer(fb);

	/*
	 * The accelerator is what makes CoreDisplay build a real DisplayPipe. It attaches to the same PCI device and is
	 * started only after the framebuffer is published (the display machine enumerates the framebuffer children). A
	 * failure here leaves the boot framebuffer working; only the display stays offline.
	 */
	/* beringia_accel=0 keeps the PCI device and the framebuffer but no accelerator: CoreDisplay then takes its
	 * VRAM-mapped display path (no display pipe, so no Metal device is required); default 1 */
	uint32_t accel = 1;
	BeringiaFramebufferInfo info;
	if (PE_parse_boot_argn("beringia_accel", &accel, sizeof(accel)) && !accel) {
		IOLog("BeringiaDisplayHost: no accelerator (beringia_accel=0)\n");
	} else if (beringia_framebuffer_info(fb, &info)) {
		fAccel = new BeringiaAccelerator;
		if (fAccel && fAccel->init(NULL)) {
			fAccel->setScanoutMemory(info.vram, info.width, info.height, info.stride);
			bool attached = fAccel->IOService::attach(fPCI);
			if (attached && fAccel->start(fPCI)) {
				fAccel->registerService(0);
				if (!fAccel->startDisplayMachine(fPCI)) {
					IOLog("BeringiaDisplayHost: the display machine did not start\n");
				}
			} else {
				IOLog("BeringiaDisplayHost: the accelerator did not start\n");
				if (attached) {
					fAccel->detach(fPCI);   /* drop the registry link attach() took */
				}
				OSSafeReleaseNULL(fAccel);
			}
		} else {
			IOLog("BeringiaDisplayHost: the accelerator did not initialize\n");
			OSSafeReleaseNULL(fAccel);
		}
	} else {
		IOLog("BeringiaDisplayHost: no framebuffer info for the accelerator\n");
	}
	IOLog("BeringiaDisplayHost: hosted under virtual PCI %04x:%04x\n", BERINGIA_PCI_VENDOR, BERINGIA_PCI_DEVICE);
	return true;
}

void
BeringiaDisplayHost::free(void)
{
	OSSafeReleaseNULL(fAccel);          /* before the device it hangs from */
	OSSafeReleaseNULL(fGPUControl);
	OSSafeReleaseNULL(fPCI);
	OSSafeReleaseNULL(fPCIBridge);
	IOService::free();
}
