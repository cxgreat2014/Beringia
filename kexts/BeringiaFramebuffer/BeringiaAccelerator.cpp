// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaAccelerator.cpp - minimal IOGraphicsAccelerator2 implementation for the
 * Beringia virtual GPU (see BeringiaAccelerator.h).
 *
 * Runtime shape:
 *   - start() publishes IOAccelDisplayPipeCapabilities on the accelerator, fills the
 *     IOAccelConfig gate byte, and lets IOGraphicsAccelerator2::start() run the
 *     configureDevice/populateAccelConfig/newEventMachine/newDisplayMachine steps.
 *   - startDisplayMachine() runs IOAccelDisplayMachine::start(IOPCIDevice*), which
 *     finds the IOFramebuffer client and creates one IOAccelDisplayPipe.
 *   - the pipe's submitTransaction() copies plane 0's IOSurface into the boot
 *     framebuffer memory supplied by setScanoutMemory().
 *   - the pipe takes the framebuffer's 60 Hz vertical blank (BeringiaFramebuffer's
 *     timer) through the base's own handler, and a live transaction completes at the
 *     first VBL after it went live, a VBL the pipe asks the framebuffer for whether or
 *     not its interrupt is enabled: presents are meant to be paced at 60 Hz and never
 *     pile up (built, not exercised yet).
 */
#include "BeringiaAccelerator.h"
#include "BeringiaFramebufferFactory.h"
#include <kern/clock.h>
#include <libkern/libkern.h>

/* The abstract IOAF2 classes are turned into concrete Beringia objects by the
 * generated declarations; their structors and the pure/local-slot stubs live here. */
OSDefineMetaClassAndStructors(BeringiaResource, IOAccelResource2);
OSDefineMetaClassAndStructors(BeringiaMemoryMap, IOAccelMemoryMap);
OSDefineMetaClassAndStructors(BeringiaSysMemory, IOAccelSysMemory);
OSDefineMetaClassAndStructors(BeringiaVidMemory, IOAccelVidMemory);
OSDefineMetaClassAndStructors(BeringiaEventMachine, IOAccelEventMachineFast2);
#include "BeringiaIOAF2AuxStubs.inc"

OSDefineMetaClassAndStructors(BeringiaDisplayPipe, IOAccelDisplayPipe);
OSDefineMetaClassAndStructors(BeringiaDisplayMachine, IOAccelDisplayMachine);
OSDefineMetaClassAndStructors(BeringiaAccelerator, IOGraphicsAccelerator2);

/* ================================================================== pipe */

void
BeringiaDisplayPipe::setScanoutMemory(IODeviceMemory *memory, UInt32 width,
    UInt32 height, UInt32 stride)
{
	OSSafeReleaseNULL(fScanoutMap);
	if (memory) {
		memory->retain();
	}
	OSSafeReleaseNULL(fScanoutMemory);
	fScanoutMemory = memory;
	fWidth = width;
	fHeight = height;
	fStride = stride;
}

bool
BeringiaDisplayPipe::init(IOGraphicsAccelerator2 *accelerator,
    IOAccelDisplayMachine *machine, IOFramebuffer *framebuffer, unsigned int index)
{
	fScanoutMap = nullptr;
	fLoggedPresent = false;
	fLoggedFailure = false;
	/* retained: the framebuffer's timer calls this pipe until free() unregisters, through this pointer */
	if (framebuffer) {
		framebuffer->retain();
	}
	fFramebuffer = framebuffer;
	fVBLCount = 0;
	fLiveTxn = nullptr;
	nanoseconds_to_absolutetime(1000000000ULL / 60, &fFrameTime);

	/* the base allocates the scanout resource through the accelerator's
	 * createResource(shared=0, type=0x40), registers the framebuffer notification
	 * and publishes IOAccelTypes/IOAccelIndex/IOAccelRevision on the framebuffer */
	if (!IOAccelDisplayPipe::init(accelerator, machine, framebuffer, index)) {
		IOLog("BeringiaDisplayPipe: base init failed for index %u\n", index);
		return false;
	}
	return true;
}

/*
 * The framebuffer's VBL (on its work loop, under the graphics gate): count it for isTransactionComplete, then the
 * base's handler. signalVBLInterrupt (IOAF2 0x4aa58) only stamps the time and calls interruptOccurred on the pipe's
 * transaction and VBL event sources (+0xd0, +0xc8): it never takes the pipe's gate, so the graphics gate held here is
 * never ordered before the pipe's.
 */
void
BeringiaDisplayPipe::vblInterrupt(OSObject *target, void *ref)
{
	BeringiaDisplayPipe *pipe = (BeringiaDisplayPipe *)target;

	OSIncrementAtomic64(&pipe->fVBLCount);
	pipe->signalVBLInterrupt(ref);
}

bool
BeringiaDisplayPipe::isTransactionComplete(IOAccelDisplayPipeTransaction2 *txn)
{
	/* the base's live transaction (+0x248) and a transaction's sequence number (+0x54), as the base's own
	 * isTransactionComplete (IOAF2 0x4defe) reads them; callers hold the pipe's gate */
	IOAccelDisplayPipeTransaction2 *live = *(IOAccelDisplayPipeTransaction2 * volatile *)((UInt8 *)this + 0x248);
	UInt64 now = mach_absolute_time();
	UInt32 id;

	if (IOAccelDisplayPipe::isTransactionComplete(txn)) {
		return true;            /* older than the live one */
	}
	if (!txn || txn != live) {
		return false;
	}
	if (!*(void * volatile *)((UInt8 *)this + 0xd8)) {
		return true;            /* no VBL to wait for (beringia_vbl=0): complete at once, never pile up */
	}
	id = *(volatile UInt32 *)((UInt8 *)txn + 0x54);
	if (txn != fLiveTxn || id != fLiveID) {
		/*
		 * It just went live (event_interrupt_gated asks at once): on screen from the next VBL. Answering "not yet"
		 * only works if something asks again, and nothing shows that the base's transaction timeout timer does; with
		 * the pipe's VBL disabled (a drain, the queue-slot wait) signalVBLInterrupt would never run. So ask the
		 * framebuffer for that VBL whatever the enable state: its tick calls vblInterrupt, which counts it and
		 * signals the base, whose transaction event source asks again. No VBL coming: complete at once. The count
		 * is taken before the VBL is asked for, so a tick that comes at once still counts as after it.
		 */
		fLiveTxn = txn;
		fLiveID = id;
		fLiveVBL = fVBLCount;
		fLiveSince = now;
		return !beringia_framebuffer_hold_vbl(fFramebuffer, *(void * volatile *)((UInt8 *)this + 0xd8));
	}
	/* a counted VBL (the one asked for above, or an enabled one), or a frame's time for a query that comes anyway */
	return fVBLCount != fLiveVBL || now - fLiveSince >= fFrameTime;
}

/* Copy the presented IOSurface rows into the framebuffer's memory.  This is the
 * whole "scanout" of the virtual GPU: the host scans the boot framebuffer, not the
 * IOSurface, so the pixels have to be copied.  A failure to map the surface is not
 * fatal to the transaction (there is no hardware to stall), so submitTransaction
 * still reports success; the log records that the frame was dropped. */
IOReturn
BeringiaDisplayPipe::presentSurface(IOSurface *surface)
{
	IOMemoryMap *surfaceMap;
	IOMemoryDescriptor *descriptor;
	UInt8 *source;
	UInt8 *destination;
	UInt32 width, height, pitch, stride, rowBytes, rows, y;
	IOByteCount destinationLength;

	if (!surface) {
		return kIOReturnBadArgument;
	}
	if (!fScanoutMemory) {
		if (!fLoggedFailure) {
			fLoggedFailure = true;
			IOLog("BeringiaDisplayPipe: no scanout memory set; frame dropped\n");
		}
		return kIOReturnNotReady;
	}
	if (!fScanoutMap) {
		fScanoutMap = fScanoutMemory->map();
		if (!fScanoutMap) {
			if (!fLoggedFailure) {
				fLoggedFailure = true;
				IOLog("BeringiaDisplayPipe: cannot map the framebuffer memory\n");
			}
			return kIOReturnNoMemory;
		}
	}
	descriptor = surface->getMemoryDescriptor();
	if (!descriptor) {
		return kIOReturnBadArgument;
	}
	surfaceMap = descriptor->map();
	if (!surfaceMap) {
		if (!fLoggedFailure) {
			fLoggedFailure = true;
			IOLog("BeringiaDisplayPipe: cannot map IOSurface %u\n", surface->getSurfaceID());
		}
		return kIOReturnNoMemory;
	}

	destination = (UInt8 *)fScanoutMap->getVirtualAddress();
	source = (UInt8 *)surfaceMap->getVirtualAddress();
	destinationLength = fScanoutMap->getLength();
	width = surface->getWidth();
	height = surface->getHeight();
	pitch = surface->getBytesPerRow();
	stride = fStride ? fStride : pitch;

	/* 32 bits per pixel on both sides (the framebuffer's only mode); never read past the surface */
	rows = height;
	if (pitch && (IOByteCount)rows * pitch > surfaceMap->getLength()) {
		rows = (UInt32)(surfaceMap->getLength() / pitch);
	}
	if (fHeight && rows > fHeight) {
		rows = fHeight;
	}
	if (stride == 0) {
		rows = 0;
	} else if ((IOByteCount)rows * stride > destinationLength) {
		rows = (UInt32)(destinationLength / stride);
	}
	rowBytes = pitch < stride ? pitch : stride;
	if (width && rowBytes > width * 4) {
		rowBytes = width * 4;
	}
	if (destination && source) {
		for (y = 0; y < rows; y++) {
			memcpy(destination + (size_t)y * stride, source + (size_t)y * pitch, rowBytes);
		}
		OSSynchronizeIO();
	}
	surfaceMap->release();

	if (!fLoggedPresent) {
		fLoggedPresent = true;
		IOLog("BeringiaDisplayPipe: presenting IOSurface %u (%ux%u, pitch %u) into %ux%u VRAM\n",
		    surface->getSurfaceID(), width, height, pitch, fWidth, fHeight);
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaDisplayPipe::submitTransaction(IOAccelDisplayPipeTransaction2 *txn)
{
	IOSurface *surface;

	if (!txn) {
		if (!fLoggedFailure) {
			fLoggedFailure = true;
			IOLog("BeringiaDisplayPipe: empty transaction\n");
		}
		return kIOReturnBadArgument;
	}
	/* plane 0, index 0 is the scanout plane the compositor binds */
	surface = txn->getPlaneIOSurface(0, 0);
	if (!surface) {
		if (!fLoggedFailure) {
			fLoggedFailure = true;
			IOLog("BeringiaDisplayPipe: transaction without plane 0 surface "
			    "(p0: %p/%p %p/%p, p1: %p/%p)\n",
			    txn->getPlaneIOSurface(0, 0), txn->getPlaneResource(0, 0),
			    txn->getPlaneIOSurface(0, 1), txn->getPlaneResource(0, 1),
			    txn->getPlaneIOSurface(1, 0), txn->getPlaneResource(1, 0));
		}
		return kIOReturnSuccess;
	}
	presentSurface(surface);
	return kIOReturnSuccess;
}

void
BeringiaDisplayPipe::displayModeDidChange(void)
{
	void **vblRef = (void **)((UInt8 *)this + 0xd8);
	IOReturn r = *vblRef ? kIOReturnSuccess : kIOReturnNotAttached;

	/* IOAccelDisplayPipe's own implementation (IOAF2 0x4a8b4) registers the VBL
	 * interrupt and then calls init_framebuffer_resource(), which asks the display
	 * machine for a framebuffer resource and treats the answer as an
	 * IOAccelMemoryMap (it calls slot +0x138 on it).  The boot framebuffer has no
	 * GPU memory map, so that path cannot succeed for this device.  This override
	 * does the first part as the base does: it registers the base's VBL handler
	 * (through vblInterrupt) with the framebuffer, keeps the reference at +0xd8 where
	 * the base's enableVBLInterrupt/disableVBLInterrupt find it, and leaves it
	 * disabled until a transaction arms it. Then it sets the per-pipe active byte at
	 * +0x298 (the field the base sets, KDK 25A349), which transaction_end checks;
	 * the pixels are copied to the scanout memory by submitTransaction().  Still a
	 * bring-up stand-in for the second part: the base sees the pipe active on the
	 * next mode change and tears down a framebuffer resource that was never set up,
	 * which drives that resource's prepare count (+0x28) negative (null checks keep
	 * it from faulting today).  Before the VBL (2026-12-01) queued transactions were
	 * never retired, so once four were queued the next present waited forever. */
	if (fFramebuffer && !*vblRef) {
		r = fFramebuffer->registerForInterruptType(kIOFBVBLInterruptType, &BeringiaDisplayPipe::vblInterrupt,
		    this, NULL, vblRef);
		if (r == kIOReturnSuccess && *vblRef) {
			fFramebuffer->setInterruptState(*vblRef, kDisabledInterruptState);
		} else {
			*vblRef = NULL;
		}
	}
	*(volatile UInt8 *)((UInt8 *)this + 0x298) = 1;
	IOLog("BeringiaDisplayPipe: display mode changed; pipe active, VBL %s (%#x)\n",
	    *vblRef ? "registered" : "not registered: transactions complete at once", r);
}

void
BeringiaDisplayPipe::free(void)
{
	void **vblRef = (void **)((UInt8 *)this + 0xd8);
	IOFramebuffer *framebuffer = fFramebuffer;

	/* the framebuffer's timer must not call a freed pipe; once unregisterInterrupt returns it will not (this runs
	 * without the pipe's gate; unregisterInterrupt takes the graphics gate to wait for a running tick) */
	if (framebuffer && *vblRef) {
		framebuffer->unregisterInterrupt(*vblRef);
		*vblRef = NULL;
	}
	OSSafeReleaseNULL(fScanoutMap);
	OSSafeReleaseNULL(fScanoutMemory);
	/* the base's free may still use the framebuffer it was given at init: release ours only after it */
	fFramebuffer = NULL;
	IOAccelDisplayPipe::free();
	OSSafeReleaseNULL(framebuffer);
}

/* ================================================================== machine */

bool
BeringiaDisplayMachine::start(IOPCIDevice *provider)
{
	bool ok = IOAccelDisplayMachine::start(provider);

	IOLog("BeringiaDisplayMachine: framebuffer walk %s, %u pipe(s)\n",
	    ok ? "ok" : "failed", getFramebufferCount());
	return ok;
}

bool
BeringiaDisplayMachine::displayModeWillChange(void)
{
	return true;
}

bool
BeringiaDisplayMachine::displayModeDidChange(void)
{
	return true;
}

IOAccelMemoryMap *
BeringiaDisplayMachine::initFramebufferResource(unsigned int index,
    unsigned int pipeIndex, IOFramebuffer *framebuffer, IOAccelResource2 *resource)
{
	(void)index;
	(void)pipeIndex;
	(void)framebuffer;
	(void)resource;
	/* The object this call must return is an IOAccelMemoryMap for the framebuffer
	 * (IOAccelDisplayPipe::init_framebuffer_resource calls slot +0x138 on it and
	 * treats the result as a mapping).  Returning the scanout IOAccelResource2
	 * instead made that call dispatch into IOAccelResource2::init with a bogus
	 * shared pointer and panic (run 20261128-140400).  There is no GPU memory map
	 * behind the boot framebuffer, so answer like the base class does; the pipe
	 * no longer uses this path (see BeringiaDisplayPipe::displayModeDidChange). */
	return nullptr;
}

/* ================================================================== accelerator */

void
BeringiaAccelerator::setScanoutMemory(IODeviceMemory *memory, UInt32 width,
    UInt32 height, UInt32 stride)
{
	if (memory) {
		memory->retain();
	}
	OSSafeReleaseNULL(fScanoutMemory);
	fScanoutMemory = memory;
	fWidth = width;
	fHeight = height;
	fStride = stride;
}

void
BeringiaAccelerator::publishCapabilities(void)
{
	OSDictionary *caps = OSDictionary::withCapacity(2);
	OSDictionary *properties = OSDictionary::withCapacity(2);
	OSString *category = OSString::withCString("IOAccelerator");

	if (!caps) {
		IOLog("BeringiaAccelerator: cannot allocate capability dictionary\n");
		return;
	}
	caps->setObject(kDisplayPipeSupportedKey, kOSBooleanTrue);
	caps->setObject(kTransactionsSupportedKey, kOSBooleanTrue);
	if (properties) {
		properties->setObject(kIOAccelDisplayPipeCapabilitiesKey, caps);
		if (category) {
			properties->setObject("IOMatchCategory", category);
		}
		setProperty("AcceleratorProperties", properties);
		properties->release();
	}
	/* IOAccelDisplayPipe::copyCapabilities() reads this property from the
	 * accelerator directly, not from AcceleratorProperties. */
	setProperty(kIOAccelDisplayPipeCapabilitiesKey, caps);
	caps->release();
	if (category) {
		category->release();
	}
}

bool
BeringiaAccelerator::configureDevice(IOPCIDevice *provider)
{
	fProvider = provider;
	/* IOGraphicsAccelerator2::start() reads provider "model" as an OSString after
	 * configureDevice() and fails the start if it is missing.  BeringiaPCIDevice
	 * does not publish one, so add it here; this keeps the accelerator independent
	 * of the order in which the framebuffer sets up the PCI device. */
	if (!provider->getProperty("model")) {
		OSString *model = OSString::withCString("Beringia Virtual GPU");
		if (model) {
			provider->setProperty("model", model);
			model->release();
		}
	}
	return true;
}

void
BeringiaAccelerator::teardownDevice(IOPCIDevice *provider)
{
	if (fProvider == provider) {
		fProvider = nullptr;
	}
}

void
BeringiaAccelerator::populateAccelConfig(IOAccelConfig *config)
{
	UInt8 *base = reinterpret_cast<UInt8 *>(config);
	UInt32 value32;
	UInt64 value64;

	if (!base) {
		return;
	}
	/* The values AppleParavirtAccelerator::populateAccelConfig writes, plus the
	 * display-pipe gate byte 0x47 (0xc88 + 0x47 = 0xccf).  Without it
	 * IOGraphicsAccelerator2::newUserClient(type 4) refuses the display-pipe user
	 * client and CoreDisplay cannot build the DisplayPipe. */
	value32 = 0x00480000;
	memcpy(base + kIOAccelConfigValue08, &value32, sizeof(value32));
	value64 = 7;
	memcpy(base + kIOAccelConfigValue0c, &value64, sizeof(value64));
	value32 = 2;
	memcpy(base + kIOAccelConfigValue64, &value32, sizeof(value32));
	base[kIOAccelConfigDisplayPipePresent] = 1;
}

bool
BeringiaAccelerator::start(IOService *provider)
{
	IOPCIDevice *pci = OSDynamicCast(IOPCIDevice, provider);

	if (!pci) {
		IOLog("BeringiaAccelerator: provider %s is not an IOPCIDevice\n",
		    provider ? provider->getName() : "(null)");
		return false;
	}
	publishCapabilities();
	/* the stamp memory is handed out by getStampMemory() from any thread: allocate it once, here */
	if (!fStampMemory) {
		fStampMemory = IOBufferMemoryDescriptor::withOptions(kIODirectionInOut, 0x1000, 0x1000);
		if (!fStampMemory) {
			IOLog("BeringiaAccelerator: cannot allocate stamp memory\n");
			return false;
		}
	}
	/* base start: configureDevice -> populateAccelConfig -> newEventMachine ->
	 * newDisplayMachine -> machine init; also requires IOSurfaceRoot to exist */
	if (!IOGraphicsAccelerator2::start(provider)) {
		IOLog("BeringiaAccelerator: IOGraphicsAccelerator2::start failed\n");
		return false;
	}
	fStarted = true;
	IOLog("BeringiaAccelerator: started on %s\n", pci->getName());
	return true;
}

bool
BeringiaAccelerator::startDisplayMachine(IOPCIDevice *provider)
{
	IOAccelDisplayPipe *pipe;
	bool ok;

	if (!fMachine) {
		IOLog("BeringiaAccelerator: no display machine (start failed?)\n");
		return false;
	}
	/* The machine walks the PCI device's children and clients for an
	 * IOFramebuffer; the framebuffer must already be attached and started. */
	ok = fMachine->start(provider);
	IOLog("BeringiaAccelerator: display machine start %s\n", ok ? "ok" : "failed");
	if (!ok) {
		return false;
	}
	/* The pipe becomes active in BeringiaDisplayPipe::displayModeDidChange(), which
	 * IOAccelDisplayMachine::display_mode_did_change() calls when CoreDisplay sets a
	 * mode on the framebuffer.  Nothing is activated here: running the mode-change
	 * path this early faulted (run 20261128-133856, CR2=0x22).  Only report it. */
	pipe = fMachine->getFramebufferCount() ? fMachine->getDisplayPipe(0) : nullptr;
	if (pipe) {
		IOLog("BeringiaAccelerator: display pipe 0 %s\n",
		    pipe->isActive() ? "is active" : "inactive until CoreDisplay connects it");
	} else {
		IOLog("BeringiaAccelerator: the machine found no framebuffer pipe\n");
	}
	return true;
}

void
BeringiaAccelerator::free(void)
{
	OSSafeReleaseNULL(fScanoutMemory);
	OSSafeReleaseNULL(fStampMemory);
	fMachine = nullptr;
	fProvider = nullptr;
	fStarted = false;
	IOGraphicsAccelerator2::free();
}

IOWorkLoop *
BeringiaAccelerator::getWorkLoop(void) const
{
	/* IOGraphicsAccelerator2::getWorkLoop is a local symbol in the KDK binary;
	 * a kext cannot bind it, so use the IOService implementation.  Not
	 * equivalent: the base returns its own workloop (+0xf0); this returns the
	 * provider's.  Nothing in IOAcceleratorFamily2 calls this slot today
	 * (review 2026-11-28); revisit if a caller appears. */
	return IOService::getWorkLoop();
}

unsigned long long
BeringiaAccelerator::tmpTotalVRAM(void)
{
	return (unsigned long long)fStride * fHeight;
}

unsigned long long
BeringiaAccelerator::totalTextureMemory(void)
{
	return 0;
}

void *
BeringiaAccelerator::getStampMemory(unsigned int *index)
{
	if (index) {
		*index = 0;
	}
	/* allocated in start(); callers (e.g. IOAccelDevice2::deviceStart) retain this
	 * object and map it into a task, so it is a real IOMemoryDescriptor */
	return fStampMemory;
}

IOAccelEventMachineFast2 *
BeringiaAccelerator::newEventMachine(void)
{
	BeringiaEventMachine *machine = new BeringiaEventMachine;

	if (!machine) {
		IOLog("BeringiaAccelerator: cannot allocate the event machine\n");
	}
	return machine;      /* base start calls its init(accel, 1000, maxstamps) */
}

IOAccelTask *
BeringiaAccelerator::makeTask(void)
{
	IOAccelTask *task;

	/* the base start asks for a task before it returns, and init() takes no event machine here
	 * (display-only), so this must work before fStarted is set (run 20261128-133311) */
	task = (IOAccelTask *)IOAccelTask::metaClass->alloc();
	if (!task) {
		IOLog("BeringiaAccelerator: cannot allocate an IOAccelTask\n");
		return nullptr;
	}
	/* no IORangeAllocator array: the display-only stack never uses GPU virtual
	 * addresses; init(count=0) only links the task into the accelerator list */
	if (!task->init(this, 0, nullptr)) {
		task->release();
		return nullptr;
	}
	return task;
}

IOAccelTask *
BeringiaAccelerator::createUserGPUTask(void)
{
	return makeTask();
}

IOAccelTask *
BeringiaAccelerator::createKernelGPUTask(void)
{
	return makeTask();
}

IOAccelDisplayMachine *
BeringiaAccelerator::newDisplayMachine(void)
{
	BeringiaDisplayMachine *machine = new BeringiaDisplayMachine;

	if (!machine) {
		IOLog("BeringiaAccelerator: cannot allocate the display machine\n");
		return nullptr;
	}
	fMachine = machine;     /* owned by the base at accelerator+0x378 */
	return machine;
}

IOReturn
BeringiaAccelerator::requestProbe(IOOptionBits options)
{
	return kIOReturnSuccess;
}

IOAccelDisplayPipe *
BeringiaAccelerator::newDisplayPipe(void)
{
	BeringiaDisplayPipe *pipe = new BeringiaDisplayPipe;

	if (!pipe) {
		IOLog("BeringiaAccelerator: cannot allocate the display pipe\n");
		return nullptr;
	}
	if (fScanoutMemory) {
		pipe->setScanoutMemory(fScanoutMemory, fWidth, fHeight, fStride);
	}
	return pipe;
}

IOAccelSysMemory *
BeringiaAccelerator::newSysMemory(void)
{
	return new BeringiaSysMemory;
}

IOAccelVidMemory *
BeringiaAccelerator::newVidMemory(void)
{
	return new BeringiaVidMemory;
}

IOAccelResource2 *
BeringiaAccelerator::newResource(void)
{
	return new BeringiaResource;
}

unsigned int
BeringiaAccelerator::resourceTypeForIOSurface(IOSurface *surface)
{
	unsigned int type = IOGraphicsAccelerator2::resourceTypeForIOSurface(surface);
	static int logged;
	if (logged++ < 6) {
		IOLog("BeringiaAccelerator: resourceTypeForIOSurface(%p) -> %#x\n", surface, type);
	}
	return type;
}

IOAccelMemoryMap *
BeringiaAccelerator::newMemoryMap(void)
{
	return new BeringiaMemoryMap;
}

IOAccelContext2 *
BeringiaAccelerator::newGLContext(void)
{
	static bool logged;
	if (!logged) {
		logged = true;
		IOLog("BeringiaAccelerator: newGLContext is not implemented (display-only)\n");
	}
	return nullptr;     /* newUserClient null-checks and fails cleanly */
}

IOAccelContext2 *
BeringiaAccelerator::newCLContext(void)
{
	static bool logged;
	if (!logged) {
		logged = true;
		IOLog("BeringiaAccelerator: newCLContext is not implemented (display-only)\n");
	}
	return nullptr;
}

IOAccelSurface *
BeringiaAccelerator::newSurface(void)
{
	static bool logged;
	if (!logged) {
		logged = true;
		IOLog("BeringiaAccelerator: newSurface is not implemented (display-only)\n");
	}
	return nullptr;
}

IOAccel2DContext2 *
BeringiaAccelerator::new2DContext(void)
{
	static bool logged;
	if (!logged) {
		logged = true;
		IOLog("BeringiaAccelerator: new2DContext is not implemented; CoreDisplay's "
		    "accelerator type-2 open will fail\n");
	}
	return nullptr;
}

IOAccelVideoContext2 *
BeringiaAccelerator::newVideoContext(void)
{
	static bool logged;
	if (!logged) {
		logged = true;
		IOLog("BeringiaAccelerator: newVideoContext is not implemented (display-only)\n");
	}
	return nullptr;
}
