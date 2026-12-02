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
 * header and its sleeping word follow gpu/remote/ring.h (shared with beringia-gpud and the client library): a sleeper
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
 */
#include "BeringiaMetalAccelerator.h"

#include <IOKit/IOLib.h>
#include <IOKit/IOPlatformExpert.h>
#include <kern/clock.h>
#include <kern/sched_prim.h>
#include <kern/thread_call.h>
#include <libkern/OSAtomic.h>
#include <pexpert/pexpert.h>

#include "ring.h"

static_assert(sizeof(beringia_gpu_open) == 40, "ABI open request layout");
static_assert(sizeof(beringia_gpu_ring_hdr) <= 4096, "ABI ring header fits its page");

/* Linux errnos, as the host returns them (negated) */
enum { kLinuxENOMEM = 12, kLinuxEBUSY = 16, kLinuxENODEV = 19, kLinuxEINVAL = 22, kLinuxENOSPC = 28, kLinuxENOSYS = 38 };

enum {
	kRingHeader = BGR_HDR_PAGE,
	kDataDefault = 1u << 20,
	kDataMin = BGR_DATA_MIN,
	kDataMax = BGR_DATA_MAX,
	kMaxRings = 64,                 /* 2 MiB wired each by default: 128 MiB at most */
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
	IOLog("BeringiaMetalAccelerator: remote device user client ready (host calls %s, device events %s)\n",
	    gHostCall ? "on" : "off", gEvents ? "on" : "off: waiters poll");
	if (!gEvents) {
		IOLog("BeringiaMetalAccelerator: device event registration answered %#x\n", ret);
	}
	return true;
}

void
beringiaGPUStop(void)
{
	const OSSymbol *name;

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
	/* only the client library's opens: Metal or anything else opening the accelerator gets no ring */
	if (type != BERINGIA_GPU_CONNECT_TYPE || !gLock) {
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

IOReturn
AGXDeviceUserClient::open(IOExternalMethodArguments *args)
{
	UInt64 want = args->scalarInput[0];
	BeringiaGPURing *ring;
	IOByteCount length = 0;
	unsigned slot;
	long result;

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

	IOLockLock(fLock);
	if (fRing || fClosed) {
		IOLockUnlock(fLock);
		return kIOReturnExclusiveAccess;
	}
	ring = static_cast<BeringiaGPURing *>(IOMallocZero(sizeof(*ring)));
	if (!ring) {
		IOLockUnlock(fLock);
		return kIOReturnNoMemory;
	}
	IOLockLock(gLock);
	for (slot = 0; slot < kMaxRings && gSlots[slot].used; slot++) {
	}
	if (slot < kMaxRings) {
		gSlots[slot].used = true;
		gSlots[slot].sleepers = 0;
		gSlots[slot].waiting[0] = gSlots[slot].waiting[1] = 0;
	}
	IOLockUnlock(gLock);
	if (slot == kMaxRings) {
		IOFree(ring, sizeof(*ring));
		IOLockUnlock(fLock);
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
		IOLockUnlock(fLock);
		return kIOReturnNoMemory;
	}
	ring->hdr = static_cast<volatile beringia_gpu_ring_hdr *>(ring->mem->getBytesNoCopy());
	bzero((void *)ring->hdr, ring->size);                   /* the data too: nothing of the memory's last user */
	bgr_init_header((void *)ring->hdr, ring->dataSize);    /* magic, version, data_size, OPEN; the rest zero */
	if (bgr_attach(&ring->guest, (void *)ring->hdr, ring->size, 1) != 0) {
		IOLog("AGXDeviceUserClient: a ring of %u bytes is not a stage 1 ring\n", ring->size);
		freeRing(ring);
		IOLockUnlock(fLock);
		return kIOReturnInternalError;
	}

	/* the request in the kernel-only page: the process cannot change ring_pa while the host reads it */
	IOLockLock(gLock);
	bzero(gOpen, sizeof(*gOpen));
	gOpen->ring_pa = ring->pa;
	gOpen->ring_size = ring->size;
	__atomic_store_n(stateWord(ring->slot), 0, __ATOMIC_RELAXED);     /* the host sets CLOSED when it is done */
	gOpen->state_pa = statePA(ring->slot);
	result = hostCall(gHostCall, BERINGIA_CALL_GPU_OPEN, gOpenPA, 0);
	ring->id = gOpen->id;
	IOLockUnlock(gLock);
	if (result != 0) {
		static bool enosysLogged, enodevLogged;
		bool *once = result == -kLinuxENOSYS ? &enosysLogged : result == -kLinuxENODEV ? &enodevLogged : NULL;

		/* every Metal process asks once (beringia_metal=2): the expected refusals are logged once each */
		if (!once || !*once) {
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
		IOLockUnlock(fLock);
		return openError(result);
	}
	ring->registered = true;
	ring->refs = 1;
	fRing = ring;
	IOLockUnlock(fLock);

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

IOReturn
AGXDeviceUserClient::externalMethod(uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	(void)dispatch;
	(void)target;
	(void)reference;
	switch (selector) {
	case BERINGIA_GPU_METHOD_OPEN:
		if (args->scalarInputCount != 1 || args->scalarOutputCount != 4) {
			return kIOReturnBadArgument;
		}
		return open(args);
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

	if (type != BERINGIA_GPU_MEMORY_RING) {
		return kIOReturnBadArgument;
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
	long result;

	IOLockLock(fLock);
	fClosed = true;
	ring = fRing;
	fRing = NULL;
	IOLockUnlock(fLock);
	if (!ring) {
		return;
	}
	result = hostCall(gHostCall, BERINGIA_CALL_GPU_CLOSE, ring->id, 0);
	if (result != 0) {
		ring->closeFailed = true;
		IOLog("AGXDeviceUserClient: GPU_CLOSE of ring %u failed (%ld): its pages stay allocated\n", ring->id, result);
	}
	ring->closedAt = mach_absolute_time();
	thread_wakeup_prim((event_t)&gSlots[ring->slot], FALSE, THREAD_AWAKENED);
	IOLockLock(gLock);
	ring->next = gClosing;
	gClosing = ring;
	IOLockUnlock(gLock);
	dropRing(ring);                 /* the client's own reference */
	thread_call_enter(gReap);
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
