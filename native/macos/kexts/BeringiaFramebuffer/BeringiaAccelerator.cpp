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
 *   - the pipe takes the framebuffer's 144 Hz vertical blank (BeringiaFramebuffer's
 *     timer) through the base's own handler, and a live transaction completes at the
 *     first VBL after it went live, a VBL the pipe asks the framebuffer for whether or
 *     not its interrupt is enabled: presents are meant to be paced at 144 Hz and never
 *     pile up (built, not exercised yet).
 *   - T13, with beringia_metal: the accelerator is the Metal device too (MetalPluginName, the
 *     remote device's rings through newUserClient), and with beringia_present the pipe sends
 *     each live transaction's plane-0 IOSurface id to the host's display ring (ADR 0008
 *     stage 3, draft; native/include/beringia/display.h). Every 10 s with presents, the pipe logs how many.
 */
#include "BeringiaAccelerator.h"
#include "BeringiaDisplayTiming.h"
#include "BeringiaAccelProbe.h"
#include "BeringiaFramebufferFactory.h"
#include "BeringiaMetalAccelerator.h"
#include "BeringiaType4Probe.h"
#include "beringia/display.h"
#include <kern/clock.h>
#include <libkern/c++/OSArray.h>
#include <libkern/c++/OSNumber.h>
#include <IOKit/IORangeAllocator.h>
#include <kern/task.h>
#include <libkern/libkern.h>
#include <pexpert/pexpert.h>
#include <sys/proc.h>

/* BeringiaFramebuffer.cpp: with beringia_fbattr=1, starts the attribute probe's 60 s window at the presentment ctor. */
extern "C" void beringiaFBAttrMarkInitialize(void);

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

/* Entry id without registering an entry that is not in the service plane: getRegistryEntryID() registers one that
 * is not, and that side effect must not be part of the discovery experiment. */
static UInt64
loggedEntryID(IORegistryEntry *entry)
{
	return entry && entry->inPlane(gIOServicePlane) ? entry->getRegistryEntryID() : 0;
}

/* T13 discovery: who an entry is attached to and how CoreDisplay can name it, by name, class and registry entry id */
static void
logEntryChain(const char *who, IORegistryEntry *entry)
{
	for (int depth = 0; entry && depth < 5; depth++) {
		IOLog("%s: %s (class %s) regID %#llx%s\n", who, entry->getName() ? entry->getName() : "?",
		    entry->getMetaClass()->getClassName(), loggedEntryID(entry),
		    entry->inPlane(gIOServicePlane) ? "" : " (not in the service plane)");
		entry = entry->getParentEntry(gIOServicePlane);
	}
}

/* T13 association probe, off by default (beringia_fbassoc=1 enables). CoreDisplay files its display pipe in a map
 * keyed by the IOFramebuffer registry ID: CoreDisplay::Framebuffer's constructor resolves the IOFB's io_service_t with
 * IORegistryEntryGetRegistryEntryID and files the pipe under that ID, and UpdateCGXDisplayDevice resolves the display
 * device's IOFB service the same way and looks the ID up (CoreDisplay::FindDisplayPipeForService). These lines print
 * the IOFB registry ID, the accelerator's registry ID, the provider class and the client pid at the three points our
 * kext can see that entry being built: the type-4 display-pipe open, the pipe's copyCapabilities (get_capabilities),
 * and the pipe's creation. */
static bool
beringiaFBAssoc(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_fbassoc", &v, sizeof(v)) && v != 0;
}

/* beringia_present: the pipe sends each transaction's plane-0 IOSurface id to the host's display ring, and the
 * accelerator serves the type-0 (IOAccelSurface) open the present path needs with the plain client. Off by
 * default: absent means copy-only, and type 0 still falls through to the base and fails its open, as before.
 * beringia_accel=0 has no accelerator at all, so the gate cannot exist there. */
static bool
beringiaPresentEnabled(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_present", &v, sizeof(v)) && v != 0;
}

/* beringia_pipereg: the display pipe is an IOService but the base never attaches or registers it — its registry ID
 * is 0 and its provider (none), so CoreDisplay's FindDisplayPipeForService cannot associate the IOFB service with it
 * later ("Unable to find display pipe for IOFB service" at shutdown). This attaches it to the display machine and
 * registers it, for the discovery A/B; off by default. */
static bool
beringiaPipeReg(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_pipereg", &v, sizeof(v)) && v != 0;
}

/* beringia_machattach: attach the display machine to the accelerator before its start walk, so the machine gets an
 * IORegistry entry and a PM parent (the experiment for the power callbacks).  Off by default: like the pipe, the
 * machine the base hands out is not attachable — IOService::attach faults (run 20261204-004237). */
static bool
beringiaMachineAttach(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_machattach", &v, sizeof(v)) && v != 0;
}

static const char *
beringiaFBProviderClass(IOService *service)
{
	return service && service->getMetaClass() ? service->getMetaClass()->getClassName() : "(none)";
}

/* The caller's pid and process name; the display pipe's opens and capability queries come from WindowServer. */
static void
beringiaFBClientName(char *buf, size_t size)
{
	char name[32] = "kernel";

	if (current_task() != kernel_task) {
		proc_selfname(name, sizeof(name));
		snprintf(buf, size, "%d %s", proc_selfpid(), name);
	} else {
		snprintf(buf, size, "kernel");
	}
}

/* beringia_fbassoc: whether an IODisplay is attached under the framebuffer. CoreDisplay's IODisplayForFramebuffer
 * (used by IOFBUpdateConnectState for the per-connection online byte) walks the framebuffer's service-plane
 * descendants for an IODisplay-conforming service; AppleDisplay attaches under the IODisplayConnect nub. */
static bool
beringiaFBIsDisplay(IORegistryEntry *entry)
{
	for (const OSMetaClass *mc = entry ? entry->getMetaClass() : nullptr; mc; mc = mc->getSuperClass()) {
		if (strcmp(mc->getClassName(), "IODisplay") == 0) {
			return true;
		}
	}
	return false;
}

static bool
beringiaFBHasDisplay(IORegistryEntry *root)
{
	OSIterator *outer = root ? root->getChildIterator(gIOServicePlane) : nullptr;
	IORegistryEntry *child;
	bool found = false;

	while (!found && outer && (child = OSDynamicCast(IORegistryEntry, outer->getNextObject())) != nullptr) {
		OSIterator *inner;

		if (beringiaFBIsDisplay(child)) {
			found = true;
			break;
		}
		inner = child->getChildIterator(gIOServicePlane);
		while (inner) {
			IORegistryEntry *entry = OSDynamicCast(IORegistryEntry, inner->getNextObject());

			if (!entry) {
				break;
			}
			if (beringiaFBIsDisplay(entry)) {
				found = true;
				break;
			}
		}
		OSSafeReleaseNULL(inner);
	}
	OSSafeReleaseNULL(outer);
	return found;
}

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
	fAccelerator = accelerator;
	/* retained: the framebuffer's timer calls this pipe until free() unregisters, through this pointer */
	if (framebuffer) {
		framebuffer->retain();
	}
	fFramebuffer = framebuffer;
	fVBLCount = 0;
	fLiveTxn = nullptr;
	nanoseconds_to_absolutetime(kFrameTimeNs, &fFrameTime);
	if (!PE_parse_boot_argn("beringia_present", &fPresentMode, sizeof(fPresentMode))) {
		fPresentMode = 0;
	}
	fWindowStart = 0;
	fWindowPresents = fWindowCopies = fWindowSent = fWindowSwitches = 0;
	fLastSurface = 0;
	fTotalPresents = 0;
	fPresenter = NULL;
	fStatsTimer = nullptr;
	fStatsLoop = nullptr;
	fStatsStop = false;
	for (unsigned i = 0; i < kSteps; i++) {
		fSteps[i] = 0;
	}

	/* the base allocates the scanout resource through the accelerator's
	 * createResource(shared=0, type=0x40), registers the framebuffer notification
	 * and publishes IOAccelTypes/IOAccelIndex/IOAccelRevision on the framebuffer */
	if (!IOAccelDisplayPipe::init(accelerator, machine, framebuffer, index)) {
		IOLog("BeringiaDisplayPipe: base init failed for index %u\n", index);
		return false;
	}
	/* T13 discovery: the pipe's identity for CoreDisplay's DisplayPipeForService, and the properties the base
	 * published on the framebuffer (IOAccelTypes/IOAccelIndex), which should be the lookup keys */
	if (framebuffer) {
		logEntryChain("BeringiaDisplayPipe: fb", framebuffer);
	}
	IOLog("BeringiaDisplayPipe: init index %u: framebuffer %p regID %#llx, pipe %p regID %#llx, provider %s; "
	    "fb IOAccelTypes %s IOAccelIndex %s\n", index,
	    framebuffer, loggedEntryID(framebuffer),
	    this, loggedEntryID(this), getProvider() ? getProvider()->getName() : "(none)",
	    framebuffer && framebuffer->getProperty("IOAccelTypes") ? "present" : "absent",
	    framebuffer && framebuffer->getProperty("IOAccelIndex") ? "present" : "absent");
	if (beringiaFBAssoc()) {
		IOService *fbProvider = framebuffer ? framebuffer->getProvider() : nullptr;

		IOLog("FBASSOC: pipe created %p: CoreDisplay files it by the IOFramebuffer registry ID %#llx "
		    "(fb %p class %s, service plane %u); fb provider %s (%s) regID %#llx; accelerator %p regID %#llx\n",
		    this, loggedEntryID(framebuffer), framebuffer,
		    framebuffer ? framebuffer->getMetaClass()->getClassName() : "(none)",
		    framebuffer && framebuffer->inPlane(gIOServicePlane) ? 1 : 0,
		    fbProvider ? fbProvider->getName() : "(none)", beringiaFBProviderClass(fbProvider),
		    loggedEntryID(fbProvider), accelerator, loggedEntryID(accelerator));
	}
	/* the counters' 10 s line: while the UI is live but no transaction arrives, nothing else logs them */
	fStatsLoop = accelerator ? accelerator->getWorkLoop() : nullptr;
	fStatsTimer = IOTimerEventSource::timerEventSource(this, &BeringiaDisplayPipe::statsTimer);
	if (fStatsLoop && fStatsTimer && fStatsLoop->addEventSource(fStatsTimer) == kIOReturnSuccess) {
		fStatsTimer->setTimeoutMS(10000);
	} else {
		OSSafeReleaseNULL(fStatsTimer);
		fStatsLoop = nullptr;
		IOLog("BeringiaDisplayPipe: no 10 s counter timer\n");
	}
	return true;
}

void
BeringiaDisplayPipe::statsTimer(OSObject *owner, IOTimerEventSource *sender)
{
	BeringiaDisplayPipe *pipe = (BeringiaDisplayPipe *)owner;

	if (pipe->fStatsStop) {
		return;
	}
	{
		/* T13 online inputs (IOGraphicsFamily 25A353): IOFramebuffer flags at +0x198 (ushort; IOFramebuffer::open
		 * 0x19a84 and updateOnline 0x18522 read it), IOFramebuffer's IOFBController pointer at +0x1c8, and the
		 * controller's shell byte at +0x27e (updateOnline 0x18522); the CGX display device needs the online
		 * transition to get its MP service.  Log-only. */
		UInt16 flags = pipe->fFramebuffer ? *(volatile UInt16 *)((UInt8 *)pipe->fFramebuffer + 0x198) : 0;
		void *ctrl = pipe->fFramebuffer ? *(void *volatile *)((UInt8 *)pipe->fFramebuffer + 0x1c8) : nullptr;
		UInt8 shell = ctrl ? *(volatile UInt8 *)((UInt8 *)ctrl + 0x27e) : 0xff;

		IOLog("BeringiaDisplayPipe: 10 s counters begin %u end %u validate %u perform %u submit %u, last txn %#x, "
		    "presents %llu; fb flags %#x shell %u\n", pipe->fSteps[kStepBegin], pipe->fSteps[kStepEnd],
		    pipe->fSteps[kStepValidate], pipe->fSteps[kStepPerform], pipe->fSteps[kStepSubmit], pipe->fLiveID,
		    (unsigned long long)pipe->fTotalPresents, flags, shell);
		beringiaType4ProbeSample(pipe);
		if (beringiaFBAssoc()) {
			/* IOAccelDisplayPipe+0xe8 = the type-4 IOAccelDisplayPipeUserClient2 that claimed this pipe
			 * (set_user_client/get_user_client, IOAF2 0x4e696/0x4e722, set from setPipeIndex 0x50abc and
			 * cleared in clientClose 0x50994); non-NULL after boot means the second type-4 create succeeded */
			void *client = pipe->fFramebuffer ? *(void *volatile *)((UInt8 *)pipe + 0xe8) : nullptr;

			IOLog("FBASSOC: 10 s state: pipe %p user client %p; fb %p regID %#llx, IODisplay %s\n",
			    pipe, client, pipe->fFramebuffer, loggedEntryID(pipe->fFramebuffer),
			    beringiaFBHasDisplay(pipe->fFramebuffer) ? "present" : "absent");
		}
	}
	sender->setTimeoutMS(10000);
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
	 * isTransactionComplete (IOAF2 0x4defe) reads them; the VBL ref at +0xd8 is the one the base's
	 * displayModeDidChange registers (0x4a8b4).  Callers hold the pipe's gate. */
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
		/* One-time scanout log: the memory's own PA/length against the mapping we copy into.  The
		 * earlier black-frame sampling probe and its magenta corner sentinel are gone: the sentinel
		 * corrupted the bottom-right 16x16 of every presented frame on screen once the display ring
		 * closed and the pipe copied into the framebuffer, and the sampling read write-combined
		 * memory on the submit thread. */
		static bool loggedScanout;

		if (!loggedScanout) {
			loggedScanout = true;
			IOLog("BeringiaDisplayPipe: scanout memory PA=%#llx length=%llu mapLen=%llu dest0=%#x "
			    "src0=%#x\n", (unsigned long long)fScanoutMemory->getPhysicalAddress(),
			    (unsigned long long)fScanoutMemory->getLength(),
			    (unsigned long long)fScanoutMap->getLength(),
			    *(volatile UInt32 *)destination, *(volatile UInt32 *)source);
		}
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

/* A transaction step, logged at its 1st, 2nd, 3rd, 10th, 100th, ... time, with the process it runs for */
void
BeringiaDisplayPipe::noteStep(unsigned step, UInt32 detail)
{
	static const char *const names[kSteps] = {
		"transaction_begin (newDisplayPipeTransaction)", "transaction_end (beginTransaction)", "validateTransaction",
		"performTransaction", "submitTransaction", "get_capabilities (copyCapabilities)",
	};
	UInt32 n = OSIncrementAtomic((volatile SInt32 *)&fSteps[step]) + 1, m = n;
	char name[32] = "kernel";

	while (m % 10 == 0) {
		m /= 10;
	}
	if (n > 3 && m != 1) {
		return;
	}
	if (current_task() != kernel_task) {
		proc_selfname(name, sizeof(name));
	}
	IOLog("BeringiaDisplayPipe: step %s #%u (%s, %#x); so far begin %u end %u validate %u perform %u submit %u\n",
	    names[step], n, name, detail, fSteps[kStepBegin], fSteps[kStepEnd], fSteps[kStepValidate],
	    fSteps[kStepPerform], fSteps[kStepSubmit]);
}

IOAccelDisplayPipeTransaction2 *
BeringiaDisplayPipe::newDisplayPipeTransaction(void)
{
	IOAccelDisplayPipeTransaction2 *txn = IOAccelDisplayPipe::newDisplayPipeTransaction();

	noteStep(kStepBegin, txn != nullptr);
	return txn;
}

void
BeringiaDisplayPipe::beginTransaction(IOAccelEvent *event)
{
	noteStep(kStepEnd, 0);
	/* transaction_end runs in the presenting process's thread (WindowServer's): its ring names its images */
	if (current_task() != kernel_task) {
		fPresenter = current_task();
	}
	IOAccelDisplayPipe::beginTransaction(event);
}

bool
BeringiaDisplayPipe::validateTransaction(IOAccelDisplayPipeTransaction2 *txn)
{
	bool ok = IOAccelDisplayPipe::validateTransaction(txn);

	noteStep(kStepValidate, ok);
	return ok;
}

void
BeringiaDisplayPipe::performTransaction(IOAccelDisplayPipeTransaction2 *txn)
{
	noteStep(kStepPerform, 0);
	IOAccelDisplayPipe::performTransaction(txn);
}

OSObject *
BeringiaDisplayPipe::copyCapabilities(void)
{
	OSObject *caps = IOAccelDisplayPipe::copyCapabilities();

	noteStep(kStepCaps, caps != nullptr);
	beringiaFBAttrMarkInitialize();
	if (beringiaFBAssoc()) {
		char client[48];
		IOService *fbProvider = fFramebuffer ? fFramebuffer->getProvider() : nullptr;

		beringiaFBClientName(client, sizeof(client));
		IOLog("FBASSOC: copyCapabilities by %s: pipe %p; fb %p regID %#llx class %s; fb provider %s (%s) regID %#llx; "
		    "accelerator %p regID %#llx; caps %s\n", client, this, fFramebuffer, loggedEntryID(fFramebuffer),
		    fFramebuffer ? fFramebuffer->getMetaClass()->getClassName() : "(none)",
		    fbProvider ? fbProvider->getName() : "(none)", beringiaFBProviderClass(fbProvider),
		    loggedEntryID(fbProvider), fAccelerator, loggedEntryID(fAccelerator), caps ? "present" : "null");
	}
	return caps;
}

/* The presents of the last 10 s, logged when the next one comes after them (nothing while the screen stands still) */
void
BeringiaDisplayPipe::countPresent(IOSurface *surface, bool copied, bool sent)
{
	UInt64 now = mach_absolute_time(), ns;
	UInt32 id = surface->getSurfaceID();

	if (!fWindowStart) {
		fWindowStart = now;
	}
	absolutetime_to_nanoseconds(now - fWindowStart, &ns);
	if (ns >= 10000000000ULL) {
		char ring[200];
		UInt64 tenths = fWindowPresents * 10000000000ULL / ns;     /* presents per 10 s */

		beringiaGPUDisplayDescribe(ring, sizeof(ring));
		IOLog("BeringiaDisplayPipe: %llu ms: %u presents (%llu.%llu/s), %u copied, %u sent, %u surface changes; "
		    "%llu in all%s%s\n", ns / 1000000, fWindowPresents, tenths / 10, tenths % 10, fWindowCopies, fWindowSent,
		    fWindowSwitches, fTotalPresents, ring[0] ? "; " : "", ring);
		fWindowStart = now;
		fWindowPresents = fWindowCopies = fWindowSent = fWindowSwitches = 0;
	}
	fWindowPresents++;
	fTotalPresents++;
	fWindowCopies += copied;
	fWindowSent += sent;
	if (id != fLastSurface) {
		fWindowSwitches++;
		fLastSurface = id;
	}
}

/*
 * The scanout surface's physical pages as the daemon maps them (display.h's pagelist_pa). IOSurface memory is
 * UPL-backed: getPhysicalSegment's first run was one 4096-byte page (probed 2026-12-04), so the pipe keeps a page
 * list per surface. The descriptor is prepared once and stays wired (the scanout surface lives for the run); the
 * list buffer is physically contiguous (16 KiB at 1080p) and its PA goes in every PRESENT. Rebuilt only if the
 * surface's memory descriptor changes (a new surface reusing the id).
 */
bool
BeringiaDisplayPipe::surfacePageList(IOSurface *surface, UInt64 *pa, UInt32 *pages)
{
	IOMemoryDescriptor *desc;
	IOByteCount len, off, segLen;
	IOPhysicalAddress lpa, seg;
	UInt64 *list;
	UInt32 i, n, slot = 4, bytes, sid;

	if (!surface || !pa || !pages)
		return false;
	len = (IOByteCount)surface->getBytesPerRow() * surface->getHeight();
	n = (UInt32)((len + PAGE_SIZE - 1) / PAGE_SIZE);
	sid = surface->getSurfaceID();
	bytes = (UInt32)len;
	if (!n)
		return false;
	/* Keyed by surface and geometry, not by the memory descriptor object: getMemoryDescriptor() may hand back a new
	 * wrapper each call (a per-call subrange), which made the old pointer-keyed cache miss every frame and rebuild
	 * the list (2048 getPhysicalSegment calls per present: guest CPU 98%, WindowServer starved). The surface's
	 * pages are fixed for its life, so the list is stable. */
	for (i = 0; i < 4; i++) {
		if (fSurfacePages[i].list && fSurfacePages[i].surface_id == sid && fSurfacePages[i].bytes == bytes) {
			*pa = fSurfacePages[i].listPA;
			*pages = fSurfacePages[i].pages;
			return true;
		}
		if (!fSurfacePages[i].list && slot == 4)
			slot = i;
	}
	if (slot == 4) {                        /* evict slot 0: one scanout surface at a time in practice */
		slot = 0;
		OSSafeReleaseNULL(fSurfacePages[slot].list);
	}
	if (!fSurfacePages[slot].list || fSurfacePages[slot].pages < n) {
		OSSafeReleaseNULL(fSurfacePages[slot].list);
		fSurfacePages[slot].list = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
		    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn,
		    (IOByteCount)n * sizeof(UInt64), ~(mach_vm_address_t)0);
		if (!fSurfacePages[slot].list)
			return false;
		fSurfacePages[slot].pages = n;
	}
	desc = surface->getMemoryDescriptor();
	if (!desc)
		return false;
	/* Wire the surface for this fill: getPhysicalSegment panics on an unwired UPL descriptor
	 * (IOMemoryDescriptor.cpp:3316). The descriptor is not kept (it may be transient); the pages are fixed. */
	if (desc->prepare(kIODirectionOutIn) != kIOReturnSuccess)
		return false;
	list = (UInt64 *)fSurfacePages[slot].list->getBytesNoCopy();
	for (off = 0; off < len; ) {
		IOByteCount k;

		segLen = 0;
		seg = desc->getPhysicalSegment(off, &segLen, kIOMemoryMapperNone);
		if (!seg || !segLen) {
			desc->complete(kIODirectionOutIn);
			return false;
		}
		for (k = 0; k < segLen && off + k < len; k += PAGE_SIZE)
			list[(off + k) / PAGE_SIZE] = (UInt64)(seg + k);
		off += segLen;
	}
	desc->complete(kIODirectionOutIn);
	segLen = 0;
	lpa = fSurfacePages[slot].list->getPhysicalSegment(0, &segLen, kIOMemoryMapperNone);
	if (!lpa)
		return false;
	fSurfacePages[slot].surface_id = sid;
	fSurfacePages[slot].bytes = bytes;
	fSurfacePages[slot].listPA = lpa;
	*pa = lpa;
	*pages = n;
	return true;
}

IOReturn
BeringiaDisplayPipe::submitTransaction(IOAccelDisplayPipeTransaction2 *txn)
{
	IOSurface *surface;
	bool copied = false, sent = false;
	UInt32 prior;

	noteStep(kStepSubmit, txn != nullptr);
	if (!txn) {
		if (!fLoggedFailure) {
			fLoggedFailure = true;
			IOLog("BeringiaDisplayPipe: empty transaction\n");
		}
		return kIOReturnBadArgument;
	}
	/* transaction_end stores the result of set_transaction_args/prepare at txn+0x58 before the queue calls
	 * this; the base submitTransaction (IOAF2 0x4d2b6) returns that IOReturn when non-zero and only otherwise
	 * goes pending (0xe0014042).  Return it here too, so a transaction that failed validation/prepare is
	 * reported to event_interrupt_gated (0x4c9c2) instead of being presented and retired as if it succeeded. */
	prior = *(volatile UInt32 *)((UInt8 *)txn + 0x58);
	if (prior) {
		static bool loggedPrior;

		if (!loggedPrior) {
			loggedPrior = true;
			IOLog("BeringiaDisplayPipe: transaction prepare error %#x (txn %p, id %u)\n",
			    prior, txn, *(volatile UInt32 *)((UInt8 *)txn + 0x54));
		}
		return (IOReturn)prior;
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
	/* beringia_present=2 sends first and copies only what was not sent; otherwise the framebuffer gets every frame */
	if (fPresentMode != 2) {
		copied = presentSurface(surface) == kIOReturnSuccess;
	}
	if (fPresentMode) {
		bgr_display_present p;
		UInt64 ns;

		/* struct bgr_display_present (native/include/beringia/display.h): the whole surface is the damage when none is
		 * known (damage_x/y = 0, damage_w/h = width/height); seed is the word IOSurfaceGetSeed reads, the
		 * same one the plugin registered with the image (getLockSeed, IOSurfaceKext 0x108b6), so
		 * display_lookup_image can reject a stale copy; flags carries BGR_DISPLAY_IN_FB only when this
		 * kext also copied the frame. */
		bzero(&p, sizeof(p));
		absolutetime_to_nanoseconds(mach_absolute_time(), &ns);
		p.surface_id = surface->getSurfaceID();
		p.ring = beringiaGPURingOfTask(fPresenter);
		p.pipe = 0;
		p.width = surface->getWidth();
		p.height = surface->getHeight();
		p.damage_w = p.width;       /* the transaction carries no damage that is known here: the whole surface */
		p.damage_h = p.height;
		p.pixel_format = surface->getPixelFormat();
		p.bytes_per_row = surface->getBytesPerRow();
		p.vbl = (UInt64)fVBLCount;
		p.guest_ns = ns;
		p.seed = surface->getLockSeed();
		/* The surface's own pages, as a list the daemon maps: the guest's syncToIOSurface already brought
		 * the pixels here, so the daemon does not read the same texture back a second time. No list (a
		 * surface whose pages the pipe cannot get, or no display image registration to fall back on): copy
		 * the frame as mode 1 does and say so in the flag. */
		{
			UInt64 lpa = 0;
			UInt32 np = 0;

			if (surfacePageList(surface, &lpa, &np)) {
				p.pagelist_pa = lpa;
				p.pagelist_pages = np;
			}
		}
		if (fPresentMode == 2 && !p.pagelist_pa && !copied)
			copied = presentSurface(surface) == kIOReturnSuccess;
		p.flags = copied ? BGR_DISPLAY_IN_FB : 0;
		sent = beringiaGPUDisplayPresent(&p);
		if (!sent && !copied) {
			copied = presentSurface(surface) == kIOReturnSuccess;
		}
	}
	countPresent(surface, copied, sent);
	/* 0 = accepted synchronously: event_interrupt_gated (0x4c9c2) makes the transaction live and asks
	 * isTransactionComplete instead of calling performTransaction (which the base stubs with 0xe00002c7). */
	return kIOReturnSuccess;
}

void
BeringiaDisplayPipe::displayModeDidChange(void)
{
	void **vblRef = (void **)((UInt8 *)this + 0xd8);
	IOReturn r = *vblRef ? kIOReturnSuccess : kIOReturnNotAttached;
	UInt8 *fbResource;
	SInt32 prepareCount = 0;

	/* IOAccelDisplayPipe's own implementation (IOAF2 0x4a8b4) registers the VBL interrupt
	 * (signalVBLInterrupt, type 'vbl ' = 0x76626c20, target this, ref NULL, &this+0xd8) and disables it,
	 * then calls init_framebuffer_resource (0x4a56a), which asks for the framebuffer resource's memory
	 * (pipe slot 0x858, whose base forwards to machine slot 0x878, 0x4a4e2), stores the answer at the
	 * resource's +0x88 as an IOAccelMemory (IOAccelResource2::map calls its createMappingInTask, slot 0x138)
	 * and prepares the resource through its slot 0x170.  Apple's paravirt pipe answers slot 0x858 with
	 * IOAccelSysMemory::withMemoryDescriptor over its framebuffer's memory (AppleParavirtGPU 25A353 0xb9bc).
	 * This pipe does not take that path: the flips the base would then make to the resource (WSAA exit, below)
	 * would go live while IOFramebuffer holds its gate, and this pipe's transactions complete on the
	 * framebuffer's VBL, which runs under that gate.  This override does the first part as the base does: it registers the base's VBL handler (through vblInterrupt) with the
	 * framebuffer, keeps the reference at +0xd8 where the base's enableVBLInterrupt/disableVBLInterrupt
	 * (0x4d6ea/0x4d728) find it, and leaves it disabled until a transaction arms it. Then it sets the
	 * per-pipe active byte at +0x298, the byte isActive (0x4a2bc) reads and init_framebuffer_resource
	 * (0x4a56a) sets / destroy_framebuffer_resource (0x4a43c) clears; transaction_end checks it.  The
	 * pixels are copied to the scanout memory by submitTransaction().  Before the VBL (2026-12-01) queued
	 * transactions were never retired, so once four were queued the next present waited forever.
	 *
	 * The framebuffer resource (+0xe0, created by the base's init as createResource(0, 0x40)) has no memory
	 * here, and the active byte makes the base treat it as set up: every display-mode-will-change while the
	 * pipe is active (IOAccelDisplayMachine::display_mode_will_change, 0xe0fc) calls
	 * destroy_framebuffer_resource (0x4a43c), whose IOAccelResource2::complete (slot 0x178, 0x274fc) takes
	 * the never-prepared resource's prepare count (+0x28) from 0 to -1.  A WindowServer that starts again
	 * (logout, crash) leaves WSAA defer: IOAccelDisplayPipe::wsaaWillExitDefer (0x4ab72) flips to this
	 * resource (submitFlipBufferTransaction -> make_flip_transaction -> set_current_plane_resources ->
	 * IOAccelResource2::prepare, 0x26fe4; in 25F80, the build of crates/core's XNU_TAG: 0x4a8f4 and 0x26e4e).
	 * With the count at 0, prepare goes to IOAccelResource2::map (0x26d5a), which finds no memory for a
	 * type-0x40 resource (+0x88 and +0x80 NULL), logs "no memory" and fails, so the flip fails cleanly; with
	 * the count not 0, prepare only counts up and then reads the resource's memory (+0x70, NULL) at +0xc:
	 * the page fault at CR2 0xc of run 20261214-232734.  So set the count to 0 here, as
	 * init_framebuffer_resource does before it sets the resource up: the resource is then as unprepared as
	 * it is.  The count is below 0 only between a will-change and this did-change, while the pipe is
	 * inactive, and wsaaWillExitDefer flips only an active pipe; both run under the accelerator's lock
	 * (display_mode_did_change, wsaa_will_exit_defer). */
	if (fFramebuffer && !*vblRef) {
		r = fFramebuffer->registerForInterruptType(kIOFBVBLInterruptType, &BeringiaDisplayPipe::vblInterrupt,
		    this, NULL, vblRef);
		if (r == kIOReturnSuccess && *vblRef) {
			fFramebuffer->setInterruptState(*vblRef, kDisabledInterruptState);
		} else {
			*vblRef = NULL;
		}
	}
	if (fFramebuffer) {
		BeringiaFramebufferInfo fbInfo;
		if (beringia_framebuffer_info(fFramebuffer, &fbInfo) && fbInfo.width && fbInfo.height && fbInfo.stride) {
			fWidth = fbInfo.width;
			fHeight = fbInfo.height;
			fStride = fbInfo.stride;
		}
	}
	fbResource = *(UInt8 * volatile *)((UInt8 *)this + 0xe0);
	if (fbResource) {
		prepareCount = *(volatile SInt32 *)(fbResource + 0x28);
		*(volatile SInt32 *)(fbResource + 0x28) = 0;
	}
	*(volatile UInt8 *)((UInt8 *)this + 0x298) = 1;
	IOLog("BeringiaDisplayPipe: display mode changed; pipe active, VBL %s (%#x); framebuffer resource %p, "
	    "prepare count %d -> 0\n", *vblRef ? "registered" : "not registered: transactions complete at once", r,
	    fbResource, (int)prepareCount);
}

void
BeringiaDisplayPipe::free(void)
{
	void **vblRef = (void **)((UInt8 *)this + 0xd8);
	IOFramebuffer *framebuffer = fFramebuffer;

	fStatsStop = true;
	if (fStatsTimer) {
		fStatsTimer->cancelTimeout();
		if (fStatsLoop) {
			fStatsLoop->removeEventSource(fStatsTimer);
		}
		fStatsTimer->release();
		fStatsTimer = nullptr;
		fStatsLoop = nullptr;
	}

	/* the framebuffer's timer must not call a freed pipe; once unregisterInterrupt returns it will not (this runs
	 * without the pipe's gate; unregisterInterrupt takes the graphics gate to wait for a running tick) */
	if (framebuffer && *vblRef) {
		framebuffer->unregisterInterrupt(*vblRef);
		*vblRef = NULL;
	}
	OSSafeReleaseNULL(fScanoutMap);
	OSSafeReleaseNULL(fScanoutMemory);
	for (unsigned int i = 0; i < 4; i++)
		OSSafeReleaseNULL(fSurfacePages[i].list);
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

void
BeringiaDisplayMachine::found_framebuffer(IOFramebuffer *fb)
{
	IOAccelDisplayPipe *pipe;

	IOAccelDisplayMachine::found_framebuffer(fb);
	IOLog("BeringiaDisplayMachine: found_framebuffer %p regID %#llx class %s; %u framebuffer(s)\n",
	    fb, loggedEntryID(fb), fb ? fb->getMetaClass()->getClassName() : "?", getFramebufferCount());
	if (fb) {
		logEntryChain("BeringiaDisplayMachine: found fb", fb);
	}
	pipe = getFramebufferCount() ? getDisplayPipe(0) : nullptr;
	if (!pipe) {
		IOLog("BeringiaDisplayMachine: found_framebuffer: no pipe 0\n");
		return;
	}
	IOLog("BeringiaDisplayMachine: pipe 0 %p regID %#llx provider %s %#llx; fb IOAccelTypes %s IOAccelIndex %s\n",
	    pipe, loggedEntryID(pipe),
	    pipe->getProvider() ? pipe->getProvider()->getName() : "(none)",
	    loggedEntryID(pipe->getProvider()),
	    fb && fb->getProperty("IOAccelTypes") ? "present" : "absent",
	    fb && fb->getProperty("IOAccelIndex") ? "present" : "absent");
	if (beringiaPipeReg() && !pipe->getProvider()) {
		/* v1 attached and registered here, inside IOAccelDisplayMachine::start()'s walk, and faulted in
		 * IOService::attach (run 20261203-235722).  The attach now waits until startDisplayMachine() sees the
		 * machine's start return, so the machine is fully started before it gains a child. */
		IOLog("BeringiaDisplayMachine: pipe 0 registration deferred to startDisplayMachine (beringia_pipereg)\n");
	}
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

/* T13: Apple's machine implements both; ours only logs them, to see whether the PM path reaches the machine once
 * it is attached to the accelerator (startDisplayMachine).  A display that never powers on stays offline in
 * CoreDisplay and WindowServer then submits transactions without a plane surface. */
void
BeringiaDisplayMachine::framebuffer_did_power_on(unsigned int index)
{
	IOLog("BeringiaDisplayMachine: framebuffer %u did power on\n", index);
	IOAccelDisplayMachine::framebuffer_did_power_on(index);
}

void
BeringiaDisplayMachine::framebuffer_will_power_off(unsigned int index)
{
	IOLog("BeringiaDisplayMachine: framebuffer %u will power off\n", index);
	IOAccelDisplayMachine::framebuffer_will_power_off(index);
}

IOAccelMemory *
BeringiaDisplayMachine::initFramebufferResource(unsigned int index,
    unsigned int pipeIndex, IOFramebuffer *framebuffer, IOAccelResource2 *resource)
{
	(void)index;
	(void)pipeIndex;
	(void)framebuffer;
	(void)resource;
	/* The object this call must return is the framebuffer resource's memory, an IOAccelMemory.  The caller
	 * (IOAccelDisplayPipe::init_framebuffer_resource, IOAF2 0x4a56a, reached through pipe slot 0x858 ->
	 * machine slot 0x878 here, 0x4a4e2) stores a non-NULL result at the framebuffer resource's +0x88 and
	 * then prepares that resource through its slot 0x170, whose map() calls the memory's slot 0x138
	 * (createMappingInTask).  Returning the scanout IOAccelResource2 instead made that call land in
	 * IOAccelResource2::init with a bogus shared pointer and panic (run 20261128-140400).  Answer like the
	 * base class does (0xedae returns NULL); the pipe does not use this path (see
	 * BeringiaDisplayPipe::displayModeDidChange for why, and for what Apple's paravirt pipe answers). */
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

/* The IOAccelDisplayPipeCapabilities payload is also the sPipelineDictionary that IOPresentment's
 * IOPresentmentCapabilitiesStructureFromDictionary() parses (IOPresentment 0x7ff8150bffca).  It requires
 * EndPointDictionary (0x7ff8150c0214: every field through VerticalSyncConfig, 0x2004 when one is missing) and
 * PipelineDictionaryVersion before it reaches DeviceArray (0x7ff8150c0838), and CoreDisplay's LoadCapabilities()
 * (CoreDisplay 0x7ff804fbf30a) then reads the device count at sPipelineDictionary+0xa8 and the first device's
 * plane count at sDeviceEntryDictionary+0x88.  Publishing only DisplayPipeSupported and TransactionsSupported
 * leaves both zero and CoreDisplay logs "capabilities with no devices", so publish one device with one plane.
 * OSDictionary/OSArray/OSNumber serialize to the CFDictionary/CFArray/CFNumber values those functions read. */
static void
setCapabilityNumber(OSDictionary *dict, const char *key, UInt64 value, UInt32 bits)
{
	OSNumber *number = OSNumber::withNumber(value, bits);

	if (number) {
		dict->setObject(key, number);
		number->release();
	}
}

static OSDictionary *
beringiaPresentmentCapabilities(UInt32 epW = kDisplayWidth, UInt32 epH = kDisplayHeight)
{
	OSDictionary *caps = OSDictionary::withCapacity(4);
	OSDictionary *endpoint = nullptr, *inlineBuffer = nullptr;
	OSDictionary *device = nullptr, *queue = nullptr, *plane = nullptr;
	OSArray *devices = nullptr, *planes = nullptr;
	UInt64 epClock;

	if (!caps) {
		return nullptr;
	}
	if (!epW || !epH) {
		epW = kDisplayWidth;
		epH = kDisplayHeight;
	}
	epClock = (UInt64)(epW + kHBlank) * (epH + kVBlank) * kRefreshHz;
	/* IOPresentment's own producer writes 0x71 as a SInt64
	 * (IOPresentmentCapabilities::IOPresentmentCreatePipelineDictionary 0x7ff8150c7874); the parser only
	 * copies it.  A version of 1 was a guess. */
	setCapabilityNumber(caps, "PipelineDictionaryVersion", 0x71, 64);

	/* sEndPointDictionary: __endPointFromDictionary requires every field through VerticalSyncConfig.
	 * The values are the fixed 1920x1080 CVT-RB mode shared with BeringiaFramebuffer through
	 * BeringiaDisplayTiming.h; IOPCapabilities::GetEndpointSize() reads HorizontalActive and VerticalActive here. */
	endpoint = OSDictionary::withCapacity(24);
	if (!endpoint) {
		goto fail;
	}
	setCapabilityNumber(endpoint, "Flags", 0, 64);  /* not reversed; 0 = no advertised extras */
	/* CoreDisplay's format mask for 'ARGB' (0x42475241) is bits 48|32 = 0x1000100000000
	 * (IOPPixelFormatMaskForIOSurfacePixelFormat, CoreDisplay 0x7ff804fbfc0a); SupportsPixelFormat
	 * (0x7ff804fc034c) ANDs this field with that mask.  1ULL << 48 was incomplete. */
	setCapabilityNumber(endpoint, "PixelFormats", 0x1000100000000ULL, 64);
	setCapabilityNumber(endpoint, "LooksLikeWidth", epW, 32);
	setCapabilityNumber(endpoint, "LooksLikeHeight", epH, 32);
	setCapabilityNumber(endpoint, "RefreshTime", kRefreshHz, 32);
	setCapabilityNumber(endpoint, "MinRefreshTime", 60, 32);
	setCapabilityNumber(endpoint, "MaxRefreshTime", kRefreshHz, 32);
	setCapabilityNumber(endpoint, "PixelClock", epClock, 64);
	/* Not reversed: the parser requires these keys (0x7ff8150c0214), so the values are assumed bounds. */
	setCapabilityNumber(endpoint, "MinPixelClock", 25175000, 64);
	setCapabilityNumber(endpoint, "MaxPixelClock", 1300000000ULL, 64);
	setCapabilityNumber(endpoint, "HorizontalActive", epW, 32);
	setCapabilityNumber(endpoint, "HorizontalBlanking", kHBlank, 32);
	setCapabilityNumber(endpoint, "HorizontalSyncOffset", kHFront, 32);
	setCapabilityNumber(endpoint, "HorizontalSyncPulseWidth", kHSync, 32);
	setCapabilityNumber(endpoint, "HorizontalSyncConfig", 0, 32);
	setCapabilityNumber(endpoint, "VerticalActive", epH, 32);
	setCapabilityNumber(endpoint, "VerticalBlanking", kVBlank, 32);
	setCapabilityNumber(endpoint, "VerticalSyncOffset", kVFront, 32);
	setCapabilityNumber(endpoint, "VerticalSyncPulseWidth", kVSync, 32);
	setCapabilityNumber(endpoint, "VerticalSyncConfig", 0, 32);
	setCapabilityNumber(endpoint, "LinkCurrentMaximumBPC", 8, 32); /* not reversed; parser default is 2 */
	caps->setObject("EndPointDictionary", endpoint);

	/* Optional; if present, __inlineBufferFromDictionary requires all six fields. */
	inlineBuffer = OSDictionary::withCapacity(6);
	if (!inlineBuffer) {
		goto fail;
	}
	setCapabilityNumber(inlineBuffer, "Flags", 0, 64);
	setCapabilityNumber(inlineBuffer, "ActivationLatency", 0, 32);
	setCapabilityNumber(inlineBuffer, "DeactivationLatency", 0, 32);
	setCapabilityNumber(inlineBuffer, "MaxWidth", 3840, 32);
	setCapabilityNumber(inlineBuffer, "MaxHeight", 2160, 32);
	setCapabilityNumber(inlineBuffer, "PixelFormats", 0x1000100000000ULL, 64); /* 'ARGB', bits 48|32; see endpoint */
	caps->setObject("InlineBufferDictionary", inlineBuffer);

	queue = OSDictionary::withCapacity(2);
	plane = OSDictionary::withCapacity(6);
	planes = OSArray::withCapacity(1);
	if (!queue || !plane || !planes) {
		goto fail;
	}
	/* IOPresentment's DisplayPipe producer writes Flags=1 and QueueDepth=4
	 * (IOPresentmentCapabilitiesDisplayPipe::IOPresentmentCreateQueueDictionary 0x7ff8150cd384).  4 is also
	 * the base pipe's transaction queue depth (slots at +0x158, write index mod 4 at +0x23c, IOAF2 0x4d20a);
	 * 0 and 1 here were guesses. */
	setCapabilityNumber(queue, "Flags", 1, 64);
	setCapabilityNumber(queue, "QueueDepth", 4, 64);
	setCapabilityNumber(plane, "Flags", 0, 64);         /* not reversed; 0 = no AGDC plane flags */
	setCapabilityNumber(plane, "BlendType", 0, 64);     /* not reversed; 0 = no blending */
	setCapabilityNumber(plane, "PixelFormats", 0x1000100000000ULL, 64); /* 'ARGB', bits 48|32; see endpoint */
	setCapabilityNumber(plane, "Width", 3840, 32);
	setCapabilityNumber(plane, "Height", 2160, 32);
	planes->setObject(plane);
	device = OSDictionary::withCapacity(2);
	if (!device) {
		goto fail;
	}
	device->setObject("QueueDictionary", queue);
	device->setObject("PlaneArray", planes);
	devices = OSArray::withCapacity(1);
	if (!devices) {
		goto fail;
	}
	devices->setObject(device);
	caps->setObject("DeviceArray", devices);

	OSSafeReleaseNULL(devices);
	OSSafeReleaseNULL(device);
	OSSafeReleaseNULL(planes);
	OSSafeReleaseNULL(plane);
	OSSafeReleaseNULL(queue);
	OSSafeReleaseNULL(inlineBuffer);
	OSSafeReleaseNULL(endpoint);
	return caps;

fail:
	OSSafeReleaseNULL(devices);
	OSSafeReleaseNULL(device);
	OSSafeReleaseNULL(planes);
	OSSafeReleaseNULL(plane);
	OSSafeReleaseNULL(queue);
	OSSafeReleaseNULL(inlineBuffer);
	OSSafeReleaseNULL(endpoint);
	OSSafeReleaseNULL(caps);
	return nullptr;
}

void
BeringiaAccelerator::publishCapabilities(void)
{
	OSDictionary *caps = OSDictionary::withCapacity(6);
	OSDictionary *properties = OSDictionary::withCapacity(2);
	OSString *category = OSString::withCString("IOAccelerator");

	if (!caps) {
		IOLog("BeringiaAccelerator: cannot allocate capability dictionary\n");
		return;
	}
	/* IOPresentmentCreateForRegistryID reads these two keys with CFNumberGetValue(..., kCFNumberSInt8Type)
	 * (IOPresentment 0x7ff8150be0b8): they must be present and non-zero or it reports the display pipe as
	 * unsupported.  OSBoolean serializes as CFBoolean, as AppleParavirtGPU publishes them. */
	caps->setObject(kDisplayPipeSupportedKey, kOSBooleanTrue);
	caps->setObject(kTransactionsSupportedKey, kOSBooleanTrue);
	{
		OSDictionary *presentment = beringiaPresentmentCapabilities(fWidth, fHeight);

		if (presentment) {
			static const char *keys[] = {
				"PipelineDictionaryVersion", "EndPointDictionary",
				"InlineBufferDictionary", "DeviceArray"
			};

			for (unsigned int i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
				OSObject *value = presentment->getObject(keys[i]);

				if (value) {
					caps->setObject(keys[i], value);
				}
			}
			presentment->release();
		} else {
			IOLog("BeringiaAccelerator: cannot build presentment capabilities; publishing flags only\n");
		}
	}
	if (properties) {
		properties->setObject(kIOAccelDisplayPipeCapabilitiesKey, caps);
		if (category) {
			properties->setObject("IOMatchCategory", category);
		}
		/* as AppleParavirtGPU's personality lists its plugin there; Metal itself reads the accelerator's own (start) */
		if (fMetal) {
			OSString *plugin = OSString::withCString("XnuCpuMetal");
			OSString *device = OSString::withCString("XnuCpuMetalDevice");

			if (plugin && device) {
				properties->setObject("MetalPluginName", plugin);
				properties->setObject("MetalPluginClassName", device);
			}
			OSSafeReleaseNULL(plugin);
			OSSafeReleaseNULL(device);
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
	/* The three config words the display-pipe path needs, as AppleParavirtAccelerator::populateAccelConfig
	 * writes them (AppleParavirtGPU 0x28f8): +0x08 u32 0x480000, +0x0c u64 7, +0x64 u32 2, plus the
	 * display-pipe gate byte 0x47.  IOAF2 start (0x3a91e line 209) passes accelerator+0xc88, so the gate is at
	 * 0xc88 + 0x47 = 0xccf, the byte IOGraphicsAccelerator2::newUserClient (0x3e056) case 4 tests; without it
	 * it refuses the display-pipe user client and CoreDisplay cannot build the DisplayPipe.  Apple also writes
	 * other aperture/limit words (+0x14/+0x20/+0x28/+0x30/+0x5c/+0x68/+0x88) for its paravirt device; Beringia
	 * does not model those, so they are left zero. */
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
	fMetal = beringia_metal_mode();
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
	/*
	 * The Metal device on this accelerator (T13): Metal.framework loads the plugin MetalPluginName names from any
	 * IOAccelerator, and with the rings' shared state the remote device's connect type opens here too (newUserClient).
	 * BeringiaMetalAccelerator on IOResources steps aside (beringia_metal_on_display), so this is the only one.
	 */
	if (fMetal || beringiaPresentEnabled()) {
		beringiaProbeInit();
		beringiaType4ProbeInit();
		fRings = beringiaGPUStart(this);
		if (fMetal) {
			setProperty("MetalPluginName", "XnuCpuMetal");
			setProperty("MetalPluginClassName", "XnuCpuMetalDevice");
			if (fRings) {
				setProperty(BERINGIA_RING_DEVICE_KEY, kOSBooleanTrue);
			}
			IOLog("BeringiaAccelerator: the Metal device is on the display's accelerator (plugin XnuCpuMetal, "
			    "beringia_metal=%u, remote device rings %s)\n", fMetal, fRings ? "here" : "unavailable");
		} else {
			/* beringia_present without Metal: the display ring needs beringiaGPUStart's locks and host state */
			IOLog("BeringiaAccelerator: presents go to the host's display ring (beringia_present, "
			    "remote device rings %s)\n", fRings ? "here" : "unavailable");
		}
	}
	return true;
}

void
BeringiaAccelerator::stop(IOService *provider)
{
	if (fRings) {
		beringiaGPUStop();
		fRings = false;
	}
	IOGraphicsAccelerator2::stop(provider);
}

/* A connect type as four characters when they are printable ('BGRN'), else in decimal */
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

/* ------------------------------------------------------------ type-2 user client */

/* Default on: the type-2 open is the present gate. Run 20261203-140706, with the open returning 0, had live
 * WindowServer output (cursor, drag and scroll pixels changing); run 20261203-133128, with the open failing
 * 0xe00002c7, had dead UI and no presents. The 2D methods themselves need not work: 140706 refused every one.
 * beringia_2dprobe=0 restores the failing open for a comparison boot. */
static bool
beringia2DProbe(void)
{
	UInt32 v = 1;

	return !PE_parse_boot_argn("beringia_2dprobe", &v, sizeof(v)) || v != 0;
}

OSDefineMetaClassAndStructors(Beringia2DUserClient, IOUserClient);

bool
Beringia2DUserClient::initWithTask(task_t owningTask, void *securityID, UInt32 type)
{
	char name[32] = "?";

	if (!IOUserClient::initWithTask(owningTask, securityID, type)) {
		return false;
	}
	if (current_task() != kernel_task) {
		proc_selfname(name, sizeof(name));
	}
	IOLog("Beringia2DUserClient: type %u (plain client) for %s; every method is logged and refused\n",
	    (unsigned)type, name);
	return true;
}

/*
 * What WindowServer asks a type-2 (2D context) user client, for the first calls of each selector: scalar and structure
 * sizes only, so the log shows the ABI the driver would have to serve without touching the caller's buffers.  Every
 * call is refused (kIOReturnUnsupported): the caller treats the open as served but the context as unavailable, as it
 * did when the open itself failed.
 */
IOReturn
Beringia2DUserClient::externalMethod(uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	static volatile SInt32 seen[64];
	static volatile SInt32 seenOther;
	UInt32 n;
	char name[32] = "kernel";

	(void)dispatch;
	(void)target;
	(void)reference;
	/*
	 * IOAccelSurface's set_id_mode (selector 7, two scalars; IOAccelSurface::externalMethod 0x36a68 case 7
	 * calls set_id_mode 0x35a4a): WindowServer's one call on a type-0 open, and it closes the client when the
	 * call is refused (ADR 0008). Accept it; the mode it sets is not used by the copy path.
	 */
	if (selector == 7) {
		if (OSIncrementAtomic(&seen[7]) + 1 <= 4) {
			if (current_task() != kernel_task) {
				proc_selfname(name, sizeof(name));
			}
			IOLog("Beringia2DUserClient: %s selector 7 (set_id_mode) -> 0\n", name);
		}
		return kIOReturnSuccess;
	}
	if (selector < 64) {
		n = OSIncrementAtomic(&seen[selector]) + 1;
	} else {
		n = OSIncrementAtomic(&seenOther) + 1;
	}
	if (n <= 4) {
		if (current_task() != kernel_task) {
			proc_selfname(name, sizeof(name));
		}
		IOLog("Beringia2DUserClient: %s selector %u scalars in %u out %u, struct in %u out %u -> unsupported\n",
		    name, (unsigned)selector,
		    args ? (unsigned)args->scalarInputCount : 0, args ? (unsigned)args->scalarOutputCount : 0,
		    args ? (unsigned)args->structureInputSize : 0, args ? (unsigned)args->structureOutputSize : 0);
	}
	return kIOReturnUnsupported;
}

/*
 * IOServiceOpen of this accelerator. IOAcceleratorFamily2's newUserClient (the 4-argument one, IOAF2 0x3e056) serves
 * 0 IOAccelSurface (newSurface: none here, nor on AppleParavirtAccelerator), 1, 3, 7 and others a driver context
 * (newContext), 2 the 2D context, 4 IOAccelDisplayPipeUserClient2 (the display pipe IOPresentment opens), 5
 * IOAccelDevice2, 6 IOAccelSharedUserClient2, 8 IOAccelCommandQueue, 9 IOAccelGLDrawableUserClient, 0x20
 * IOAccelSurfaceMTL and 0x21 IOAccelMemoryInfoUserClient. The ring's type is never IOAF2's: it goes to
 * AGXDeviceUserClient, and so does type 0 with beringia_probe=2, as a client that logs each call and refuses it.
 * With beringia_present, type 0 (the IOAccelSurface open the present path gates on) is served here by the plain
 * client instead, so the open succeeds; beringia_probe=2 still takes it to the AGX probe first.
 *
 * Type 4 is IOAccelDisplayPipeUserClient2: its setPipeIndex (IOAF2 0x50abc) returns 0xe00002c2 for an index past
 * the machine's framebuffer count and 0xe00002c5 when the pipe already has an owner (pipe+0xe8, set_user_client
 * 0x4e696); clientClose (0x50994) clears +0xe8 when this client owns it.  The pipe index it stores at its +0x1a4
 * (getDisplayPipeNoLock 0x517a2).
 */
IOReturn
BeringiaAccelerator::newUserClient(task_t owningTask, void *securityID, UInt32 type, OSDictionary *properties,
    IOUserClient **handler)
{
	IOReturn ret;
	bool ours = type == BERINGIA_GPU_CONNECT_TYPE || (type == 0 && fRings && beringiaProbeAGX());
	bool plain = (type == 2 && beringia2DProbe()) || (type == 0 && beringiaPresentEnabled());

	if (ours) {
		ret = fRings ? beringiaGPUNewUserClient(this, owningTask, securityID, type, properties, handler) :
		    kIOReturnUnsupported;
	} else if (plain) {
		/* type 2 is the 2D context, default on: the open succeeds and WindowServer's methods are measured (see
		 * above). type 0 is the IOAccelSurface open the present path gates on (beringia_present): a plain client
		 * attached and started here is enough for the open to succeed; its methods are logged and refused. */
		Beringia2DUserClient *client = OSTypeAlloc(Beringia2DUserClient);

		ret = kIOReturnNoMemory;
		if (client) {
			if (!static_cast<IOUserClient *>(client)->initWithTask(owningTask, securityID, type, properties)) {
				client->release();
				ret = kIOReturnBadArgument;
			} else if (!client->attach(this)) {
				client->release();
				ret = kIOReturnUnsupported;
			} else if (!client->start(this)) {
				client->detach(this);
				client->release();
				ret = kIOReturnUnsupported;
			} else {
				*handler = client;
				ret = kIOReturnSuccess;
			}
		}
	} else {
		ret = IOService::newUserClient(owningTask, securityID, type, properties, handler);
	}
	/* beringia_t4probe: every selector CoreDisplay and IOPresentment send this client */
	beringiaType4ProbeOpen(type, ret, (ret == kIOReturnSuccess && handler) ? *handler : nullptr);
	if (beringiaFBAssoc() && type == 4) {
		char client[48];
		unsigned count = fMachine ? fMachine->getFramebufferCount() : 0;

		beringiaFBClientName(client, sizeof(client));
		IOLog("FBASSOC: type-4 open by %s: accelerator %p regID %#llx provider %s (%s); %u pipe(s); open -> %#x%s%s\n",
		    client, this, loggedEntryID(this), fProvider ? fProvider->getName() : "(none)",
		    beringiaFBProviderClass(fProvider), count, ret,
		    ret == kIOReturnSuccess && *handler ? ", a " : "",
		    ret == kIOReturnSuccess && *handler ? (*handler)->getMetaClass()->getClassName() : "");
		for (unsigned i = 0; i < count; i++) {
			BeringiaDisplayPipe *pipe = OSDynamicCast(BeringiaDisplayPipe, fMachine->getDisplayPipe(i));
			IOFramebuffer *fb = pipe ? pipe->getFramebuffer() : nullptr;
			IOService *fbProvider = fb ? fb->getProvider() : nullptr;

			IOLog("FBASSOC: type-4 open, pipe %u: pipe %p regID %#llx; fb %p regID %#llx class %s; "
			    "fb provider %s (%s) regID %#llx\n", i, pipe, loggedEntryID(pipe), fb, loggedEntryID(fb),
			    fb ? fb->getMetaClass()->getClassName() : "(none)", fbProvider ? fbProvider->getName() : "(none)",
			    beringiaFBProviderClass(fbProvider), loggedEntryID(fbProvider));
		}
	}
	if (beringiaProbeOn()) {
		char t[16];

		fourcc(type, t);
		beringiaProbeLog("open", type, "type %s (%#x) on the display's accelerator -> %#x%s%s", t, (unsigned)type, ret,
		    ret == kIOReturnSuccess && *handler ? ", a " : "",
		    ret == kIOReturnSuccess && *handler ? (*handler)->getMetaClass()->getClassName() : "");
	}
	return ret;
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
	/* T13: the machine is created by newDisplayMachine() but never attached, so it has no IORegistry entry
	 * (fPropertyTable NULL, which is why pipe->attach(machine) panicked) and no power-management parent.
	 * Attach it to the accelerator, which is started here, before the walk; the power callbacks logged in
	 * framebuffer_did_power_on() then have a path, and the pipe's attach may become safe later. */
	if (beringiaMachineAttach() && !fMachine->getProvider()) {
		if (fMachine->attach(this)) {
			IOLog("BeringiaAccelerator: display machine attached to the accelerator\n");
		} else {
			IOLog("BeringiaAccelerator: display machine attach failed\n");
		}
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
	/* beringia_pipereg is dead: both v1 (inside found_framebuffer) and v2 (here, after the machine's start walk)
	 * faulted in IOService::attach at the same kernel address (runs 20261203-235722, 20261204-000002).  The pipe
	 * object that IOAccelDisplayPipe::init builds is not attachable afterwards; leave it as the base made it
	 * (registry ID 0, provider none).  The knob stays as a no-op so old job variants cannot panic a boot. */
	if (beringiaPipeReg()) {
		IOLog("BeringiaAccelerator: beringia_pipereg is disabled (attach faults, 235722/000002)\n");
	}
	return true;
}

void
BeringiaAccelerator::free(void)
{
	if (fRings) {
		beringiaGPUStop();
		fRings = false;
	}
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
	if (fScanoutMemory) {
		return (unsigned long long)fScanoutMemory->getLength();
	}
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
	IORangeAllocator *gpuAddresses;
	IORangeAllocator *allocators[1];

	/* the base start asks for a task before it returns, and init() takes no event machine here
	 * (display-only), so this must work before fStarted is set (run 20261128-133311) */
	task = (IOAccelTask *)IOAccelTask::metaClass->alloc();
	if (!task) {
		IOLog("BeringiaAccelerator: cannot allocate an IOAccelTask\n");
		return nullptr;
	}
	/* The display transaction with a real IOSurface scanout goes
	 * IOAccelDisplayPipeTransaction2::set_transaction_args (0x4e709dc + 0x1d4) ->
	 * IOAccelDisplayPipe::set_current_plane_ioSurfaceDeviceCache (0x4e73500 + 0x1bc) ->
	 * IOAccelResource2::prepare -> IOAccelMemoryMap::allocGPUVirtualAddress (0x527ca) ->
	 * IOAccelTask::allocate (0x39460), which takes the GPU address from
	 * task->allocators[memoryMap->type] (IOAccelTask::init stores them at task+0x168;
	 * IOAccelMemoryMap::init always sets type 0 at map+0x78).  Passing count 0 left +0x168
	 * zero and IOAccelTask::allocate dereferenced NULL (run 20261204-034728, CR2 0).
	 * The setup mirrors AppleParavirtTask::init (0x35b0): init(endOfRange, 0x1000, 0x400, 0) then
	 * allocateRange(0, 0x1000).  The zero page must be reserved because IOAccelMemoryMap::
	 * allocGPUVirtualAddress treats a returned address of 0 as failure; page alignment keeps every
	 * plane address distinct.  The address is bookkeeping for a remote GPU here; one 1 TiB range at
	 * index 0 covers every scanout plane. */
	gpuAddresses = new IORangeAllocator;
	if (!gpuAddresses ||
	    !gpuAddresses->init(0xFFFFFFFFFFULL /* end of a 1 TiB range */, 0x1000 /* alignment */,
	                        0x400 /* fragments */, 0)) {
		if (gpuAddresses) {
			gpuAddresses->release();
		}
		IOLog("BeringiaAccelerator: cannot create the GPU address allocator\n");
		task->release();
		return nullptr;
	}
	/* never hand out address 0: allocGPUVirtualAddress reads a 0 result as "allocation failed" */
	gpuAddresses->allocateRange(0, 0x1000);
	allocators[0] = gpuAddresses;
	if (!task->init(this, 1, allocators)) {   /* init retains the allocator */
		gpuAddresses->release();
		task->release();
		return nullptr;
	}
	gpuAddresses->release();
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
	/* type 0 (IOAccelSurface, a window's legacy GL surface): AppleParavirtAccelerator answers none too */
	beringiaProbeLog("surface", 0, "IOAccelSurface (type 0) asked for: none");
	return nullptr;
}

IOAccel2DContext2 *
BeringiaAccelerator::new2DContext(void)
{
	static bool logged;
	if (!logged) {
		logged = true;
		IOLog("BeringiaAccelerator: new2DContext is not implemented; the type-2 open is served "
		    "by Beringia2DUserClient instead\n");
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
