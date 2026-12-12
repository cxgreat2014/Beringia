// SPDX-License-Identifier: BSD-2-Clause-Patent
// BeringiaNet: en0 of the hosted macOS, an IOEthernetController whose frames go through the host: the Linux network
// device beringia0 (native/linux/host/net.c), where Linux routes, NATs and answers DHCP (tools/net/beringia-net.sh).
//
// Adapted from xnulinux's XnuEthernet kext (github.com/AFK-surf/xnulinux at dc8b093, BSD-2-Clause-Patent), which
// follows DroidVMEthernet of Droid-VM/macOS-DroidVM (BSD-2-Clause-Patent). Changed for Beringia: the transport is the
// hosted ABI's BERINGIA_CALL_NET_SEND/_NET_RECV (native/include/beringia/abi.h) through the beringia_hc entry, with the
// transmit and receive buffers in physically contiguous pages, since the host takes physical addresses.
//
// Why a driver and not only the kernel's own ifnet (xnulinux's finding): IOTimeSyncClockManager takes the TimeSync clock
// identifier from a built-in IOEthernetInterface's MAC, once, at its start.
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-anon-enum-enum-conversion"   // the family's headers mix anonymous enums
#include <IOKit/network/IOEthernetController.h>
#include <IOKit/network/IOEthernetInterface.h>
#include <IOKit/network/IONetworkMedium.h>
#include <IOKit/network/IOOutputQueue.h>   // kIOReturnOutputSuccess, kIOReturnOutputDropped
#pragma clang diagnostic pop
#include <kern/thread.h>
#include <mach/kmod.h>
#include <net/ethernet.h>
#include <pexpert/pexpert.h>
#include <sys/errno.h>
#include <sys/kpi_mbuf.h>

extern "C" {
#include <beringia/abi.h>
}

namespace {
constexpr unsigned frameBytes = BERINGIA_NET_FRAME_MAX;    // a full Ethernet frame without the FCS
constexpr unsigned fastPollMs = 1, idlePollMs = 10, fastPollTicks = 1000;   // 1 ms polls for a second after traffic
constexpr UInt64 linkSpeed = 1000 * 1000000ULL;

// SysV host-call stub, the convention of native/include/beringia/abi.h (as BeringiaDisk and BeringiaInput).
long hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}

// One physically contiguous page: its kernel address and physical address.
struct DMAPage {
	IOBufferMemoryDescriptor *md = nullptr;
	uint8_t *va = nullptr;
	UInt64 pa = 0;

	bool allocate()
	{
		md = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
		    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn, 4096, ~(mach_vm_address_t)0);
		if (!md)
			return false;
		IOByteCount length = 0;
		va = static_cast<uint8_t *>(md->getBytesNoCopy());
		pa = md->getPhysicalSegment(0, &length, kIOMemoryMapperNone);
		return va && pa && length >= 4096;
	}
	void release()
	{
		OSSafeReleaseNULL(md);
		va = nullptr;
		pa = 0;
	}
};
}

class BeringiaNet : public IOEthernetController {
	OSDeclareDefaultStructors(BeringiaNet)

	IOEthernetInterface *fInterface = nullptr;
	IOEthernetAddress fAddress = {{0x02, 0x42, 0x52, 0x47, 0x00, 0x01}};   // locally administered, "BRG"
	IOLock *fTxLock = nullptr;
	UInt64 fHostCall = 0;
	DMAPage fTx, fRx;
	volatile bool fEnabled = false, fActive = false, fStopping = false;
	UInt64 fRxPackets = 0, fTxPackets = 0, fRxDrops = 0, fTxDrops = 0;

	void pollReceive();
	static void pollThread(void *self, wait_result_t);

public:
	bool start(IOService *provider) override;
	void stop(IOService *provider) override;
	void free() override;
	IOReturn getHardwareAddress(IOEthernetAddress *address) override;
	IOReturn enable(IONetworkInterface *interface) override;
	IOReturn disable(IONetworkInterface *interface) override;
	// IOBSD is up (our IOResourceMatch); the family's wait for it from start() needs IOResources matched, which it is
	// not while IOResources' own matching starts us (DroidVMEthernet)
	UInt32 getFeatures() const override { return kIONetworkFeatureNoBSDWait; }
	UInt32 outputPacket(mbuf_t packet, void *param) override;
	IOReturn setPromiscuousMode(bool active) override { return kIOReturnSuccess; }
	IOReturn setMulticastMode(bool active) override { return kIOReturnSuccess; }
	IOReturn setMulticastList(IOEthernetAddress *addresses, UInt32 count) override { return kIOReturnSuccess; }
};

OSDefineMetaClassAndStructors(BeringiaNet, IOEthernetController)

bool BeringiaNet::start(IOService *provider)
{
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &fHostCall, sizeof(fHostCall)) || !fHostCall) {
		IOLog("BeringiaNet: no %s boot argument; no network\n", BERINGIA_HOSTCALL_BOOT_ARG);
		return false;
	}
	if (!IOEthernetController::start(provider))
		return false;
	fTxLock = IOLockAlloc();
	if (!fTxLock || !fTx.allocate() || !fRx.allocate()) {
		IOLog("BeringiaNet: no transmit/receive pages\n");
		return false;
	}
	OSDictionary *media = OSDictionary::withCapacity(1);
	IONetworkMedium *medium = IONetworkMedium::medium(IOMediumType(kIOMediumEthernetAuto) |
	    IOMediumType(kIOMediumOptionFullDuplex), linkSpeed);
	if (!media || !medium || !IONetworkMedium::addMedium(media, medium) || !publishMediumDictionary(media)) {
		OSSafeReleaseNULL(media);
		OSSafeReleaseNULL(medium);
		IOLog("BeringiaNet: cannot publish the medium\n");
		return false;
	}
	media->release();
	setSelectedMedium(medium);
	setLinkStatus(kIONetworkLinkValid | kIONetworkLinkActive, medium, linkSpeed);
	medium->release();
	if (!attachInterface(reinterpret_cast<IONetworkInterface **>(&fInterface), false)) {
		IOLog("BeringiaNet: cannot attach the interface\n");
		return false;
	}
	// IOTimeSyncClockManager takes the clock identifier from the built-in interfaces only and looks once, at its start
	fInterface->setProperty(kIOBuiltin, true);
	fInterface->registerService(kIOServiceSynchronous);
	publishResource("BeringiaNet");
	thread_t thread;
	retain();               // the poll thread's reference, dropped when it exits (after stop())
	if (kernel_thread_start(pollThread, this, &thread) == KERN_SUCCESS)
		thread_deallocate(thread);
	else
		release();
	const uint8_t *m = fAddress.bytes;
	IOLog("BeringiaNet: en0 through the host's beringia0, MAC %02x:%02x:%02x:%02x:%02x:%02x\n", m[0], m[1], m[2], m[3],
	    m[4], m[5]);
	return true;
}

void BeringiaNet::stop(IOService *provider)
{
	fStopping = true;
	if (fInterface) {
		detachInterface(fInterface);
		OSSafeReleaseNULL(fInterface);
	}
	IOEthernetController::stop(provider);
}

void BeringiaNet::free()
{
	// the poll thread holds a reference until it has exited, so nothing uses the pages any more
	fTx.release();
	fRx.release();
	if (fTxLock)
		IOLockFree(fTxLock);
	fTxLock = nullptr;
	IOEthernetController::free();
}

IOReturn BeringiaNet::getHardwareAddress(IOEthernetAddress *address)
{
	*address = fAddress;
	return kIOReturnSuccess;
}

IOReturn BeringiaNet::enable(IONetworkInterface *interface)
{
	fEnabled = true;
	return kIOReturnSuccess;
}

IOReturn BeringiaNet::disable(IONetworkInterface *interface)
{
	fEnabled = false;
	return kIOReturnSuccess;
}

// No output queue: the interface calls in from the stack's threads, so the one transmit page is taken under a lock.
UInt32 BeringiaNet::outputPacket(mbuf_t packet, void *param)
{
	size_t length = mbuf_pkthdr_len(packet);
	if (!fEnabled || length < ETHER_HDR_LEN || length > frameBytes) {
		++fTxDrops;
		freePacket(packet);
		return kIOReturnOutputDropped;
	}
	IOLockLock(fTxLock);
	long result = mbuf_copydata(packet, 0, length, fTx.va) == 0 ?
	    hostCall(fHostCall, BERINGIA_CALL_NET_SEND, fTx.pa, length) : -1;
	IOLockUnlock(fTxLock);
	freePacket(packet);
	if (result != 0) {
		++fTxDrops;
		return kIOReturnOutputDropped;
	}
	++fTxPackets;
	fActive = true;
	return kIOReturnOutputSuccess;
}

// Takes every frame the host has queued and hands it to the interface. One thread only, so the interface's
// inputPacket calls are serialized as the family requires.
void BeringiaNet::pollReceive()
{
	for (unsigned n = 0; n < 256 && !fStopping; n++) {
		long length = hostCall(fHostCall, BERINGIA_CALL_NET_RECV, fRx.pa, 4096);
		if (length < ETHER_HDR_LEN) {
			if (length < 0 && ++fRxDrops <= 3)
				IOLog("BeringiaNet: receive failed (%ld)\n", length);
			if (length == -BERINGIA_EMSGSIZE)       // the host's errno (90), not macOS's EMSGSIZE (40)
				continue;       // the host dropped an oversized frame; take the next one
			return;
		}
		mbuf_t packet = nullptr;
		int copied = -1;
		if (fEnabled && fInterface && length <= frameBytes && (packet = allocatePacket(static_cast<UInt32>(length))) &&
		    (copied = mbuf_copyback(packet, 0, static_cast<size_t>(length), fRx.va, MBUF_DONTWAIT)) == 0) {
			fInterface->inputPacket(packet, static_cast<UInt32>(length));
			++fRxPackets;
		} else {
			if (packet)
				freePacket(packet);
			if (++fRxDrops <= 3 && fEnabled)   // frames before the interface is enabled (boot) are dropped as expected
				IOLog("BeringiaNet: frame of %ld bytes dropped (packet %p, copyback %d)\n", length, packet, copied);
		}
		fActive = true;
	}
}

// 1 ms polls for a second after traffic, 10 ms otherwise (as DroidVMEthernet).
void BeringiaNet::pollThread(void *self, wait_result_t)
{
	BeringiaNet *ethernet = static_cast<BeringiaNet *>(self);
	for (unsigned quiet = fastPollTicks; !ethernet->fStopping;) {
		ethernet->pollReceive();
		if (ethernet->fActive) {
			ethernet->fActive = false;
			quiet = 0;
		} else if (quiet < fastPollTicks) {
			++quiet;
		}
		IOSleep(quiet < fastPollTicks ? fastPollMs : idlePollMs);
	}
	ethernet->release();    // the reference start() took for this thread
	thread_terminate(current_thread());
}

extern "C" {
kern_return_t beringia_net_start(kmod_info_t *, void *) { return KERN_SUCCESS; }
kern_return_t beringia_net_stop(kmod_info_t *, void *) { return KERN_SUCCESS; }
KMOD_EXPLICIT_DECL(com.beringia.net, "1.0.0", beringia_net_start, beringia_net_stop)
}
