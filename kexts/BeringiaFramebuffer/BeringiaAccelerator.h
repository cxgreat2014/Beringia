// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaAccelerator - the minimal IOAccelerator for the Beringia virtual GPU.
 *
 * One IOGraphicsAccelerator2 subclass (BeringiaAccelerator) plus a display machine
 * (BeringiaDisplayMachine) and a display pipe (BeringiaDisplayPipe).  The pipe
 * consumes IOAccelDisplayPipeTransaction2 plane 0 IOSurfaces and copies them into
 * the boot framebuffer memory the caller hands over with setScanoutMemory().
 *
 * The accelerator must be created and started as an IOService client of the same
 * IOPCIDevice that owns the IOFramebuffer, after that framebuffer has been
 * attached/started/registered; the caller then calls startDisplayMachine() once so
 * IOAccelDisplayMachine::start(IOPCIDevice*) enumerates the framebuffer and
 * IOAccelDisplayPipe::init publishes IOAccelTypes/IOAccelIndex on it.
 *
 * The IOAF2 memory/event-machine classes this needs are abstract in the KDK; their
 * slot-accurate declarations and concrete stubs are generated in
 * BeringiaIOAF2Aux.h / BeringiaIOAF2AuxStubs.inc.
 */
#ifndef _BERINGIA_ACCELERATOR_H
#define _BERINGIA_ACCELERATOR_H

#include <IOKit/IOLib.h>
#include <IOKit/IOService.h>
#include <IOKit/pci/IOPCIDevice.h>
#include <IOKit/IODeviceMemory.h>
#include <IOKit/IOMemoryDescriptor.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IORangeAllocator.h>
#include <libkern/c++/OSDictionary.h>
#include <libkern/c++/OSBoolean.h>
#include <libkern/c++/OSString.h>

#include "IOGraphicsAccelerator2.h"
#include "BeringiaIOAF2Aux.h"

/* IOAccelTask is concrete: its metaclass alloc() constructs a real instance, but
 * its default constructor is not exported, so allocate through the metaclass. */
class IOAccelTask : public OSObject
{
public:
	static const OSMetaClass * const metaClass;
	bool init(IOGraphicsAccelerator2 *accelerator, unsigned int allocatorCount,
	    IORangeAllocator **allocators);
};

/* The kernel IOSurface methods used by the present path (all exported by
 * com.apple.iokit.IOSurface).  Direct (non-virtual) calls: the mangled symbols are
 * plain member functions. */
class IOSurface : public OSObject
{
public:
	IOMemoryDescriptor *getMemoryDescriptor(void) const;
	unsigned int getWidth(void) const;
	unsigned int getHeight(void) const;
	unsigned int getBytesPerRow(void) const;
	unsigned int getSurfaceID(void) const;
};

/* ------------------------------------------------------------------ pipe */
class BeringiaDisplayPipe : public IOAccelDisplayPipe
{
	OSDeclareDefaultStructors(BeringiaDisplayPipe)

	IODeviceMemory *fScanoutMemory;   /* retained; the framebuffer's VRAM range */
	IOMemoryMap *fScanoutMap;         /* lazily mapped kernel view of it */
	IOFramebuffer *fFramebuffer;      /* retained; the VBL is registered with it */
	UInt32 fWidth, fHeight, fStride;
	bool fLoggedPresent;
	bool fLoggedFailure;
	/* VBLs seen (the framebuffer's 60 Hz timer through vblInterrupt), the live transaction as first seen (its VBL
	 * count and absolute time), and a frame's absolute time */
	volatile SInt64 fVBLCount;
	IOAccelDisplayPipeTransaction2 *fLiveTxn;
	UInt32 fLiveID;
	SInt64 fLiveVBL;
	UInt64 fLiveSince;
	UInt64 fFrameTime;

	IOReturn presentSurface(IOSurface *surface);
	static void vblInterrupt(OSObject *target, void *ref);

public:
	void setScanoutMemory(IODeviceMemory *memory, UInt32 width, UInt32 height, UInt32 stride);

	virtual bool init(IOGraphicsAccelerator2 *accelerator, IOAccelDisplayMachine *machine,
	    IOFramebuffer *framebuffer, unsigned int index) APPLE_KEXT_OVERRIDE;
	/* vtable slot 0x8b8; al = IOReturn stored in the transaction by the base */
	virtual IOReturn submitTransaction(IOAccelDisplayPipeTransaction2 *txn) APPLE_KEXT_OVERRIDE;
	/* vtable slot 0x870.  The base implementation activates the pipe through
	 * init_framebuffer_resource(), which calls the machine's
	 * initFramebufferResource() and then treats the returned object as an
	 * IOAccelMemoryMap (it calls slot +0x138 on it).  There is no GPU memory map
	 * behind the boot framebuffer, and returning the scanout resource from there
	 * made the base dispatch into IOAccelResource2::init with mismatched
	 * arguments (run 20261128-140400, CR2=0xffffff9a5b6fc69c).  The display pipe
	 * only needs to be marked active so transaction_end accepts presents; the
	 * pixels are copied by submitTransaction(), not by a GPU mapping. It also registers the base's VBL handler
	 * with the framebuffer, as the base does, so that transactions retire. */
	virtual void displayModeDidChange(void) APPLE_KEXT_OVERRIDE;
	/* vtable slot 0x8b0.  The base answers "complete" only for a transaction older than the live one (+0x248), so
	 * the live one never completes by itself: hardware pipes override this with their flip status. submitTransaction
	 * copies the pixels at once, so the live transaction is complete at the first VBL after it went live (one the pipe
	 * asks the framebuffer for, beringia_framebuffer_hold_vbl, whether or not its VBL is enabled), or once a frame's
	 * time has passed when it is asked again before that VBL. */
	virtual bool isTransactionComplete(IOAccelDisplayPipeTransaction2 *txn) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
};

/* ------------------------------------------------------------------ machine */
class BeringiaDisplayMachine : public IOAccelDisplayMachine
{
	OSDeclareDefaultStructors(BeringiaDisplayMachine)

public:
	virtual bool start(IOPCIDevice *provider) APPLE_KEXT_OVERRIDE;
	/* machine-level (not per-pipe) mode callbacks; al = ok */
	virtual bool displayModeWillChange(void) APPLE_KEXT_OVERRIDE;
	virtual bool displayModeDidChange(void) APPLE_KEXT_OVERRIDE;
	/* Called by IOAccelDisplayPipe::initFramebufferResource (slot 0x858 forwards
	 * here).  The base returns NULL; the caller expects an IOAccelMemoryMap, and
	 * there is none behind the boot framebuffer, so Beringia also returns NULL.
	 * The pipe's own displayModeDidChange() marks it active without this path. */
	virtual IOAccelMemoryMap *initFramebufferResource(unsigned int index,
	    unsigned int pipeIndex, IOFramebuffer *framebuffer,
	    IOAccelResource2 *resource) APPLE_KEXT_OVERRIDE;
};

/* ------------------------------------------------------------------ accelerator */
class BeringiaAccelerator : public IOGraphicsAccelerator2
{
	OSDeclareDefaultStructors(BeringiaAccelerator)

	IOPCIDevice *fProvider;            /* provider, not retained (our parent) */
	BeringiaDisplayMachine *fMachine;  /* owned by the base after start */
	IODeviceMemory *fScanoutMemory;    /* retained; the framebuffer VRAM range */
	IOBufferMemoryDescriptor *fStampMemory;
	UInt32 fWidth, fHeight, fStride;
	bool fStarted;

	void publishCapabilities(void);
	IOAccelTask *makeTask(void);

public:
	/* Called by BeringiaDisplayHost::start() before start(). */
	void setScanoutMemory(IODeviceMemory *memory, UInt32 width, UInt32 height, UInt32 stride);
	/* Called by BeringiaDisplayHost::start() after start() succeeded and the framebuffer is
	 * registered: runs the IOAccelDisplayMachine::start(IOPCIDevice*) walk that
	 * finds the IOFramebuffer client and creates the display pipe. */
	bool startDisplayMachine(IOPCIDevice *provider);

	/* IOFramebuffer::probeAccelerator() sends kIOFBUserRequestProbe to the accelerator; the base
	 * requestProbe faults with no device behind it (run 20261128-134517). The pipe is already
	 * announced, so there is nothing to re-probe. */
	virtual IOReturn requestProbe(IOOptionBits options) APPLE_KEXT_OVERRIDE;

	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
	virtual IOWorkLoop *getWorkLoop(void) const APPLE_KEXT_OVERRIDE;
	virtual unsigned long long tmpTotalVRAM(void) APPLE_KEXT_OVERRIDE;
	virtual unsigned long long totalTextureMemory(void) APPLE_KEXT_OVERRIDE;

	/* ---- the 17 pure slots of the KDK vtable ---- */
	virtual void *getStampMemory(unsigned int *index) APPLE_KEXT_OVERRIDE;
	virtual IOAccelEventMachineFast2 *newEventMachine(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelTask *createUserGPUTask(void) APPLE_KEXT_OVERRIDE;
	virtual void populateAccelConfig(IOAccelConfig *config) APPLE_KEXT_OVERRIDE;
	virtual bool configureDevice(IOPCIDevice *provider) APPLE_KEXT_OVERRIDE;
	virtual void teardownDevice(IOPCIDevice *provider) APPLE_KEXT_OVERRIDE;
	virtual IOAccelTask *createKernelGPUTask(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelDisplayMachine *newDisplayMachine(void) APPLE_KEXT_OVERRIDE;
	/* base newDisplayPipe() allocates a plain IOAccelDisplayPipe; override it so
	 * createDisplayPipe() reaches BeringiaDisplayPipe::submitTransaction */
	virtual IOAccelDisplayPipe *newDisplayPipe(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelContext2 *newGLContext(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelContext2 *newCLContext(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelSurface *newSurface(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccel2DContext2 *new2DContext(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelVideoContext2 *newVideoContext(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelSysMemory *newSysMemory(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelVidMemory *newVidMemory(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelResource2 *newResource(void) APPLE_KEXT_OVERRIDE;
	virtual IOAccelMemoryMap *newMemoryMap(void) APPLE_KEXT_OVERRIDE;

	/* documented (bring-up tracing): which resource type an IOSurface gets */
	virtual unsigned int resourceTypeForIOSurface(IOSurface *surface) APPLE_KEXT_OVERRIDE;
};

#endif /* _BERINGIA_ACCELERATOR_H */
