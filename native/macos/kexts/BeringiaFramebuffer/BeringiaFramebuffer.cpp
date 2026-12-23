// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaFramebuffer: an IOFramebuffer over the boot framebuffer the Beringia loader provides (loader fb=WxH).
 *
 * The memory is the device-tree node /display's "reg" range, outside XNU's RAM; its geometry is the boot console's
 * (boot_args Video, through PE_Video). Linux shows the same memory (/dev/beringia-fb). There is one mode, at the
 * boot geometry, 32 bpp, which this driver describes completely, unlike IONDRVSupport's IOBootNDRV: a 144 Hz detailed
 * timing and an EDID, so that CoreDisplay can build a mode list and a display identity (with IOBootNDRV it found no
 * usable mode, kept the display offline and composited into a virtual framebuffer).
 *
 * No hardware: no cursor and no gamma. The vertical blank is a 144 Hz timer on the work loop that calls every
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
 * outside it; hosted patch 0061 (beringia_fbwb, on by default) gives the framebuffer's pages write-back, so the flag
 * makes WindowServer's stores cached. It is off by default: with WindowServer CPU-bound, macOS made as many frames
 * with it as without (docs/research/2026-12-02-performance-and-limits.md, Performance).
 * beringia_fbbench=1 measures the memory's bandwidth
 * through each mapping type once at start, and that of XNU's own RAM for comparison.
 *
 * The display (IODisplayConnect, then AppleDisplay) is created by the kernel open, and CoreDisplay's
 * IOFBCreateSharedCursor computes the connection's online bit only on its first pass (the 0x1de sentinel). If that
 * pass happens while the connects are being created, AppleDisplay has not attached yet and the connection stays
 * offline: CoreDisplay builds no mode list and composites into a virtual framebuffer. So the driver opens the
 * framebuffer early (beringiaEarlyOpenOn, 2 s after start) to let the display attach first, and also supports the
 * connect-change interrupt, raised shortly after an IODisplay appears under it, as a monitor being plugged in
 * would; CoreDisplay then rebuilds the connection with the display present.
 */
#include <IOKit/IOLib.h>
#include <IOKit/IOPlatformExpert.h>
#include <IOKit/IODeviceMemory.h>
#include <IOKit/IOUserClient.h>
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
#include <libkern/c++/OSBoolean.h>
#include <mach/kmod.h>
#include <kern/task.h>
#include <sys/proc.h>
#include <pexpert/pexpert.h>
#include <libkern/c++/OSNumber.h>
#include "BeringiaFbProbe.h"
#include "BeringiaDisplayTiming.h"

/*
 * T13 online probe (run 20261204 experiments): CoreDisplay's IOFBUpdateConnectState (0x7ff804fc4e94) computes the
 * connection's online bit as (IODisplayForFramebuffer(conn->service) != 0), i.e. whether an IODisplay-conforming
 * service is a descendant of the IOFramebuffer service at that instant (bit 0 at connect+0x9c).  Log the same
 * answer at each user open so the live runs can separate "attached too late" from "lookup miss".
 */
static bool
beringiaFBOwnsDisplay(IORegistryEntry *entry)
{
	for (const OSMetaClass *mc = entry ? entry->getMetaClass() : nullptr; mc; mc = mc->getSuperClass()) {
		if (strcmp(mc->getClassName(), "IODisplay") == 0) {
			return true;
		}
	}
	return false;
}

static bool
beringiaFBDisplayPresent(IORegistryEntry *root)
{
	OSIterator *outer = root ? root->getChildIterator(gIOServicePlane) : nullptr;
	IORegistryEntry *child;
	bool found = false;

	while (!found && outer && (child = OSDynamicCast(IORegistryEntry, outer->getNextObject())) != nullptr) {
		OSIterator *inner;

		if (beringiaFBOwnsDisplay(child)) {
			found = true;
			break;
		}
		inner = child->getChildIterator(gIOServicePlane);
		while (inner) {
			IORegistryEntry *entry = OSDynamicCast(IORegistryEntry, inner->getNextObject());

			if (!entry) {
				break;
			}
			if (beringiaFBOwnsDisplay(entry)) {
				found = true;
				break;
			}
		}
		OSSafeReleaseNULL(inner);
	}
	OSSafeReleaseNULL(outer);
	return found;
}

/* the calling process's name, for the probes ("kernel" for the kernel task) */
static void
beringiaFBCaller(char *name, size_t len)
{
	strlcpy(name, "kernel", len);
	if (current_task() != kernel_task) {
		proc_selfname(name, len);
	}
}

#define TRACE(fmt, ...) do { \
	static int traced; \
	if (traced < 4) { \
		traced++; \
		IOLog("BeringiaFramebuffer: " fmt "\n", ##__VA_ARGS__); \
	} \
} while (0)

enum {
	kModeBoot = 1,                  /* boot display mode */
	kModeCustomA = 2,               /* alternating dynamic custom mode IDs (VMwareGfx pattern) */
	kModeCustomB = 3,
	kBeringiaModeClientType = 0x42524E47, /* 'BRNG': custom IOUserClient for dynamic mode changes */
	kBeringiaModeSetCustom = 0,     /* scalar[0]=width, scalar[1]=height */
	kBeringiaModeGetInfo = 1,       /* out[0]=width, out[1]=height, out[2]=vramCapacity */
	kVBLClients = 4,                /* IOFramebuffer's own handler and the display pipe's, with room to spare */
};

/*
 * The runtime class name is load-bearing.  CoreDisplay's _GetGPUVendorForFramebufferService
 * (0x7ff80509120c) calls IOObjectCopyClass(service) (CoreDisplay stub 0x7ff8050a5838) and then
 * CFStringFind(classString, key, 1) (stub 0x7ff8050a530a -> CFStringFind 0x7ff802bb4d28); option 1
 * is kCFCompareCaseInsensitive, so it is a case-insensitive substring search of the class NAME, not a
 * property lookup.  "AppleParavirt" (CFString at 0x7ff8405273f8) is the vendor code 0x10; without it
 * the mask stays 0 and CoreDisplay::UseIOPresentment (0x7ff804fbd71e) disables the IOSurface display
 * pool.  Hence the class is not simply BeringiaFramebuffer (see start()).
 */
class BeringiaAppleParavirtFramebuffer : public IOFramebuffer
{
	OSDeclareDefaultStructors(BeringiaAppleParavirtFramebuffer);

	friend bool beringia_framebuffer_info(IOService *, BeringiaFramebufferInfo *);
	friend bool beringia_framebuffer_hold_vbl(IOService *, void *);
	friend IOService *beringia_framebuffer_create(unsigned long long);
	friend class BeringiaModeUserClient;

	IODeviceMemory *fVRAM;     /* the provider's range 0: the whole reserved framebuffer region */
	IOByteCount fVRAMCapacity; /* total reserved bytes available for dynamic modes */
	UInt32 fBootWidth, fBootHeight, fBootStride;
	UInt32 fWidth, fHeight, fStride;
	IODisplayModeID fCurMode;
	bool fHasCustomMode;
	IODisplayModeID fCustomModeId;
	UInt32 fCustomWidth, fCustomHeight;
	bool fDynamicConnectPending;
	UInt32 fVBlank;
	UInt8 fEDID[128];
	/* the connect-change interrupt IOFramebuffer registers ('dci ') */
	IOFBInterruptProc fConnectProc;
	OSObject *fConnectTarget;
	void *fConnectRef;
	bool fConnectRaised;
	UInt32 fConnectRaises;          /* T13: the boot raise, then one more once WindowServer has set a mode */
	bool fConnectSecondPending;
	bool fNotifyPending;            /* T13: re-deliver the mode/online notifications the early open sent to no client */
	UInt32 fNotifyStage;
	bool fReconnectPending;         /* T13: destroy/recreate the display connects after the display pipe exists */
	IONotifier *fDisplayNotifier;
	IOTimerEventSource *fConnectTimer;
	thread_call_t fOpenCall;
	bool fStopping;
	/*
	 * The vertical blank contract, from IOGraphicsFamily: IOFramebuffer::open (0x19a84) registers its own handler
	 * through registerForInterruptType(kIOFBVBLInterruptType = 'vbl ', handleVBL, ...) and switches it with
	 * setInterruptState.  handleVBL (0x14808) writes the VBL count and time into the shared cursor memory
	 * (this+0x90, allocated by createSharedCursor 0xd200 at this+0xa0); setVBLTiming (0x17500) derives the period
	 * from the mode's pixel count and pixel clock, and getTimeOfVBL (0xecf2) extrapolates from it.  The reference
	 * AppleParavirtFramebuffer implements the same contract in registerForInterruptType (0x6dd4), setInterruptState
	 * (0x7214) and setVBLTimer (0x5800).
	 *
	 * The vertical blank. fVBLLock (a spin lock: setInterruptState comes from the display pipe with the pipe's gate
	 * held) guards the clients, fVBLTimer, fVBLWorkLoop, and the arming. fVBLTimer runs on its own dedicated work
	 * loop (fVBLWorkLoop), NOT on IOFramebuffer's graphics work loop (getWorkLoop()): during shutdown
	 * (kPEPagingOff) or display teardown WindowServer can hold the graphics gate while sleeping in the display
	 * pipe's transaction_queue_idle_gated waiting for the next VBL (run 20261217-090431 stall-threads.txt), which
	 * deadlocked when the VBL timer also needed the graphics gate. Both VBL handlers (IOFramebuffer::handleVBL and
	 * BeringiaDisplayPipe::vblInterrupt) are hardware-interrupt-style leaf handlers that never take either the
	 * graphics gate or the pipe's gate, so fVBLWorkLoop sits at the bottom of the lock order.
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
	IOWorkLoop *fVBLWorkLoop;
	IOTimerEventSource *fVBLTimer;
	UInt64 fVBLBase;           /* absolute time of VBL 0: beringia_vblphase, or the first arm with beringia_vblgrid=0 */
	UInt64 fVBLPeriod;         /* absolute time from one VBL to the next, IOFramebuffer's own (setVBLTiming) */
	bool fVBLFromZero;         /* the grid starts at absolute time 0 (default), not at the first arm */
	UInt64 fVBLFrame;          /* the number of the VBL the timer is armed for */
	UInt64 fVBLTicks;          /* VBLs delivered */
	UInt64 fVBLLateTicks;       /* delivered after their grid deadline */
	UInt64 fVBLSkipped;         /* future grid points skipped while catching up */
	UInt32 fVBLMode;           /* beringia_vbl: 0 none, 1 while enabled (default), 2 on every tick */
	bool fVBLArmed;
	bool fCopyback;            /* beringia_fbcache: tell CoreDisplay the memory may be cached */

	static UInt32 refreshFor(UInt32 w, UInt32 h)
	{
		UInt64 total = (UInt64)(w + kHBlank) * (h + kVBlank);
		if (total * kRefreshHz / 10000ULL <= 0xffffULL) {
			return kRefreshHz;
		}
		if (total * 120ULL / 10000ULL <= 0xffffULL) {
			return 120;
		}
		return 60;
	}
	static UInt64 pixelClockFor(UInt32 w, UInt32 h)
	{
		return (UInt64)(w + kHBlank) * (h + kVBlank) * refreshFor(w, h);
	}
	UInt64 pixelClock(void) const
	{
		return pixelClockFor(fWidth, fHeight);
	}
	/* EDID's detailed timing has 12-bit active fields and a 16-bit 10 kHz pixel clock: a larger mode cannot be
	 * described (4096 would wrap to 0), so start() / setCustomMode() refuses it. */
	static bool edidFitsFor(UInt32 w, UInt32 h)
	{
		return w >= 640 && w <= 4095 && h >= 480 && h <= 4095 && pixelClockFor(w, h) / 10000ULL <= 0xffffULL;
	}
	bool edidFits(void) const
	{
		return edidFitsFor(fWidth, fHeight);
	}
	bool modeGeom(IODisplayModeID mode, UInt32 *w, UInt32 *h, UInt32 *stride) const
	{
		if (mode == kModeBoot) {
			*w = fBootWidth;
			*h = fBootHeight;
			*stride = fBootStride;
			return true;
		}
		if (fHasCustomMode && mode == fCustomModeId) {
			*w = fCustomWidth;
			*h = fCustomHeight;
			*stride = fCustomWidth * 4;
			return true;
		}
		return false;
	}
	IOReturn setCustomMode(UInt32 w, UInt32 h);
	void buildEDIDFor(UInt32 w, UInt32 h);
	void buildEDID(void) { buildEDIDFor(fWidth, fHeight); }
	static bool displayAppeared(void *target, void *refCon, IOService *display, IONotifier *notifier);
	static void raiseConnectChange(OSObject *owner, IOTimerEventSource *sender);
	void sendOnlineNotification(void);
	void reconnectDisplays(void);
	static void earlyOpen(thread_call_param_t self, thread_call_param_t unused);
	static void earlyConnect(thread_call_param_t self, thread_call_param_t unused);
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
	virtual IOReturn open(void) APPLE_KEXT_OVERRIDE;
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
	using IOFramebuffer::newUserClient;
	virtual IOReturn newUserClient(task_t owningTask, void *securityID, UInt32 type,
	    IOUserClient **handler) APPLE_KEXT_OVERRIDE;
	virtual IOReturn message(UInt32 type, IOService *provider, void *argument = 0) APPLE_KEXT_OVERRIDE;
	using IORegistryEntry::setProperty;
	virtual bool setProperty(const char *aKey, unsigned long long aValue,
	    unsigned int aNumberOfBits) APPLE_KEXT_OVERRIDE;
	virtual IOReturn registerForInterruptType(IOSelect interruptType, IOFBInterruptProc proc, OSObject *target,
	    void *ref, void **interruptRef) APPLE_KEXT_OVERRIDE;
};

/* Out-of-line definitions below keep using this name; it is the same class as far as C++ is concerned. */
typedef BeringiaAppleParavirtFramebuffer BeringiaFramebuffer;

OSDefineMetaClassAndStructors(BeringiaAppleParavirtFramebuffer, IOFramebuffer);

/* A 128-byte EDID 1.3: one detailed timing (the mode), a monitor name, the range limits.  CoreDisplay's readers
 * fix the layout used below: _IODisplayEDIDName (0x7ff804fccd58) scans the four 18-byte descriptors at 0x36 for
 * tag 0xfc and takes the name from descriptor+5; ParseMonitorDescriptor (0x7ff804fd1b34) reads tag 0xfd's range
 * limits at descriptor+5/+6; InstallFromEDIDDesc (0x7ff804fd1c5d) reads the detailed timing: pixel clock in 10 kHz
 * units at bytes 0-1, active/blanking with high nibbles in bytes 4/7, sync offset/pulse in 8/9/10 with high bits
 * in 11, physical size in 12-14, and sync flags in byte 17. */
void
BeringiaFramebuffer::buildEDIDFor(UInt32 w, UInt32 h)
{
	UInt8 *e = fEDID, sum = 0;
	UInt8 *d;
	UInt64 clk = pixelClockFor(w, h) / 10000;      /* EDID unit: 10 kHz */
	UInt64 total = (UInt64)(w + kHBlank) * (h + fVBlank);
	UInt32 hmm = w * 264 / 1000, vmm = h * 264 / 1000;  /* ~96 dpi */
	UInt32 vmin = (UInt32)(clk * 10000 / total);
	UInt32 vmax = (UInt32)((clk * 10000 + total - 1) / total);
	UInt32 hmin = (UInt32)(clk * 10 / (w + kHBlank));
	UInt32 hmax = (UInt32)((clk * 10 + (w + kHBlank) - 1) / (w + kHBlank));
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
	d[2] = (UInt8)w;
	d[3] = (UInt8)kHBlank;
	d[4] = (UInt8)(((w >> 8) & 0xf) << 4 | ((kHBlank >> 8) & 0xf));
	d[5] = (UInt8)h;
	d[6] = (UInt8)fVBlank;
	d[7] = (UInt8)(((h >> 8) & 0xf) << 4 | ((fVBlank >> 8) & 0xf));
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
	d = e + 90;                             /* range limits bracketing the quantized detailed timing */
	d[3] = 0xfd;
	d[5] = (UInt8)(vmin < 60 ? vmin : 60);  /* minimum vertical, Hz */
	d[6] = (UInt8)(vmax > kRefreshHz ? vmax : kRefreshHz); /* maximum vertical, Hz */
	d[7] = (UInt8)hmin;                     /* minimum horizontal, kHz */
	d[8] = (UInt8)(hmax < 255 ? hmax : 255);/* maximum horizontal, kHz: no 8-bit saturation */
	d[9] = (UInt8)((clk + 999) / 1000);     /* max pixel clock, rounded up to 10 MHz units */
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

/* Custom IOUserClient (`type = 'BRNG'`) allowing beringia-agent --gui to register a dynamic custom display mode
 * (VMwareGfx pattern) without root privileges. */
class BeringiaModeUserClient : public IOUserClient
{
	OSDeclareDefaultStructors(BeringiaModeUserClient);

	BeringiaFramebuffer *fOwner;

public:
	virtual bool start(IOService *provider) APPLE_KEXT_OVERRIDE
	{
		fOwner = OSDynamicCast(BeringiaFramebuffer, provider);
		return fOwner != nullptr && IOUserClient::start(provider);
	}

	virtual IOReturn clientClose(void) APPLE_KEXT_OVERRIDE
	{
		fOwner = nullptr;
		terminate();
		return kIOReturnSuccess;
	}

	virtual IOReturn externalMethod(uint32_t selector, IOExternalMethodArguments *args,
	    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference) APPLE_KEXT_OVERRIDE
	{
		if (!fOwner || !args) {
			return kIOReturnNotReady;
		}
		if (selector == kBeringiaModeSetCustom) {
			if (args->scalarInputCount < 2 || !args->scalarInput) {
				return kIOReturnBadArgument;
			}
			return fOwner->setCustomMode((UInt32)args->scalarInput[0], (UInt32)args->scalarInput[1]);
		}
		if (selector == kBeringiaModeGetInfo) {
			if (args->scalarOutputCount < 3 || !args->scalarOutput) {
				return kIOReturnBadArgument;
			}
			args->scalarOutput[0] = fOwner->fWidth;
			args->scalarOutput[1] = fOwner->fHeight;
			args->scalarOutput[2] = fOwner->fVRAMCapacity;
			args->scalarOutputCount = 3;
			return kIOReturnSuccess;
		}
		return kIOReturnUnsupported;
	}
};

OSDefineMetaClassAndStructors(BeringiaModeUserClient, IOUserClient);

IOReturn
BeringiaFramebuffer::setCustomMode(UInt32 w, UInt32 h)
{
	w &= ~7U;
	h &= ~1U;
	if (w < 640 || w > 3840 || h < 480 || h > 2160) {
		return kIOReturnBadArgument;
	}
	if ((UInt64)w * 4ULL * h > fVRAMCapacity) {
		IOLog("BeringiaFramebuffer: custom mode %ux%u exceeds VRAM capacity %llu\n",
		    w, h, (unsigned long long)fVRAMCapacity);
		return kIOReturnNoMemory;
	}
	if (!edidFitsFor(w, h)) {
		return kIOReturnUnsupportedMode;
	}
	if (w == fBootWidth && h == fBootHeight) {
		if (!fHasCustomMode) {
			return kIOReturnSuccess;
		}
		fHasCustomMode = false;
		buildEDIDFor(fBootWidth, fBootHeight);
	} else {
		if (fHasCustomMode && fCustomWidth == w && fCustomHeight == h) {
			return kIOReturnSuccess;
		}
		fCustomModeId = (fCustomModeId == kModeCustomA) ? kModeCustomB : kModeCustomA;
		fCustomWidth = w;
		fCustomHeight = h;
		fHasCustomMode = true;
		buildEDIDFor(w, h);
	}
	IOLog("BeringiaFramebuffer: registered dynamic mode %ux%u @ %u Hz (id %d, vram %llu KiB)\n",
	    w, h, (unsigned)refreshFor(w, h), (int)(fHasCustomMode ? fCustomModeId : kModeBoot),
	    (unsigned long long)(fVRAMCapacity >> 10));
	if (fConnectTimer && fConnectProc) {
		fDynamicConnectPending = true;
		fConnectTimer->setTimeoutMS(20);
	}
	return kIOReturnSuccess;
}

/*
 * The instance that matches the device tree node does not drive the display itself: it creates the virtual PCI device
 * under the node and a framebuffer under that, because GPUWrangler lists a GPU only with an IOPCIDevice ancestor (see
 * BeringiaPCI.h). The instance under the PCI device (fHosted) does the work.
 */
/* H2 experiment, default on (beringia_fbident=0 disables): publish the property named after the framebuffer class.
 * CoreDisplay's binary has "AppleParavirtFramebuffer" and "Can't get value for key '%s'" next to each other in a
 * registry-dump/triage diagnostic (CoreDisplay.bin file offsets 0x11db21 and 0x11dd6d, vmaddrs 0x7ff8050cbb21 /
 * 0x7ff8050cbd6d), so some diagnostic asks for it; nothing shows that the present path consumes it.  The effective
 * vendor identity is the class name, not this property (see the class definition and start()). */
static bool
beringiaFBIdent(void)
{
	UInt32 v = 1;

	return !PE_parse_boot_argn("beringia_fbident", &v, sizeof(v)) || v != 0;
}

/* T13 experiment, default on (beringia_fbnotify=0 disables): IOFramebuffer::open() sends the display-mode and
 * online-change notifications (kIOFBNotifyDisplayModeDidChange, then kIOFBNotifyOnlineChange only when the online state
 * differs from the last one notified) while holding the gate. Our earlyOpen opens the framebuffer before WindowServer's
 * IOFramebufferUserClient exists, so that notification reaches nobody and the "last notified" byte stays at online;
 * WindowServer's own open then returns early (IOFramebuffer::open sets 0x198 bit 0 on the first open). CoreDisplay
 * therefore builds the CGX display device from a state it was never told changed. After WindowServer sets a mode
 * (raise #2), re-deliver the same two notifications once its client is up. */
static bool
beringiaFBNotify(void)
{
	UInt32 v = 1;

	return !PE_parse_boot_argn("beringia_fbnotify", &v, sizeof(v)) || v != 0;
}

/* T13 online fix (default on for now): the early open.  CoreDisplay's IOFBCreateSharedCursor (0x7ff804fcb333)
 * computes the connect's online byte through IOFBUpdateConnectState (0x7ff804fc4e94, online at connect+0x9c bit 0)
 * and then writes the 0x101 "built" sentinel at connect+0x1de; the whole loop is gated on byte 0x1de being 0, so
 * every later IOFBCreateSharedCursor for that connect skips the update (dump: gate at line 127, sentinel at line
 * 447).  Without the early open the kernel open that creates the connects happens inside that same first
 * IOFBCreateSharedCursor, before AppleDisplay has attached, and online is frozen at 0.  With it, AppleDisplay is
 * already present when WindowServer's only update runs.  beringia_earlyopen=0 leaves the first open to
 * WindowServer. */
static bool
beringiaEarlyOpenOn(void)
{
	UInt32 v = 1;

	return !PE_parse_boot_argn("beringia_earlyopen", &v, sizeof(v)) || v != 0;
}

/* beringia_connects: create the IODisplayConnect nubs from a thread call at start, without opening the
 * framebuffer, so AppleDisplay can attach before WindowServer's first open.  Use with beringia_earlyopen=0;
 * off by default. */
static bool
beringiaConnects(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_connects", &v, sizeof(v)) && v != 0;
}

/* beringia_noaperture: deny the direct VRAM aperture mapping (T13 experiment).  If WindowServer composites into
 * the mapped framebuffer it never presents through the display pipe; denying the aperture forces the pooled
 * DisplaySurface/DisplayPipe path if the stack can fall back.  Off by default. */
static bool
beringiaNoAperture(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_noaperture", &v, sizeof(v)) && v != 0;
}

/* T13 experiment, off by default (beringia_fbreconnect=1 enables): CoreDisplay builds the CGX display device before
 * the IOPresentment display pipe exists (run 20261203-164010: device at 7722.03-7722.09 s, the pipe's type-4 opens
 * and copyCapabilities at 7722.46-7722.47 s), so FindDisplayPipeForService has nothing to find and the display stays
 * virtual. About 5 s after the userspace mode set, destroy and recreate the IODisplayConnect nubs exactly as
 * IOFramebuffer::extProcessConnectionChange does, so WindowServer re-runs display setup with the pipe now present. */
static bool
beringiaFBReconnect(void)
{
	UInt32 v = 0;

	return PE_parse_boot_argn("beringia_fbreconnect", &v, sizeof(v)) && v != 0;
}

/* IODisplayWrangler is only forward-declared in the shipped IODisplay.h (its methods live behind
 * IOFRAMEBUFFER_PRIVATE); these are the exported symbols extProcessConnectionChange itself calls. */
extern "C" {
bool beringiaMakeDisplayConnects(IOFramebuffer *) __asm("__ZN17IODisplayWrangler19makeDisplayConnectsEP13IOFramebuffer");
void beringiaDestroyDisplayConnects(IOFramebuffer *)
    __asm("__ZN17IODisplayWrangler22destroyDisplayConnectsEP13IOFramebuffer");
}

bool
BeringiaFramebuffer::start(IOService *provider)
{
	PE_Video video;
	IODeviceMemory *mem;

	fConnectRaised = false;
	fConnectRaises = 0;
	fConnectSecondPending = false;
	fNotifyPending = false;
	fNotifyStage = 0;
	fReconnectPending = false;
	fCurMode = kModeBoot;
	fHasCustomMode = false;
	fCustomModeId = kModeCustomB;
	fCustomWidth = 0;
	fCustomHeight = 0;
	fDynamicConnectPending = false;
	bzero(&video, sizeof(video));
	if (!getPlatform() || getPlatform()->getConsoleInfo(&video) != kIOReturnSuccess || !video.v_baseAddr ||
	    video.v_depth != 32 || !video.v_width || !video.v_height || video.v_rowBytes < video.v_width * 4) {
		IOLog("BeringiaFramebuffer: no 32 bpp boot framebuffer (base %#lx depth %lu)\n",
		    (unsigned long)video.v_baseAddr, (unsigned long)video.v_depth);
		return false;
	}
	fBootWidth = fWidth = (UInt32)video.v_width;
	fBootHeight = fHeight = (UInt32)video.v_height;
	fBootStride = fStride = (UInt32)video.v_rowBytes;
	IOByteCount bootLen = (IOByteCount)fStride * fHeight;
	if (fVRAMCapacity < bootLen) {
		fVRAMCapacity = bootLen;
	}
	/* The fixed CVT-RB mode's vertical blanking: 77 lines, at least 460 us at 144 Hz. */
	fVBlank = kVBlank;
	fVBLTicks = fVBLLateTicks = fVBLSkipped = 0;
	/* provider memory: the device-tree node describes the region the loader reserved; a virtual PCI device has no
	 * bars, and BeringiaDisplayHost passes the full DT capacity via beringia_framebuffer_create(vramCap) */
	mem = provider->getDeviceMemoryWithIndex(0);
	if (mem) {
		if (video.v_baseAddr < mem->getPhysicalAddress() ||
		    video.v_baseAddr + bootLen > mem->getPhysicalAddress() + mem->getLength()) {
			IOLog("BeringiaFramebuffer: the boot framebuffer is not inside the provider's memory\n");
			return false;
		}
		IOByteCount avail = mem->getLength() - (video.v_baseAddr - mem->getPhysicalAddress());
		if (avail > fVRAMCapacity) {
			fVRAMCapacity = avail;
		}
		fVRAM = IODeviceMemory::withSubRange(mem, video.v_baseAddr - mem->getPhysicalAddress(), fVRAMCapacity);
	} else if (OSDynamicCast(IOPCIDevice, provider) != NULL) {
		fVRAM = IODeviceMemory::withRange(video.v_baseAddr, fVRAMCapacity);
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
		 * scrolled at half the rate with it (docs/research/2026-12-02-performance-and-limits.md, Performance),
		 * so there it is opt-in */
		bool pipe = PE_parse_boot_argn("beringia_pci", &pci, sizeof(pci)) && pci &&
		    !(PE_parse_boot_argn("beringia_accel", &accel, sizeof(accel)) && !accel);

		fVBLMode = PE_parse_boot_argn("beringia_vbl", &v, sizeof(v)) ? v : (pipe ? 1 : 0);
		/*
		 * The VBL grid. kFrameTimeNs is the whole-nanosecond period IOFramebuffer computes from this mode's pixel count
		 * over its pixel clock (setVBLTiming), so the two cannot drift apart. Until a VBL has
		 * come, IOFramebuffer's shared VBL time is 0, and getTimeOfVBL puts VBLs on that period's grid from
		 * absolute time 0; with VBL throttling (its default) a VBL every five seconds or so then moves that grid
		 * to the timer's. So the timer's grid starts at absolute time 0 too, plus beringia_vblphase microseconds
		 * (default 0, an experiment knob). beringia_vblgrid=0 starts it at the first arm instead, as the first
		 * version did, which put it at whatever phase the boot left it.
		 */
		nanoseconds_to_absolutetime(kFrameTimeNs, &fVBLPeriod);
		fVBLFromZero = !(PE_parse_boot_argn("beringia_vblgrid", &v, sizeof(v)) && v == 0);
		if (fVBLFromZero) {
			v = 0;
			PE_parse_boot_argn("beringia_vblphase", &v, sizeof(v));
			nanoseconds_to_absolutetime((UInt64)v * 1000ULL, &fVBLBase);
			fVBLBase %= fVBLPeriod;
		}
		/* off by default: it makes WindowServer's stores cached only with hosted patch 0061 (beringia_fbwb), and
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
	if (fVBLMode) {
		fVBLWorkLoop = IOWorkLoop::workLoop();
		if (!fVBLWorkLoop) {
			IOLog("BeringiaFramebuffer: no work loop for the vertical blank\n");
			return false;
		}
	}
	IOLog("BeringiaFramebuffer: %ux%u, %u bytes per row, at %#llx; %u lines of vertical blanking, %llu Hz pixel clock; "
	    "VBL %s, grid %s +%llu, period %llu; %s\n", fWidth, fHeight, fStride,
	    (unsigned long long)fVRAM->getPhysicalAddress(), fVBlank, (unsigned long long)pixelClock(),
	    fVBLMode == 0 ? "off" : fVBLMode == 2 ? "on every tick" : "on", fVBLFromZero ? "from 0" : "from the first arm",
	    (unsigned long long)fVBLBase, (unsigned long long)fVBLPeriod,
	    fCopyback ? "copy-back VRAM" : "write-combining VRAM");
	/*
	 * The framebuffer's place on its GPU, as AppleParavirtFramebuffer::start (0x54c8) sets it.  Its disassembly:
	 * 0x550a MOV RDI,R14 (the provider) / CALL getRegistryEntryID / 0x551f setProperty(this,"IOFBDependentID",
	 * providerID, 0x40), all BEFORE the base start at 0x553b; after the base returns, 0x556c calls
	 * getRegistryEntryID(this), 0x557c OSNumber::withNumber(value,0x40), then withNumber(0,0x20), and publishes
	 * both under IOFBDependentID/IOFBDependentIndex.  IOFBController::copyController (0x9eb2) groups controllers
	 * by the OSNumber IOFBDependentID during the base's start; IOFramebuffer::open (0x19a84) reads the index
	 * with unsigned32BitValue and stores this in controller->fFbs[index] (0 when absent, panic above 0x1f).
	 */
	setProperty("IOFBDependentID", provider->getRegistryEntryID(), 64);
	if (!IOFramebuffer::start(provider)) {
		return false;
	}
	/* then, as AppleParavirtFramebuffer does after the base's start (0x556c/0x557c/0x55e4), the framebuffer's own
	 * registry ID and its index on the GPU: these are the properties CoreDisplay sees on the framebuffer service. */
	setProperty("IOFBDependentID", getRegistryEntryID(), 64);
	setProperty("IOFBDependentIndex", (unsigned long long)0, 32);
	IOLog("BeringiaFramebuffer: IOFBDependentID %#llx (this framebuffer), IOFBDependentIndex 0; provider %s %#llx\n",
	    getRegistryEntryID(), provider->getName(), provider->getRegistryEntryID());
	/* CoreDisplay's vendor classifier reads the service's CLASS NAME, not a property:
	 * _GetGPUVendorForFramebufferService (0x7ff80509120c) does IOObjectCopyClass(service) (stub 0x7ff8050a5838)
	 * then CFStringFind(classString, key, 1) (stub 0x7ff8050a530a -> CFStringFind 0x7ff802bb4d28), with the keys
	 * at 0x7ff8405273d8 "Intel" -> 2, 0x7ff8405233b8 "AMD" -> 4, 0x7ff8405273f8 "AppleParavirt" -> 0x10 and
	 * 0x7ff84051f8b8 "NVDA" -> 8.  Option 1 is kCFCompareCaseInsensitive and the search is a substring, so the
	 * class name BeringiaAppleParavirtFramebuffer matches (see the class definition).  No match gives 1, which
	 * the caller ORs into _DAT_7ff843a1abc4 and then clears bit 0 (0x7ff805091470/0x7ff80509147e), leaving mask
	 * 0; CoreDisplay::UseIOPresentment (0x7ff804fbd71e) then always returns false, so the IOSurface display
	 * surface pool is never used and type-4 plane words stay zero.  The property below is harmless and kept for
	 * diagnostics, but this classifier does not read it. */
	setProperty("AppleParavirt", kOSBooleanTrue);
	IOLog("BeringiaFramebuffer: published the AppleParavirt vendor property (diagnostic; the class name is what "
	    "CoreDisplay classifies)\n");
	if (beringiaFBIdent()) {
		setProperty("AppleParavirtFramebuffer", kOSBooleanTrue);
		IOLog("BeringiaFramebuffer: published the AppleParavirtFramebuffer identity property (beringia_fbident)\n");
	}
	/*
	 * Early open.  The kernel open (inside CoreDisplay's IOFramebufferServerOpen) is what creates the
	 * IODisplayConnect nubs: updateOnline -> displaysOnline -> IODisplayWrangler::makeDisplayConnects
	 * (IOFramebuffer::open 0x19a84, displaysOnline 0x18274).  CoreDisplay's IOFBCreateSharedCursor
	 * (0x7ff804fcb333) runs IOFBUpdateConnectState (0x7ff804fc4e94) only while connect+0x1de is 0 and writes
	 * the 0x101 sentinel there on that first pass; later opens reuse the connect and skip the update.  If the
	 * connects appear during that same IOFramebufferServerOpen call, no AppleDisplay has attached yet, so
	 * IODisplayForFramebuffer returns 0 and online is frozen at 0.  Opening here, 2 s before WindowServer,
	 * lets AppleDisplay attach first, so WindowServer's first (and only) update computes online 1.
	 * beringia_earlyopen=0 leaves that first open to WindowServer; beringia_connects=1 creates the nubs
	 * without opening.
	 */
	if (beringiaEarlyOpenOn()) {
		fOpenCall = thread_call_allocate(&BeringiaFramebuffer::earlyOpen, this);
		if (fOpenCall) {
			uint64_t deadline;

			retain();
			clock_interval_to_deadline(2, kSecondScale, &deadline);
			if (thread_call_enter_delayed(fOpenCall, deadline)) {
				release();      /* already pending: cannot happen for a fresh call */
			}
			IOLog("BeringiaFramebuffer: early open scheduled (2 s)\n");
		} else {
			IOLog("BeringiaFramebuffer: early open not scheduled (no thread call)\n");
		}
	} else if (beringiaConnects()) {
		fOpenCall = thread_call_allocate(&BeringiaFramebuffer::earlyConnect, this);
		if (fOpenCall) {
			uint64_t deadline;

			retain();
			clock_interval_to_deadline(2, kSecondScale, &deadline);
			if (thread_call_enter_delayed(fOpenCall, deadline)) {
				release();
			}
			IOLog("BeringiaFramebuffer: early connect scheduled (2 s, no open)\n");
		}
	} else {
		IOLog("BeringiaFramebuffer: no early open or connect (beringia_earlyopen=0)\n");
	}
	return true;
}

void
BeringiaFramebuffer::earlyOpen(thread_call_param_t param, thread_call_param_t unused)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)param;
	IOReturn r;

	IOLog("BeringiaFramebuffer: early open enters\n");
	if (self->fStopping) {
		self->release();        /* stopped: do not open a dead framebuffer */
		return;
	}
	r = self->open();
	IOLog("BeringiaFramebuffer: opened at boot: %#x\n", r);
	self->release();
}

/* beringia_connects: create the IODisplayConnect nubs without opening the framebuffer.  If IODisplayWrangler
 * accepts it, AppleDisplay attaches here, before WindowServer's first open, and the online byte (computed in
 * that open's IOFBCreateSharedCursor) sees it. */
void
BeringiaFramebuffer::earlyConnect(thread_call_param_t param, thread_call_param_t unused)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)param;
	bool made;

	IOLog("BeringiaFramebuffer: early connect enters\n");
	if (self->fStopping) {
		self->release();
		return;
	}
	made = beringiaMakeDisplayConnects(self);
	IOLog("BeringiaFramebuffer: early makeDisplayConnects -> %u\n", made ? 1 : 0);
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
		IOWorkLoop *wl;

		/* the timer and its dedicated work loop leave under the lock, so setInterruptState and registerVBL
		 * cannot arm it again; disabled first, so a tick's own wakeAtTime after this is a no-op and a callout
		 * already queued finds it disabled; removeEventSource takes fVBLWorkLoop's gate, so it also waits for
		 * any tick currently running */
		IOSimpleLockLock(fVBLLock);
		timer = fVBLTimer;
		fVBLTimer = NULL;
		wl = fVBLWorkLoop;
		fVBLWorkLoop = NULL;
		bzero(fVBL, sizeof(fVBL));
		fVBLArmed = false;
		IOSimpleLockUnlock(fVBLLock);
		if (timer) {
			timer->disable();
			timer->cancelTimeout();
			if (wl) {
				wl->removeEventSource(timer);
			}
			timer->release();
		}
		OSSafeReleaseNULL(wl);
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
	OSSafeReleaseNULL(fVBLWorkLoop);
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
			UInt64 catchup = self->vblFrameAfter(now);
			self->fVBLLateTicks++;
			self->fVBLSkipped += catchup - self->fVBLFrame;
			self->fVBLFrame = catchup;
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
			IOLog("BeringiaFramebuffer: VBL %llu (%u handler%s), late %llu, skipped %llu\n",
				t, n, n == 1 ? "" : "s", self->fVBLLateTicks, self->fVBLSkipped);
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
	IOWorkLoop *wl = (!have && !fStopping && fVBLWorkLoop) ? fVBLWorkLoop : NULL;
	if (wl) {
		wl->retain();
	}
	IOSimpleLockUnlock(fVBLLock);
	if (!have) {
		if (!wl) {
			IOLog("BeringiaFramebuffer: no work loop for the vertical blank (%s)\n",
			    target ? target->getMetaClass()->getClassName() : "(no target)");
			return kIOReturnNotReady;
		}
		timer = IOTimerEventSource::timerEventSource(kIOTimerEventSourceOptionsPriorityHigh, this,
		    &BeringiaFramebuffer::vblTick);
		if (timer && wl->addEventSource(timer) != kIOReturnSuccess) {
			OSSafeReleaseNULL(timer);
		}
		if (!timer) {
			wl->release();
			IOLog("BeringiaFramebuffer: no timer for the vertical blank\n");
			return kIOReturnNoResources;
		}
		/*
		 * Installed only while the framebuffer is not stopping: stop() sets fStopping before it takes fVBLLock to
		 * remove fVBLTimer, so a timer installed after that would stay on the work loop and tick on a freed
		 * framebuffer (the pipe registers again from displayModeDidChange during termination).
		 */
		IOSimpleLockLock(fVBLLock);
		if (!fVBLTimer && !fStopping && fVBLWorkLoop == wl) {
			fVBLTimer = timer;      /* the reference timerEventSource returned */
			timer = NULL;
		}
		IOSimpleLockUnlock(fVBLLock);
		if (timer) {                    /* another registration added one meanwhile, or stopping */
			wl->removeEventSource(timer);
			OSSafeReleaseNULL(timer);
		}
		wl->release();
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
	 * without hosted patch 0061 (beringia_fbwb=0) the three numbers above come out alike. The framebuffer's reads come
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

/* An IODisplay was matched; if it is ours (IODisplay -> IODisplayConnect -> this), raise the interrupt soon.
 * IODisplayWrangler::makeDisplayConnects (0x7720) creates the IODisplayConnect and does connect->attach(fb), so
 * the connect's provider is this framebuffer and the IODisplay nub's provider is that connect. */
bool
BeringiaFramebuffer::displayAppeared(void *target, void *refCon, IOService *display, IONotifier *notifier)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)target;
	IOService *connect = display ? display->getProvider() : NULL;
	beringiaFbProbeDisplayAttached(display);

	if (connect && connect->getProvider() == self && self->fConnectTimer && !self->fConnectRaised) {
		IOLog("BeringiaFramebuffer: display %s attached\n", display->getName());
		self->fConnectTimer->setTimeoutMS(500);
	}
	return true;
}

/*
 * Where the kernel's online answer ends up in CoreDisplay (user space; not reachable from the kext):
 * _UpdateCGXDisplayDevice (0x7ff8050878c8) writes ROInfo (CGX device +0x10) +0x128 = online (input info +0x120
 * bit 0), sets ROInfo +0x129 = 1 ("registered"), and clears device+0x64 bit 7 (`& 0x7f`, the virtual/offline
 * breadcrumb that _CGXConstructVirtualFramebuffer sets with |0x80).  _CGXGetDisplayWithOptions (0x7ff80508e768)
 * only selects devices whose ROInfo +0x128 == 1 and +0x129 == 1, and _CGXOnlineEnabledHardwareDisplayDevices
 * counts device+0x64 bit 7 == 0.  The kext's only input is the connect online bit IOFBUpdateConnectState computes
 * (connect+0x9c bit 0), which getAttributeForConnection('cena') and the notifications below influence.
 */
static void onlineState(BeringiaFramebuffer *fb, UInt16 *flags, UInt8 *shell);

/* On the work loop: tell IOFramebuffer (and through it WindowServer) that the connection changed. The boot raise
 * goes out before WindowServer's IOFramebufferUserClient exists; the second raise (setDisplayMode, userspace) lands
 * after the client is connected, and schedules beringia_fbnotify's re-notification. */
void
BeringiaFramebuffer::raiseConnectChange(OSObject *owner, IOTimerEventSource *sender)
{
	BeringiaFramebuffer *self = (BeringiaFramebuffer *)owner;
	UInt16 flags;
	UInt8 shell;

	if (self->fDynamicConnectPending) {
		self->fDynamicConnectPending = false;
		if (self->fConnectProc) {
			IOLog("BeringiaFramebuffer: raising connect-change for dynamic mode update\n");
			self->fConnectProc(self->fConnectTarget, self->fConnectRef);
		}
		return;
	}
	if (self->fNotifyPending) {
		self->fNotifyPending = false;
		if (beringiaFBNotify()) {
			self->sendOnlineNotification();
			self->fNotifyStage++;
			/* the notification port is registered around WindowServer's connect-change processing; three rounds,
			 * 5 s, 15 s and 45 s after the userspace mode set, cover clients that come up late */
			if (self->fNotifyStage < 3) {
				self->fNotifyPending = true;
				self->fConnectTimer->setTimeoutMS(self->fNotifyStage == 1 ? 10000 : 30000);
			}
		}
		if (self->fReconnectPending) {
			self->fReconnectPending = false;
			self->reconnectDisplays();
		}
		return;
	}
	if (self->fConnectRaises >= 2 || !self->fConnectProc) {
		return;
	}
	self->fConnectRaises++;
	self->fConnectRaised = true;
	onlineState(self, &flags, &shell);
	IOLog("BeringiaFramebuffer: raising the connect-change interrupt (#%u); flags %#x shell %u\n",
	    self->fConnectRaises, flags, shell);
	self->fConnectProc(self->fConnectTarget, self->fConnectRef);
	if (self->fConnectRaises == 2 && self->fConnectTimer &&
	    (beringiaFBNotify() || beringiaFBReconnect())) {
		self->fNotifyStage = 0;
		self->fNotifyPending = true;
		self->fReconnectPending = beringiaFBReconnect();
		self->fConnectTimer->setTimeoutMS(5000);
	}
}

/* On the work loop: tell IOFramebuffer's clients what open() computed before they existed.  The base does exactly
 * this in deliverDisplayModeDidChangeNotification (0x1598e): deliver kIOFBNotifyDisplayModeDidChange (2), then, only
 * if __private->online (+0x27d) differs from lastNotifyOnline (+0x280), deliver kIOFBNotifyOnlineChange (40) and
 * store it.  The early open already stored online in +0x280, so the base's comparison suppresses the re-delivery
 * this experiment needs. */
void
BeringiaFramebuffer::sendOnlineNotification(void)
{
	void *controller = *(void *volatile *)((UInt8 *)this + 0x1c8);
	UInt8 online = controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x27d) : 0;
	UInt8 notified = controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x280) : 0;

	IOLog("BeringiaFramebuffer: online notification %u: online %u, last notified %u; notifying clients\n",
	    fNotifyStage + 1, online, notified);
	deliverFramebufferNotification(kIOFBNotifyDisplayModeDidChange, NULL);
	deliverFramebufferNotification(kIOFBNotifyOnlineChange, (void *)(uintptr_t)online);
	if (controller) {
		/* what IOFramebuffer::deliverDisplayModeDidChangeNotification leaves behind (lastNotifyOnline) */
		*(volatile UInt8 *)((UInt8 *)controller + 0x280) = online;
	}
}

/* On the work loop: drop and rebuild the IODisplayConnect nubs.  IOFramebuffer::extProcessConnectionChange
 * (0x17e28) destroys them with IODisplayWrangler::destroyDisplayConnects and then runs processConnectChange
 * (0xaa4c), which calls updateOnline and displaysOnline (0x18274) -> makeDisplayConnects; this experiment calls
 * the destroy/make pair directly.  WindowServer sees the display disappear and come back and re-runs its display
 * setup; by now the IOPresentment display pipe exists, so the rebuilt CGX device can find it. */
void
BeringiaFramebuffer::reconnectDisplays(void)
{
	void *controller = *(void *volatile *)((UInt8 *)this + 0x1c8);
	UInt16 flags;
	UInt8 shell;
	bool made;

	onlineState(this, &flags, &shell);
	IOLog("BeringiaFramebuffer: fb-reconnect: before destroy/make; online %u, last notified %u, flags %#x shell %u\n",
	    controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x27d) : 0xff,
	    controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x280) : 0xff, flags, shell);
	beringiaDestroyDisplayConnects(this);
	IOLog("BeringiaFramebuffer: fb-reconnect: display connects destroyed\n");
	made = beringiaMakeDisplayConnects(this);
	onlineState(this, &flags, &shell);
	IOLog("BeringiaFramebuffer: fb-reconnect: makeDisplayConnects -> %u; online %u, last notified %u, flags %#x shell %u\n",
	    made ? 1 : 0, controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x27d) : 0xff,
	    controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x280) : 0xff, flags, shell);
}

IOReturn
BeringiaFramebuffer::enableController(void)
{
	TRACE("enableController");
	return kIOReturnSuccess;
}

/* T13 online probe: every open (the early console-style one at boot, then WindowServer's) logs the answer
 * IODisplayForFramebuffer would give right now, plus the dependent-ID properties CoreDisplay's
 * IOFBCreateSharedCursor gates its state update on. */
IOReturn
BeringiaFramebuffer::open(void)
{
	char name[32];
	OSNumber *dependent = OSDynamicCast(OSNumber, getProperty("IOFBDependentID"));
	OSNumber *index = OSDynamicCast(OSNumber, getProperty("IOFBDependentIndex"));
	bool present;

	beringiaFBCaller(name, sizeof(name));
	IOLog("BeringiaFramebuffer: probe open enters by %s\n", name);
	/* Probe before the base: this open is what creates the IODisplayConnect nubs and computes online (updateOnline
	 * 0x18522 via displaysOnline 0x18274), so the entry state separates "already attached" from "created now". */
	present = beringiaFBDisplayPresent(this);
	IOLog("BeringiaFramebuffer: probe open by %s: IODisplay %s, IOFBDependentID %#llx, IOFBDependentIndex %s%llu\n",
	    name, present ? "present" : "absent",
	    dependent ? dependent->unsigned64BitValue() : 0,
	    index ? "" : "(none) ", index ? index->unsigned64BitValue() : 0);
	beringiaFbProbeOpenState("enter", this);
	{
		IOReturn r = IOFramebuffer::open();
		beringiaFbProbeOpenState("exit", this);
		return r;
	}
}

bool
BeringiaFramebuffer::isConsoleDevice(void)
{
	return true;
}

IODeviceMemory *
BeringiaFramebuffer::getApertureRange(IOPixelAperture aperture)
{
	/* IOFramebuffer::getApertureRangeWithLength (0x167da) calls this with kIOFBSystemAperture and rejects (logs
	 * or panics) a zero length or one below the open's rowBytes*height; AppleParavirtFramebuffer::getApertureRange
	 * (0x5d18) tail-jumps to its getVRAMRange (0x5d26), returning the whole framebuffer range and ignoring the
	 * aperture. */
	TRACE("getApertureRange(%d)", (int)aperture);
	if (beringiaNoAperture()) {
		static int logged;
		char name[32];

		if (!logged) {
			logged = 1;
			beringiaFBCaller(name, sizeof(name));
			IOLog("BeringiaFramebuffer: denying aperture 0 to %s (beringia_noaperture)\n", name);
		}
		return NULL;
	}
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
	return fHasCustomMode ? 2 : 1;
}

IOReturn
BeringiaFramebuffer::getDisplayModes(IODisplayModeID *allDisplayModes)
{
	TRACE("getDisplayModes");
	if (!allDisplayModes) {
		return kIOReturnBadArgument;
	}
	allDisplayModes[0] = kModeBoot;
	if (fHasCustomMode) {
		allDisplayModes[1] = fCustomModeId;
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::getInformationForDisplayMode(IODisplayModeID mode, IODisplayModeInformation *info)
{
	static int probed;
	char probeName[32];
	UInt32 w, h, stride;

	TRACE("getInformationForDisplayMode(%d)", (int)mode);
	if (!probed) {
		probed = 1;
		beringiaFBCaller(probeName, sizeof(probeName));
		IOLog("BeringiaFramebuffer: probe getInformationForDisplayMode by %s: IODisplay %s\n",
		    probeName, beringiaFBDisplayPresent(this) ? "present" : "absent");
	}
	if (!info || !modeGeom(mode, &w, &h, &stride)) {
		return kIOReturnBadArgument;
	}
	bzero(info, sizeof(*info));
	info->nominalWidth = w;
	info->nominalHeight = h;
	info->refreshRate = refreshFor(w, h) << 16;
	info->maxDepthIndex = 0;
	bool isDefault = fHasCustomMode ? (mode == fCustomModeId) : (mode == kModeBoot);
	info->flags = kDisplayModeValidFlag | kDisplayModeSafeFlag | (isDefault ? kDisplayModeDefaultFlag : 0);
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
	UInt32 w, h, stride;

	TRACE("getPixelInformation(%d, %d, %d)", (int)mode, (int)depth, (int)aperture);
	if (depth != 0 || aperture != kIOFBSystemAperture || !pixelInfo || !modeGeom(mode, &w, &h, &stride)) {
		return kIOReturnBadArgument;
	}
	bzero(pixelInfo, sizeof(*pixelInfo));
	pixelInfo->bytesPerRow = stride;
	pixelInfo->bytesPerPlane = 0;
	pixelInfo->bitsPerPixel = 32;
	pixelInfo->pixelType = kIORGBDirectPixels;
	pixelInfo->componentCount = 3;
	pixelInfo->bitsPerComponent = 8;
	pixelInfo->componentMasks[0] = 0x00ff0000;
	pixelInfo->componentMasks[1] = 0x0000ff00;
	pixelInfo->componentMasks[2] = 0x000000ff;
	strlcpy(pixelInfo->pixelFormat, IO32BitDirectPixels, sizeof(pixelInfo->pixelFormat));
	pixelInfo->activeWidth = w;
	pixelInfo->activeHeight = h;
	/* CoreDisplay reads these flags when it maps the VRAM.  In CoreDisplay::Framebuffer's constructor
	 * (0x7ff80509b29a) it tests pixelInfo.flags bits 16/17 at 0x7ff80509bacd / 0x7ff80509badd and calls
	 * IOConnectMapMemory64(connect, 0x6e, task, &addr, &size, options) at 0x7ff80509bb14 with options
	 * kIOMapCopybackCache|kIOMapAnywhere (0x301) for bit 16, kIOMapWriteThruCache|kIOMapAnywhere (0x201) for
	 * bit 17, and kIOMapAnywhere (default cache) otherwise.  Under Linux's PAT the default mapping of this
	 * outside-RAM memory arrives uncached, so every WindowServer store is a bus transaction
	 * (docs/current-issues.md); the memory is RAM, and Linux's view of it is write-back too, as XNU's is with
	 * hosted patch 0061 (see fCopyback). */
	if (fCopyback) {
		pixelInfo->flags |= kFramebufferSupportsCopybackCache;
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::getCurrentDisplayMode(IODisplayModeID *mode, IOIndex *depth)
{
	static int probed;
	char probeName[32];

	TRACE("getCurrentDisplayMode");
	if (!probed) {
		probed = 1;
		beringiaFBCaller(probeName, sizeof(probeName));
		IOLog("BeringiaFramebuffer: probe getCurrentDisplayMode by %s: IODisplay %s\n",
		    probeName, beringiaFBDisplayPresent(this) ? "present" : "absent");
	}
	if (mode) {
		*mode = fCurMode;
	}
	if (depth) {
		*depth = 0;
	}
	return kIOReturnSuccess;
}

IOReturn
BeringiaFramebuffer::setDisplayMode(IODisplayModeID mode, IOIndex depth)
{
	UInt32 w, h, stride;
	IOReturn r = (depth == 0 && modeGeom(mode, &w, &h, &stride)) ? kIOReturnSuccess : kIOReturnBadArgument;

	TRACE("setDisplayMode(%d, %d)", (int)mode, (int)depth);
	if (r == kIOReturnSuccess) {
		if (fCurMode != mode || fWidth != w || fHeight != h || fStride != stride) {
			fCurMode = mode;
			fWidth = w;
			fHeight = h;
			fStride = stride;
			buildEDIDFor(w, h);
			IOLog("BeringiaFramebuffer: active mode %d -> %ux%u (stride %u)\n", (int)mode, w, h, stride);
		}
	}
	/* T13: WindowServer's mode set comes ~11 s after the boot open, once its IOFramebufferUserClient is connected.
	 * Raising the connect-change again here makes IOFramebuffer::processConnectChange (0xaa4c) run updateOnline
	 * (0x18522) and displaysOnline (0x18274) with the client present; then (beringia_fbnotify) re-deliver the
	 * mode/online notifications that the early open sent before any client existed. */
	if (r == kIOReturnSuccess && current_task() != kernel_task && fConnectRaises == 1 &&
	    !fConnectSecondPending && fConnectTimer) {
		fConnectSecondPending = true;
		IOLog("BeringiaFramebuffer: scheduling the connect-change after the userspace mode set\n");
		fConnectTimer->setTimeoutMS(250);
	}
	return r;
}

IOReturn
BeringiaFramebuffer::getStartupDisplayMode(IODisplayModeID *mode, IOIndex *depth)
{
	return getCurrentDisplayMode(mode, depth);
}

IOReturn
BeringiaFramebuffer::setStartupDisplayMode(IODisplayModeID mode, IOIndex depth)
{
	UInt32 w, h, stride;
	return depth == 0 && modeGeom(mode, &w, &h, &stride) ? kIOReturnSuccess : kIOReturnBadArgument;
}

IOReturn
BeringiaFramebuffer::getTimingInfoForDisplayMode(IODisplayModeID mode, IOTimingInformation *info)
{
	UInt32 w, h, stride;

	TRACE("getTimingInfoForDisplayMode(%d)", (int)mode);
	if (!info || !modeGeom(mode, &w, &h, &stride)) {
		return kIOReturnBadArgument;
	}
	bzero(info, sizeof(*info));
	info->appleTimingID = kIOTimingIDInvalid;
	info->flags = kIODetailedTimingValid;
	IODetailedTimingInformationV2 *t = &info->detailedInfo.v2;
	t->pixelClock = t->minPixelClock = t->maxPixelClock = pixelClockFor(w, h);
	t->horizontalActive = w;
	t->horizontalBlanking = kHBlank;
	t->horizontalSyncOffset = kHFront;
	t->horizontalSyncPulseWidth = kHSync;
	t->verticalActive = h;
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

/* T13 attribute probe (beringia_fbattr=1): every attribute call the display stack makes on this framebuffer and its
 * answer, for 60 s after the presentment ctor's CopyCapabilities (beringiaFBAttrMarkInitialize, called from
 * BeringiaAccelerator.cpp). Which selectors WindowServer asks for, and when, tells whether it ever reads the connect
 * state that IOFBUpdateConnectState and GetMappedDisplay key on. Log only, off by default; the window and the line
 * cap bound the serial log. Attribute calls before the mark keep the mark bit 0 so the timeline reads both sides. */
enum { kFBAttrLinesMax = 5000 };
static const UInt64 kFBAttrWindowNs = 60000000000ULL;   /* 60 s */

static volatile UInt64 gFBAttrMark;     /* mach_absolute_time() of the presentment ctor, 0 until it runs */
static volatile UInt64 gFBAttrFirst;    /* mach_absolute_time() of the first line, 0 until then */
static volatile SInt32 gFBAttrLines;

static bool
beringiaFBAttrOn(void)
{
	static volatile SInt32 on = -1;
	SInt32 v = on;

	if (v < 0) {
		UInt32 arg = 0;

		v = (PE_parse_boot_argn("beringia_fbattr", &arg, sizeof(arg)) && arg != 0) ? 1 : 0;
		on = v;
	}
	return v != 0;
}

/* Called from BeringiaDisplayPipe::copyCapabilities: the presentment ctor's DisplayPipeConnect got this far. */
extern "C" void
beringiaFBAttrMarkInitialize(void)
{
	UInt64 now, ns;

	if (!beringiaFBAttrOn()) {
		return;
	}
	now = mach_absolute_time();
	if (OSCompareAndSwap64(0, now, &gFBAttrMark)) {
		absolutetime_to_nanoseconds(now, &ns);
		IOLog("FBATTR: presentment ctor CopyCapabilities at %llu ns uptime\n", ns);
	}
}

static void
beringiaFBAttrLog(const char *op, int connect, IOSelect attribute, uintptr_t value, IOReturn r)
{
	UInt64 now, start, ns = 0;
	SInt32 n;

	if (!beringiaFBAttrOn()) {
		return;
	}
	n = OSIncrementAtomic(&gFBAttrLines);
	if (n == kFBAttrLinesMax) {
		IOLog("FBATTR: %d lines; no more\n", (int)kFBAttrLinesMax);
	}
	if (n >= kFBAttrLinesMax) {
		return;
	}
	now = mach_absolute_time();
	if (!gFBAttrFirst) {
		OSCompareAndSwap64(0, now, &gFBAttrFirst);
	}
	start = gFBAttrMark ? gFBAttrMark : gFBAttrFirst;
	if (start) {
		absolutetime_to_nanoseconds(now - start, &ns);
	}
	if (ns > kFBAttrWindowNs) {
		return;
	}
	IOLog("FBATTR: %s conn %d '%c%c%c%c' %#x value %#lx -> %#x at %llu ns mark %u\n", op, connect,
	    (char)(attribute >> 24), (char)(attribute >> 16), (char)(attribute >> 8), (char)attribute,
	    (unsigned)attribute, (unsigned long)value, r, ns, gFBAttrMark ? 1 : 0);
}

/* T13 hook probe (beringia_fbmsg=1): the IOService messages this framebuffer receives (the kernel side of the
 * IOGeneralInterest notifier CoreDisplay's IOFBInterestCallback listens on) and every framebuffer user client open
 * (the connection CoreDisplay's connect ref is keyed by), for 60 s by default from the presentment ctor mark or the
 * first line. IOFBCreateSharedCursor is user-space CoreDisplay code and cannot be logged from here; its IOFBRebuild
 * is the getAttribute('mrdf') the attribute probe records. Log only, off by default; the window and cap bound the log.
 * beringia_fbmsgsecs (default 60) and beringia_fbmsgmax (default 2000) widen them for boot args whose traffic arrives
 * later than the presentment ctor (the userspace mode set, the AGC backchannel); the defaults are the old values. */
static volatile UInt64 gFBMsgFirst;
static volatile SInt32 gFBMsgLines;

static bool
beringiaFBMsgOn(void)
{
	static volatile SInt32 on = -1;
	SInt32 v = on;

	if (v < 0) {
		UInt32 arg = 0;

		v = (PE_parse_boot_argn("beringia_fbmsg", &arg, sizeof(arg)) && arg != 0) ? 1 : 0;
		on = v;
	}
	return v != 0;
}

static UInt64
beringiaFBMsgWindowNs(void)
{
	static volatile SInt32 secs = -1;
	SInt32 v = secs;

	if (v < 0) {
		UInt32 arg = 0;

		v = (PE_parse_boot_argn("beringia_fbmsgsecs", &arg, sizeof(arg)) && arg != 0) ? (SInt32)arg : 60;
		secs = v;
	}
	return (UInt64)v * 1000000000ULL;
}

static SInt32
beringiaFBMsgLinesMax(void)
{
	static volatile SInt32 linesMax = -1;
	SInt32 v = linesMax;

	if (v < 0) {
		UInt32 arg = 0;

		v = (PE_parse_boot_argn("beringia_fbmsgmax", &arg, sizeof(arg)) && arg != 0) ? (SInt32)arg : 2000;
		linesMax = v;
	}
	return v;
}

/* True for a line now: inside the window and under the line cap; returns the uptime in ns. */
static bool
beringiaFBMsgWindow(UInt64 *uptimeNs)
{
	UInt64 now, start;

	if (!beringiaFBMsgOn()) {
		return false;
	}
	now = mach_absolute_time();
	absolutetime_to_nanoseconds(now, uptimeNs);
	if (!gFBMsgFirst) {
		OSCompareAndSwap64(0, now, &gFBMsgFirst);
	}
	start = gFBAttrMark ? gFBAttrMark : gFBMsgFirst;
	if (start && now > start && now - start > beringiaFBMsgWindowNs()) {
		return false;
	}
	if (OSIncrementAtomic(&gFBMsgLines) >= beringiaFBMsgLinesMax()) {
		return false;
	}
	return true;
}

/* T13 online inputs, from IOGraphicsFamily 25A353: IOFramebuffer's flags word at +0x198 (open 0x19a84 sets bit 0
 * "opened"; updateOnline 0x18522 tests bit 1 "dead") and the IOFBController's shell/offline byte at +0x27e (probeAll
 * 0x173a4; updateOnline reads it at 0x1868b to decide nowOnline). */
static void
onlineState(BeringiaFramebuffer *fb, UInt16 *flags, UInt8 *shell)
{
	void *controller = *(void *volatile *)((UInt8 *)fb + 0x1c8);

	*flags = *(volatile UInt16 *)((UInt8 *)fb + 0x198);
	*shell = controller ? *(volatile UInt8 *)((UInt8 *)controller + 0x27e) : 0xff;
}

IOReturn
BeringiaFramebuffer::getAttributeForConnection(IOIndex connect, IOSelect attribute, uintptr_t *value)
{
	IOReturn r;

	/* Base IOFramebuffer::getAttributeForConnection (0x207ee): 'cena' forwards to 'enab'; 'hddc' succeeds when
	 * the connection can do DDC; anything else returns 0xe00002c7.  AppleParavirtFramebuffer::
	 * getAttributeForConnection (0x5ec8) answers 'cena'/'enab' with its own enable/online byte and 'hddc' with
	 * success.  This display is always connected and enabled, so both are 1.  'chng' is cosmetic:
	 * processConnectChange (0xaa4c) asks it and ignores the result.  'flgs' 0 is this driver's answer for an
	 * external, non-built-in connection (kIOConnectionBuiltIn 0x800); the base and the reference leave it
	 * unsupported. */
	switch (attribute) {
	case kConnectionEnable:
	case kConnectionCheckEnable:
		if (value) {
			*value = 1;     /* a display is always connected and on */
		}
		r = kIOReturnSuccess;
		break;
	case kConnectionChanged:
		/* IOFramebuffer::processConnectChange asks this during the connect-change; it ignores the result (0xac08 in
		 * 25A353), and the base returns 0xe00002c7 for it too, so this answer is cosmetic: the interrupt was raised,
		 * so the connection should be re-read. */
		if (value) {
			*value = 1;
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
	beringiaFBAttrLog("getc", (int)connect, attribute, value ? *value : 0, r);
	/* T13: updateOnline (0x185ae) reads kConnectionCheckEnable and processConnectChange (0xaacc) kConnectionChanged;
	 * log their answers with the online inputs, past the TRACE four-call cap */
	if (attribute == kConnectionCheckEnable || attribute == kConnectionChanged) {
		static volatile SInt32 seenCena, seenChng;
		UInt32 n = OSIncrementAtomic(attribute == kConnectionCheckEnable ? &seenCena : &seenChng) + 1;

		if (n <= 12) {
			UInt16 flags;
			UInt8 shell;
			char name[32] = "kernel";

			onlineState(this, &flags, &shell);
			if (current_task() != kernel_task) {
				proc_selfname(name, sizeof(name));
			}
			IOLog("BeringiaFramebuffer: online probe '%c%c%c%c' value %#lx -> %#x; flags %#x shell %u task %s\n",
			    (char)(attribute >> 24), (char)(attribute >> 16), (char)(attribute >> 8), (char)attribute,
			    (unsigned long)(value ? *value : 0), r, flags, shell, name);
		}
	}
	TRACE("getAttributeForConnection(%d, '%c%c%c%c') -> %#x", (int)connect, (char)(attribute >> 24),
	    (char)(attribute >> 16), (char)(attribute >> 8), (char)attribute, r);
	return r;
}

IOReturn
BeringiaFramebuffer::setAttributeForConnection(IOIndex connect, IOSelect attribute, uintptr_t value)
{
	/* kConnectionChanged is acknowledged, not forwarded (T13: see getAttributeForConnection) */
	IOReturn r = attribute == kConnectionChanged ? kIOReturnSuccess :
	    IOFramebuffer::setAttributeForConnection(connect, attribute, value);

	beringiaFBAttrLog("setc", (int)connect, attribute, value, r);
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
	/* kIODDCBlockTypeEDID is 0 (IOFramebuffer.h); AppleParavirtFramebuffer::getDDCBlock (0x663e) also requires
	 * blockType 0, a length pointer and its online byte, and reports the 128-byte block in *length.  This EDID
	 * has no extensions (e[126] = 0), so block 1 is the only one. */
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
	/* Base IOFramebuffer::getAttribute (0x1ef58) answers only 'DCHs' and 'malc' (clamshell) and returns
	 * 0xe00002c7 for everything else, including the IOAccel* selectors: those belong to the accelerator, not the
	 * framebuffer, so they must keep going to the base.  'cena'/'chng' are connection attributes and are handled
	 * in getAttributeForConnection above, not here. */
	IOReturn r = IOFramebuffer::getAttribute(attribute, value);

	beringiaFBAttrLog("get", 0, attribute, value ? *value : 0, r);
	TRACE("getAttribute('%c%c%c%c') -> %#x", (char)(attribute >> 24), (char)(attribute >> 16),
	    (char)(attribute >> 8), (char)attribute, r);
	return r;
}

IOReturn
BeringiaFramebuffer::setAttribute(IOSelect attribute, uintptr_t value)
{
	/* Base IOFramebuffer::setAttribute (0x1ea6a) handles 'capd', 'crsc', 'pnlp', 'powr' and 'DCHs' and returns
	 * 0xe00002c7 for the rest; forwarding keeps the accelerator's attributes out of this driver. */
	IOReturn r = IOFramebuffer::setAttribute(attribute, value);

	beringiaFBAttrLog("set", 0, attribute, value, r);
	TRACE("setAttribute('%c%c%c%c', %#lx) -> %#x", (char)(attribute >> 24), (char)(attribute >> 16),
	    (char)(attribute >> 8), (char)attribute, (unsigned long)value, r);
	return r;
}

IOReturn
BeringiaFramebuffer::newUserClient(task_t owningTask, void *securityID, UInt32 type, IOUserClient **handler)
{
	if (type == kBeringiaModeClientType) {
		BeringiaModeUserClient *uc = new BeringiaModeUserClient;
		if (!uc || !uc->initWithTask(owningTask, securityID, type)) {
			OSSafeReleaseNULL(uc);
			return kIOReturnNoMemory;
		}
		if (!uc->attach(this) || !uc->start(this)) {
			uc->detach(this);
			uc->release();
			return kIOReturnUnsupported;
		}
		*handler = uc;
		return kIOReturnSuccess;
	}
	IOReturn r = IOFramebuffer::newUserClient(owningTask, securityID, type, handler);

	beringiaFbProbeOpen(type, r, (r == kIOReturnSuccess) ? *handler : NULL);
	if (beringiaFBMsgOn()) {
		UInt64 ns;
		char name[32] = "kernel";
		int pid = 0;

		if (beringiaFBMsgWindow(&ns)) {
			if (current_task() != kernel_task) {
				proc_selfname(name, sizeof(name));
				pid = proc_selfpid();
			}
			IOLog("FBMSG: user client open type %u by %d %s -> %#x at %llu ns\n", (unsigned)type, pid, name, r, ns);
		}
	}
	return r;
}

/* iog_msg(n) = iokit_family_msg(sub_iokit_graphics, n) = err_system(0x38) | err_sub(5) | n = 0xE0000000 | 0x14000 | n,
 * so the two types IOFramebuffer::message consumes print as 0xE0016001 / 0xE0016002, not as four printable bytes
 * (IOGraphicsTypesPrivate.h: kIOMessageGraphicsNotifyTerminated = iog_msg(0x2001),
 * kIOMessageGraphicsProbeAccelerator = iog_msg(0x2002)). */
static const char *
beringiaFBMsgName(UInt32 type)
{
	switch (type) {
	case 0xE0016001: return "kIOMessageGraphicsNotifyTerminated";
	case 0xE0016002: return "kIOMessageGraphicsProbeAccelerator";
	default: return "?";
	}
}

IOReturn
BeringiaFramebuffer::message(UInt32 type, IOService *provider, void *argument)
{
	IOReturn r = IOFramebuffer::message(type, provider, argument);

	if (beringiaFBMsgOn()) {
		UInt64 ns;

		if (beringiaFBMsgWindow(&ns)) {
			IOLog("FBMSG: message %#x (%s) from %s arg %p -> %#x at %llu ns\n", (unsigned)type,
			    beringiaFBMsgName(type),
			    provider && provider->getMetaClass() ? provider->getMetaClass()->getClassName() : "(none)",
			    argument, r, ns);
		}
	}
	return r;
}

/* IOFramebuffer::createSharedCursor writes the wait-cursor properties (kIOFBWaitCursorFramesKey/PeriodKey) before its
 * doSetup; those two writes are the kernel-side signature of CoreDisplay's user-space IOFBCreateSharedCursor, which is
 * where IOFBUpdateConnectState sets the connect-ref online bit. Logging every numeric property set makes that call
 * timestampable; the pass-through is the base's. */
bool
BeringiaFramebuffer::setProperty(const char *aKey, unsigned long long aValue, unsigned int aNumberOfBits)
{
	bool ok = IORegistryEntry::setProperty(aKey, aValue, aNumberOfBits);

	if (beringiaFBMsgOn()) {
		UInt64 ns;
		char name[32] = "kernel";
		int pid = 0;

		if (beringiaFBMsgWindow(&ns)) {
			/* the wait-cursor writes are CoreDisplay's IOFBCreateSharedCursor, the user-space side of the online
			 * gate; the caller separates them from the kernel's own property writes */
			if (current_task() != kernel_task) {
				proc_selfname(name, sizeof(name));
				pid = proc_selfpid();
			}
			IOLog("FBMSG: setProperty %s = %llu (%u bits) by %d %s -> %u at %llu ns\n", aKey ? aKey : "(null)",
			    aValue, aNumberOfBits, pid, name, ok, ns);
		}
	}
	return ok;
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
		IOWorkLoop *wl;

		IOSimpleLockLock(fVBLLock);
		bzero(c, sizeof(*c));
		wl = fVBLWorkLoop;
		if (wl) {
			wl->retain();
		}
		IOSimpleLockUnlock(fVBLLock);
		/* a tick that copied this handler before may still be calling it: it runs under fVBLWorkLoop's gate, so
		 * taking that leaf gate waits for it without contending with the graphics or pipe gates */
		if (wl) {
			wl->runAction(&BeringiaFramebuffer::gateBarrier, this);
			wl->release();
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
beringia_framebuffer_create(unsigned long long vramCapacity)
{
	BeringiaFramebuffer *fb = new BeringiaFramebuffer;

	if (!fb || !fb->init(NULL)) {
		if (fb) {
			fb->release();
		}
		return NULL;
	}
	fb->fVRAMCapacity = (IOByteCount)vramCapacity;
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
