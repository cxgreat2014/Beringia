// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaMetalAccelerator: the hosted macOS's Metal device, as a registry entry (boot argument beringia_metal=1).
 *
 * Metal.framework finds GPUs by watching IOServiceMatching("IOAccelerator") and loads the plugin bundle named by the
 * service's MetalPluginName from /Library/GPUBundles, taking MetalPluginClassName (an IOGPUMetalDevice subclass) as
 * the device class. The plugin (gpu/cpu-metal: XnuCpuMetal.bundle, from xnulinux) runs everything in the calling
 * process (Metal -> metal2vulkan -> Mesa lavapipe on the CPU), so this service is only a registry entry: no user
 * client, no hardware. It matches IOResources and is independent of the display: with beringia_accel=0 CoreDisplay
 * keeps its VRAM-mapped display and applications get Metal. The same approach as xnulinux's kexts/XnuCpuMetal.
 *
 * Metal skips a service that carries "Removable" or "SafeEjectRequested" at all, whatever the value (xnulinux's
 * finding), so neither is set.
 */
#include <IOKit/IOLib.h>
#include <IOKit/graphics/IOAccelerator.h>
#include <pexpert/pexpert.h>

class BeringiaMetalAccelerator : public IOAccelerator
{
	OSDeclareDefaultStructors(BeringiaMetalAccelerator)

public:
	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE;
};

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
	registerService();
	IOLog("BeringiaMetalAccelerator: Metal device published (plugin XnuCpuMetal)\n");
	return true;
}
