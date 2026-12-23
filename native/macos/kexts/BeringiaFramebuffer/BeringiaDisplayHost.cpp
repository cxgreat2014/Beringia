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

IOService *beringia_metal_accelerator_create(void);    /* BeringiaMetalAccelerator.cpp */

OSDefineMetaClassAndStructors(BeringiaDisplayHost, IOService);

bool
BeringiaDisplayHost::start(IOService *provider)
{
	IOService *fb;
	IODeviceMemory *dtMem = provider ? provider->getDeviceMemoryWithIndex(0) : nullptr;
	unsigned long long vramCap = dtMem ? (unsigned long long)dtMem->getLength() : 0;

	/* without beringia_pci this host is the plain node framebuffer the old personality published: IONDRVFramebuffer
	 * must not take the node instead (same IOMatchCategory), and without a PCI parent the display stays offline in
	 * CoreDisplay, which is what the default boot has always shown */
	uint32_t pci = 0;
	if (!PE_parse_boot_argn("beringia_pci", &pci, sizeof(pci)) || !pci) {
		fb = beringia_framebuffer_create(vramCap);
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
	/* start() does not need the framebuffer; registration is delayed until the AGDC can answer 0x980. */

	fb = beringia_framebuffer_create(vramCap);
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
	 * Publish the AGDC only now. Its 0x980 answer carries the framebuffer list: the base handler
	 * (AppleGraphicsDeviceControl::filtered_doDeviceAttribute 0x17be, 0x980 case) converts the +0x3c services to
	 * registry IDs, and IOPresentment (0x7ff8150bc730) reads framebufferCount at +0x30 and the IDs at +0x3c. If
	 * the service were registered before setFramebuffer(), a client could see an empty list. AppleParavirtGPUControl
	 * creates its framebuffers on the 0x3 SET (0x121c) and therefore never has this window.
	 */
	fGPUControl->registerService(0);

	/*
	 * The accelerator is what makes CoreDisplay build a real DisplayPipe. IOGraphicsAccelerator2::start (IOAF2
	 * 0x3a91e) creates and inits the display machine but neither attaches, registers nor starts it; the driver
	 * does that. IOAccelDisplayMachine::start (IOAF2 0xdc9e) walks the provider's IOFramebuffer children, so the
	 * framebuffer must be registered (above) before startDisplayMachine(). AppleParavirtAccelerator::start
	 * (AppleParavirtGPU 0x1ee2) has the same shape: base start, then its hardware setup. A failure here leaves the
	 * boot framebuffer working; only the display stays offline.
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
				/* no IOKit matching for this manually created service: register it here, where a matched
				 * driver would have been registered after start() returned */
				fAccel->registerService(0);
				/* the driver half of the contract: IOAccelDisplayMachine::start walks the framebuffers */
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
	/*
	 * Trial (T12): beringia_metal_gpu=1 puts the Metal accelerator under the PCI device too, where GPUWrangler pairs it
	 * with this framebuffer (on IOResources it lists it as a GPU of its own, vendor ffff, with no display). Only without
	 * the display's accelerator: with one (beringia_accel=1) that accelerator is the Metal device (T13).
	 */
	uint32_t metal = 0, metalGPU = 0;
	if (!accel && PE_parse_boot_argn("beringia_metal", &metal, sizeof(metal)) && metal &&
	    PE_parse_boot_argn("beringia_metal_gpu", &metalGPU, sizeof(metalGPU)) && metalGPU) {
		fMetalAccel = beringia_metal_accelerator_create();
		bool attached = fMetalAccel && fMetalAccel->init(NULL) && fMetalAccel->attach(fPCI);
		if (attached && fMetalAccel->start(fPCI)) {          /* its start registers it */
			IOLog("BeringiaDisplayHost: the Metal accelerator is under the PCI device (beringia_metal_gpu=1)\n");
		} else {
			IOLog("BeringiaDisplayHost: the Metal accelerator did not start under the PCI device\n");
			if (attached) {
				fMetalAccel->detach(fPCI);
			}
			OSSafeReleaseNULL(fMetalAccel);
		}
	}
	IOLog("BeringiaDisplayHost: hosted under virtual PCI %04x:%04x\n", BERINGIA_PCI_VENDOR, BERINGIA_PCI_DEVICE);
	return true;
}

void
BeringiaDisplayHost::free(void)
{
	OSSafeReleaseNULL(fAccel);          /* before the device it hangs from */
	OSSafeReleaseNULL(fMetalAccel);
	OSSafeReleaseNULL(fGPUControl);
	OSSafeReleaseNULL(fPCI);
	OSSafeReleaseNULL(fPCIBridge);
	IOService::free();
}
