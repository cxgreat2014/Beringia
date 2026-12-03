// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaMetalAccelerator (the Metal device's registry entry, beringia_metal=1) and its user client for the remote
 * Metal device of ADR 0008, stage 1: AGXDeviceUserClient, one ring per connection (BeringiaGPUUserClient.h).
 */
#ifndef _BERINGIA_METAL_ACCELERATOR_H_
#define _BERINGIA_METAL_ACCELERATOR_H_

#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOUserClient.h>
#include <IOKit/graphics/IOAccelerator.h>

extern "C" {
#include <beringia/abi.h>
}
#include "BeringiaGPUUserClient.h"

class BeringiaMetalAccelerator : public IOAccelerator
{
	OSDeclareDefaultStructors(BeringiaMetalAccelerator)

public:
	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void stop(IOService *provider) APPLE_KEXT_OVERRIDE;

	/* Discovery (T12, beringia_probe): what user space asks of the service. Each logs, then does what IOService does. */
	using IOService::newUserClient;
	virtual IOReturn newUserClient(task_t owningTask, void *securityID, UInt32 type, OSDictionary *properties,
	    IOUserClient **handler) APPLE_KEXT_OVERRIDE;
	using IOService::matchPropertyTable;
	virtual bool matchPropertyTable(OSDictionary *table, SInt32 *score) APPLE_KEXT_OVERRIDE;
	using IORegistryEntry::copyProperty;
	virtual OSObject *copyProperty(const OSSymbol *aKey) const APPLE_KEXT_OVERRIDE;
	virtual bool serializeProperties(OSSerialize *serialize) const APPLE_KEXT_OVERRIDE;
	virtual IOReturn setProperties(OSObject *properties) APPLE_KEXT_OVERRIDE;
};

/* One remote Metal device's ring and its bookkeeping (BeringiaGPUUserClient.cpp). */
struct BeringiaGPURing;

/* A BeringiaMetalAccelerator for BeringiaDisplayHost to attach under the display's PCI device (beringia_metal_gpu=1) */
IOService *beringia_metal_accelerator_create(void);

/*
 * Which accelerator carries the Metal device (beringia_metal: 0 none, 1 the CPU device, 2 the remote one first): the
 * display's BeringiaAccelerator when it exists (beringia_pci=1 and beringia_accel not 0: one accelerator for the display
 * pipe and Metal), else BeringiaMetalAccelerator on IOResources (beringia_accel=0, the VRAM display).
 */
unsigned beringia_metal_mode(void);
bool beringia_metal_on_display(void);

/* The property the client library matches (gpu/dxg/src/xr_ring.c): this accelerator serves the ring's connect type */
#define BERINGIA_RING_DEVICE_KEY    "BeringiaRingDevice"

/* The remote device's shared state, set up once by the accelerator that serves the rings (BeringiaGPUUserClient.cpp). */
bool beringiaGPUStart(IOService *accelerator);
void beringiaGPUStop(void);
/* An AGXDeviceUserClient for an open of `provider`, as IOService::newUserClient makes one from IOUserClientClass */
IOReturn beringiaGPUNewUserClient(IOService *provider, task_t owningTask, void *securityID, UInt32 type,
    OSDictionary *properties, IOUserClient **handler);

/*
 * ADR 0008 stage 3 (draft): a present for the host's display ring (gpu/remote/display.h), opened by the first call.
 * false: not sent (no display ring: the host refused it or it ended; or no room): the caller copies the pixels.
 */
struct bgr_display_present;
bool beringiaGPUDisplayPresent(struct bgr_display_present *present);
UInt32 beringiaGPURingOfTask(task_t task);
void beringiaGPUDisplayDescribe(char *buf, size_t size);

/*
 * The name is Apple GPUs' device user client: sandbox profiles of processes that draw admit user clients of an
 * IOAccelerator, and those that list classes by name admit this one (xnulinux's finding with its XnuDrm kext). No AGX
 * kext is in the hosted collection, so the name is free. Only BERINGIA_GPU_CONNECT_TYPE opens get one.
 */
class AGXDeviceUserClient : public IOUserClient
{
	OSDeclareDefaultStructors(AGXDeviceUserClient)

	IOLock *fLock;                  /* fRing, fClosed, the ring's sleeper count */
	BeringiaGPURing *fRing;         /* NULL until OPEN, and again after close */
	bool fClosed;
	UInt32 fType;                   /* the connect type it was opened with */
	task_t fTask;                   /* the owning task, only compared (beringiaGPURingOfTask) */
	bool fProbe;                    /* beringia_probe=2: a type other than the ring's, every method logged and refused */

	BeringiaGPURing *take(void);    /* fRing with a reference, or NULL */
	IOReturn open(IOExternalMethodArguments *args);
	IOReturn kick(void);
	IOReturn wait(uint32_t which, uint64_t seen, uint64_t timeoutUs);
	void closeRing(void);

public:
	virtual bool initWithTask(task_t owningTask, void *securityID, UInt32 type) APPLE_KEXT_OVERRIDE;
	virtual IOReturn clientClose(void) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
	virtual IOReturn externalMethod(uint32_t selector, IOExternalMethodArguments *args,
	    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference) APPLE_KEXT_OVERRIDE;
	virtual IOReturn clientMemoryForType(UInt32 type, IOOptionBits *options, IOMemoryDescriptor **memory)
	APPLE_KEXT_OVERRIDE;
	/* Discovery (T12): logged for a probe client, refused */
	using IOUserClient::registerNotificationPort;
	virtual IOReturn registerNotificationPort(mach_port_t port, UInt32 type, io_user_reference_t refCon)
	APPLE_KEXT_OVERRIDE;
	virtual IOReturn registerNotificationPort(mach_port_t port, UInt32 type, UInt32 refCon) APPLE_KEXT_OVERRIDE;
	virtual IOReturn connectClient(IOUserClient *client) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setProperties(OSObject *properties) APPLE_KEXT_OVERRIDE;
};

#endif /* _BERINGIA_METAL_ACCELERATOR_H_ */
