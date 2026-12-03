// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaMetalAccelerator: the hosted macOS's Metal device, as a registry entry (boot argument beringia_metal=1).
 *
 * Metal.framework watches IOServicePublish for services that conform to IOAccelerator and, for each, asks for
 * MetalPluginName and MetalPluginClassName (Metal 25A353: -[MTLIOAccelServiceGlobalContext init], 0x7ff80ee68bf0,
 * registers the "IOAccelerator" match and calls _getMetalPluginClassForService, 0x7ff80ee68951, which reads the
 * two CFString keys). The plugin (gpu/cpu-metal: XnuCpuMetal.bundle, from xnulinux) runs everything in the calling
 * process (Metal -> metal2vulkan -> Mesa lavapipe on the CPU), so for the CPU device this service is only a registry
 * entry: no hardware. It matches IOResources and is independent of the display: with beringia_accel=0 CoreDisplay
 * keeps its VRAM-mapped display and applications get Metal. The same approach as xnulinux's kexts/XnuCpuMetal.
 * (The bundle directory and how Metal resolves MetalPluginName to a bundle are not in the decompiled functions;
 * only the two property names are.)
 *
 * The remote device (ADR 0008, stage 1) hangs a user client off it: IOUserClientClass names AGXDeviceUserClient
 * (BeringiaGPUUserClient.cpp), through which a process's client library gets a ring to beringia-gpud on Linux. That
 * is IOKit's property-driven IOService::newUserClient (the same mechanism AppleGraphicsDeviceControl::newUserClient
 * uses at 0x2d22), not something AppleParavirtGPU does. The plugin is the same; which device a process gets is the
 * client library's choice (gpu/dxg/README.md).
 *
 * Metal's binary carries "Removable" and "SafeEjectRequested" (Metal.bin 0x7ff80eeeeca7 / 0x7ff80eeeecb1), and
 * xnulinux reports that a service carrying either is skipped whatever its value; the skip itself is not in the
 * decompiled functions available here (UNVERIFIED). Neither property is set.
 *
 * Discovery (T12, boot argument beringia_probe, BeringiaAccelProbe.h): every user-space match against the service,
 * user client opened, property read and property set is logged ("AGXDISC:"). With beringia_probe=2 the service also
 * carries probe-only accelerator properties (beringiaProbeProperties), and AGXDeviceUserClient takes every type.
 *
 * T13: with the display's accelerator (beringia_pci=1, beringia_accel=1) the Metal device moves onto it, so that one
 * IOAccelerator has the display pipe, the Metal plugin and the rings, and GPUWrangler pairs it with the framebuffer
 * (BeringiaAccelerator.cpp). This service then steps aside; with beringia_accel=0 it is the Metal device as before.
 */
#include "BeringiaMetalAccelerator.h"

#include "BeringiaAccelProbe.h"

#include <IOKit/IOLib.h>
#include <IOKit/pci/IOPCIDevice.h>
#include <libkern/c++/OSDictionary.h>
#include <libkern/c++/OSNumber.h>
#include <libkern/c++/OSSerialize.h>
#include <libkern/c++/OSString.h>
#include <libkern/c++/OSSymbol.h>
#include <pexpert/pexpert.h>

OSDefineMetaClassAndStructors(BeringiaMetalAccelerator, IOAccelerator);

/*
 * beringia_probe=2 only: a set of property names user space may look for on an accelerator, with values chosen so
 * that a reader's selection is visible in the logs. This is a discovery aid, not a claim of hardware: the names are
 * the ones seen on GPU accelerator services, and nothing here is required by the CPU Metal plugin.
 */
static void
beringiaProbeProperties(IOService *s)
{
	OSDictionary *stats = OSDictionary::withCapacity(8);
	static const char *const zeroes[] = {
		"Device Utilization %", "Renderer Utilization %", "Tiler Utilization %", "In use system memory",
		"Alloc system memory", "Allocated PB Size", "recoveryCount", "lastRecoveryTime", "SplitSceneCount",
		"TiledSceneBytes",
	};
	UInt32 vendor = 0x106b;

	if (stats) {
		for (const char *k : zeroes) {
			OSNumber *n = OSNumber::withNumber(0ULL, 64);

			if (n) {
				stats->setObject(k, n);
				n->release();
			}
		}
		s->setProperty("PerformanceStatistics", stats);
		stats->release();
	}
	/* IOAccelRevision 2 is what IOGraphicsAccelerator2::start publishes (IOAF2 0x3a91e); IOAccelIndex is what
	 * IOAccelDisplayPipe::init publishes on its framebuffer. The remaining names are probe-only; IOGLBundleName
	 * and GPUConfigurationVariable have no reader in the dumped images (UNVERIFIED). */
	s->setProperty("IOGLBundleName", "AppleMetalOpenGLRenderer");
	s->setProperty("IOAccelIndex", 0ULL, 32);
	s->setProperty("IOAccelRevision", 2ULL, 32);
	s->setProperty("vendor-id", &vendor, sizeof(vendor));
	s->setProperty("model", "Apple M1");
	s->setProperty("GPUConfigurationVariable", "beringia");
}

unsigned
beringia_metal_mode(void)
{
	uint32_t metal = 0;

	if (!PE_parse_boot_argn("beringia_metal", &metal, sizeof(metal))) {
		metal = 0;              /* off by default: no Metal device unless asked for */
	}
	return metal;
}

/* BeringiaDisplayHost's rule for its accelerator: beringia_pci=1 (default 0) and beringia_accel not 0 (default 1) */
bool
beringia_metal_on_display(void)
{
	uint32_t pci = 0, accel = 1;

	if (!PE_parse_boot_argn("beringia_pci", &pci, sizeof(pci))) {
		pci = 0;
	}
	if (!PE_parse_boot_argn("beringia_accel", &accel, sizeof(accel))) {
		accel = 1;
	}
	return pci && accel;
}

bool
BeringiaMetalAccelerator::start(IOService *provider)
{
	if (!beringia_metal_mode()) {
		return false;
	}
	if (beringia_metal_on_display()) {
		return false;           /* the display's accelerator carries the Metal device (BeringiaAccelerator.cpp) */
	}
	/*
	 * Trial (T12): beringia_metal_gpu=1 publishes this accelerator under the display's virtual PCI GPU instead
	 * (BeringiaDisplayHost makes it there), so that GPUWrangler pairs it with the framebuffer. The personality's
	 * instance on IOResources then steps aside.
	 */
	{
		uint32_t onGPU = 0;
		bool underPCI = OSDynamicCast(IOPCIDevice, provider) != NULL;

		if (!PE_parse_boot_argn("beringia_metal_gpu", &onGPU, sizeof(onGPU))) {
			onGPU = 0;
		}
		if ((onGPU != 0) != underPCI) {
			return false;
		}
	}
	if (!IOService::start(provider)) {
		return false;
	}
	/* The two keys Metal's _getMetalPluginClassForService reads (0x7ff80ee68951; CFSTRs at Metal 0x7ff8411a5710
	 * and 0x7ff8411a5730). Metal's global context (0x7ff80ee68bf0) adds this service to its IOAccelerator set. */
	setProperty("MetalPluginName", "XnuCpuMetal");
	setProperty("MetalPluginClassName", "XnuCpuMetalDevice");
	setProperty("model", "Beringia CPU Metal (lavapipe)");
	beringiaProbeInit();
	if (beringiaProbeAGX()) {
		beringiaProbeProperties(this);
	}
	/* The remote device's rings; without its shared state the service is the CPU device's registry entry, as before. */
	if (beringiaGPUStart(this)) {
		setProperty("IOUserClientClass", "AGXDeviceUserClient");
		setProperty(BERINGIA_RING_DEVICE_KEY, kOSBooleanTrue);
	}
	registerService();
	IOLog("BeringiaMetalAccelerator: Metal device published (plugin XnuCpuMetal)\n");
	return true;
}

/* For BeringiaDisplayHost (beringia_metal_gpu=1): an accelerator to attach under the display's PCI device */
IOService *
beringia_metal_accelerator_create(void)
{
	return OSTypeAlloc(BeringiaMetalAccelerator);
}

void
BeringiaMetalAccelerator::stop(IOService *provider)
{
	beringiaGPUStop();
	IOService::stop(provider);
}

/* A connect type as its four characters when they are printable ('BGRN'), else in hex */
static void
fourcc(UInt32 type, char out[16])
{
	char c[4] = { (char)(type >> 24), (char)(type >> 16), (char)(type >> 8), (char)type };
	bool printable = true;

	for (char ch : c) {
		printable &= ch >= 0x20 && ch < 0x7f;
	}
	if (printable) {
		snprintf(out, 16, "'%c%c%c%c'", c[0], c[1], c[2], c[3]);
	} else {
		snprintf(out, 16, "%u", (unsigned)type);
	}
}

IOReturn
BeringiaMetalAccelerator::newUserClient(task_t owningTask, void *securityID, UInt32 type, OSDictionary *properties,
    IOUserClient **handler)
{
	IOReturn ret = IOService::newUserClient(owningTask, securityID, type, properties, handler);

	if (beringiaProbeOn()) {
		char t[16], keys[256];

		fourcc(type, t);
		beringiaProbeKeys(properties, keys, sizeof(keys));
		beringiaProbeLog("open", type, "type %s (%#x) properties %s -> %#x", t, (unsigned)type, keys, ret);
	}
	return ret;
}

bool
BeringiaMetalAccelerator::matchPropertyTable(OSDictionary *table, SInt32 *score)
{
	bool ok = IOService::matchPropertyTable(table, score);

	if (beringiaProbeOn()) {
		char keys[384];

		beringiaProbeKeys(table, keys, sizeof(keys));
		beringiaProbeLog("match", beringiaProbeHash(keys), "%s -> %d", keys, ok);
	}
	return ok;
}

OSObject *
BeringiaMetalAccelerator::copyProperty(const OSSymbol *aKey) const
{
	OSObject *obj = IOService::copyProperty(aKey);

	if (beringiaProbeOn() && aKey) {
		beringiaProbeLog("property", beringiaProbeHash(aKey->getCStringNoCopy()), "%s %s", aKey->getCStringNoCopy(),
		    obj ? obj->getMetaClass()->getClassName() : "MISSING");
	}
	return obj;
}

bool
BeringiaMetalAccelerator::serializeProperties(OSSerialize *serialize) const
{
	if (beringiaProbeOn()) {
		beringiaProbeLog("properties", 0, "all of them");
	}
	return IOService::serializeProperties(serialize);
}

IOReturn
BeringiaMetalAccelerator::setProperties(OSObject *properties)
{
	IOReturn ret = IOService::setProperties(properties);

	if (beringiaProbeOn()) {
		char keys[256];

		beringiaProbeKeys(properties, keys, sizeof(keys));
		beringiaProbeLog("set-properties", beringiaProbeHash(keys), "%s -> %#x", keys, ret);
	}
	return ret;
}
