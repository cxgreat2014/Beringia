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
};

/* One remote Metal device's ring and its bookkeeping (BeringiaGPUUserClient.cpp). */
struct BeringiaGPURing;

/* The remote device's shared state, set up once by the accelerator's start (BeringiaGPUUserClient.cpp). */
bool beringiaGPUStart(IOService *accelerator);
void beringiaGPUStop(void);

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
};

#endif /* _BERINGIA_METAL_ACCELERATOR_H_ */
