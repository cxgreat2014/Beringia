// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaMetalAccelerator: the hosted macOS's Metal device, as a registry entry (boot argument beringia_metal=1).
 *
 * Metal.framework finds GPUs by watching IOServiceMatching("IOAccelerator") and loads the plugin bundle named by the
 * service's MetalPluginName from /Library/GPUBundles, taking MetalPluginClassName (an IOGPUMetalDevice subclass) as
 * the device class. The plugin (gpu/cpu-metal: XnuCpuMetal.bundle, from xnulinux) runs everything in the calling
 * process (Metal -> metal2vulkan -> Mesa lavapipe on the CPU), so for the CPU device this service is only a registry
 * entry: no hardware. It matches IOResources and is independent of the display: with beringia_accel=0 CoreDisplay
 * keeps its VRAM-mapped display and applications get Metal. The same approach as xnulinux's kexts/XnuCpuMetal.
 *
 * The remote device (ADR 0008, stage 1) hangs a user client off it: IOUserClientClass names AGXDeviceUserClient
 * (BeringiaGPUUserClient.cpp), through which a process's client library gets a ring to beringia-gpud on Linux. The
 * plugin is the same; which device a process gets is the client library's choice (gpu/dxg/README.md).
 *
 * Metal skips a service that carries "Removable" or "SafeEjectRequested" at all, whatever the value (xnulinux's
 * finding), so neither is set.
 */
#include "BeringiaMetalAccelerator.h"

#include <IOKit/IOLib.h>
#include <pexpert/pexpert.h>

OSDefineMetaClassAndStructors(BeringiaMetalAccelerator, IOAccelerator);

bool
BeringiaMetalAccelerator::start(IOService *provider)
{
	uint32_t metal = 0;

	if (!PE_parse_boot_argn("beringia_metal", &metal, sizeof(metal)) || !metal) {
		return false;           /* off by default: no Metal device unless asked for */
	}
	if (!IOService::start(provider)) {
		return false;
	}
	setProperty("MetalPluginName", "XnuCpuMetal");
	setProperty("MetalPluginClassName", "XnuCpuMetalDevice");
	setProperty("model", "Beringia CPU Metal (lavapipe)");
	/* The remote device's rings; without its shared state the service is the CPU device's registry entry, as before. */
	if (beringiaGPUStart(this)) {
		setProperty("IOUserClientClass", "AGXDeviceUserClient");
	}
	registerService();
	IOLog("BeringiaMetalAccelerator: Metal device published (plugin XnuCpuMetal)\n");
	return true;
}

void
BeringiaMetalAccelerator::stop(IOService *provider)
{
	beringiaGPUStop();
	IOService::stop(provider);
}
