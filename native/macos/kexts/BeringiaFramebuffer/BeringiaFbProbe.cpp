// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaFbProbe.cpp - kernel-side observation point for CoreDisplay's on-line decision.
 *
 * Off unless beringia_fbprobe=1. See BeringiaFbProbe.h for the why. The facts this file relies on:
 *
 *  - IOFramebuffer::newUserClient (IOGraphicsFamily 0x1014c) allocates
 *    IOFramebufferUserClient::withTask(task) itself for type 0 (IOFramebuffer::newUserClient
 *    0x1014c, down the param_3 == 0 branch), calls
 *    IOUserClient::attach/start and returns the started object through *handler.
 *    IOFramebufferUserClient::start stores the IOFramebuffer at +0xd8 (dumped:
 *    IOFramebufferUserClient__start.c, 0x23f66: movq %rax,0xd8(%rbx)), and getService() returns it
 *    (0x2410e: movq 0xd8(%rdi),%rax).
 *  - KDK 25A353 x86_64, IOGraphicsFamily.kext/IOGraphicsFamily (file offsets):
 *    __ZTV23IOFramebufferUserClient = 0x373c0 and the next __ZTV symbol
 *    (__ZTVN23IOFramebufferUserClient9MetaClassE) = 0x37d38, so the address point
 *    (vptr = __ZTV+0x10 = 0x373d0) has (0x37d38-0x373d0)/8 = 0x968/8 = 301 entries.
 *    externalMethod (0x242ca) is at 0x37c20 = address point +0x850, slot 266.
 *    Commands (llvm tools in /usr/lib/llvm-21/bin):
 *      llvm-nm --arch=x86_64 -m IOGraphicsFamily | grep -E 'ZTV(23|N23)IOFramebufferUserClient'
 *      llvm-objdump --macho --arch=x86_64 -s --section=__DATA,__const IOGraphicsFamily \
 *        | grep '^0000000000037c20'
 *    withTask (0x23ec8) allocates a 0xf0-byte object and stores vptr 0x373d0
 *    (PTR__IOFramebufferUserClient_000373d0), so a type-0 client from this path is exactly
 *    IOFramebufferUserClient; it cannot be a subclass with a different-length table.  The
 *    interposer still checks the class name exactly before copying 301 entries, so a subclass or
 *    an unexpected class is skipped rather than read past a shorter vtable.
 *  - IOFramebufferUserClient::externalMethod (0x242ca) dispatch: selector in ESI, 22 entries at
 *    0x37e20 (24 bytes each), entry 0 = IOFramebuffer::extCreateSharedCursor (0xd002) with
 *    {scalarIn=3, structIn=0, scalarOut=0, structOut=0}. The three scalars are CoreDisplay
 *    IOFBCreateSharedCursor's args 2..4 (version/mode word, size, size); the connection handle is
 *    arg 1 and is the Mach port, not a scalar.
 *  - IOFramebuffer::extCreateSharedCursor reads args->scalarInput[0..2] and calls
 *    IOFramebuffer::createSharedCursor(fb, a, b, c); it touches no display state. So selector 0 is
 *    *after* the on-line decision, which CoreDisplay makes in userland in IOFBUpdateConnectState
 *    before issuing any pass-2 / selector-0 call. The only kernel-visible trace of that decision is
 *    the external methods that precede selector 0 on the same client: pass 2 (mode queries) runs
 *    only when IOFBConnect+0x9c bit 0 is set.
 */
#include "BeringiaFbProbe.h"

#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOUserClient.h>
#include <IOKit/IORegistryEntry.h>
#include <IOKit/IOService.h>
#include <libkern/OSAtomic.h>
#include <libkern/libkern.h>
#include <libkern/c++/OSMetaClass.h>
#include <libkern/c++/OSNumber.h>
#include <libkern/c++/OSIterator.h>
#include <mach/mach_time.h>
#include <pexpert/pexpert.h>
#include <kern/task.h>
#include <sys/proc.h>

/* IOFramebufferUserClient's externalMethod in the 25A353 IOGraphicsFamily vtable:
 * 0x37c20 = address point +0x850, slot 266 (see the file comment for the measurement commands). */
static const unsigned kFbExternalMethodSlot = 0x850 / sizeof(void *);
/* Address point 0x373d0 .. next __ZTV symbol 0x37d38: 0x968/8 = 301 entries (measured). */
static const unsigned kFbVtableQwords = 0x968 / sizeof(void *);
static_assert(kFbExternalMethodSlot < kFbVtableQwords,
    "IOFramebufferUserClient externalMethod slot must be inside the measured vtable");
/* One type-0 client per framebuffer (IOFramebuffer::newUserClient checks fb+0x188), a few fbs. */
static const unsigned kFbMaxClients = 4;
static const unsigned kFbMaxFbs = 8;

typedef IOReturn (*FbExternalMethod)(IOUserClient *client, uint32_t selector,
    IOExternalMethodArguments *args, IOExternalMethodDispatch *dispatch, OSObject *target, void *reference);

struct FbProbeClient {
	IOUserClient *client;
	void         *original;
	UInt32        before;     /* external methods seen before the first selector 0 */
	UInt32        sel0;       /* selector-0 calls seen */
	UInt32        lastSel;
};

struct FbProbeCount {
	UInt64 id;
	UInt32 sel0;
};

static void *gFbVtables[kFbMaxClients][kFbVtableQwords];
static FbProbeClient gFbClients[kFbMaxClients];
static FbProbeCount gFbCounts[kFbMaxFbs];
static IOLock *gFbLock;
static SInt32 gFbOn = -1;
static SInt32 gFbSeq;

static IOReturn
beringiaFbExternalMethod(IOUserClient *client, uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference);

bool
beringiaFbProbeOn(void)
{
	if (gFbOn < 0) {
		UInt32 v = 0;

		gFbOn = (PE_parse_boot_argn("beringia_fbprobe", &v, sizeof(v)) && v != 0) ? 1 : 0;
		if (gFbOn) {
			IOLog("BeringiaFbProbe: on (beringia_fbprobe=1)\n");
		}
	}
	return gFbOn == 1;
}

static void
beringiaFbLockInit(void)
{
	if (gFbLock == NULL) {
		gFbLock = IOLockAlloc();
	}
}

/* Same class-hierarchy test as BeringiaFramebuffer.cpp's beringiaFBOwnsDisplay. */
static bool
beringiaFbIsDisplay(IORegistryEntry *entry)
{
	for (const OSMetaClass *mc = entry ? entry->getMetaClass() : NULL; mc; mc = mc->getSuperClass()) {
		if (strcmp(mc->getClassName(), "IODisplay") == 0) {
			return true;
		}
	}
	return false;
}

/*
 * The two-level walk IODisplayForFramebuffer does without the recursive option: children of the
 * service, then their children. The IODisplay is grandchild of the IOFramebuffer via
 * IODisplayConnect. Returns the count and the first display for the log line.
 */
static unsigned
beringiaFbScan(IORegistryEntry *root, IORegistryEntry **first)
{
	OSIterator *outer;
	IORegistryEntry *child;
	unsigned n = 0;

	*first = NULL;
	if (!root) {
		return 0;
	}
	outer = root->getChildIterator(gIOServicePlane);
	if (!outer) {
		return 0;
	}
	while ((child = OSDynamicCast(IORegistryEntry, outer->getNextObject())) != NULL) {
		OSIterator *inner;

		if (beringiaFbIsDisplay(child)) {
			if (!*first) {
				*first = child;
			}
			n++;
		}
		inner = child->getChildIterator(gIOServicePlane);
		if (inner) {
			IORegistryEntry *e;

			while ((e = OSDynamicCast(IORegistryEntry, inner->getNextObject())) != NULL) {
				if (beringiaFbIsDisplay(e)) {
					if (!*first) {
						*first = e;
					}
					n++;
				}
			}
			OSSafeReleaseNULL(inner);
		}
	}
	OSSafeReleaseNULL(outer);
	return n;
}

unsigned
beringiaFbProbeCountDisplays(IORegistryEntry *root)
{
	IORegistryEntry *first;

	return beringiaFbScan(root, &first);
}

void
beringiaFbProbeDisplayAttached(IOService *display)
{
	if (!beringiaFbProbeOn() || !display) {
		return;
	}
	IOLog("BeringiaFbProbe: display attach %p %s provider %p t %llu\n",
	    display, display->getName(), display->getProvider(), mach_absolute_time());
}

void
beringiaFbProbeOpenState(const char *when, IOService *fb)
{
	IORegistryEntry *first;
	unsigned n;

	if (!beringiaFbProbeOn() || !fb) {
		return;
	}
	n = beringiaFbScan(fb, &first);
	IOLog("BeringiaFbProbe: open %s fb %p/%#llx displays %u%s%p t %llu\n",
	    when ? when : "?", fb, fb->getRegistryEntryID(), n, first ? " first " : "",
	    first, mach_absolute_time());
}

static unsigned
beringiaFbBumpCount(UInt64 id)
{
	unsigned n = 0;

	if (gFbLock) {
		IOLockLock(gFbLock);
	}
	for (unsigned i = 0; i < kFbMaxFbs; i++) {
		if (gFbCounts[i].id == id) {
			n = ++gFbCounts[i].sel0;
			break;
		}
		if (gFbCounts[i].id == 0) {
			gFbCounts[i].id = id;
			n = ++gFbCounts[i].sel0;
			break;
		}
	}
	if (gFbLock) {
		IOLockUnlock(gFbLock);
	}
	return n;
}

static FbProbeClient *
beringiaFbClientFor(IOUserClient *client)
{
	for (unsigned i = 0; i < kFbMaxClients; i++) {
		if (gFbClients[i].client == client) {
			return &gFbClients[i];
		}
	}
	return NULL;
}

static void
beringiaFbLogSel0(IOUserClient *client, FbProbeClient *pc, IOExternalMethodArguments *args,
    IOReturn ret)
{
	IOService *svc = *(IOService *volatile *)((UInt8 *)client + 0xd8);
	IORegistryEntry *first = NULL;
	OSNumber *depID = NULL, *depIdx = NULL;
	UInt64 id = 0, dID = 0, dIdx = 0;
	UInt64 in[3] = { 0, 0, 0 };
	unsigned n = 0, displays = 0;
	UInt32 inCount = 0;
	char proc[32] = "kernel";
	int pid = 0;

	if (svc) {
		id = svc->getRegistryEntryID();
		n = beringiaFbBumpCount(id);
		displays = beringiaFbScan(svc, &first);
		depID = OSDynamicCast(OSNumber, svc->getProperty("IOFBDependentID"));
		depIdx = OSDynamicCast(OSNumber, svc->getProperty("IOFBDependentIndex"));
		if (depID) {
			dID = depID->unsigned64BitValue();
		}
		if (depIdx) {
			dIdx = depIdx->unsigned64BitValue();
		}
	}
	if (args && args->scalarInput && args->scalarInputCount >= 3) {
		inCount = args->scalarInputCount;
		in[0] = args->scalarInput[0];
		in[1] = args->scalarInput[1];
		in[2] = args->scalarInput[2];
	} else if (args) {
		inCount = args->scalarInputCount;
	}
	if (current_task() != kernel_task) {
		proc_selfname(proc, sizeof(proc));
		pid = proc_selfpid();
	}
	IOLog("BeringiaFbProbe: sel0 #%u client %p fb %p svc %#llx (%s) depID %#llx depIdx %llu "
	    "displays %u%s%p before %u prev %u in %u [%#llx %#llx %#llx] proc %d %s t %llu -> %#x\n",
	    n, client, svc, id, svc ? svc->getMetaClass()->getClassName() : "none", dID, dIdx,
	    displays, first ? " first " : "", first, pc->before, pc->lastSel, inCount,
	    in[0], in[1], in[2], pid, proc, mach_absolute_time(), ret);
}

static IOReturn
beringiaFbExternalMethod(IOUserClient *client, uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	FbProbeClient *pc = beringiaFbClientFor(client);
	FbExternalMethod original = pc ? (FbExternalMethod)pc->original : NULL;
	IOReturn ret;

	if (pc) {
		if (pc->sel0 == 0 && selector != 0) {
			pc->before++;
		}
		pc->lastSel = selector;
	}
	ret = original ? original(client, selector, args, dispatch, target, reference) : kIOReturnUnsupported;
	if (pc && selector == 0) {
		pc->sel0++;
		beringiaFbLogSel0(client, pc, args, ret);
	} else if (selector != 0) {
		/* A first line per selector is enough; pass 2 fires 2/3/4/5 only when online. */
		static volatile SInt32 seen[32];
		UInt32 s = selector < 32 ? selector : 31;
		SInt32 k = OSIncrementAtomic(&seen[s]) + 1;

		if (k <= 2) {
			IOLog("BeringiaFbProbe: ext sel %u #%d in %u/%u out %u/%u t %llu -> %#x\n",
			    (unsigned)selector, (int)k,
			    args ? (unsigned)args->scalarInputCount : 0,
			    args ? (unsigned)args->structureInputSize : 0,
			    args ? (unsigned)args->scalarOutputCount : 0,
			    args ? (unsigned)args->structureOutputSize : 0,
			    mach_absolute_time(), ret);
		}
	}
	return ret;
}

void
beringiaFbProbeOpen(UInt32 type, IOReturn ret, IOUserClient *client)
{
	const char *cls;
	void **vptr;
	void *original;
	SInt32 slot;
	FbProbeClient *pc;
	unsigned i;

	if (!beringiaFbProbeOn() || ret != kIOReturnSuccess || !client || type != 0) {
		return;
	}
	/*
	 * kFbVtableQwords is the measured IOFramebufferUserClient address-point length (301 in KDK
	 * 25A353).  IOFramebuffer::newUserClient allocates exactly IOFramebufferUserClient for type 0,
	 * but check the class anyway: copying kFbVtableQwords qwords out of a different (possibly
	 * shorter) vtable would read past it and then install a truncated table whose later slots are
	 * zero.  A subclass or an unexpected class is skipped, not wrapped.
	 */
	cls = client->getMetaClass() ? client->getMetaClass()->getClassName() : NULL;
	if (!cls || strcmp(cls, "IOFramebufferUserClient") != 0) {
		static volatile SInt32 once;

		if (OSIncrementAtomic(&once) == 0) {
			IOLog("BeringiaFbProbe: type-0 open returned a %s, not IOFramebufferUserClient; not wrapped\n",
			    cls ? cls : "(null class)");
		}
		return;
	}
	vptr = *(void ***)client;
	if (!vptr) {
		return;
	}
	for (i = 0; i < kFbMaxClients; i++) {
		if (vptr == gFbVtables[i]) {
			return;     /* already wrapped: never copy our thunk back as the original */
		}
	}
	original = vptr[kFbExternalMethodSlot];
	if (!original) {
		static volatile SInt32 once;

		if (OSIncrementAtomic(&once) == 0) {
			IOLog("BeringiaFbProbe: %p slot %u (+0x%x) is null; not wrapped\n", client,
			    kFbExternalMethodSlot, (unsigned)(kFbExternalMethodSlot * sizeof(void *)));
		}
		return;
	}
	beringiaFbLockInit();
	/* OSIncrementAtomic returns the pre-increment value (the type-4 probe relies on the same): the first
	 * client gets 0.  The previous "- 1" made the first call slot -1 and lost every client. */
	slot = OSIncrementAtomic(&gFbSeq);
	if (slot < 0 || (unsigned)slot >= kFbMaxClients) {
		IOLog("BeringiaFbProbe: no vtable slot for client %p\n", client);
		return;
	}
	pc = &gFbClients[slot];
	pc->client = client;
	pc->before = 0;
	pc->sel0 = 0;
	pc->lastSel = 0xffffffff;
	for (i = 0; i < kFbVtableQwords; i++) {
		gFbVtables[slot][i] = vptr[i];
	}
	pc->original = original;
	gFbVtables[slot][kFbExternalMethodSlot] = (void *)&beringiaFbExternalMethod;
	*(void ***)client = gFbVtables[slot];
	IOLog("BeringiaFbProbe: interposed client %p vptr %p orig %p\n",
	    client, gFbVtables[slot], pc->original);
}
