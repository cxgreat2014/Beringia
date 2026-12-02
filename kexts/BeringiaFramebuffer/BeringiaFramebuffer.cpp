// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaFramebuffer: an IOFramebuffer over the boot framebuffer the Beringia loader provides (loader fb=WxH).
 *
 * The memory is the device-tree node /display's "reg" range, outside XNU's RAM; its geometry is the boot console's
 * (boot_args Video, through PE_Video). Linux shows the same memory (/dev/beringia-fb). There is one mode, at the
 * boot geometry, 32 bpp, which this driver describes completely, unlike IONDRVSupport's IOBootNDRV: a 60 Hz detailed
 * timing and an EDID, so that CoreDisplay can build a mode list and a display identity (with IOBootNDRV it found no
 * usable mode, kept the display offline and composited into a virtual framebuffer).
 *
 * No hardware: no cursor and no gamma. The vertical blank is a 60 Hz timer on the work loop that calls every
 * registered 'vbl ' handler (IOFramebuffer's own, which keeps the VBL time in the shared memory WindowServer reads,
 * and the display pipe's, which retires its transactions), each while its interrupt is enabled. It is on by default
 * only with the display pipe (beringia_pci=1, beringia_accel not 0); boot-arg beringia_vbl=1 turns it on, 0 off,
 * 2 calls the handlers on every tick even while disabled. The first calls of each entry point are logged
 * ("BeringiaFramebuffer: ..."), to see what WindowServer asks for.
 *
 * The "VRAM" is ordinary RAM (a carve-out) that Linux maps write-back. With boot-arg beringia_fbcache=1 the pixel
 * information says the memory may be cached (kFramebufferSupportsCopybackCache), and CoreDisplay maps it copy-back
 * instead of write-combining, which under Linux's PAT is uncached (UC-, every store a bus transaction). Stock XNU maps
 * every page outside its managed RAM uncached whatever the mapping asks for, and the loader puts the framebuffer
 * outside it; hosted patch 0063 (beringia_fbwb, on by default) gives the framebuffer's pages write-back, so the flag
 * makes WindowServer's stores cached. It is off by default: with WindowServer CPU-bound, macOS made as many frames
 * with it as without (docs/current-issues.md, Performance). beringia_fbbench=1 measures the memory's bandwidth
 * through each mapping type once at start, and that of XNU's own RAM for comparison.
 *
 * The display (IODisplayConnect, then AppleDisplay) attaches only once WindowServer opens the framebuffer, after
 * CoreDisplay has looked for it and found none: CoreDisplay then marks the connection unusable, builds no mode list
 * and composites into a virtual framebuffer. So the driver supports the connect-change interrupt and raises it once,
 * shortly after an IODisplay appears under it, as a monitor being plugged in would; CoreDisplay then rebuilds the
 * connection with the display present.
 */
#include <IOKit/IOLib.h>
#include <IOKit/IOPlatformExpert.h>
#include <IOKit/IODeviceMemory.h>
#include <IOKit/pci/IOPCIDevice.h>
#include "BeringiaPCI.h"
#include "BeringiaFramebufferFactory.h"
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <libkern/OSAtomic.h>
#include <kern/clock.h>
#include <kern/thread_call.h>
#include <IOKit/graphics/IOFramebuffer.h>
#include <libkern/libkern.h>
#include <mach/kmod.h>
#include <pexpert/pexpert.h>

#define TRACE(fmt, ...) do { \
	static int traced; \
	if (traced < 4) { \
		traced++; \
		IOLog("BeringiaFramebuffer: " fmt "\n", ##__VA_ARGS__); \
	} \
} while (0)

enum {
	kMode = 1,                 /* the only display mode */
	kRefreshHz = 60,
	kHBlank = 160,             /* CVT reduced blanking: front porch 48, sync 32, back porch 80 */
	kHFront = 48,
	kHSync = 32,
	kVFront = 3,
	kVSync = 6,
	kVBLClients = 4,           /* IOFramebuffer's own handler and the display pipe's, with room to spare */
	kVBLLogEvery = 3600,       /* a log line per minute of continuous VBLs */
};

class BeringiaFramebuffer : public IOFramebuffer
{
	OSDeclareDefaultStructors(BeringiaFramebuffer);

	friend bool beringia_framebuffer_info(IOService *, BeringiaFramebufferInfo *);
	friend bool beringia_framebuffer_hold_vbl(IOService *, void *);

	IODeviceMemory *fVRAM;     /* the provider's range 0: the whole reserved framebuffer region */
	UInt32 fWidth, fHeight, fStride;
	UInt32 fVBlank;
	UInt8 fEDID[128];
	/* the connect-change interrupt IOFramebuffer registers ('dci ') */
	IOFBInterruptProc fConnectProc;
	OSObject *fConnectTarget;
	void *fConnectRef;
	bool fConnectRaised;
	IONotifier *fDisplayNotifier;
	IOTimerEventSource *fConnectTimer;
	thread_call_t fOpenCall;
	bool fStopping;
	/*
	 * The vertical blank. fVBLLock (a spin lock: setInterruptState comes from the display pipe with the pipe's gate
	 * held, and the graphics gate cannot be taken there without risking a lock-order inversion) guards the clients,
	 * fVBLTimer and the arming; the tick runs on the work loop, under the graphics gate, and calls the handlers
	 * outside the spin lock (the pipe's handler never takes the pipe's gate: BeringiaDisplayPipe::vblInterrupt). The
	 * graphics gate is taken only on IOFramebuffer's paths: the timer is added for IOFramebuffer's own handler, at
	 * open, and unregisterInterrupt's barrier runs from IOFramebuffer (gate held) or the pipe's free (no pipe gate).
	 * VBL n is due at fVBLBase + n * fVBLPeriod, so the phase holds across disable and enable.
	 */
	struct VBLClient {
		IOFBInterruptProc proc;
		OSObject *target;
		void *ref;
		bool enabled;
		bool held;         /* one VBL wanted whatever the enable state (beringia_framebuffer_hold_vbl) */
	} fVBL[kVBLClients];
	IOSimpleLock *fVBLLock;
	IOTimerEventSource *fVBLTimer;
	UInt64 fVBLBase;           /* absolute time of VBL 0: beringia_vblphase, or the first arm with beringia_vblgrid=0 */
	UInt64 fVBLPeriod;         /* absolute time from one VBL to the next, IOFramebuffer's own (setVBLTiming) */
	bool fVBLFromZero;         /* the grid starts at absolute time 0 (default), not at the first arm */
	UInt64 fVBLFrame;          /* the number of the VBL the timer is armed for */
	UInt64 fVBLTicks;          /* VBLs delivered */
	UInt32 fVBLMode;           /* beringia_vbl: 0 none, 1 while enabled (default), 2 on every tick */
	bool fVBLArmed;
	bool fCopyback;            /* beringia_fbcache: tell CoreDisplay the memory may be cached */

	UInt64 pixelClock(void) const
	{
		return (UInt64)(fWidth + kHBlank) * (fHeight + fVBlank) * kRefreshHz;
	}
	/* EDID's detailed timing has 12-bit active fields and a 16-bit 10 kHz pixel clock: a larger mode cannot be
	 * described (4096 would wrap to 0), so start() refuses it rather than publish a mode that is not the memory. */
	bool edidFits(void) const
	{
		return fWidth <= 4095 && fHeight <= 4095 && pixelClock() / 10000 <= 0xffff;
	}
	void buildEDID(void);
	static bool displayAppeared(void *target, void *refCon, IOService *display, IONotifier *notifier);
	static void raiseConnectChange(OSObject *owner, IOTimerEventSource *sender);
	static void earlyOpen(thread_call_param_t self, thread_call_param_t unused);
	UInt64 vblDeadline(UInt64 frame) const;
	UInt64 vblFrameAfter(UInt64 now) const;
	bool vblWanted(void) const;
	bool vblArmLocked(UInt64 *deadline);
	VBLClient *vblClient(void *interruptRef);
	bool holdVBL(void *interruptRef);
	static void vblTick(OSObject *owner, IOTimerEventSource *sender);
	static IOReturn gateBarrier(OSObject *, void *, void *, void *, void *) { return kIOReturnSuccess; }
	IOReturn registerVBL(IOFBInterruptProc proc, OSObject *target, void *ref, void **interruptRef);
	static void benchmark(IODeviceMemory *vram, UInt32 stride, UInt32 height);

public:
	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void stop(IOService *provider) APPLE_KEXT_OVERRIDE;
	virtual void free(void) APPLE_KEXT_OVERRIDE;
	virtual IOReturn unregisterInterrupt(void *interruptRef) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setInterruptState(void *interruptRef, UInt32 state) APPLE_KEXT_OVERRIDE;

	virtual IOReturn enableController(void) APPLE_KEXT_OVERRIDE;
	virtual bool isConsoleDevice(void) APPLE_KEXT_OVERRIDE;
	virtual IODeviceMemory *getApertureRange(IOPixelAperture aperture) APPLE_KEXT_OVERRIDE;
	virtual const char *getPixelFormats(void) APPLE_KEXT_OVERRIDE;
	virtual IOItemCount getDisplayModeCount(void) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getDisplayModes(IODisplayModeID *allDisplayModes) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getInformationForDisplayMode(IODisplayModeID mode, IODisplayModeInformation *info) APPLE_KEXT_OVERRIDE;
	virtual UInt64 getPixelFormatsForDisplayMode(IODisplayModeID mode, IOIndex depth) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getPixelInformation(IODisplayModeID mode, IOIndex depth, IOPixelAperture aperture,
	    IOPixelInformation *pixelInfo) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getCurrentDisplayMode(IODisplayModeID *mode, IOIndex *depth) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setDisplayMode(IODisplayModeID mode, IOIndex depth) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getStartupDisplayMode(IODisplayModeID *mode, IOIndex *depth) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setStartupDisplayMode(IODisplayModeID mode, IOIndex depth) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getTimingInfoForDisplayMode(IODisplayModeID mode, IOTimingInformation *info) APPLE_KEXT_OVERRIDE;
	virtual IOItemCount getConnectionCount(void) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getAttributeForConnection(IOIndex connect, IOSelect attribute, uintptr_t *value) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setAttributeForConnection(IOIndex connect, IOSelect attribute, uintptr_t value) APPLE_KEXT_OVERRIDE;
	virtual bool hasDDCConnect(IOIndex connect) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getDDCBlock(IOIndex connect, UInt32 blockNumber, IOSelect blockType, IOOptionBits options,
	    UInt8 *data, IOByteCount *length) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setGammaTable(UInt32 channelCount, UInt32 dataCount, UInt32 dataWidth, void *data) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setCLUTWithEntries(IOColorEntry *colors, UInt32 index, UInt32 numEntries,
	    IOOptionBits options) APPLE_KEXT_OVERRIDE;
	virtual IOReturn getAttribute(IOSelect attribute, uintptr_t *value) APPLE_KEXT_OVERRIDE;
	virtual IOReturn setAttribute(IOSelect attribute, uintptr_t value) APPLE_KEXT_OVERRIDE;
	virtual IOReturn registerForInterruptType(IOSelect interruptType, IOFBInterruptProc proc, OSObject *target,
	    void *ref, void **interruptRef) APPLE_KEXT_OVERRIDE;
};

OSDefineMetaClassAndStructors(BeringiaFramebuffer, IOFramebuffer);

/* A 128-byte EDID 1.3: one detailed timing (the mode), a monitor name, the range limits. */
void
BeringiaFramebuffer::buildEDID(void)
{
	UInt8 *e = fEDID, sum = 0;
	UInt8 *d;
	UInt64 clk = pixelClock() / 10000;      /* EDID unit: 10 kHz */
	UInt32 hmm = fWidth * 264 / 1000, vmm = fHeight * 264 / 1000;  /* ~96 dpi */
	UInt32 i;
	/* "BRN": letters A..Z as 1..26, 5 bits each, big-endian */
	UInt16 mfg = (UInt16)((('B' - 64) << 10) | (('R' - 64) << 5) | ('N' - 64));
	static const char name[] = "Beringia";

	bzero(e, sizeof(fEDID));
	e[1] = e[2] = e[3] = e[4] = e[5] = e[6] = 0xff;     /* header 00 ff*6 00 */
	e[8] = (UInt8)(mfg >> 8);
	e[9] = (UInt8)mfg;
	e[10] = 0x01;                           /* product 0x0001 */
	e[12] = 0x01;                           /* serial 1 */
	e[16] = 1;                              /* week 1 of 2026 */
	e[17] = 2026 - 1990;
	e[18] = 1;                              /* EDID 1.3 */
	e[19] = 3;
	e[20] = 0x80;                           /* digital input */
	e[21] = (UInt8)((hmm + 5) / 10);        /* cm */
	e[22] = (UInt8)((vmm + 5) / 10);
	e[23] = 120;                            /* gamma 2.2 */
	e[24] = 0x0a;                           /* RGB colour, first detailed timing is preferred */
	/* chromaticity: sRGB primaries and D65 */
	static const UInt8 chroma[10] = { 0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54 };
	memcpy(e + 25, chroma, sizeof(chroma));
	for (i = 38; i < 54; i += 2) {          /* no standard timings */
		e[i] = 0x01;
		e[i + 1] = 0x01;
	}
	d = e + 54;                             /* detailed timing descriptor */
	d[0] = (UInt8)clk;
	d[1] = (UInt8)(clk >> 8);
	d[2] = (UInt8)fWidth;
	d[3] = (UInt8)kHBlank;
	d[4] = (UInt8)(((fWidth >> 8) & 0xf) << 4 | ((kHBlank >> 8) & 0xf));
	d[5] = (UInt8)fHeight;
	d[6] = (UInt8)fVBlank;
	d[7] = (UInt8)(((fHeight >> 8) & 0xf) << 4 | ((fVBlank >> 8) & 0xf));
	d[8] = kHFront;
	d[9] = kHSync;
	d[10] = (UInt8)((kVFront & 0xf) << 4 | (kVSync & 0xf));
	d[11] = 0;
	d[12] = (UInt8)hmm;
	d[13] = (UInt8)vmm;
	d[14] = (UInt8)(((hmm >> 8) & 0xf) << 4 | ((vmm >> 8) & 0xf));
	d[17] = 0x1a;                           /* digital separate sync, hsync +, vsync - (CVT-RB) */
	d = e + 72;                             /* monitor name */
	d[3] = 0xfc;
	for (i = 0; i < 13; i++) {
		d[5 + i] = i < sizeof(name) - 1 ? (UInt8)name[i] : (i == sizeof(name) - 1 ? 0x0a : 0x20);
	}
	d = e + 90;                             /* range limits, around this mode: no display may be told they exclude it */
	d[3] = 0xfd;
	d[5] = 50;                              /* minimum vertical, Hz */
	d[6] = kRefreshHz + 10;
	d[7] = 30;                              /* minimum horizontal, kHz */
	d[8] = (UInt8)min(255u, (unsigned)(((UInt64)(fWidth + kHBlank) * (kRefreshHz + 10) + 999) / 1000));
	d[9] = (UInt8)((clk / 1000 + 1) & 0xff); /* max pixel clock, 10 MHz units */
	d[10] = 0x00;
	d[11] = 0x0a;
	for (i = 12; i < 18; i++) {
		d[i] = 0x20;
	}
	d = e + 108;                            /* unused descriptor */
	d[3] = 0x10;
	e[126] = 0;                             /* no extensions */
	for (i = 0; i < 127; i++) {
		sum += e[i];
	}
	e[127] = (UInt8)(0x100 - sum);
}

/*
 * The instance that matches the device tree node does not drive the display itself: it creates the virtual PCI device
 * under the node and a framebuffer under that, because GPUWrangler lists a GPU only with an IOPCIDevice ancestor (see
 * BeringiaPCI.h). The instance under the PCI device (fHosted) does the work.
 */
bool
BeringiaFramebuffer::start(IOService *provider)
{
	PE_Video video;
	IODeviceMemory *mem;

	bzero(&video, sizeof(video));
	if (!getPlatform() || getPlatform()->getConsoleInfo(&video) != kIOReturnSuccess || !video.v_baseAddr ||
	    video.v_depth != 32 || !video.v_width || !video.v_height || video.v_rowBytes < video.v_width * 4) {
		IOLog("BeringiaFramebuffer: no 32 bpp boot framebuffer (base %#lx depth %lu)\n",
		    (unsigned long)video.v_baseAddr, (unsigned long)video.v_depth);
		return false;
	}
	fWidth = (UInt32)video.v_width;
	fHeight = (UInt32)video.v_height;
	fStride = (UInt32)video.v_rowBytes;
	/* vertical blanking of at least 460 us (CVT-RB): lines / (total lines * refresh) >= 460e-6 s */
	fVBlank = 23;
	while ((UInt64)fVBlank * 1000000ULL < 460ULL * (fHeight + fVBlank) * kRefreshHz) {
		fVBlank++;
	}
	/* provider memory: the device-tree node describes the region the loader reserved; a virtual PCI device has no
	 * bars, and the loader's PE_Video already names the same memory */
	mem = provider->getDeviceMemoryWithIndex(0);
	if (mem) {
		if (video.v_baseAddr < mem->getPhysicalAddress() ||
		    video.v_baseAddr + (UInt64)video.v_rowBytes * video.v_height >
		    mem->getPhysicalAddress() + mem->getLength()) {
			IOLog("BeringiaFramebuffer: the boot framebuffer is not inside the provider's memory\n");
			return false;
		}
		fVRAM = IODeviceMemory::withSubRange(mem, video.v_baseAddr - mem->getPhysicalAddress(),
		    (IOByteCount)fStride * fHeight);
	} else if (OSDynamicCast(IOPCIDevice, provider) != NULL) {
		fVRAM = IODeviceMemory::withRange(video.v_baseAddr, (IOByteCount)fStride * fHeight);
	} else {
		IOLog("BeringiaFramebuffer: the provider has no memory for the boot framebuffer\n");
		return false;
	}
	if (!fVRAM) {
		return false;
	}
	if (!edidFits()) {
		IOLog("BeringiaFramebuffer: %ux%u at %llu Hz has no EDID detailed timing (12-bit sizes, 16-bit clock)\n",
		    fWidth, fHeight, (unsigned long long)pixelClock());
		return false;
	}
	buildEDID();
	{
		UInt32 v, pci = 0, accel = 1;
		/* the display pipe (BeringiaDisplayHost: beringia_pci=1 and beringia_accel not 0) retires its transactions
		 * at the VBL, so it gets one by default; on the VRAM path the VBL bought nothing measurable and Chrome
		 * scrolled at half the rate with it (docs/current-issues.md, Performance), so there it is opt-in */
		bool pipe = PE_parse_boot_argn("beringia_pci", &pci, sizeof(pci)) && pci &&
		    !(PE_parse_boot_argn("beringia_accel", &accel, sizeof(accel)) && !accel);

		fVBLMode = PE_parse_boot_argn("beringia_vbl", &v, sizeof(v)) ? v : (pipe ? 1 : 0);
		/*
		 * The VBL grid. The period is the one IOFramebuffer computes from this mode's timing (setVBLTiming: the
		 * pixel count over the pixel clock, in whole nanoseconds), so the two cannot drift apart. Until a VBL has
		 * come, IOFramebuffer's shared VBL time is 0, and getTimeOfVBL puts VBLs on that period's grid from
		 * absolute time 0; with VBL throttling (its default) a VBL every five seconds or so then moves that grid
		 * to the timer's. So the timer's grid starts at absolute time 0 too, plus beringia_vblphase microseconds
		 * (default 0, an experiment knob). beringia_vblgrid=0 starts it at the first arm instead, as the first
		 * version did, which put it at whatever phase the boot left it.
		 */
		nanoseconds_to_absolutetime((UInt64)(fWidth + kHBlank) * (fHeight + fVBlank) * 1000000000ULL / pixelClock(),
		    &fVBLPeriod);
		fVBLFromZero = !(PE_parse_boot_argn("beringia_vblgrid", &v, sizeof(v)) && v == 0);
		if (fVBLFromZero) {
			v = 0;
			PE_parse_boot_argn("beringia_vblphase", &v, sizeof(v));
			nanoseconds_to_absolutetime((UInt64)v * 1000ULL, &fVBLBase);
			fVBLBase %= fVBLPeriod;
		}
		/* off by default: it makes WindowServer's stores cached only with hosted patch 0063 (beringia_fbwb), and
		 * with both macOS made no more frames than without, its compositing being CPU-bound (current-issues.md) */
		fCopyback = PE_parse_boot_argn("beringia_fbcache", &v, sizeof(v)) && v != 0;
		/* before IOFramebuffer maps the memory (its mappings are write-combining), once */
		if (PE_parse_boot_argn("beringia_fbbench", &v, sizeof(v)) && v) {
			static bool benched;

			if (!benched) {
				benched = true;
				benchmark(fVRAM, fStride, fHeight);
			}
		}
	}
	fVBLLock = IOSimpleLockAlloc();
	if (!fVBLLock) {
		return false;
	}
	IOLog("BeringiaFramebuffer: %ux%u, %u bytes per row, at %#llx; %u lines of vertical blanking, %llu Hz pixel clock; "
	    "VBL %s, grid %s +%llu, period %llu; %s\n", fWidth, fHeight, fStride,
	    (unsigned long long)fVRAM->getPhysicalAddress(), fVBlank, (unsigned long long)pixelClock(),
	    fVBLMode == 0 ? "off" : fVBLMode == 2 ? "on every tick" : "60 Hz", fVBLFromZero ? "from 0" : "from the first arm",
	    (unsigned long long)fVBLBase, (unsigned long long)fVBLPeriod,
	    fCopyback ? "copy-back VRAM" : "write-combining VRAM");
	if (!IOFramebuffer::start(provider)) {
		return false;
	}
	/*
	 * Open the framebuffer before WindowServer does, as the console opens a GPU's at boot: opening creates the
	 * display connection, on which AppleDisplay attaches; CoreDisplay considers a framebuffer without a display
	 * offline. From a thread call, not from start (open takes the graphics system gate).
	 */
	fOpenCall = thread_call_allocate(&BeringiaFramebuffer::earlyOpen, this);
	if (fOpenCall) {
		uint64_t deadline;

		retain();
		clock_interval_to_deadline(2, kSecondScale, &deadline);
		if (thread_call_enter_delayed(fOpenCall, deadline)) {
			release();      /* already pending: cannot happen for a fresh call */
		}
	}
	return true;
}

void
BeringiaFramebuffer::earlyOpen(thread_call_param_t param, thread_call_param_t unused)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)param;
	IOReturn r;

	if (self->fStopping) {
		self->release();        /* stopped: do not open a dead framebuffer */
		return;
	}
	r = self->open();
	IOLog("BeringiaFramebuffer: opened at boot: %#x\n", r);
	self->release();
}

void
BeringiaFramebuffer::stop(IOService *provider)
{
	fStopping = true;
	if (fOpenCall && thread_call_cancel(fOpenCall)) {
		release();              /* the call was pending: drop the reference start() took; otherwise earlyOpen does */
	}
	if (fDisplayNotifier) {
		fDisplayNotifier->remove();
		fDisplayNotifier = NULL;
	}
	if (fConnectTimer) {
		fConnectTimer->cancelTimeout();
		if (getWorkLoop()) {
			getWorkLoop()->removeEventSource(fConnectTimer);
		}
		OSSafeReleaseNULL(fConnectTimer);
	}
	if (fVBLLock) {
		IOTimerEventSource *timer;

		/* the timer leaves under the lock, so setInterruptState and registerVBL cannot arm it again; disabled
		 * first, so a tick's own wakeAtTime after this is a no-op and a callout already queued finds it disabled;
		 * removeEventSource takes the gate, so it also waits for a tick that is running */
		IOSimpleLockLock(fVBLLock);
		timer = fVBLTimer;
		fVBLTimer = NULL;
		bzero(fVBL, sizeof(fVBL));
		fVBLArmed = false;
		IOSimpleLockUnlock(fVBLLock);
		if (timer) {
			timer->disable();
			timer->cancelTimeout();
			if (getWorkLoop()) {
				getWorkLoop()->removeEventSource(timer);
			}
			timer->release();
		}
	}
	IOFramebuffer::stop(provider);
}

void
BeringiaFramebuffer::free(void)
{
	if (fOpenCall) {
		thread_call_free(fOpenCall);
		fOpenCall = NULL;
	}
	if (fVBLLock) {
		IOSimpleLockFree(fVBLLock);
		fVBLLock = NULL;
	}
	OSSafeReleaseNULL(fVRAM);
	IOFramebuffer::free();
}

/* ---- the vertical blank ---- */

/* VBL n's absolute time: n periods after VBL 0, computed from n so that no rounding accumulates. */
UInt64
BeringiaFramebuffer::vblDeadline(UInt64 frame) const
{
	return fVBLBase + frame * fVBLPeriod;
}

/* The number of the first VBL after now. */
UInt64
BeringiaFramebuffer::vblFrameAfter(UInt64 now) const
{
	return now >= fVBLBase ? (now - fVBLBase) / fVBLPeriod + 1 : 0;
}

/* Whether any handler wants VBLs now. Under fVBLLock. */
bool
BeringiaFramebuffer::vblWanted(void) const
{
	unsigned i;

	for (i = 0; i < kVBLClients; i++) {
		if (fVBL[i].proc && (fVBL[i].enabled || fVBL[i].held || fVBLMode == 2)) {
			return true;
		}
	}
	return false;
}

/*
 * Under fVBLLock: if handlers want VBLs and the timer is not armed, choose the next VBL after now, mark the timer armed
 * and return true with its deadline; the caller arms it (wakeAtTime) after dropping the lock.
 */
bool
BeringiaFramebuffer::vblArmLocked(UInt64 *deadline)
{
	UInt64 now;

	if (fVBLArmed || !fVBLTimer || !vblWanted()) {
		return false;
	}
	now = mach_absolute_time();
	if (!fVBLFromZero && !fVBLBase) {
		fVBLBase = now;
	}
	fVBLFrame = vblFrameAfter(now);
	*deadline = vblDeadline(fVBLFrame);
	fVBLArmed = true;
	return true;
}

BeringiaFramebuffer::VBLClient *
BeringiaFramebuffer::vblClient(void *interruptRef)
{
	VBLClient *c = (VBLClient *)interruptRef;

	return c >= &fVBL[0] && c < &fVBL[kVBLClients] ? c : NULL;
}

/*
 * beringia_framebuffer_hold_vbl: one VBL for this handler whatever its enable state. Only fVBLLock and the timer's
 * wakeAtTime (a thread call), as in setInterruptState, so the display pipe can ask with its gate held. Whether a VBL is
 * coming: the timer exists, the handler is registered and the framebuffer is not stopping.
 */
bool
BeringiaFramebuffer::holdVBL(void *interruptRef)
{
	VBLClient *c = vblClient(interruptRef);
	IOTimerEventSource *timer = NULL;
	UInt64 deadline = 0;
	bool coming;

	if (!c || !fVBLLock) {
		return false;
	}
	IOSimpleLockLock(fVBLLock);
	coming = c->proc && fVBLTimer && !fStopping;
	if (coming) {
		c->held = true;
		if (vblArmLocked(&deadline)) {
			timer = fVBLTimer;      /* stop() may drop fVBLTimer once unlocked: hold a reference */
			timer->retain();
		}
	}
	IOSimpleLockUnlock(fVBLLock);
	if (timer) {
		timer->wakeAtTime(kIOTimeOptionsWithLeeway, deadline, 0);
		timer->release();
	}
	return coming;
}

bool
beringia_framebuffer_hold_vbl(IOService *framebuffer, void *interruptRef)
{
	BeringiaFramebuffer *fb = OSDynamicCast(BeringiaFramebuffer, framebuffer);

	return fb && fb->holdVBL(interruptRef);
}

/* On the work loop, under the graphics gate: call the handlers that want this VBL, and arm the timer for the next. */
void
BeringiaFramebuffer::vblTick(OSObject *owner, IOTimerEventSource *sender)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)owner;
	VBLClient calls[kVBLClients];
	unsigned i, n = 0;
	UInt64 now, next = 0;
	bool rearm = false;

	IOSimpleLockLock(self->fVBLLock);
	if (!self->fVBLArmed) {
		IOSimpleLockUnlock(self->fVBLLock);
		return;         /* disarmed (stop) after the timer fired */
	}
	for (i = 0; i < kVBLClients; i++) {
		if (self->fVBL[i].proc && (self->fVBL[i].enabled || self->fVBL[i].held || self->fVBLMode == 2)) {
			calls[n++] = self->fVBL[i];
			self->fVBL[i].held = false;     /* a hold is for one VBL */
		}
	}
	if (self->vblWanted()) {
		/* the next VBL on the grid; after a late tick (the gate was held) skip to the next one still ahead */
		now = mach_absolute_time();
		self->fVBLFrame++;
		next = self->vblDeadline(self->fVBLFrame);
		if (next <= now) {
			self->fVBLFrame = self->vblFrameAfter(now);
			next = self->vblDeadline(self->fVBLFrame);
		}
		rearm = true;
	} else {
		self->fVBLArmed = false;  /* every handler disabled: stop until one is enabled again */
	}
	IOSimpleLockUnlock(self->fVBLLock);
	if (rearm) {
		sender->wakeAtTime(kIOTimeOptionsWithLeeway, next, 0);
	}
	for (i = 0; i < n; i++) {
		calls[i].proc(calls[i].target, calls[i].ref);
	}
	if (n) {
		UInt64 t = ++self->fVBLTicks;

		/* at 1, 2, 4, ... 4096 and then once a minute of continuous VBLs: the log's timestamps give the rate */
		if ((t <= 4096 && !(t & (t - 1))) || t % kVBLLogEvery == 0) {
			IOLog("BeringiaFramebuffer: VBL %llu (%u handler%s)\n", t, n, n == 1 ? "" : "s");
		}
	}
}

IOReturn
BeringiaFramebuffer::registerVBL(IOFBInterruptProc proc, OSObject *target, void *ref, void **interruptRef)
{
	VBLClient *c = NULL;
	IOTimerEventSource *timer = NULL;
	UInt64 deadline = 0;
	bool arm, have;
	unsigned i;

	if (!fVBLMode || !proc || !interruptRef || !fVBLLock) {
		return kIOReturnUnsupported;
	}
	if (fStopping) {
		return kIOReturnNotReady;       /* and again under fVBLLock below, where it counts */
	}
	IOSimpleLockLock(fVBLLock);
	have = fVBLTimer != NULL;
	IOSimpleLockUnlock(fVBLLock);
	if (!have) {
		IOWorkLoop *wl = getWorkLoop();

		/*
		 * Adding the timer takes the graphics gate, which the display pipe must not take from its own gated paths
		 * (fVBLLock). So it is added only for IOFramebuffer's own handler (target == this; IOFramebuffer registers it
		 * at open, before the pipe can register) or with the gate already held; a pipe that comes first does
		 * without the VBL (its transactions then complete at once).
		 */
		if (!wl || (target != this && !wl->inGate())) {
			IOLog("BeringiaFramebuffer: no vertical blank for %s yet\n",
			    target ? target->getMetaClass()->getClassName() : "(no target)");
			return kIOReturnNotReady;
		}
		timer = IOTimerEventSource::timerEventSource(kIOTimerEventSourceOptionsPriorityHigh, this,
		    &BeringiaFramebuffer::vblTick);
		if (timer && wl->addEventSource(timer) != kIOReturnSuccess) {
			OSSafeReleaseNULL(timer);
		}
		if (!timer) {
			IOLog("BeringiaFramebuffer: no timer for the vertical blank\n");
			return kIOReturnNoResources;
		}
		/*
		 * Installed only while the framebuffer is not stopping: stop() sets fStopping before it takes fVBLLock to
		 * remove fVBLTimer, so a timer installed after that would stay on the work loop and tick on a freed
		 * framebuffer (the pipe registers again from displayModeDidChange during termination).
		 */
		IOSimpleLockLock(fVBLLock);
		if (!fVBLTimer && !fStopping) {
			fVBLTimer = timer;      /* the reference timerEventSource returned */
			timer = NULL;
		}
		IOSimpleLockUnlock(fVBLLock);
		if (timer) {                    /* another registration added one meanwhile, or stopping */
			wl->removeEventSource(timer);
			OSSafeReleaseNULL(timer);
		}
	}
	IOSimpleLockLock(fVBLLock);
	if (fStopping) {
		IOSimpleLockUnlock(fVBLLock);
		return kIOReturnNotReady;
	}
	for (i = 0; i < kVBLClients && !c; i++) {
		if (!fVBL[i].proc) {
			c = &fVBL[i];
		}
	}
	if (c) {
		/* enabled, as IOFramebuffer's own interrupt registers start; the owner switches it with setInterruptState */
		c->proc = proc;
		c->target = target;
		c->ref = ref;
		c->enabled = true;
		*interruptRef = c;
	}
	arm = c && vblArmLocked(&deadline);
	if (arm) {
		timer = fVBLTimer;      /* vblArmLocked armed it only if there is one; stop() may drop it once unlocked */
		timer->retain();
	}
	IOSimpleLockUnlock(fVBLLock);
	if (!c) {
		return kIOReturnNoResources;
	}
	if (timer) {
		timer->wakeAtTime(kIOTimeOptionsWithLeeway, deadline, 0);
		timer->release();
	}
	IOLog("BeringiaFramebuffer: vertical blank at %u Hz for %s\n", (unsigned)kRefreshHz,
	    target ? target->getMetaClass()->getClassName() : "(no target)");
	return kIOReturnSuccess;
}

/*
 * beringia_fbbench=1: the framebuffer memory's bandwidth through copy-back, write-combining and uncached mappings, with
 * 8-byte loads and stores (kernel code has no vector registers; WindowServer's 32-byte stores do better through an
 * uncached mapping, the same through a cached one). It rewrites the pixels it read, so the screen does not change.
 */
static UInt64
bench_copy(volatile UInt64 *dst, const volatile UInt64 *src, size_t len)
{
	UInt64 t0 = mach_absolute_time(), ns;
	size_t i;

	for (i = 0; i < len / 8; i++) {
		dst[i] = src[i];
	}
	absolutetime_to_nanoseconds(mach_absolute_time() - t0, &ns);
	return ns ? ns : 1;
}

void
BeringiaFramebuffer::benchmark(IODeviceMemory *vram, UInt32 stride, UInt32 height)
{
	static const struct {
		IOOptionBits cache;
		const char *name;
	} kinds[] = {
		{ kIOMapCopybackCache, "copy-back" },
		{ kIOMapWriteCombineCache, "write-combining (UC- under Linux's PAT)" },
		{ kIOMapInhibitCache, "uncached" },
	};
	IOByteCount size = (IOByteCount)stride * height, len = size < (4u << 20) ? size : (4u << 20), rlen;
	UInt64 *save = (UInt64 *)IOMalloc(len);
	unsigned k;

	if (!save) {
		return;
	}
	for (k = 0; k < sizeof(kinds) / sizeof(kinds[0]); k++) {
		/* the last len bytes of the screen, its bottom rows */
		IOMemoryMap *m = vram->createMappingInTask(kernel_task, 0, kIOMapAnywhere | kinds[k].cache, size - len, len);
		volatile UInt64 *p;
		UInt64 r, w;

		if (!m) {
			IOLog("BeringiaFramebuffer: bench: no %s mapping\n", kinds[k].name);
			continue;
		}
		p = (volatile UInt64 *)m->getVirtualAddress();
		/* reading uncached memory is slow: a quarter of it is enough, and the save copy comes from the first map */
		rlen = k ? len / 4 : len;
		r = bench_copy(save, p, rlen);
		w = bench_copy(p, save, len);
		IOLog("BeringiaFramebuffer: bench: %s: write %llu MB/s, read %llu MB/s (%llu KiB)\n", kinds[k].name,
		    (unsigned long long)(len * 1000ULL / w), (unsigned long long)(rlen * 1000ULL / r),
		    (unsigned long long)(len >> 10));
		m->release();
	}
	/*
	 * The same loop on RAM XNU manages, for comparison: stock XNU's pmap maps a page outside its managed RAM uncached
	 * whatever the mapping asks for (pmap_get_cache_attributes), and the loader puts the framebuffer outside it, so
	 * without hosted patch 0063 (beringia_fbwb=0) the three numbers above come out alike. The framebuffer's reads come
	 * first, from cold memory; these re-read what was just written, from the cache.
	 */
	{
		IOBufferMemoryDescriptor *buf = IOBufferMemoryDescriptor::withOptions(kIODirectionInOut, len, PAGE_SIZE);
		volatile UInt64 *p = buf ? (volatile UInt64 *)buf->getBytesNoCopy() : NULL;

		if (p) {
			UInt64 w = bench_copy(p, save, len), r = bench_copy(save, p, len);

			IOLog("BeringiaFramebuffer: bench: XNU's own RAM (copy-back): write %llu MB/s, read %llu MB/s\n",
			    (unsigned long long)(len * 1000ULL / w), (unsigned long long)(len * 1000ULL / r));
		}
		OSSafeReleaseNULL(buf);
	}
	IOFree(save, len);
}

/* An IODisplay was matched; if it is ours (IODisplay -> IODisplayConnect -> this), raise the interrupt soon. */
bool
BeringiaFramebuffer::displayAppeared(void *target, void *refCon, IOService *display, IONotifier *notifier)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)target;
	IOService *connect = display ? display->getProvider() : NULL;

	if (connect && connect->getProvider() == self && self->fConnectTimer && !self->fConnectRaised) {
		IOLog("BeringiaFramebuffer: display %s attached\n", display->getName());
		self->fConnectTimer->setTimeoutMS(500);
	}
	return true;
}

/* On the work loop: tell IOFramebuffer (and through it WindowServer) that the connection changed, once. */
void
BeringiaFramebuffer::raiseConnectChange(OSObject *owner, IOTimerEventSource *sender)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)owner;

	if (self->fConnectRaised || !self->fConnectProc) {
		return;
	}
	self->fConnectRaised = true;
	IOLog("BeringiaFramebuffer: raising the connect-change interrupt\n");
	self->fConnectProc(self->fConnectTarget, self->fConnectRef);
}

IOReturn
BeringiaFramebuffer::enableController(void)
{
	TRACE("enableController");
	return kIOReturnSuccess;
}

bool
BeringiaFramebuffer::isConsoleDevice(void)
{
	return true;
}

IODeviceMemory *
BeringiaFramebuffer::getApertureRange(IOPixelAperture aperture)
{
	TRACE("getApertureRange(%d)", (int)aperture);
	if (aperture != kIOFBSystemAperture || !fVRAM) {
		return NULL;
	}
	fVRAM->retain();
	return fVRAM;
}

const char *
BeringiaFramebuffer::getPixelFormats(void)
{
	return IO32BitDirectPixels "\0";
}

IOItemCount
BeringiaFramebuffer::getDisplayModeCount(void)
{
	TRACE("getDisplayModeCount");
	return 1;
}

IOReturn
BeringiaFramebuffer::getDisplayModes(IODisplayModeID *allDisplayModes)
{
	TRACE("getDisplayModes");
	allDisplayModes[0] = kMode;
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::getInformationForDisplayMode(IODisplayModeID mode, IODisplayModeInformation *info)
{
	TRACE("getInformationForDisplayMode(%d)", (int)mode);
	if (mode != kMode || !info) {
		return kIOReturnBadArgument;
	}
	bzero(info, sizeof(*info));
	info->nominalWidth = fWidth;
	info->nominalHeight = fHeight;
	info->refreshRate = kRefreshHz << 16;
	info->maxDepthIndex = 0;
	info->flags = kDisplayModeValidFlag | kDisplayModeSafeFlag | kDisplayModeDefaultFlag;
	return kIOReturnSuccess;
}

UInt64
BeringiaFramebuffer::getPixelFormatsForDisplayMode(IODisplayModeID mode, IOIndex depth)
{
	return 0;       /* obsolete; the formats come from getPixelInformation */
}

IOReturn
BeringiaFramebuffer::getPixelInformation(IODisplayModeID mode, IOIndex depth, IOPixelAperture aperture,
    IOPixelInformation *pixelInfo)
{
	TRACE("getPixelInformation(%d, %d, %d)", (int)mode, (int)depth, (int)aperture);
	if (mode != kMode || depth != 0 || aperture != kIOFBSystemAperture || !pixelInfo) {
		return kIOReturnBadArgument;
	}
	bzero(pixelInfo, sizeof(*pixelInfo));
	pixelInfo->bytesPerRow = fStride;
	pixelInfo->bytesPerPlane = 0;
	pixelInfo->bitsPerPixel = 32;
	pixelInfo->pixelType = kIORGBDirectPixels;
	pixelInfo->componentCount = 3;
	pixelInfo->bitsPerComponent = 8;
	pixelInfo->componentMasks[0] = 0x00ff0000;
	pixelInfo->componentMasks[1] = 0x0000ff00;
	pixelInfo->componentMasks[2] = 0x000000ff;
	strlcpy(pixelInfo->pixelFormat, IO32BitDirectPixels, sizeof(pixelInfo->pixelFormat));
	pixelInfo->activeWidth = fWidth;
	pixelInfo->activeHeight = fHeight;
	/* CoreDisplay maps the VRAM (IOConnectMapMemory, kIOFBVRAMMemory) with kIOMapCopybackCache when this flag is
	 * set, otherwise write-combining, which Linux's PAT turns into uncached: every store of WindowServer's
	 * compositing a bus transaction (docs/current-issues.md). The memory is RAM, and Linux's view of it is write-back
	 * too, as XNU's is with hosted patch 0063 (see fCopyback). */
	if (fCopyback) {
		pixelInfo->flags |= kFramebufferSupportsCopybackCache;
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::getCurrentDisplayMode(IODisplayModeID *mode, IOIndex *depth)
{
	TRACE("getCurrentDisplayMode");
	if (mode) {
		*mode = kMode;
	}
	if (depth) {
		*depth = 0;
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::setDisplayMode(IODisplayModeID mode, IOIndex depth)
{
	TRACE("setDisplayMode(%d, %d)", (int)mode, (int)depth);
	return mode == kMode && depth == 0 ? kIOReturnSuccess : kIOReturnBadArgument;
}

IOReturn
BeringiaFramebuffer::getStartupDisplayMode(IODisplayModeID *mode, IOIndex *depth)
{
	return getCurrentDisplayMode(mode, depth);
}

IOReturn
BeringiaFramebuffer::setStartupDisplayMode(IODisplayModeID mode, IOIndex depth)
{
	return mode == kMode && depth == 0 ? kIOReturnSuccess : kIOReturnBadArgument;
}

IOReturn
BeringiaFramebuffer::getTimingInfoForDisplayMode(IODisplayModeID mode, IOTimingInformation *info)
{
	TRACE("getTimingInfoForDisplayMode(%d)", (int)mode);
	if (mode != kMode || !info) {
		return kIOReturnBadArgument;
	}
	bzero(info, sizeof(*info));
	info->appleTimingID = kIOTimingIDInvalid;
	info->flags = kIODetailedTimingValid;
	IODetailedTimingInformationV2 *t = &info->detailedInfo.v2;
	t->pixelClock = t->minPixelClock = t->maxPixelClock = pixelClock();
	t->horizontalActive = fWidth;
	t->horizontalBlanking = kHBlank;
	t->horizontalSyncOffset = kHFront;
	t->horizontalSyncPulseWidth = kHSync;
	t->verticalActive = fHeight;
	t->verticalBlanking = fVBlank;
	t->verticalSyncOffset = kVFront;
	t->verticalSyncPulseWidth = kVSync;
	t->numLinks = 1;
	return kIOReturnSuccess;
}

IOItemCount
BeringiaFramebuffer::getConnectionCount(void)
{
	return 1;
}

IOReturn
BeringiaFramebuffer::getAttributeForConnection(IOIndex connect, IOSelect attribute, uintptr_t *value)
{
	IOReturn r;

	switch (attribute) {
	case kConnectionEnable:
	case kConnectionCheckEnable:
		if (value) {
			*value = 1;     /* a display is always connected and on */
		}
		r = kIOReturnSuccess;
		break;
	case kConnectionFlags:
		if (value) {
			*value = 0;     /* an external display: no backlight, no built-in panel */
		}
		r = kIOReturnSuccess;
		break;
	case kConnectionSupportsHLDDCSense:
		r = kIOReturnSuccess;  /* hasDDCConnect/getDDCBlock: the EDID */
		break;
	case kConnectionSupportsAppleSense:
	case kConnectionSupportsLLDDCSense:
		r = kIOReturnUnsupported;
		break;
	default:
		r = IOFramebuffer::getAttributeForConnection(connect, attribute, value);
		break;
	}
	TRACE("getAttributeForConnection(%d, '%c%c%c%c') -> %#x", (int)connect, (char)(attribute >> 24),
	    (char)(attribute >> 16), (char)(attribute >> 8), (char)attribute, r);
	return r;
}

IOReturn
BeringiaFramebuffer::setAttributeForConnection(IOIndex connect, IOSelect attribute, uintptr_t value)
{
	IOReturn r = IOFramebuffer::setAttributeForConnection(connect, attribute, value);

	TRACE("setAttributeForConnection(%d, '%c%c%c%c', %#lx) -> %#x", (int)connect, (char)(attribute >> 24),
	    (char)(attribute >> 16), (char)(attribute >> 8), (char)attribute, (unsigned long)value, r);
	return r;
}

bool
BeringiaFramebuffer::hasDDCConnect(IOIndex connect)
{
	TRACE("hasDDCConnect(%d)", (int)connect);
	return connect == 0;
}

IOReturn
BeringiaFramebuffer::getDDCBlock(IOIndex connect, UInt32 blockNumber, IOSelect blockType, IOOptionBits options,
    UInt8 *data, IOByteCount *length)
{
	TRACE("getDDCBlock(%d, %u)", (int)connect, blockNumber);
	if (connect != 0 || blockNumber != 1 || blockType != kIODDCBlockTypeEDID || !data || !length ||
	    *length < sizeof(fEDID)) {
		return kIOReturnBadArgument;
	}
	memcpy(data, fEDID, sizeof(fEDID));
	*length = sizeof(fEDID);
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::setGammaTable(UInt32 channelCount, UInt32 dataCount, UInt32 dataWidth, void *data)
{
	return kIOReturnSuccess;        /* no hardware gamma: accepted and ignored */
}

IOReturn
BeringiaFramebuffer::setCLUTWithEntries(IOColorEntry *colors, UInt32 index, UInt32 numEntries, IOOptionBits options)
{
	return kIOReturnSuccess;        /* direct pixels only */
}

IOReturn
BeringiaFramebuffer::getAttribute(IOSelect attribute, uintptr_t *value)
{
	IOReturn r = IOFramebuffer::getAttribute(attribute, value);

	TRACE("getAttribute('%c%c%c%c') -> %#x", (char)(attribute >> 24), (char)(attribute >> 16),
	    (char)(attribute >> 8), (char)attribute, r);
	return r;
}

IOReturn
BeringiaFramebuffer::setAttribute(IOSelect attribute, uintptr_t value)
{
	IOReturn r = IOFramebuffer::setAttribute(attribute, value);

	TRACE("setAttribute('%c%c%c%c', %#lx) -> %#x", (char)(attribute >> 24), (char)(attribute >> 16),
	    (char)(attribute >> 8), (char)attribute, (unsigned long)value, r);
	return r;
}

IOReturn
BeringiaFramebuffer::registerForInterruptType(IOSelect interruptType, IOFBInterruptProc proc, OSObject *target,
    void *ref, void **interruptRef)
{
	TRACE("registerForInterruptType('%c%c%c%c')", (char)(interruptType >> 24), (char)(interruptType >> 16),
	    (char)(interruptType >> 8), (char)interruptType);
	if (interruptType == kIOFBVBLInterruptType) {
		return registerVBL(proc, target, ref, interruptRef);
	}
	if (interruptType != kIOFBConnectInterruptType || !proc || !interruptRef) {
		return kIOReturnUnsupported;
	}
	fConnectProc = proc;
	fConnectTarget = target;
	fConnectRef = ref;
	*interruptRef = &fConnectProc;
	/* IOFramebuffer has its work loop by now (open time; there is none yet in start) */
	if (!fConnectTimer && getWorkLoop()) {
		fConnectTimer = IOTimerEventSource::timerEventSource(this, &BeringiaFramebuffer::raiseConnectChange);
		if (fConnectTimer && getWorkLoop()->addEventSource(fConnectTimer) != kIOReturnSuccess) {
			OSSafeReleaseNULL(fConnectTimer);
		}
	}
	if (!fConnectTimer) {
		IOLog("BeringiaFramebuffer: no timer for the connect-change interrupt\n");
	}
	if (!fDisplayNotifier) {
		OSDictionary *match = serviceMatching("IODisplay");

		/* gIOMatchedNotification also reports displays that are already there */
		fDisplayNotifier = match ? addMatchingNotification(gIOMatchedNotification, match,
		    &BeringiaFramebuffer::displayAppeared, this, NULL, 0) : NULL;
		OSSafeReleaseNULL(match);
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::unregisterInterrupt(void *interruptRef)
{
	VBLClient *c = vblClient(interruptRef);

	if (c) {
		IOSimpleLockLock(fVBLLock);
		bzero(c, sizeof(*c));
		IOSimpleLockUnlock(fVBLLock);
		/* a tick that copied this handler before may still be calling it: it runs under the gate, so taking the
		 * gate (recursive: IOFramebuffer unregisters with it held already, the pipe from its free, which holds no
		 * pipe gate) waits for it */
		if (getWorkLoop()) {
			getWorkLoop()->runAction(&BeringiaFramebuffer::gateBarrier, this);
		}
		return kIOReturnSuccess;
	}
	if (interruptRef != &fConnectProc) {
		return IOFramebuffer::unregisterInterrupt(interruptRef);
	}
	fConnectProc = NULL;
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::setInterruptState(void *interruptRef, UInt32 state)
{
	VBLClient *c = vblClient(interruptRef);

	if (c) {
		IOTimerEventSource *timer = NULL;
		UInt64 deadline = 0;

		TRACE("VBL for %s %s", c->target ? c->target->getMetaClass()->getClassName() : "(no target)",
		    state == kEnabledInterruptState ? "enabled" : "disabled");
		IOSimpleLockLock(fVBLLock);
		c->enabled = state == kEnabledInterruptState;
		if (vblArmLocked(&deadline)) {
			timer = fVBLTimer;      /* stop() may drop fVBLTimer once unlocked: hold a reference */
			timer->retain();
		}
		IOSimpleLockUnlock(fVBLLock);
		/* disabling does not cancel the timer: its next tick finds no handler that wants it and stops */
		if (timer) {
			timer->wakeAtTime(kIOTimeOptionsWithLeeway, deadline, 0);
			timer->release();
		}
		return kIOReturnSuccess;
	}
	if (interruptRef != &fConnectProc) {
		return IOFramebuffer::setInterruptState(interruptRef, state);
	}
	return kIOReturnSuccess;        /* raised at most once anyway */
}

bool
beringia_framebuffer_info(IOService *framebuffer, BeringiaFramebufferInfo *info)
{
	BeringiaFramebuffer *fb = OSDynamicCast(BeringiaFramebuffer, framebuffer);

	if (!fb || !info || !fb->fVRAM) {
		return false;
	}
	info->vram = fb->fVRAM;
	info->width = fb->fWidth;
	info->height = fb->fHeight;
	info->stride = fb->fStride;
	return true;
}

/* BeringiaDisplayHost's way in: a new, initialised instance under the virtual PCI device. */
IOService *
beringia_framebuffer_create(void)
{
	BeringiaFramebuffer *fb = new BeringiaFramebuffer;

	if (!fb || !fb->init(NULL)) {
		if (fb) {
			fb->release();
		}
		return NULL;
	}
	return fb;
}

/* The kmod_info the kext linker needs (OpenCore's refuses a kext without one); IOKit manages the instances. */
extern "C" {
kern_return_t
beringia_fb_start(kmod_info_t *, void *)
{
	return KERN_SUCCESS;
}

kern_return_t
beringia_fb_stop(kmod_info_t *, void *)
{
	return KERN_SUCCESS;
}

KMOD_EXPLICIT_DECL(com.beringia.framebuffer, "1.0.0",
    beringia_fb_start, beringia_fb_stop)
}
