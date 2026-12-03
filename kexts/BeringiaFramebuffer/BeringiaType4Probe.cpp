// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaType4Probe.cpp - what CoreDisplay/IOPresentment send to the display pipe's type-4 user
 * client (see BeringiaType4Probe.h). Off unless beringia_t4probe=1.
 *
 * The wrapper is a per-instance vtable interposer, because neither of the two obvious shapes is
 * possible with what the build has:
 *   - a subclass of IOAccelDisplayPipeUserClient2 needs a declaration of the class; the KDK ships
 *     no header for it (only the binary and its exported symbols), and IOAF2's
 *     IOGraphicsAccelerator2::newUserClient (IOAF2 0x3e056, table 0x3e864 entry 4 -> 0x3e3fc)
 *     allocates IOAccelDisplayPipeUserClient2 itself, so a subclass would never be constructed;
 *   - a replacement IOUserClient in newUserClient would have to implement selectors 0 (set pipe
 *     index, with the pipe ownership check), 2 (copy capabilities), 4 (transaction begin), 8
 *     (transaction end, 0x118-byte args), 9 (transaction wait), and the gamma/copy selectors, and
 *     would replace the very object whose behaviour is being measured.
 * What is available: the class's vtable is exported (__ZTV29IOAccelDisplayPipeUserClient2, IOAF2
 * __const 0x7eab0; the object's vptr is __ZTV+0x10 = 0x7eac0) and the object's vptr is writable.
 * After IOService::newUserClient has returned the started instance, we copy that vtable and put our
 * thunk in the externalMethod slot; every call is forwarded to the original entry, which is what
 * was there before. Both clients CoreDisplay opens (IOPresentmentDisplayPipeConnect and
 * IOPresentmentInitialize) are covered; set_pipe_index and copyCapabilities are logged as well.
 *
 * Facts measured in KDK 25A353 x86_64 (IOAcceleratorFamily2.kext; addresses are x86_64 file
 * offsets).  Re-measure with the executable at
 * .../25A353/final-root/System/Library/Extensions/IOAcceleratorFamily2.kext/Contents/MacOS/
 * IOAcceleratorFamily2 (llvm-nm/llvm-objdump are under /usr/lib/llvm-21/bin):
 *   __ZTV29IOAccelDisplayPipeUserClient2 = 0x7eab0, next symbol
 *   __ZTVN29IOAccelDisplayPipeUserClient29MetaClassE = 0x7f428, so the address point
 *   (vptr = __ZTV+0x10 = 0x7eac0) has (0x7f428-0x7eac0)/8 = 0x968/8 = 301 entries
 *   (`llvm-nm --arch=x86_64 -m IOAcceleratorFamily2 | grep ZTV29IOAccelDisplayPipeUserClient2`);
 *   externalMethod = 0x50a7a at vptr+0x850, i.e. slot 266 (0x850 / sizeof(void *)):
 *   `llvm-objdump --macho --arch=x86_64 -s --section=__DATA,__const IOAcceleratorFamily2`
 *   shows 0x7f310 = 0x50a7a; the constructor (0x50590/0x506c0) stores vptr 0x7eac0;
 *   IOAccelDisplayPipeUserClient2::start (0x507b4) stores the accelerator at +0xd8, its
 *     IOAccelDisplayMachine at +0xe0, sets byte +0x190 = 1 and +0x1a4 = 0xffffffff
 *     (movq %rax,0xd8(%rbx); movq %rax,0xe0(%rbx); movb $1,0x190(%rbx);
 *     movl $0xffffffff,0x1a4(%rbx));
 *   setPipeIndex (0x50abc) stores the pipe at +0xe8 (movq %rax,0xe8(%rbx)), the index at
 *     +0x1a4, and returns *(u32 *)(accelerator + 0x178) (an accelerator id, not a pipe id);
 *   transactionBegin (0x50f20) tests byte +0x191 bit 0 (testb $1,0x191(%rbx)), refuses a
 *     second transaction (0xe00002d5), refuses with no pipe (0xe00002d9), and otherwise calls
 *     IOAccelDisplayPipe::transaction_begin (0x4b3a2), which increments the pipe's transaction
 *     id counter at +0x288 and calls newDisplayPipeTransaction (pipe vtable +0x898);
 *   transactionEnd (0x513ba) requires the in-flight flag (+0x191 bit 0), the pipe (+0xe8), and
 *     pipe->isActive (0x4a2bc, the byte at +0x298), then calls
 *     IOAccelDisplayPipe::transaction_end (0x4b6ce), which calls the pipe's beginTransaction
 *     (vtable +0x8d8);
 *   selector 8 (transaction_end) is dispatch entry 8 in sDisplayMethodDescs at 0x7e950 with
 *     structureInputSize 0x118; set_transaction_args (0x4b808) reads the plane kind at
 *     args+plane*0x40+0x18 and the two plane surface ids at args+plane*0x40+0x20/+0x24.
 * These offsets are 25A353-specific.  beringiaType4ProbeOpen only wraps an object whose class
 * name is exactly IOAccelDisplayPipeUserClient2 (the class IOGraphicsAccelerator2::newUserClient
 * allocates at 0x3e056), so it never copies a different, possibly shorter vtable.
 * The pipe's +0x288 is read in the sample line only; the client is never dereferenced there.
 */
#include "BeringiaType4Probe.h"

#include <IOKit/IOLib.h>
#include <IOKit/IOUserClient.h>
#include <libkern/OSAtomic.h>
#include <libkern/libkern.h>
#include <kern/task.h>
#include <pexpert/pexpert.h>
#include <sys/proc.h>

/* IOUserClient's externalMethod slot in the 25A353 IOAF2 vtable: vptr+0x850, qword 0x50a7a
 * at 0x7f310 (see the file comment for the nm/objdump commands). */
static const unsigned kType4ExternalMethodSlot = 0x850 / sizeof(void *);
/* Address point 0x7eac0 .. next __ZTV symbol 0x7f428: 0x968/8 = 301 entries. */
static const unsigned kType4VtableEntries = 0x968 / sizeof(void *);
static_assert(kType4ExternalMethodSlot < kType4VtableEntries,
    "Type-4 externalMethod slot must be inside the measured vtable");

/* IOAccelDisplayPipeUserClient2 ivars, as set by start/setPipeIndex (see the file comment). */
static const unsigned kClientPipe        = 0x0e8;   /* IOAccelDisplayPipe *, cleared by clientClose */
static const unsigned kClientInFlight   = 0x191;    /* bit 0: transaction_begin succeeded */
static const unsigned kClientPipeIndex  = 0x1a4;    /* 0xffffffff until set_pipe_index */
/* IOAccelDisplayPipe's transaction id counter (transaction_begin increments it). */
static const unsigned kPipeTransactionID = 0x288;

typedef IOReturn (*BeringiaType4Method)(IOUserClient *client, uint32_t selector,
    IOExternalMethodArguments *args, IOExternalMethodDispatch *dispatch, OSObject *target, void *reference);

static void *gType4Vtable[kType4VtableEntries];     /* our copy of __ZTV29...'s address point */
static void *gType4ExternalMethod;                  /* the original entry, called after logging */
static SInt32 gType4On = -1;                        /* beringia_t4probe, parsed once */
static SInt32 gType4Steal = -1;                     /* beringia_t4steal: clear a stale pipe owner */
static void *gType4Pipe;                            /* the machine's pipe 0, from the clients that bound it */
static volatile SInt32 gType4Clients;

static IOReturn
beringiaType4ExternalMethod(IOUserClient *client, uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference);

/*
 * One line per selector, at the 1st, 2nd, 3rd, 10th, 100th, ... call: enough to see what
 * CoreDisplay asks at setup (selectors 0 and 2) without flooding a run that does present
 * (selectors 4 and 8 are per frame). Sizes come from the arguments IOKit validated; the first
 * scalar is read only when scalarInputCount says it is there.
 */
static void
beringiaType4Log(IOUserClient *client, uint32_t selector, IOExternalMethodArguments *args, IOReturn ret)
{
	static const char *const names[] = {
		"set_pipe_index", "get_display_mode_scaler", "get_capabilities_data", "request_notify",
		"transaction_begin", "transaction_set_plane_gamma_table", "transaction_set_pipe_pregamma_table",
		"transaction_set_pipe_postgamma_table", "transaction_end", "transaction_wait",
		"transaction_set_pipe_precsclinearization_vid", "transaction_set_pipe_postcscgamma_vid",
		"copy_surface", "triage",
	};
	static volatile SInt32 seen[16];
	static volatile SInt32 seenOther;
	const char *what = selector < 14 ? names[selector] : "unknown";
	char name[32] = "kernel";
	UInt64 in0 = 0, out0 = 0;
	void *pipe;
	UInt32 pipeIndex, n, m;

	if (selector < 16) {
		n = OSIncrementAtomic(&seen[selector]) + 1;
	} else {
		n = OSIncrementAtomic(&seenOther) + 1;
	}
	m = n;
	while (m % 10 == 0) {
		m /= 10;
	}
	if (n > 3 && m != 1) {
		return;
	}
	if (current_task() != kernel_task) {
		proc_selfname(name, sizeof(name));
	}
	if (args && args->scalarInput && args->scalarInputCount > 0) {
		in0 = args->scalarInput[0];
	}
	if (args && args->scalarOutput && args->scalarOutputCount > 0) {
		/* set_pipe_index: accel+0x178 id (0x50abc); transaction_begin: pipe+0x288 txn id (0x4b3a2) */
		out0 = args->scalarOutput[0];
	}
	/* the object is alive here (the caller holds its user client reference): these reads are safe */
	pipe = *(void *volatile *)((UInt8 *)client + kClientPipe);
	pipeIndex = *(volatile UInt32 *)((UInt8 *)client + kClientPipeIndex);
	if (pipe) {
		gType4Pipe = pipe;      /* the steal below needs the pipe before the first 10 s sample runs */
	}
	IOLog("BeringiaType4: %s selector %u (%s) #%u: scalars in %u out %u, struct in %u out %u, in0 %#llx "
	    "out0 %#llx; client %p pipe %p index %u inflight %u -> %#x\n", name, (unsigned)selector, what, (unsigned)n,
	    args ? (unsigned)args->scalarInputCount : 0, args ? (unsigned)args->scalarOutputCount : 0,
	    args ? (unsigned)args->structureInputSize : 0, args ? (unsigned)args->structureOutputSize : 0,
	    (unsigned long long)in0, (unsigned long long)out0, client, pipe, (unsigned)pipeIndex,
	    (unsigned)(*(volatile UInt8 *)((UInt8 *)client + kClientInFlight) & 1), ret);
	/*
	 * T13: the transaction_end structure (0x118 bytes) carries the plane surface ids at 0x20 + plane*0x40 +
	 * index*4.  An empty plane set is what keeps submitTransaction from presenting (233403/t4probe), so the
	 * first three ends dump the words around plane 0/1 for the next boot.
	 */
	if (selector == 8 && n <= 3 && args && args->structureInput && args->structureInputSize >= 0x28) {
		const uint32_t *w = (const uint32_t *)args->structureInput;
		unsigned words = (unsigned)(args->structureInputSize / 4);
		unsigned lim = words < 32 ? words : 32, i;
		char buf[320];
		int off = 0;

		for (i = 0; i < lim && off < (int)sizeof(buf) - 10; i++) {
			off += snprintf(buf + off, sizeof(buf) - off, " %08x", (unsigned)w[i]);
		}
		buf[off] = 0;
		IOLog("BeringiaType4: transaction_end #%u structure %u bytes, words 0..%u:%s\n",
		    (unsigned)n, (unsigned)args->structureInputSize, lim - 1, buf);
	}
}

static bool
beringiaType4StealOn(void)
{
	if (gType4Steal < 0) {
		UInt32 v = 0;

		gType4Steal = (PE_parse_boot_argn("beringia_t4steal", &v, sizeof(v)) && v != 0) ? 1 : 0;
		if (gType4Steal) {
			IOLog("BeringiaType4: pipe-owner steal on (beringia_t4steal=1)\n");
		}
	}
	return gType4Steal == 1;
}

static IOReturn
beringiaType4ExternalMethod(IOUserClient *client, uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	BeringiaType4Method original = (BeringiaType4Method)gType4ExternalMethod;
	IOReturn ret;

	/*
	 * The third open (~2.4 s after the IOPresentment pair) is a second __DisplayPipeCreate; it gets
	 * 0xe00002c5 because the persistent client still occupies pipe+0xe8.  Whether that create is what
	 * starts the display is the point of beringia_t4steal: clear the stale owner and let it retry.
	 */
	if (selector == 0 && beringiaType4StealOn() && gType4Pipe) {
		void *owner = *(void *volatile *)((UInt8 *)gType4Pipe + kClientPipe);

		if (owner && owner != (void *)client) {
			*(void *volatile *)((UInt8 *)gType4Pipe + kClientPipe) = nullptr;
			IOLog("BeringiaType4: steal: pipe %p owner %p cleared for client %p\n",
			    gType4Pipe, owner, client);
		}
	}
	ret = original ? original(client, selector, args, dispatch, target, reference) : kIOReturnUnsupported;
	beringiaType4Log(client, selector, args, ret);
	return ret;
}

bool
beringiaType4ProbeOn(void)
{
	if (gType4On < 0) {
		UInt32 v = 0;

		gType4On = (PE_parse_boot_argn("beringia_t4probe", &v, sizeof(v)) && v != 0) ? 1 : 0;
		if (gType4On) {
			IOLog("BeringiaType4: selector logging on (beringia_t4probe=1)\n");
		}
	}
	return gType4On == 1;
}

void
beringiaType4ProbeInit(void)
{
	(void)beringiaType4ProbeOn();
}

void
beringiaType4ProbeOpen(UInt32 type, IOReturn ret, IOUserClient *client)
{
	const char *cls;
	void **vptr;
	void *original;
	UInt32 n;
	unsigned i;

	if (type != 4 || ret != kIOReturnSuccess || !client || !beringiaType4ProbeOn()) {
		return;
	}
	cls = client->getMetaClass() ? client->getMetaClass()->getClassName() : nullptr;
	if (!cls || strcmp(cls, "IOAccelDisplayPipeUserClient2") != 0) {
		static volatile SInt32 once;

		if (OSIncrementAtomic(&once) == 0) {
			IOLog("BeringiaType4: type-4 open returned a %s, not IOAccelDisplayPipeUserClient2; not wrapped\n",
			    cls ? cls : "(null class)");
		}
		return;
	}
	vptr = *(void ***)client;
	if (!vptr) {
		return;
	}
	/* A second call for an already-wrapped object must not copy our thunk back as the original. */
	if (vptr == gType4Vtable) {
		return;
	}
	/*
	 * The exact-class check above is the vtable-length guard: only the measured 301-entry
	 * IOAccelDisplayPipeUserClient2 address point is ever copied.  Refuse to install on a slot
	 * with no original (a shorter/truncated table, or an unexpected entry) instead of exposing a
	 * truncated table whose later slots are zero.
	 *
	 * Every instance is constructed with the class's real vptr, so copying it again per client is
	 * idempotent; two opens racing here write the same pointers. Set the original before the slot
	 * is replaced so a call cannot see a null thunk target.
	 */
	original = vptr[kType4ExternalMethodSlot];
	if (!original) {
		static volatile SInt32 once;

		if (OSIncrementAtomic(&once) == 0) {
			IOLog("BeringiaType4: %p slot %u (+0x%x) is null; not wrapped\n", client,
			    kType4ExternalMethodSlot, (unsigned)(kType4ExternalMethodSlot * sizeof(void *)));
		}
		return;
	}
	for (i = 0; i < kType4VtableEntries; i++) {
		gType4Vtable[i] = vptr[i];
	}
	gType4ExternalMethod = original;
	gType4Vtable[kType4ExternalMethodSlot] = (void *)&beringiaType4ExternalMethod;
	*(void ***)client = gType4Vtable;
	n = OSIncrementAtomic(&gType4Clients) + 1;
	IOLog("BeringiaType4: type-4 client #%u %p wrapped (externalMethod %p, vptr+0x%x)\n", (unsigned)n,
	    client, gType4ExternalMethod, (unsigned)(kType4ExternalMethodSlot * sizeof(void *)));
}

void
beringiaType4ProbeSample(const void *pipe)
{
	static void *last;
	void *client;

	if (!pipe || !beringiaType4ProbeOn()) {
		return;
	}
	client = *(void *volatile *)((const UInt8 *)pipe + kClientPipe);
	if (client) {
		gType4Pipe = (void *)pipe;
	}
	if (client != last) {
		UInt32 id = *(volatile UInt32 *)((const UInt8 *)pipe + kPipeTransactionID);

		/* the pointer only: clientClose clears pipe+0xe8 and may free the client at any time */
		IOLog("BeringiaType4: 10 s sample: pipe %p user client %p (was %p), txn id %u\n",
		    pipe, client, last, (unsigned)id);
		last = client;
	}
}
