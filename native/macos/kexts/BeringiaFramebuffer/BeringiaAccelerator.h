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
 *
 * With beringia_metal (T13) this accelerator is also the Metal device: it carries
 * MetalPluginName and serves the remote device's ring type ('BGRN', AGXDeviceUserClient)
 * beside IOAcceleratorFamily2's own user-client types, so that GPUWrangler pairs one
 * accelerator, with the display pipe and Metal, with the framebuffer.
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
#include <IOKit/IOUserClient.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOWorkLoop.h>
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
	unsigned int getPixelFormat(void) const;
	/* The word userspace IOSurfaceGetSeed reads, and the one the plugin registers with the image; the
	 * PRESENT carries it so display_lookup_image can reject a stale copy (IOSurfaceKext 0x108b6). */
	unsigned int getLockSeed(void) const;
};

/* ------------------------------------------------------------------ pipe */
class BeringiaDisplayPipe : public IOAccelDisplayPipe
{
	OSDeclareDefaultStructors(BeringiaDisplayPipe)

	IODeviceMemory *fScanoutMemory;   /* retained; the framebuffer's VRAM range */
	IOMemoryMap *fScanoutMap;         /* lazily mapped kernel view of it */
	IOFramebuffer *fFramebuffer;      /* retained; the VBL is registered with it */
	IOGraphicsAccelerator2 *fAccelerator; /* not retained (it owns the pipe); only for the beringia_fbassoc log */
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
	/* T13: beringia_present (0 copy the pixels into the framebuffer; 1 send the plane-0 IOSurface id to the host's
	 * display ring and copy; 2 send only, copying when it was not sent), and the presents of the current 10 s, for the
	 * log: transactions with a surface, copies, sends, surface id changes */
	UInt32 fPresentMode;
	UInt64 fWindowStart;
	UInt32 fWindowPresents, fWindowCopies, fWindowSent, fWindowSwitches;
	UInt32 fLastSurface;
	UInt64 fTotalPresents;

	/* T13: how far CoreDisplay's transactions get, per step (transaction_begin's newDisplayPipeTransaction,
	 * transaction_end's beginTransaction, then IOAF2's surface lookup, validate, perform, submit; get_capabilities) */
	enum { kStepBegin, kStepEnd, kStepValidate, kStepPerform, kStepSubmit, kStepCaps, kSteps };
	volatile UInt32 fSteps[kSteps];
	task_t fPresenter;              /* the task of the last transaction_end (only compared: beringiaGPURingOfTask) */
	/* T13: the 10 s counter line (begin/end/validate/perform/submit and the live transaction's id), on the
	 * accelerator's work loop */
	IOTimerEventSource *fStatsTimer;
	IOWorkLoop *fStatsLoop;         /* not retained: the accelerator owns it */
	bool fStatsStop;

	/* Base IOAccelDisplayPipe fields this file touches (all proven by the IOAF2 dump): +0xd8 VBL interrupt
	 * ref (displayModeDidChange 0x4a8b4; enableVBLInterrupt/disableVBLInterrupt 0x4d6ea/0x4d728), +0xe8 the
	 * owning type-4 user client (set_user_client/get_user_client 0x4e696/0x4e722, setPipeIndex 0x50abc,
	 * clientClose 0x50994), +0x248 the live transaction and +0x54 its sequence number (isTransactionComplete
	 * 0x4defe), +0x298 the active byte (isActive 0x4a2bc, set by init_framebuffer_resource 0x4a56a, cleared by
	 * destroy_framebuffer_resource 0x4a43c).  Base fields not touched here: +0x288 is the pipe's transaction-id
	 * counter (transaction_begin 0x4b3a2), +0x2a4 the transaction-interrupt/queue flag (enable_transaction_
	 * interrupt 0x4d312, disable 0x4d386, transaction_queue_gated 0x4d20a), and +0x1a4 is on the *user client*
	 * (its selected pipe index, setPipeIndex 0x50abc), not on the pipe. */
	/* Per scanout surface: its memory descriptor (kept prepared, so the pages stay wired) and the u64 physical
	 * page list the daemon maps (display.h's pagelist_pa). IOSurface memory is UPL-backed (first run 4096 B), so
	 * a list, not one PA. Small fixed table: the scanout surface is stable for a run. */
	struct SurfacePages {
		UInt32 surface_id;
		UInt32 bytes;                    /* the surface's frame bytes: a new geometry rebuilds */
		IOBufferMemoryDescriptor *list;  /* the page list, physically contiguous and wired */
		UInt64 listPA;
		UInt32 pages;
	} fSurfacePages[4];
	bool surfacePageList(IOSurface *surface, UInt64 *pa, UInt32 *pages);

	IOReturn presentSurface(IOSurface *surface);
	void countPresent(IOSurface *surface, bool copied, bool sent);
	void noteStep(unsigned step, UInt32 detail);
	static void vblInterrupt(OSObject *target, void *ref);
	static void statsTimer(OSObject *owner, IOTimerEventSource *sender);

public:
	void setScanoutMemory(IODeviceMemory *memory, UInt32 width, UInt32 height, UInt32 stride);
	/* beringia_fbassoc: the framebuffer whose registry ID is the DisplayPipe map key (see BeringiaAccelerator.cpp) */
	IOFramebuffer *getFramebuffer(void) const { return fFramebuffer; }

	virtual bool init(IOGraphicsAccelerator2 *accelerator, IOAccelDisplayMachine *machine,
	    IOFramebuffer *framebuffer, unsigned int index) APPLE_KEXT_OVERRIDE;
	/* vtable slot 0x8b8 (IOAF2 transaction_queue_gated 0x4d20a calls it and stores the result at txn+0x58).
	 * The base (0x4d2b6) returns the transaction's stored IOReturn (+0x58) when non-zero, else the pending
	 * sentinel 0xe0014042; event_interrupt_gated (0x4c9c2) treats pending as "call performTransaction".  This
	 * pipe submits synchronously (it copies/sends in submitTransaction), so it returns 0 for an accepted
	 * transaction, which event_interrupt_gated takes as "live, ask isTransactionComplete". */
	virtual IOReturn submitTransaction(IOAccelDisplayPipeTransaction2 *txn) APPLE_KEXT_OVERRIDE;
	/* vtable slot 0x870.  The base implementation (IOAF2 0x4a8b4) registers its VBL handler
	 * (signalVBLInterrupt, type 'vbl ' = 0x76626c20, target = this, ref = NULL, &+0xd8) and disables it, then
	 * calls init_framebuffer_resource (0x4a56a).  That asks for the resource's memory, an IOAccelMemory (pipe
	 * slot 0x858 -> machine slot 0x878, IOAF2 0x4a4e2/0xedae) and, only if one comes back, stores it at the
	 * framebuffer resource's +0x88, prepares that resource (IOAccelResource2 slot 0x170) and sets the active
	 * byte +0x298.  Returning the scanout resource from there made IOAccelResource2::map call the resource's
	 * slot 0x138 (IOAccelMemory's createMappingInTask, IOAccelResource2's init) with mismatched arguments (run
	 * 20261128-140400, CR2=0xffffff9a5b6fc69c).  The display pipe only needs to be marked active so
	 * transaction_end/isActive (0x4a2bc) accept presents; the pixels are copied by submitTransaction(), not by
	 * a GPU mapping. It also registers the base's VBL handler with the framebuffer, as the base does, so that
	 * transactions retire.  It also keeps the memoryless framebuffer resource's prepare count at 0, so that the
	 * base's flip to it at a WSAA exit fails instead of faulting (the logout panic; BeringiaAccelerator.cpp). */
	virtual void displayModeDidChange(void) APPLE_KEXT_OVERRIDE;
	/* vtable slot 0x8b0 (IOAF2 event_interrupt_gated 0x4c9c2 calls it with the live transaction).  The base
	 * (0x4defe) answers "complete" only for a transaction older than the live one (+0x248) or at/below the
	 * finished one (+0x250), so the live one never completes by itself: hardware pipes override this with their
	 * flip status. submitTransaction copies the pixels at once, so the live transaction is complete at the
	 * first VBL after it went live (one the pipe asks the framebuffer for, beringia_framebuffer_hold_vbl,
	 * whether or not its VBL is enabled), or once a frame's time has passed when it is asked again before that
	 * VBL. */
	virtual bool isTransactionComplete(IOAccelDisplayPipeTransaction2 *txn) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
	/* T13, counted and logged (noteStep), then the base's: where CoreDisplay's transactions stop.  Slots, from
	 * the call sites: newDisplayPipeTransaction 0x898 (transaction_begin 0x4b3a2), beginTransaction 0x8d8
	 * (transaction_end 0x4b6ce), validateTransaction 0x8a0 (IOAccelDisplayPipeTransaction2::set_transaction_args
	 * calls it as an IOReturn, 0 = ok), performTransaction 0x8a8 (event_interrupt_gated 0x4c9c2, only for a
	 * pending submit), copyCapabilities 0x8d0 (IOAccelDisplayPipeUserClient2::getCapabilitiesData 0x50cee). */
	virtual IOAccelDisplayPipeTransaction2 *newDisplayPipeTransaction(void) APPLE_KEXT_OVERRIDE;
	virtual void beginTransaction(IOAccelEvent *event) APPLE_KEXT_OVERRIDE;
	virtual bool validateTransaction(IOAccelDisplayPipeTransaction2 *txn) APPLE_KEXT_OVERRIDE;
	virtual void performTransaction(IOAccelDisplayPipeTransaction2 *txn) APPLE_KEXT_OVERRIDE;
	virtual OSObject *copyCapabilities(void) APPLE_KEXT_OVERRIDE;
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
	/* Called by IOAccelDisplayMachine::start (IOAF2 0xdc9e) for each IOFramebuffer it finds, machine slot 0x8d8
	 * (base 0xe046, which creates the pipe through accelerator createDisplayPipe, 0x3f3fc); logged for T13
	 * discovery: the framebuffer's registry identity, the pipe's, and the keys the base published on the fb */
	virtual void found_framebuffer(IOFramebuffer *fb) APPLE_KEXT_OVERRIDE;
	/* Machine slot 0x878, called by IOAccelDisplayPipe::initFramebufferResource (pipe slot 0x858 forwards here;
	 * IOAF2 0x4a4e2/0x4a56a).  The base (0xedae) returns NULL; the caller expects the resource's memory, an
	 * IOAccelMemory (see BeringiaAccelerator.cpp), and Beringia returns NULL too.  The pipe's own
	 * displayModeDidChange() marks it active without this path. */
	virtual IOAccelMemory *initFramebufferResource(unsigned int index,
	    unsigned int pipeIndex, IOFramebuffer *framebuffer,
	    IOAccelResource2 *resource) APPLE_KEXT_OVERRIDE;
	/* Machine slots 0x8b8/0x8c0; the base (IOAF2 0xe7d0/0xe876) forwards each to the pipe's
	 * framebuffer_will_power_off/did_power_on (pipe slots 0x978/0x980).  AppleParavirtDisplayPipe overrides
	 * the pipe-side pair (AppleParavirtGPU 0xc4e6/0xc4f8); the machine-side pair here is the base's.
	 * They reach the machine only through the power-management tree, so an unattached machine never sees them;
	 * logged to test whether attaching it to the accelerator makes the panel power on. */
	virtual void framebuffer_will_power_off(unsigned int index) APPLE_KEXT_OVERRIDE;
	virtual void framebuffer_did_power_on(unsigned int index) APPLE_KEXT_OVERRIDE;
};

/* ------------------------------------------------------------ type-2 user client */
/*
 * T13: WindowServer's type-2 open (IOAF2 calls the accelerator's new2DContext and serves the returned object as the
 * user client).  AppleParavirtAccelerator returns an AppleParavirt2DContext (an IOAccel2DContext2 subclass); that
 * class's layout exists only in the committed IOAF2 binary (no headers, and its vtable's imported slots are not
 * readable from the kext), so a slot-accurate subclass cannot be written safely here.  This client serves the open
 * by default with a plain IOUserClient, logs each external method WindowServer asks for and refuses it: the open is
 * the present gate (run 20261203-140706), the 2D methods need not work.  beringia_2dprobe=0 restores the failing
 * open for a comparison boot.
 */
class Beringia2DUserClient : public IOUserClient
{
	OSDeclareDefaultStructors(Beringia2DUserClient)

public:
	virtual bool initWithTask(task_t owningTask, void *securityID, UInt32 type) APPLE_KEXT_OVERRIDE;
	virtual IOReturn externalMethod(uint32_t selector, IOExternalMethodArguments *args,
	    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference) APPLE_KEXT_OVERRIDE;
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
	unsigned fMetal;                   /* beringia_metal: 0 display only, 1 the CPU device, 2 the remote one first */
	bool fRings;                       /* the remote device's shared state is ours (beringiaGPUStart) */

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
	virtual void stop(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
	virtual IOWorkLoop *getWorkLoop(void) const APPLE_KEXT_OVERRIDE;

	/* IOService::newUserClient with properties, the one IOServiceOpen calls: the ring's type (and with
	 * beringia_probe=2 type 0, IOAccelSurface) goes to AGXDeviceUserClient, everything else to IOAcceleratorFamily2's
	 * own (the 4-argument one, through IOService's). Each open is logged with beringia_probe. */
	using IOGraphicsAccelerator2::newUserClient;
	virtual IOReturn newUserClient(task_t owningTask, void *securityID, UInt32 type, OSDictionary *properties,
	    IOUserClient **handler) APPLE_KEXT_OVERRIDE;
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
