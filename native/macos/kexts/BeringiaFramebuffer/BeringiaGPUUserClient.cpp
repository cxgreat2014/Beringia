// SPDX-License-Identifier: APSL-2.0
/*
 * AGXDeviceUserClient: a process's remote Metal device (ADR 0008, stage 1), one ring per connection.
 *
 * The ring is wired, physically contiguous XNU memory: a header page (struct beringia_gpu_ring_hdr) and two byte rings
 * of data_size bytes. OPEN allocates it, fills the header and registers it with BERINGIA_CALL_GPU_OPEN; the host checks
 * it and maps it for beringia-gpud. The process maps it too (clientMemoryForType) and moves the bytes itself: its
 * client library writes xnulinux's proto.h messages into the guest-to-host ring and reads answers from the other. The
 * kernel is involved only to ring the host (KICK -> BERINGIA_CALL_GPU_KICK, when the header says the daemon sleeps) and
 * to sleep (WAIT, after the library has spun).
 *
 * Waking: the daemon rings with device event bit 0 (BERINGIA_DEVICE_GPU, ABI 5), registered with the platform expert.
 * The handler runs in interrupt context: it wakes every ring that has sleepers and kicks the reaper, nothing else.
 * Sleepers sit on their ring's slot in a static table (so the handler never touches memory that can be freed); each
 * re-checks its own counter. A kernel without device events (ABI 4) leaves WAIT polling every millisecond. The ring's
 * header and its sleeping word follow native/include/beringia/ring.h (shared with beringia-gpud and the client library): a sleeper
 * sets the bit of what it waits for, BGR_WAIT_DATA (an answer) or BGR_WAIT_SPACE (room to write), and the daemon rings
 * only for the bit it just served.
 *
 * Closing: clientClose (IOServiceClose, or the process dying: clientDied) makes BERINGIA_CALL_GPU_CLOSE, which never
 * blocks. The host tells the daemon, which drops the client's objects and confirms; the host then revokes the daemon's
 * mapping (forcibly after 1 s) and stores CLOSED in the ring's state word. Only then are the pages freed (the reaper,
 * on the device event and every 100 ms while a ring is closing): until then the daemon may still write into them. The
 * process's own mapping holds the memory descriptor as long as it exists.
 *
 * Security: a process never names a physical address. The open request lives in a kernel-only page (the host maps
 * whatever XNU RAM ring_pa names), and the process maps only its own ring. Nothing the kernel reads from the shared
 * header is trusted: it only decides whether a sleeper wakes. In particular the header's state never frees a ring: a
 * process can write CLOSED there while the daemon still maps the pages. The ring's state word, which the host writes,
 * sits in the same kernel-only page as the open request (struct beringia_gpu_open's state_pa).
 *
 * Against a loader without calls 39-41, GPU_OPEN answers -ENOSYS and OPEN kIOReturnUnsupported: the library falls back
 * to the CPU device.
 *
 * The accelerator: BeringiaMetalAccelerator on IOResources (beringia_accel=0, the VRAM display), or the display's own
 * BeringiaAccelerator under the virtual PCI GPU (beringia_accel=1: one accelerator with the display pipe and the Metal
 * device, which GPUWrangler pairs with the framebuffer), whose newUserClient hands the ring's type to
 * beringiaGPUNewUserClient. Either carries BeringiaRingDevice, which the client library matches.
 *
 * The display ring (ADR 0008 stage 3, draft; native/include/beringia/display.h): with beringia_present, the display pipe opens one
 * ring of its own (GPU_OPEN with BERINGIA_GPU_OPEN_DISPLAY) and sends each live transaction's plane-0 IOSurface id
 * through it; a host that does not take the flag leaves the pipe copying pixels into the framebuffer.
 */
#include "BeringiaMetalAccelerator.h"
#include "BeringiaAccelProbe.h"

#include <IOKit/IOLib.h>
#include <IOKit/IOPlatformExpert.h>
#include <kern/clock.h>
#include <kern/sched_prim.h>
#include <kern/thread_call.h>
#include <libkern/OSAtomic.h>
#include <pexpert/pexpert.h>

#include "beringia/ring.h"
#include "beringia/display.h"

static_assert(sizeof(beringia_gpu_open) == 40, "ABI open request layout");
static_assert(sizeof(beringia_gpu_ring_hdr) <= 4096, "ABI ring header fits its page");

/* Linux errnos, as the host returns them (negated) */
enum { kLinuxENOMEM = 12, kLinuxEBUSY = 16, kLinuxENODEV = 19, kLinuxEINVAL = 22, kLinuxENOSPC = 28, kLinuxENOSYS = 38 };

enum {
	kRingHeader = BGR_HDR_PAGE,
	kDataDefault = 1u << 20,        /* a policy choice within ring.h's BGR_DATA_MIN..BGR_DATA_MAX, not an ABI value */
	kDataMin = BGR_DATA_MIN,
	kDataMax = BGR_DATA_MAX,
	/* The host's ring id range: BERINGIA_GPU_MAX_RINGS is 64 in native/linux/host/include/beringia/gpu_dev.h:32, and a ring's
	 * id is that slot. abi.h does not carry the number, so it is repeated here. 2 MiB wired each by default: 128 MiB
	 * at most. */
	kMaxRings = 64,
	kPollUs = 1000,                 /* WAIT's longest sleep without device events */
	kMaxWaitUs = 10 * 1000 * 1000,
	kReapMs = 100,
	kSlowCloseMs = 5000,
	kStateWords = 512,              /* gOpenMem: the open request at 0, each slot's state word at 512 + 8 * slot */
};

struct BeringiaGPURing {
	IOBufferMemoryDescriptor *mem;
	volatile beringia_gpu_ring_hdr *hdr;
	struct bgr guest;               /* the guest's side, for the sleeping word only: the process moves the bytes */
	UInt64 pa;
	UInt32 size, dataSize, id;
	unsigned slot;                  /* gSlots index: the sleep event and the sleeper count */
	volatile SInt32 refs;           /* the owning client's one, and one per method in flight */
	bool registered;                /* GPU_OPEN succeeded: the host may map it until its state word says CLOSED */
	bool closeFailed;               /* GPU_CLOSE did not answer 0 */
	bool slowLogged;
	bool forged;                    /* the header said CLOSED before the host did (the process wrote it) */
	UInt64 closedAt;                /* mach_absolute_time() of GPU_CLOSE */
	BeringiaGPURing *next;          /* on gClosing */
};

/*
 * Sleepers wait on &gSlots[i]; the interrupt handler only reads sleepers. Static: never freed under the handler.
 * waiting[] counts the client's threads asleep for BGR_WAIT_DATA (0) and BGR_WAIT_SPACE (1), under the client's fLock:
 * a bit of guest_sleeping is set while its count is nonzero, so one thread waking cannot clear it under another.
 */
static struct {
	volatile UInt32 sleepers;
	UInt32 waiting[2];
	bool used;
	/* the open ring's owning task and id (for the display ring's PRESENT: which ring presents), under gLock; the task
	 * is only compared, never followed */
	task_t task;
	UInt32 id;
} gSlots[kMaxRings];

static UInt64 gHostCall;                /* beringia_hc: the host call entry, 0: none */
static IOLock *gLock;                   /* gSlots[].used, gClosing, gOpenMem */
static IOBufferMemoryDescriptor *gOpenMem;  /* one kernel-only page for struct beringia_gpu_open */
static beringia_gpu_open *gOpen;
static UInt64 gOpenPA;
static thread_call_t gReap;
static BeringiaGPURing *volatile gClosing;  /* rings closed by their clients, waiting for their host to say CLOSED */
static bool gEvents;                    /* device event bit 0 is ours */
static bool gNoHostLogged;
/* Whether the host has calls 39-41: 0 not known yet, 1 yes, -1 no (-ENOSYS; a loader does not gain them during a run).
 * Known before the first allocation, so that no process wires and frees a ring for nothing. */
static volatile int gRemote;
/* Device events taken, published as the accelerator's BeringiaDeviceEvents (from a thread call: the handler runs in
 * interrupt context), so a test can see the host reach the kext. */
static volatile SInt32 gEventCount;
static thread_call_t gStats;
static IOService *gAccelerator;
/* The display ring (below): its lock, the ring, and 0 not tried, 1 open, -1 refused or ended (copies only from then on) */
static IOLock *gDisplayLock;
static BeringiaGPURing *gDisplay;
static int gDisplayState;

static void ringClose(BeringiaGPURing *ring, const char *who);

/* SysV host-call stub, same convention as BeringiaInput and osfmk/x86_64/beringia.c. */
static long
hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}

static UInt64
msSince(UInt64 then)
{
	UInt64 ns;

	absolutetime_to_nanoseconds(mach_absolute_time() - then, &ns);
	return ns / 1000000;
}

/* Interrupt context, interrupts off (beringia_device_events_dispatch): wake, nothing else. */
static void
deviceEvent(void *refcon, unsigned int bit)
{
	(void)refcon;
	(void)bit;
	OSIncrementAtomic(&gEventCount);
	if (gStats) {
		thread_call_enter(gStats);
	}
	for (unsigned i = 0; i < kMaxRings; i++) {
		if (gSlots[i].sleepers) {
			thread_wakeup_prim((event_t)&gSlots[i], FALSE, THREAD_AWAKENED);
		}
	}
	if (gClosing && gReap) {
		thread_call_enter(gReap);
	}
}

static void
freeRing(BeringiaGPURing *ring)
{
	OSSafeReleaseNULL(ring->mem);   /* the pages go with the last reference: a process's mapping holds one */
	IOLockLock(gLock);
	gSlots[ring->slot].used = false;
	IOLockUnlock(gLock);
	IOFree(ring, sizeof(*ring));
}

/* The ring's state word, which only the host writes (BERINGIA_GPU_CLOSED once it is done with the pages), and its
 * physical address for the open request. In gOpenMem, which no process maps. */
static volatile UInt32 *
stateWord(unsigned slot)
{
	return reinterpret_cast<volatile UInt32 *>(reinterpret_cast<UInt8 *>(gOpen) + kStateWords + 8 * slot);
}

static UInt64
statePA(unsigned slot)
{
	return gOpenPA + kStateWords + 8 * slot;
}

static void
dropRing(BeringiaGPURing *ring)
{
	OSDecrementAtomic(&ring->refs);    /* the reaper frees it once it is closed and unreferenced */
}

/* Frees the closed rings nobody uses any more; runs again in kReapMs while some wait for their host. */
static void
reap(thread_call_param_t p0, thread_call_param_t p1)
{
	BeringiaGPURing *done = NULL, **pp, *ring;
	bool more;

	(void)p0;
	(void)p1;
	IOLockLock(gLock);
	for (pp = (BeringiaGPURing **)&gClosing; (ring = *pp) != NULL;) {
		/* only the host's word: the header is the process's to write */
		bool closed = !ring->registered ||
		    __atomic_load_n(stateWord(ring->slot), __ATOMIC_ACQUIRE) == BERINGIA_GPU_CLOSED;

		if (!closed && !ring->forged && ring->hdr->state == BERINGIA_GPU_CLOSED) {
			ring->forged = true;
			IOLog("AGXDeviceUserClient: ring %u: its header says CLOSED and its host does not: the pages stay\n",
			    ring->id);
		}
		if (closed && ring->refs == 0) {
			*pp = ring->next;
			ring->next = done;
			done = ring;
			if (ring->forged) {
				IOLog("AGXDeviceUserClient: ring %u freed %llu ms after its close, once its host said CLOSED\n",
				    ring->id, msSince(ring->closedAt));
			}
			continue;
		}
		if (!ring->slowLogged && msSince(ring->closedAt) > kSlowCloseMs) {
			ring->slowLogged = true;
			IOLog("AGXDeviceUserClient: ring %u not closed after %u ms (state %u%s): its %u bytes stay allocated\n",
			    ring->id, (unsigned)kSlowCloseMs, ring->hdr->state, ring->closeFailed ? ", GPU_CLOSE failed" : "",
			    ring->size);
		}
		pp = &ring->next;
	}
	/* a ring whose GPU_CLOSE failed leaves the list only if its host says CLOSED anyway (the end of the run) */
	more = false;
	for (ring = gClosing; ring; ring = ring->next) {
		more |= !ring->closeFailed;
	}
	IOLockUnlock(gLock);
	while ((ring = done) != NULL) {
		done = ring->next;
		freeRing(ring);
	}
	if (more) {
		uint64_t deadline;

		clock_interval_to_deadline(kReapMs, kMillisecondScale, &deadline);
		thread_call_enter_delayed(gReap, deadline);
	}
}

static void
publishStats(thread_call_param_t p0, thread_call_param_t p1)
{
	(void)p0;
	(void)p1;
	if (gAccelerator) {
		gAccelerator->setProperty("BeringiaDeviceEvents", (unsigned long long)(UInt32)gEventCount, 32);
	}
}

bool
beringiaGPUStart(IOService *accelerator)
{
	const OSSymbol *name;
	IOByteCount length = 0;
	IOReturn ret;

	if (gLock) {
		return true;
	}
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &gHostCall, sizeof(gHostCall))) {
		gHostCall = 0;  /* OPEN answers kIOReturnUnsupported: the CPU device */
	}
	gLock = IOLockAlloc();
	gDisplayLock = IOLockAlloc();
	gReap = thread_call_allocate(&reap, NULL);
	gOpenMem = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn, 4096, ~(mach_vm_address_t)0);
	if (gOpenMem) {
		gOpen = static_cast<beringia_gpu_open *>(gOpenMem->getBytesNoCopy());
		gOpenPA = gOpenMem->getPhysicalSegment(0, &length, kIOMemoryMapperNone);
	}
	if (!gLock || !gReap || !gOpen || !gOpenPA || length < kStateWords + 8 * kMaxRings) {
		IOLog("BeringiaMetalAccelerator: no remote device (out of memory)\n");
		OSSafeReleaseNULL(gOpenMem);
		if (gDisplayLock) {
			IOLockFree(gDisplayLock);
			gDisplayLock = NULL;
		}
		gOpen = NULL;
		if (gReap) {
			thread_call_free(gReap);
			gReap = NULL;
		}
		if (gLock) {
			IOLockFree(gLock);
			gLock = NULL;
		}
		return false;
	}

	gAccelerator = accelerator;
	gStats = thread_call_allocate(&publishStats, NULL);
	accelerator->setProperty("BeringiaDeviceEvents", 0ULL, 32);
	/* Hosted kexts cannot import the kernel's beringia_device_event_register: the platform expert passes it on. */
	name = OSSymbol::withCString("beringia_device_event_register");
	ret = name ? IOService::getPlatform()->callPlatformFunction(name, false, (void *)(uintptr_t)BERINGIA_DEVICE_GPU,
	    (void *)&deviceEvent, accelerator, NULL) : kIOReturnNoMemory;
	OSSafeReleaseNULL(name);
	gEvents = ret == kIOReturnSuccess;
	IOLog("%s: remote device user client ready (host calls %s, device events %s)\n",
	    accelerator->getMetaClass()->getClassName(), gHostCall ? "on" : "off", gEvents ? "on" : "off: waiters poll");
	if (!gEvents) {
		IOLog("%s: device event registration answered %#x\n", accelerator->getMetaClass()->getClassName(), ret);
	}
	return true;
}

void
beringiaGPUStop(void)
{
	const OSSymbol *name;

	if (gDisplayLock) {
		IOLockLock(gDisplayLock);
		if (gDisplay) {
			ringClose(gDisplay, "BeringiaDisplayPipe");
			gDisplay = NULL;
		}
		gDisplayState = -1;
		IOLockUnlock(gDisplayLock);
	}
	if (!gEvents) {
		return;
	}
	name = OSSymbol::withCString("beringia_device_event_register");
	if (name) {
		IOService::getPlatform()->callPlatformFunction(name, false, (void *)(uintptr_t)BERINGIA_DEVICE_GPU, NULL,
		    NULL, NULL);
		name->release();
	}
	gEvents = false;
}

OSDefineMetaClassAndStructors(AGXDeviceUserClient, IOUserClient);

bool
AGXDeviceUserClient::initWithTask(task_t owningTask, void *securityID, UInt32 type)
{
	/*
	 * Only the client library's opens: Metal or anything else opening the accelerator gets no ring. Discovery
	 * (beringia_probe=2) takes any other type too, as a probe client that logs each call and refuses it, to see what
	 * a process asks of a GPU's device user client once the open succeeds.
	 */
	fProbe = type != BERINGIA_GPU_CONNECT_TYPE && beringiaProbeAGX();
	fType = type;
	fTask = owningTask;
	if ((type != BERINGIA_GPU_CONNECT_TYPE && !fProbe) || !gLock) {
		return false;
	}
	if (!IOUserClient::initWithTask(owningTask, securityID, type)) {
		return false;
	}
	fLock = IOLockAlloc();
	if (!fLock) {
		return false;
	}
	/*
	 * No IOKit per-client lock around the methods: a WAIT asleep for seconds would hold IOServiceClose that long. The
	 * methods and the close order themselves: fLock for fRing and fClosed, the ring's references for its memory (the
	 * reaper frees a ring only when no method holds it), and a close wakes the ring's sleepers.
	 */
	setProperty(kIOUserClientDefaultLockingKey, kOSBooleanFalse);
	setProperty(kIOUserClientDefaultLockingSetPropertiesKey, kOSBooleanFalse);
	setProperty(kIOUserClientDefaultLockingSingleThreadExternalMethodKey, kOSBooleanFalse);
	return true;
}

BeringiaGPURing *
AGXDeviceUserClient::take(void)
{
	BeringiaGPURing *ring;

	IOLockLock(fLock);
	ring = fRing;
	if (ring) {
		OSIncrementAtomic(&ring->refs);
	}
	IOLockUnlock(fLock);
	return ring;
}

static IOReturn
openError(long result)
{
	switch (-result) {
	case kLinuxENOSYS:
		return kIOReturnUnsupported;
	case kLinuxENODEV:
		return kIOReturnNotAttached;
	case kLinuxENOMEM:
	case kLinuxENOSPC:
	case kLinuxEBUSY:
		return kIOReturnNoResources;
	case kLinuxEINVAL:
		return kIOReturnBadArgument;
	default:
		return kIOReturnError;
	}
}

/*
 * A ring of `want` data bytes registered with the host (GPU_OPEN with `flags`): a process's (flags 0), the display
 * pipe's (BERINGIA_GPU_OPEN_DISPLAY) or the capture agent's (BERINGIA_GPU_OPEN_CAPTURE). On success *out has one
 * reference, the caller's.
 */
static IOReturn
ringOpen(UInt64 want, unsigned flags, BeringiaGPURing **out)
{
	BeringiaGPURing *ring;
	IOByteCount length = 0;
	unsigned slot;
	long result;

	*out = NULL;
	if (!gHostCall) {
		if (!gNoHostLogged) {
			gNoHostLogged = true;
			IOLog("AGXDeviceUserClient: no %s boot argument: no remote device\n", BERINGIA_HOSTCALL_BOOT_ARG);
		}
		return kIOReturnUnsupported;
	}
	if (!want) {
		want = kDataDefault;
	}
	if (want < kDataMin || want > kDataMax || (want & (want - 1))) {
		return kIOReturnBadArgument;
	}
	if (!gRemote) {
		/* a kick of no ring: -ENOSYS from a loader without the calls, -EINVAL from one with them */
		gRemote = hostCall(gHostCall, BERINGIA_CALL_GPU_KICK, 0xffffffffu, 0) == -kLinuxENOSYS ? -1 : 1;
		if (gRemote < 0) {
			IOLog("AGXDeviceUserClient: the host has no remote device (calls 39-41 answer -ENOSYS); processes use the CPU device\n");
		}
	}
	if (gRemote < 0) {
		return kIOReturnUnsupported;
	}

	ring = static_cast<BeringiaGPURing *>(IOMallocZero(sizeof(*ring)));
	if (!ring) {
		return kIOReturnNoMemory;
	}
	IOLockLock(gLock);
	for (slot = 0; slot < kMaxRings && gSlots[slot].used; slot++) {
	}
	if (slot < kMaxRings) {
		gSlots[slot].used = true;
		gSlots[slot].sleepers = 0;
		gSlots[slot].waiting[0] = gSlots[slot].waiting[1] = 0;
		/* A reused slot must not keep the previous ring's task or id: the display ring is not the open() path and
		 * never sets them, and beringiaGPURingOfTask() compares the task (possibly freed and reused by then). */
		gSlots[slot].task = NULL;
		gSlots[slot].id = 0;
	}
	IOLockUnlock(gLock);
	if (slot == kMaxRings) {
		IOFree(ring, sizeof(*ring));
		return kIOReturnNoResources;
	}
	ring->slot = slot;

	/* Contiguous memory may be short late in a run (ADR 0008's open question): a smaller ring still works. */
	for (UInt64 data = want; data >= kDataMin && !ring->mem; data /= 2) {
		ring->size = (UInt32)(kRingHeader + 2 * data);
		ring->dataSize = (UInt32)data;
		ring->mem = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
		    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIOMemoryKernelUserShared |
		    (IOOptionBits)kIODirectionOutIn, ring->size, ~(mach_vm_address_t)0);
		if (ring->mem) {
			ring->pa = ring->mem->getPhysicalSegment(0, &length, kIOMemoryMapperNone);
			if (!ring->pa || (ring->pa & 4095) || length < ring->size) {
				IOLog("AGXDeviceUserClient: ring of %u bytes not contiguous (pa %#llx, %llu bytes)\n", ring->size,
				    ring->pa, (unsigned long long)length);
				OSSafeReleaseNULL(ring->mem);
				break;
			}
		}
	}
	if (!ring->mem) {
		IOLog("AGXDeviceUserClient: no contiguous memory for a ring\n");
		freeRing(ring);
		return kIOReturnNoMemory;
	}
	ring->hdr = static_cast<volatile beringia_gpu_ring_hdr *>(ring->mem->getBytesNoCopy());
	bzero((void *)ring->hdr, ring->size);                   /* the data too: nothing of the memory's last user */
	bgr_init_header((void *)ring->hdr, ring->dataSize);    /* magic, version, data_size, OPEN; the rest zero */
	if (bgr_attach(&ring->guest, (void *)ring->hdr, ring->size, 1) != 0) {
		IOLog("AGXDeviceUserClient: a ring of %u bytes is not a stage 1 ring\n", ring->size);
		freeRing(ring);
		return kIOReturnInternalError;
	}

	/* the request in the kernel-only page: the process cannot change ring_pa while the host reads it */
	IOLockLock(gLock);
	bzero(gOpen, sizeof(*gOpen));
	gOpen->ring_pa = ring->pa;
	gOpen->ring_size = ring->size;
	gOpen->flags = flags;
	__atomic_store_n(stateWord(ring->slot), 0, __ATOMIC_RELAXED);     /* the host sets CLOSED when it is done */
	gOpen->state_pa = statePA(ring->slot);
	result = hostCall(gHostCall, BERINGIA_CALL_GPU_OPEN, gOpenPA, 0);
	ring->id = gOpen->id;
	IOLockUnlock(gLock);
	if (result != 0) {
		static bool enosysLogged, enodevLogged;
		bool *once = result == -kLinuxENOSYS ? &enosysLogged : result == -kLinuxENODEV ? &enodevLogged : NULL;

		/* every Metal process asks once (beringia_metal=2): the expected refusals are logged once each; the display
		 * ring's caller logs its own */
		if (!flags && (!once || !*once)) {
			if (once) {
				*once = true;
			}
			IOLog("AGXDeviceUserClient: GPU_OPEN of a %u-byte ring failed (%ld)%s\n", ring->size, result,
			    result == -kLinuxENOSYS ? ": the host has no remote device (calls 39-41); processes use the CPU device" :
			    result == -kLinuxENODEV ? ": no beringia-gpud on the host; processes use the CPU device" : "");
		}
		if (result == -kLinuxENOSYS) {
			gRemote = -1;
		}
		freeRing(ring);         /* not registered: the host does not map it */
		return openError(result);
	}
	ring->registered = true;
	ring->refs = 1;
	*out = ring;
	return kIOReturnSuccess;
}

/* GPU_CLOSE, then the ring waits on gClosing for its host to say CLOSED (the caller's reference goes) */
static void
ringClose(BeringiaGPURing *ring, const char *who)
{
	long result = hostCall(gHostCall, BERINGIA_CALL_GPU_CLOSE, ring->id, 0);

	if (result != 0) {
		ring->closeFailed = true;
		IOLog("%s: GPU_CLOSE of ring %u failed (%ld): its pages stay allocated\n", who, ring->id, result);
	}
	ring->closedAt = mach_absolute_time();
	thread_wakeup_prim((event_t)&gSlots[ring->slot], FALSE, THREAD_AWAKENED);
	IOLockLock(gLock);
	ring->next = gClosing;
	gClosing = ring;
	IOLockUnlock(gLock);
	dropRing(ring);
	thread_call_enter(gReap);
}

IOReturn
AGXDeviceUserClient::open(IOExternalMethodArguments *args)
{
	return openWithFlags(args, 0);
}

/* OPEN (flags 0) and OPEN_FLAGS (the capture agent's ring, BERINGIA_GPU_OPEN_CAPTURE) share this body. */
IOReturn
AGXDeviceUserClient::openWithFlags(IOExternalMethodArguments *args, UInt64 flags)
{
	BeringiaGPURing *ring;
	IOReturn ret;

	/* fLock across the whole open: one ring per connection, even with two OPENs at once */
	IOLockLock(fLock);
	if (fRing || fClosed) {
		IOLockUnlock(fLock);
		return kIOReturnExclusiveAccess;
	}
	ret = ringOpen(args->scalarInput[0], (unsigned)flags, &ring);
	if (ret != kIOReturnSuccess) {
		IOLockUnlock(fLock);
		return ret;
	}
	fRing = ring;
	IOLockLock(gLock);
	gSlots[ring->slot].task = fTask;
	gSlots[ring->slot].id = ring->id;
	IOLockUnlock(gLock);
	IOLockUnlock(fLock);
	if (beringiaProbeOn()) {
		beringiaProbeLog("ring", ring->id, "ring %u open, %u-byte rings", ring->id, ring->dataSize);
	}

	args->scalarOutput[0] = ring->id;
	args->scalarOutput[1] = ring->dataSize;
	args->scalarOutput[2] = ring->size;
	args->scalarOutput[3] = gEvents ? BERINGIA_GPU_FLAG_EVENTS : 0;
	return kIOReturnSuccess;
}

IOReturn
AGXDeviceUserClient::kick(void)
{
	BeringiaGPURing *ring = take();
	long result;

	if (!ring) {
		return kIOReturnNotOpen;
	}
	result = hostCall(gHostCall, BERINGIA_CALL_GPU_KICK, ring->id, 0);
	dropRing(ring);
	if (result == -kLinuxENODEV) {
		return kIOReturnNotAttached;
	}
	return result ? kIOReturnError : kIOReturnSuccess;
}

/*
 * Sleep until the counter `which` moves past `seen`, the ring stops being OPEN or the client closes. The library has
 * spun before calling. While a thread sleeps, guest_sleeping has the bit of what it waits for (BGR_WAIT_DATA for rx_head,
 * BGR_WAIT_SPACE for tx_tail; bgr_sleep_begin, which issues the full barrier), then the counter gets a second look, as
 * the protocol says: the daemon rings after it publishes or consumes, so a wakeup that comes before assert_wait finds
 * the counter already moved.
 */
IOReturn
AGXDeviceUserClient::wait(uint32_t which, uint64_t seen, uint64_t timeoutUs)
{
	BeringiaGPURing *ring;
	volatile beringia_gpu_ring_hdr *hdr;
	event_t event;
	uint64_t deadline;
	IOReturn ret = kIOReturnSuccess;
	unsigned int what = which == BERINGIA_GPU_WAIT_RX ? BGR_WAIT_DATA : BGR_WAIT_SPACE;

	static_assert(BERINGIA_GPU_WAIT_RX == 0 && BERINGIA_GPU_WAIT_TX == 1, "waiting[] index");
	if (which != BERINGIA_GPU_WAIT_RX && which != BERINGIA_GPU_WAIT_TX) {
		return kIOReturnBadArgument;
	}
	ring = take();
	if (!ring) {
		return kIOReturnNotOpen;
	}
	hdr = ring->hdr;
	event = (event_t)&gSlots[ring->slot];
	if (!timeoutUs || timeoutUs > kMaxWaitUs) {
		timeoutUs = kMaxWaitUs;
	}
	if (!gEvents && timeoutUs > kPollUs) {
		timeoutUs = kPollUs;
	}
	clock_interval_to_deadline((uint32_t)timeoutUs, kMicrosecondScale, &deadline);

	IOLockLock(fLock);
	gSlots[ring->slot].sleepers = gSlots[ring->slot].sleepers + 1;
	if (gSlots[ring->slot].waiting[which]++ == 0) {
		bgr_sleep_begin(&ring->guest, what);
	}
	IOLockUnlock(fLock);

#define BERINGIA_GPU_MOVED() \
	(fClosed || hdr->state != BERINGIA_GPU_OPEN_STATE || \
	 (which == BERINGIA_GPU_WAIT_RX ? hdr->rx_head : hdr->tx_tail) != seen)
	while (!BERINGIA_GPU_MOVED()) {
		wait_result_t wr = assert_wait_deadline(event, THREAD_ABORTSAFE, deadline);

		if (wr == THREAD_WAITING) {
			if (BERINGIA_GPU_MOVED()) {
				thread_wakeup_prim(event, FALSE, THREAD_AWAKENED);     /* cancels our own wait */
			}
			wr = thread_block(THREAD_CONTINUE_NULL);
		}
		if (wr == THREAD_INTERRUPTED) {
			ret = kIOReturnAborted;
			break;
		}
		if (wr == THREAD_TIMED_OUT) {
			if (!BERINGIA_GPU_MOVED()) {
				ret = kIOReturnTimeout;
			}
			break;
		}
	}
	if (ret == kIOReturnSuccess && (fClosed || hdr->state != BERINGIA_GPU_OPEN_STATE)) {
		ret = kIOReturnNotAttached;
	}
#undef BERINGIA_GPU_MOVED

	IOLockLock(fLock);
	if (--gSlots[ring->slot].waiting[which] == 0) {
		bgr_sleep_end(&ring->guest, what);
	}
	gSlots[ring->slot].sleepers = gSlots[ring->slot].sleepers - 1;
	IOLockUnlock(fLock);
	dropRing(ring);
	return ret;
}

/* Discovery: one external method call, its shape and the first bytes of an inline structure */
static void
probeMethod(UInt32 type, uint32_t selector, const IOExternalMethodArguments *args)
{
	char scalars[96] = "", bytes[100] = "";
	size_t n = 0;

	for (uint32_t i = 0; i < args->scalarInputCount && i < 4 && n < sizeof(scalars); i++) {
		n += (size_t)snprintf(scalars + n, sizeof(scalars) - n, "%s%#llx", i ? "," : "",
		    (unsigned long long)args->scalarInput[i]);
	}
	n = 0;
	if (args->structureInput) {
		const UInt8 *b = static_cast<const UInt8 *>(args->structureInput);

		for (uint32_t i = 0; i < args->structureInputSize && i < 32 && n < sizeof(bytes); i++) {
			n += (size_t)snprintf(bytes + n, sizeof(bytes) - n, "%02x", b[i]);
		}
	}
	beringiaProbeLog("method", ((UInt64)type << 32) | selector,
	    "type %#x selector %u scalars in %u [%s] out %u, struct in %u%s (desc %llu) out %u (desc %llu)%s [%s]",
	    (unsigned)type, selector, args->scalarInputCount, scalars, args->scalarOutputCount, args->structureInputSize,
	    args->structureInput ? "" : " (none)",
	    (unsigned long long)(args->structureInputDescriptor ? args->structureInputDescriptor->getLength() : 0),
	    args->structureOutputSize,
	    (unsigned long long)(args->structureOutputDescriptor ? args->structureOutputDescriptor->getLength() : 0),
	    args->asyncWakePort ? " async" : "", bytes);
}

IOReturn
AGXDeviceUserClient::externalMethod(uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	(void)dispatch;
	(void)target;
	(void)reference;
	if (beringiaProbeOn()) {
		probeMethod(fType, selector, args);
	}
	if (fProbe) {
		return kIOReturnUnsupported;
	}
	switch (selector) {
	case BERINGIA_GPU_METHOD_OPEN:
		if (args->scalarInputCount != 1 || args->scalarOutputCount != 4) {
			return kIOReturnBadArgument;
		}
		return open(args);
	case BERINGIA_GPU_METHOD_OPEN_FLAGS:
		/* the capture agent's ring: no other flag is a process's to ask for here (0 is OPEN) */
		if (args->scalarInputCount != 2 || args->scalarOutputCount != 4 ||
		    args->scalarInput[1] != BERINGIA_GPU_OPEN_CAPTURE) {
			return kIOReturnBadArgument;
		}
		return openWithFlags(args, args->scalarInput[1]);
	case BERINGIA_GPU_METHOD_KICK:
		if (args->scalarInputCount != 0) {
			return kIOReturnBadArgument;
		}
		return kick();
	case BERINGIA_GPU_METHOD_WAIT:
		if (args->scalarInputCount != 3) {
			return kIOReturnBadArgument;
		}
		return wait((uint32_t)args->scalarInput[0], args->scalarInput[1], args->scalarInput[2]);
	default:
		return kIOReturnUnsupported;
	}
}

IOReturn
AGXDeviceUserClient::clientMemoryForType(UInt32 type, IOOptionBits *options, IOMemoryDescriptor **memory)
{
	IOReturn ret = kIOReturnNotReady;

	if (beringiaProbeOn()) {
		beringiaProbeLog("memory", ((UInt64)fType << 32) | type, "type %#x memory type %u", (unsigned)fType,
		    (unsigned)type);
	}
	if (fProbe || type != BERINGIA_GPU_MEMORY_RING) {
		return fProbe ? kIOReturnUnsupported : kIOReturnBadArgument;
	}
	IOLockLock(fLock);
	if (fRing) {
		fRing->mem->retain();   /* IOKit releases it once mapped */
		*memory = fRing->mem;
		*options = 0;
		ret = kIOReturnSuccess;
	}
	IOLockUnlock(fLock);
	return ret;
}

/* GPU_CLOSE, then the ring waits on gClosing for its host to say CLOSED; sleepers wake and see fClosed. */
void
AGXDeviceUserClient::closeRing(void)
{
	BeringiaGPURing *ring;

	IOLockLock(fLock);
	fClosed = true;
	ring = fRing;
	fRing = NULL;
	IOLockUnlock(fLock);
	if (ring) {
		IOLockLock(gLock);
		gSlots[ring->slot].task = NULL;
		IOLockUnlock(gLock);
		ringClose(ring, "AGXDeviceUserClient");     /* the client's own reference */
	}
}

IOReturn
AGXDeviceUserClient::registerNotificationPort(mach_port_t port, UInt32 type, io_user_reference_t refCon)
{
	if (beringiaProbeOn()) {
		beringiaProbeLog("notification-port", ((UInt64)fType << 32) | type, "type %#x notification type %u refcon %#llx",
		    (unsigned)fType, (unsigned)type, (unsigned long long)refCon);
	}
	return fProbe ? kIOReturnUnsupported : IOUserClient::registerNotificationPort(port, type, refCon);
}

IOReturn
AGXDeviceUserClient::registerNotificationPort(mach_port_t port, UInt32 type, UInt32 refCon)
{
	if (beringiaProbeOn()) {
		beringiaProbeLog("notification-port", ((UInt64)fType << 32) | type, "type %#x notification type %u refcon %#x (32)",
		    (unsigned)fType, (unsigned)type, (unsigned)refCon);
	}
	return fProbe ? kIOReturnUnsupported : IOUserClient::registerNotificationPort(port, type, refCon);
}

IOReturn
AGXDeviceUserClient::connectClient(IOUserClient *client)
{
	if (beringiaProbeOn()) {
		beringiaProbeLog("connect-client", ((UInt64)fType << 32), "type %#x with a %s", (unsigned)fType,
		    client ? client->getMetaClass()->getClassName() : "null");
	}
	return fProbe ? kIOReturnUnsupported : IOUserClient::connectClient(client);
}

IOReturn
AGXDeviceUserClient::setProperties(OSObject *properties)
{
	if (beringiaProbeOn()) {
		char keys[256];

		beringiaProbeKeys(properties, keys, sizeof(keys));
		beringiaProbeLog("client-set-properties", beringiaProbeHash(keys), "type %#x %s", (unsigned)fType, keys);
	}
	return fProbe ? kIOReturnUnsupported : IOUserClient::setProperties(properties);
}

IOReturn
AGXDeviceUserClient::clientClose(void)
{
	closeRing();
	terminate();
	return kIOReturnSuccess;
}

void
AGXDeviceUserClient::free(void)
{
	if (fLock) {
		closeRing();            /* a client freed without a close (it does not happen through IOKit) */
		IOLockFree(fLock);
		fLock = NULL;
	}
	IOUserClient::free();
}

/*
 * An AGXDeviceUserClient for an open of `provider` that is not BeringiaMetalAccelerator (IOService::newUserClient makes
 * one there from IOUserClientClass): the display's BeringiaAccelerator, whose own newUserClient serves IOAccelerator
 * Family 2's types and hands the ring's type (and, for discovery, others) to this.
 */
IOReturn
beringiaGPUNewUserClient(IOService *provider, task_t owningTask, void *securityID, UInt32 type,
    OSDictionary *properties, IOUserClient **handler)
{
	AGXDeviceUserClient *client = OSTypeAlloc(AGXDeviceUserClient);

	if (!client) {
		return kIOReturnNoMemory;
	}
	/* the 4-argument initWithTask, as IOService::newUserClient calls it: it takes the properties and calls ours */
	if (!static_cast<IOUserClient *>(client)->initWithTask(owningTask, securityID, type, properties)) {
		client->release();
		return kIOReturnBadArgument;
	}
	if (!client->attach(provider)) {
		client->release();
		return kIOReturnUnsupported;
	}
	if (!client->start(provider)) {
		client->detach(provider);
		client->release();
		return kIOReturnUnsupported;
	}
	*handler = client;
	return kIOReturnSuccess;
}

/*
 * The display ring (ADR 0008, stage 3, draft; native/include/beringia/display.h): the kernel's own ring to beringia-gpud, opened
 * by the first present that asks for it (beringia_present). The display pipe calls in from its transaction path, one
 * at a time; gDisplayLock is for the stop. Nothing here waits: a full ring drops the message and the caller copies the
 * pixels into the framebuffer as before.
 */
/* BGR_DATA_MIN (ring.h: 64 KiB, the smallest data_size T1 allows; ADR 0008 stage 3's "one ring of its own (64 KiB
 * data areas)"). A PRESENT is 96 bytes (24-byte header + 72-byte payload) and an answer 40 (16 + 24): ample. */
enum { kDisplayData = BGR_DATA_MIN };

static UInt64 gDisplaySeq;
static struct {
	UInt64 sent, full, shown, unknown, dropped, answers;
	UInt64 lastSeq, lastHostNs;
} gDisplayStats;
static UInt8 gAns[sizeof(bgr_display_ans) + 64];   /* an answer as far as it has come */
static UInt32 gAnsGot, gAnsWant;

/*
 * The answers there are now: counted, nothing else (presents are paced by the VBL, not by them). The wire is
 * display.h's: proto.h's 16-byte xr_ans with len at offset 8, then len payload bytes, 8-byte aligned (bgr_read
 * skips ring.h's padding). The daemon writes them in PRESENT order (display_answer() as it drains); this only
 * counts them, it does not wait.
 */
static void
displayDrain(BeringiaGPURing *ring)
{
	struct bgr *r = &ring->guest;

	for (;;) {
		UInt32 want = gAnsWant ? gAnsWant : (UInt32)sizeof(bgr_display_ans);
		size_t n = bgr_read(r, gAns + gAnsGot, want - gAnsGot);

		gAnsGot += (UInt32)n;
		if (gAnsGot < want) {
			break;
		}
		if (!gAnsWant) {
			const bgr_display_ans *a = reinterpret_cast<const bgr_display_ans *>(gAns);

			/* a payload of another size (a later version) is read as far as this one knows it and skipped */
			gAnsWant = (UInt32)sizeof(bgr_display_ans) + (UInt32)(a->len < 64 ? a->len : 64);
			if (a->len > 64) {
				IOLog("BeringiaDisplayPipe: the display ring's answer has %llu bytes: the ring is not used any more\n",
				    (unsigned long long)a->len);
				gDisplayState = -1;
				break;
			}
			if (gAnsWant > gAnsGot) {
				continue;
			}
		}
		const bgr_display_ans *a = reinterpret_cast<const bgr_display_ans *>(gAns);
		gDisplayStats.answers++;
		/* T13 SHOWN probe: the counters came out "answers 21, shown 0, unknown 0, dropped 0", which
		 * means the parse below never ran.  Log the first answer that misses its op/size test so the
		 * reason (misaligned read, foreign op, short payload) is visible. */
		if (a->op != BGR_DISPLAY_PRESENT || a->len < sizeof(bgr_display_presented)) {
			static bool loggedOddAnswer;

			if (!loggedOddAnswer) {
				loggedOddAnswer = true;
				IOLog("BeringiaDisplayPipe: display answer not parsed: op=%#x status=%u len=%llu (answers %llu)\n",
				    a->op, a->status, (unsigned long long)a->len, (unsigned long long)gDisplayStats.answers);
			}
		}
		if (a->op == BGR_DISPLAY_PRESENT && a->len >= sizeof(bgr_display_presented)) {
			const bgr_display_presented *p = reinterpret_cast<const bgr_display_presented *>(gAns + sizeof(*a));

			gDisplayStats.lastSeq = p->seq;
			gDisplayStats.lastHostNs = p->host_ns;
			switch (a->status) {
			case BGR_DISPLAY_SHOWN:
				gDisplayStats.shown++;
				break;
			case BGR_DISPLAY_UNKNOWN:
				gDisplayStats.unknown++;
				break;
			default:
				gDisplayStats.dropped++;
				break;
			}
		}
		gAnsGot = gAnsWant = 0;
	}
	if (bgr_consumed(r)) {
		hostCall(gHostCall, BERINGIA_CALL_GPU_KICK, ring->id, 0);
	}
}

bool
beringiaGPUDisplayPresent(bgr_display_present *present)
{
	struct {
		bgr_display_hdr h;
		bgr_display_present p;
	} m;
	BeringiaGPURing *ring;
	bool sent = false;

	/* display.h: 24-byte guest-to-host header (proto.h xr_hdr) with len at offset 8 = 72, then the 72-byte payload;
	 * 96 is a multiple of 8, so ring.h writes no padding. It never waits (the daemon answers in order and never
	 * rings this ring); a full ring drops the PRESENT and the pipe copies instead. */
	static_assert(sizeof(m) % 8 == 0, "a present needs no padding");
	if (!gLock || !gDisplayLock) {
		return false;
	}
	IOLockLock(gDisplayLock);
	if (gDisplayState == 0) {
		IOReturn ret = ringOpen(kDisplayData, BERINGIA_GPU_OPEN_DISPLAY, &ring);

		gDisplayState = ret == kIOReturnSuccess ? 1 : -1;
		if (ret == kIOReturnSuccess) {
			gDisplay = ring;
			IOLog("BeringiaDisplayPipe: display ring %u open: presents go to beringia-gpud by IOSurface id\n", ring->id);
		} else {
			IOLog("BeringiaDisplayPipe: no display ring (%#x%s): presents are copied into the framebuffer\n", ret,
			    ret == kIOReturnBadArgument ? ", the host does not take BERINGIA_GPU_OPEN_DISPLAY" : "");
		}
	}
	ring = gDisplay;
	if (gDisplayState == 1 && ring) {
		if (ring->guest.broken || bgr_state(&ring->guest) != BERINGIA_GPU_OPEN_STATE) {
			IOLog("BeringiaDisplayPipe: the display ring is %s: presents are copied into the framebuffer\n",
			    ring->guest.broken ? "broken" : "no longer open");
			gDisplayState = -1;
		} else {
			displayDrain(ring);
		}
	}
	if (gDisplayState == 1 && ring) {
		if (bgr_room(&ring->guest) < sizeof(m) || !bgr_frame_boundary(&ring->guest.wr)) {
			gDisplayStats.full++;
		} else {
			bzero(&m, sizeof(m));
			m.h.op = BGR_DISPLAY_PRESENT;
			m.h.version = BGR_DISPLAY_VERSION;
			m.h.len = sizeof(m.p);
			m.h.seq = ++gDisplaySeq;
			m.p = *present;
			bgr_write(&ring->guest, &m, sizeof(m));
			if (bgr_publish(&ring->guest)) {
				hostCall(gHostCall, BERINGIA_CALL_GPU_KICK, ring->id, 0);
			}
			gDisplayStats.sent++;
			sent = true;
		}
	}
	if (gDisplayState < 0 && gDisplay) {
		ring = gDisplay;
		gDisplay = NULL;
		ringClose(ring, "BeringiaDisplayPipe");
	}
	IOLockUnlock(gDisplayLock);
	return sent;
}

/*
 * The device ring a task has open (the first found), or BGR_DISPLAY_RING_NONE: which process's images a PRESENT
 * names. The sentinel cannot be 0: ring ids are the host's slots and start at 0 (native/linux/host/gpu.c:150), so 0 is a real
 * ring. display.h carries BGR_DISPLAY_RING_NONE for this.
 */
UInt32
beringiaGPURingOfTask(task_t task)
{
	UInt32 id = BGR_DISPLAY_RING_NONE;

	if (!gLock || !task) {
		return BGR_DISPLAY_RING_NONE;
	}
	IOLockLock(gLock);
	for (unsigned i = 0; i < kMaxRings && id == BGR_DISPLAY_RING_NONE; i++) {
		if (gSlots[i].used && gSlots[i].task == task) {
			id = gSlots[i].id;
		}
	}
	IOLockUnlock(gLock);
	return id;
}

/* One line about the display ring for the pipe's periodic log; empty when it was never asked for */
void
beringiaGPUDisplayDescribe(char *buf, size_t size)
{
	buf[0] = 0;
	if (!gDisplayLock || !gDisplayState) {
		return;
	}
	IOLockLock(gDisplayLock);
	snprintf(buf, size, "display ring %s: %llu sent, %llu not sent (full), %llu answers: %llu shown, %llu unknown "
	    "surfaces, %llu dropped",
	    gDisplayState > 0 ? "open" : "off", gDisplayStats.sent, gDisplayStats.full, gDisplayStats.answers,
	    gDisplayStats.shown, gDisplayStats.unknown, gDisplayStats.dropped);
	IOLockUnlock(gDisplayLock);
}
