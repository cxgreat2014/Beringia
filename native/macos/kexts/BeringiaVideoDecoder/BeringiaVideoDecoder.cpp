// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaVideoDecoder.kext: clean-room implementation of macOS 26.x's native
 * AppleVideoToolboxParavirtualizationDriver / AppleVideoToolboxParavirtualizationUserClient
 * interface, forwarding VideoToolbox's built-in ParavirtualizedVideoDecoder wire
 * protocol ('vtpv') and guest IOSurface physical page lists over a BERINGIA_GPU_OPEN_VDEC
 * ring to beringia-gpud (NVDEC / D3D12 VA-API / FFmpeg fallback).
 *
 * External methods (verified against x86_64 VideoToolboxParavirtualizationSupport.framework):
 *   0: MapBuffers(in[0]=tx_size) -> out[0]=tx_size, out[1]=tx_va, out[2]=rx_queue_va
 *   1: RegisterGuestUUID(structIn=uuid[16])
 *   2: DeregisterGuestUUID(structIn=uuid[16])
 *   3: SendRawMessageToHost(in[0]=msg_len, in[1..5]=iosurf_ids[0..4]) -> out[0]=OSStatus
 *   4: AckHostToGuestQueue()
 */
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IOSharedDataQueue.h>
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOService.h>
#include <IOKit/IOUserClient.h>
#include <kern/thread.h>
#include <mach/kmod.h>
#include <pexpert/pexpert.h>

extern "C" {
#include <beringia/abi.h>
#include <beringia/vdec.h>
}

/* Kernel IOSurface & IOSurfaceRoot symbols exported by com.apple.iokit.IOSurface */
class IOSurface : public OSObject {
public:
	IOMemoryDescriptor *getMemoryDescriptor(void) const;
	unsigned int getWidth(void) const;
	unsigned int getHeight(void) const;
	unsigned int getBytesPerRow(void) const;
	unsigned int getSurfaceID(void) const;
	unsigned int getPixelFormat(void) const;
	unsigned int getAllocSize(void) const;
	unsigned int getBaseOffset(void) const;
	unsigned int getPlaneCount(void) const;
	unsigned int getPlaneWidth(unsigned int plane) const;
	unsigned int getPlaneHeight(unsigned int plane) const;
	unsigned int getPlaneOffset(unsigned int plane) const;
	unsigned int getPlaneBytesPerRow(unsigned int plane) const;
	IOReturn lockSurface(unsigned int options, unsigned int *seed);
	IOReturn unlockSurface(unsigned int options, unsigned int *seed);
};

class IOSurfaceRoot : public IOService {
public:
	IOSurface *lookupSurface(unsigned int surfaceID, task_t task);
};

namespace {

constexpr uint32_t kRingDataSize = 2u * 1024u * 1024u;           /* 2 MiB each way */
constexpr uint32_t kRingTotalSize = 4096u + 2u * kRingDataSize;  /* 4 KiB hdr + 4 MiB data */
constexpr uint32_t kRxQueueCapacity = 256u * 1024u;              /* 256 KiB IODataQueue per client */
constexpr uint32_t kMinTxSize = 0x4000u;                         /* 16 KiB initial TX buffer */
constexpr uint32_t kMaxTxSize = 8u * 1024u * 1024u;              /* 8 MiB max TX buffer */
constexpr uint32_t kMaxClients = 32u;
constexpr uint32_t kSurfaceCacheSlots = 32u;

static inline uint32_t
align8(uint32_t n)
{
	return (n + 7u) & ~7u;
}

static inline long
hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}

struct PinnedSurface {
	uint32_t surface_id = 0;
	uint32_t alloc_size = 0;
	uint32_t num_pages = 0;
	uint64_t list_pa = 0;
	IOSurface *surface = nullptr;
	IOBufferMemoryDescriptor *pagelist = nullptr;
	beringia_vdec_surface_desc desc{};

	void reset()
	{
		OSSafeReleaseNULL(pagelist);
		OSSafeReleaseNULL(surface);
		surface_id = 0;
		alloc_size = 0;
		num_pages = 0;
		list_pa = 0;
	}
};

} // namespace

class AppleVideoToolboxParavirtualizationUserClient;

class AppleVideoToolboxParavirtualizationDriver : public IOService {
	OSDeclareDefaultStructors(AppleVideoToolboxParavirtualizationDriver)

public:
	bool start(IOService *provider) override;
	void stop(IOService *provider) override;

	uint32_t registerClient(AppleVideoToolboxParavirtualizationUserClient *uc);
	void unregisterClient(uint32_t client_id, AppleVideoToolboxParavirtualizationUserClient *uc);

	bool sendRingMsg(uint32_t type, uint32_t client_id,
	    const beringia_vdec_surface_desc *surfs, uint32_t num_surfs,
	    const void *payload, uint32_t payload_len);

	IOSurfaceRoot *surfaceRoot();

private:
	static void rxThreadEntry(void *arg, wait_result_t);
	void rxLoop();
	void ringWriteBytes(const void *src, uint32_t len, uint64_t &head);
	void ringReadBytes(void *dst, uint32_t len, uint64_t &tail);
	void kickHostIfSleeping();

	UInt64 fHostCall = 0;
	IOLock *fTxLock = nullptr;
	IOLock *fClientsLock = nullptr;

	IOBufferMemoryDescriptor *fRingMem = nullptr;
	IOBufferMemoryDescriptor *fStateMem = nullptr;
	beringia_gpu_ring_hdr *fRingHdr = nullptr;
	uint8_t *fTxData = nullptr;
	uint8_t *fRxData = nullptr;
	volatile uint32_t *fStateWord = nullptr;
	uint32_t fRingId = 0;
	bool fRingOpen = false;
	volatile bool fStopping = false;
	thread_t fRxThread = nullptr;

	IOSurfaceRoot *fSurfaceRoot = nullptr;
	uint32_t fNextClientId = 1;
	uint32_t fActiveClients = 0;
	struct ClientSlot {
		uint32_t id = 0;
		AppleVideoToolboxParavirtualizationUserClient *uc = nullptr;
	};
	ClientSlot fClients[kMaxClients]{};
};

class AppleVideoToolboxParavirtualizationUserClient : public IOUserClient {
	OSDeclareDefaultStructors(AppleVideoToolboxParavirtualizationUserClient)

public:
	bool initWithTask(task_t owningTask, void *securityToken, UInt32 type, OSDictionary *properties) override;
	bool start(IOService *provider) override;
	IOReturn clientClose(void) override;
	IOReturn registerNotificationPort(mach_port_t port, UInt32 type, io_user_reference_t refCon) override;
	IOReturn externalMethod(uint32_t selector, IOExternalMethodArguments *args,
	    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference) override;
	void free(void) override;

	void deliverRxMessage(const void *data, uint32_t len);
	void releasePinnedSurface(uint32_t surface_id);

private:
	IOReturn handleMapBuffers(IOExternalMethodArguments *args);
	IOReturn handleRegUUID(bool reg, IOExternalMethodArguments *args);
	IOReturn handleSendRaw(IOExternalMethodArguments *args);
	bool pinSurface(uint32_t surface_id, beringia_vdec_surface_desc *out);

	AppleVideoToolboxParavirtualizationDriver *fDriver = nullptr;
	task_t fTask = nullptr;
	IOLock *fLock = nullptr;
	uint32_t fClientId = 0;
	bool fClosed = false;

	IOBufferMemoryDescriptor *fTxBuf = nullptr;
	IOMemoryMap *fTxMap = nullptr;
	uint32_t fTxSize = 0;

	IOSharedDataQueue *fRxQueue = nullptr;
	IOMemoryMap *fRxMap = nullptr;

	PinnedSurface fSurfaces[kSurfaceCacheSlots]{};
	uint32_t fSurfNextEvict = 0;
};

OSDefineMetaClassAndStructors(AppleVideoToolboxParavirtualizationDriver, IOService)
OSDefineMetaClassAndStructors(AppleVideoToolboxParavirtualizationUserClient, IOUserClient)

/* ---------------------------------------------------------------- Driver */

bool
AppleVideoToolboxParavirtualizationDriver::start(IOService *provider)
{
	if (!IOService::start(provider))
		return false;

	uint32_t vdec_arg = 1;
	if (PE_parse_boot_argn("beringia_vdec", &vdec_arg, sizeof(vdec_arg)) && vdec_arg == 0) {
		IOLog("BeringiaVideoDecoder: disabled by beringia_vdec=0\n");
		return false;
	}
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &fHostCall, sizeof(fHostCall)) || !fHostCall) {
		IOLog("BeringiaVideoDecoder: no host-call hook; not registering\n");
		return false;
	}

	fTxLock = IOLockAlloc();
	fClientsLock = IOLockAlloc();
	if (!fTxLock || !fClientsLock)
		return false;

	fRingMem = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn,
	    kRingTotalSize, ~(mach_vm_address_t)0);
	fStateMem = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn,
	    4096, ~(mach_vm_address_t)0);
	if (!fRingMem || !fStateMem) {
		IOLog("BeringiaVideoDecoder: failed to allocate ring/state memory\n");
		return false;
	}

	void *ringVa = fRingMem->getBytesNoCopy();
	void *stateVa = fStateMem->getBytesNoCopy();
	memset(ringVa, 0, kRingTotalSize);
	memset(stateVa, 0, 4096);

	fRingHdr = static_cast<beringia_gpu_ring_hdr *>(ringVa);
	fTxData = static_cast<uint8_t *>(ringVa) + 4096u;
	fRxData = fTxData + kRingDataSize;
	fStateWord = static_cast<volatile uint32_t *>(stateVa);

	fRingHdr->magic = BERINGIA_GPU_RING_MAGIC;
	fRingHdr->version = BERINGIA_GPU_RING_VERSION;
	fRingHdr->data_size = kRingDataSize;
	fRingHdr->state = BERINGIA_GPU_OPEN_STATE;

	IOByteCount segLen = 0;
	uint64_t ringPa = fRingMem->getPhysicalSegment(0, &segLen, kIOMemoryMapperNone);
	if (!ringPa || segLen < kRingTotalSize) {
		IOLog("BeringiaVideoDecoder: ring not contiguous (%llu)\n", (unsigned long long)segLen);
		return false;
	}
	uint64_t statePa = fStateMem->getPhysicalSegment(0, &segLen, kIOMemoryMapperNone);
	if (!statePa)
		return false;

	/* Open the VDEC ring on the host */
	IOBufferMemoryDescriptor *reqMem = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn,
	    4096, ~(mach_vm_address_t)0);
	if (!reqMem)
		return false;
	beringia_gpu_open *req = static_cast<beringia_gpu_open *>(reqMem->getBytesNoCopy());
	memset(req, 0, sizeof(*req));
	req->ring_pa = ringPa;
	req->ring_size = kRingTotalSize;
	req->flags = BERINGIA_GPU_OPEN_VDEC;
	req->state_pa = statePa;

	uint64_t reqPa = reqMem->getPhysicalSegment(0, &segLen, kIOMemoryMapperNone);
	long r = hostCall(fHostCall, BERINGIA_CALL_GPU_OPEN, (unsigned long)reqPa, 0);
	uint32_t id = req->id;
	int status = req->status;
	reqMem->release();

	if (r != 0 || status != 0) {
		IOLog("BeringiaVideoDecoder: host refused VDEC ring (r=%ld status=%d); falling back to SW decode\n",
		    r, status);
		return false;
	}

	fRingId = id;
	fRingOpen = true;
	fStopping = false;

	if (kernel_thread_start(rxThreadEntry, this, &fRxThread) != KERN_SUCCESS) {
		IOLog("BeringiaVideoDecoder: failed to start RX thread\n");
		return false;
	}

	IOLog("BeringiaVideoDecoder: started AppleVideoToolboxParavirtualizationDriver (ring id=%u)\n", fRingId);
	registerService();
	return true;
}

void
AppleVideoToolboxParavirtualizationDriver::stop(IOService *provider)
{
	fStopping = true;
	if (fRingOpen) {
		hostCall(fHostCall, BERINGIA_CALL_GPU_CLOSE, fRingId, 0);
		fRingOpen = false;
	}
	if (fRxThread) {
		thread_deallocate(fRxThread);
		fRxThread = nullptr;
	}
	OSSafeReleaseNULL(fSurfaceRoot);
	if (fTxLock) {
		IOLockFree(fTxLock);
		fTxLock = nullptr;
	}
	if (fClientsLock) {
		IOLockFree(fClientsLock);
		fClientsLock = nullptr;
	}
	IOService::stop(provider);
}

IOSurfaceRoot *
AppleVideoToolboxParavirtualizationDriver::surfaceRoot()
{
	if (fSurfaceRoot)
		return fSurfaceRoot;
	OSDictionary *match = IOService::serviceMatching("IOSurfaceRoot");
	if (!match)
		return nullptr;
	IOService *svc = IOService::copyMatchingService(match);
	match->release();
	if (svc) {
		fSurfaceRoot = static_cast<IOSurfaceRoot *>(svc);
	}
	return fSurfaceRoot;
}

uint32_t
AppleVideoToolboxParavirtualizationDriver::registerClient(AppleVideoToolboxParavirtualizationUserClient *uc)
{
	IOLockLock(fClientsLock);
	uint32_t cid = 0;
	for (uint32_t i = 0; i < kMaxClients; i++) {
		if (!fClients[i].uc) {
			cid = fNextClientId++;
			if (cid == 0)
				cid = fNextClientId++;
			fClients[i].id = cid;
			fClients[i].uc = uc;
			uc->retain();
			fActiveClients++;
			break;
		}
	}
	IOLockUnlock(fClientsLock);
	if (cid) {
		sendRingMsg(BERINGIA_VDEC_TX_CLIENT_OPEN, cid, nullptr, 0, nullptr, 0);
	}
	return cid;
}

void
AppleVideoToolboxParavirtualizationDriver::unregisterClient(uint32_t client_id,
    AppleVideoToolboxParavirtualizationUserClient *uc)
{
	bool removed = false;
	IOLockLock(fClientsLock);
	for (uint32_t i = 0; i < kMaxClients; i++) {
		if (fClients[i].id == client_id && fClients[i].uc == uc) {
			fClients[i].id = 0;
			fClients[i].uc = nullptr;
			if (fActiveClients > 0)
				fActiveClients--;
			removed = true;
			break;
		}
	}
	IOLockUnlock(fClientsLock);
	if (removed) {
		sendRingMsg(BERINGIA_VDEC_TX_CLIENT_CLOSE, client_id, nullptr, 0, nullptr, 0);
		uc->release();
	}
}

void
AppleVideoToolboxParavirtualizationDriver::ringWriteBytes(const void *src, uint32_t len, uint64_t &head)
{
	if (!len)
		return;
	uint32_t pos = static_cast<uint32_t>(head & (kRingDataSize - 1u));
	uint32_t first = kRingDataSize - pos;
	if (first > len)
		first = len;
	memcpy(fTxData + pos, src, first);
	if (len > first)
		memcpy(fTxData, static_cast<const uint8_t *>(src) + first, len - first);
	head += len;
}

void
AppleVideoToolboxParavirtualizationDriver::ringReadBytes(void *dst, uint32_t len, uint64_t &tail)
{
	if (!len)
		return;
	uint32_t pos = static_cast<uint32_t>(tail & (kRingDataSize - 1u));
	uint32_t first = kRingDataSize - pos;
	if (first > len)
		first = len;
	memcpy(dst, fRxData + pos, first);
	if (len > first)
		memcpy(static_cast<uint8_t *>(dst) + first, fRxData, len - first);
	tail += len;
}

void
AppleVideoToolboxParavirtualizationDriver::kickHostIfSleeping()
{
	__sync_synchronize();
	if (__atomic_load_n(&fRingHdr->host_sleeping, __ATOMIC_ACQUIRE) != 0) {
		hostCall(fHostCall, BERINGIA_CALL_GPU_KICK, fRingId, 0);
	}
}

bool
AppleVideoToolboxParavirtualizationDriver::sendRingMsg(uint32_t type, uint32_t client_id,
    const beringia_vdec_surface_desc *surfs, uint32_t num_surfs,
    const void *payload, uint32_t payload_len)
{
	if (!fRingOpen || fStopping)
		return false;

	uint32_t surf_bytes = num_surfs * static_cast<uint32_t>(sizeof(beringia_vdec_surface_desc));
	uint32_t total_payload = surf_bytes + payload_len;
	uint32_t padded_total = sizeof(beringia_vdec_hdr) + align8(total_payload);
	if (padded_total >= kRingDataSize)
		return false;

	beringia_vdec_hdr hdr{};
	hdr.type = type;
	hdr.client_id = client_id;
	hdr.payload_len = total_payload;
	hdr.num_surfaces = num_surfs;

	IOLockLock(fTxLock);
	uint64_t head = __atomic_load_n(&fRingHdr->tx_head, __ATOMIC_RELAXED);
	for (int waits = 0; waits < 2000; waits++) {
		if (__atomic_load_n(&fRingHdr->state, __ATOMIC_ACQUIRE) != BERINGIA_GPU_OPEN_STATE) {
			IOLockUnlock(fTxLock);
			return false;
		}
		uint64_t tail = __atomic_load_n(&fRingHdr->tx_tail, __ATOMIC_ACQUIRE);
		if (kRingDataSize - (head - tail) >= padded_total)
			break;
		if (waits == 1999) {
			IOLockUnlock(fTxLock);
			return false;
		}
		kickHostIfSleeping();
		IOSleep(1);
	}

	ringWriteBytes(&hdr, sizeof(hdr), head);
	if (surf_bytes)
		ringWriteBytes(surfs, surf_bytes, head);
	if (payload_len)
		ringWriteBytes(payload, payload_len, head);
	uint32_t pad = align8(total_payload) - total_payload;
	if (pad) {
		uint64_t zero = 0;
		ringWriteBytes(&zero, pad, head);
	}

	__atomic_store_n(&fRingHdr->tx_head, head, __ATOMIC_RELEASE);
	kickHostIfSleeping();
	IOLockUnlock(fTxLock);
	return true;
}

void
AppleVideoToolboxParavirtualizationDriver::rxThreadEntry(void *arg, wait_result_t)
{
	static_cast<AppleVideoToolboxParavirtualizationDriver *>(arg)->rxLoop();
}

void
AppleVideoToolboxParavirtualizationDriver::rxLoop()
{
	constexpr uint32_t kMaxRxBuf = 64u * 1024u;
	uint8_t *buf = static_cast<uint8_t *>(IOMalloc(kMaxRxBuf));
	if (!buf)
		return;

	uint32_t idleSpins = 0;
	while (!fStopping) {
		if (__atomic_load_n(&fRingHdr->state, __ATOMIC_ACQUIRE) != BERINGIA_GPU_OPEN_STATE)
			break;

		uint64_t head = __atomic_load_n(&fRingHdr->rx_head, __ATOMIC_ACQUIRE);
		uint64_t tail = __atomic_load_n(&fRingHdr->rx_tail, __ATOMIC_RELAXED);
		uint64_t avail = head - tail;
		if (avail < sizeof(beringia_vdec_hdr)) {
			if (fActiveClients > 0 && idleSpins < 200) {
				idleSpins++;
				IODelay(10);
			} else {
				IOSleep(fActiveClients > 0 ? 1 : 10);
			}
			continue;
		}
		idleSpins = 0;

		beringia_vdec_hdr hdr{};
		uint64_t t = tail;
		ringReadBytes(&hdr, sizeof(hdr), t);
		uint32_t padded = align8(hdr.payload_len);
		if (avail < sizeof(hdr) + padded) {
			IODelay(10);
			continue;
		}

		if (hdr.payload_len <= kMaxRxBuf) {
			ringReadBytes(buf, hdr.payload_len, t);
			t += padded - hdr.payload_len;
			__atomic_store_n(&fRingHdr->rx_tail, t, __ATOMIC_RELEASE);

			AppleVideoToolboxParavirtualizationUserClient *target = nullptr;
			IOLockLock(fClientsLock);
			for (uint32_t i = 0; i < kMaxClients; i++) {
				if (fClients[i].id == hdr.client_id && fClients[i].uc) {
					target = fClients[i].uc;
					target->retain();
					break;
				}
			}
			IOLockUnlock(fClientsLock);

			if (target) {
				if (hdr.type == BERINGIA_VDEC_RX_RAW_MSG) {
					target->deliverRxMessage(buf, hdr.payload_len);
				} else if (hdr.type == BERINGIA_VDEC_RX_RELEASE_SURF && hdr.payload_len >= 4) {
					uint32_t sid = 0;
					memcpy(&sid, buf, 4);
					target->releasePinnedSurface(sid);
				}
				target->release();
			}
		} else {
			t += padded;
			__atomic_store_n(&fRingHdr->rx_tail, t, __ATOMIC_RELEASE);
		}
	}

	IOFree(buf, kMaxRxBuf);
}

/* ---------------------------------------------------------------- UserClient */

bool
AppleVideoToolboxParavirtualizationUserClient::initWithTask(task_t owningTask, void *securityToken,
    UInt32 type, OSDictionary *properties)
{
	if (!IOUserClient::initWithTask(owningTask, securityToken, type, properties))
		return false;
	fTask = owningTask;
	fLock = IOLockAlloc();
	return fLock != nullptr;
}

bool
AppleVideoToolboxParavirtualizationUserClient::start(IOService *provider)
{
	if (!IOUserClient::start(provider))
		return false;
	fDriver = OSDynamicCast(AppleVideoToolboxParavirtualizationDriver, provider);
	if (!fDriver)
		return false;
	fRxQueue = IOSharedDataQueue::withCapacity(kRxQueueCapacity);
	if (!fRxQueue)
		return false;
	fClientId = fDriver->registerClient(this);
	if (!fClientId)
		return false;
	return true;
}

IOReturn
AppleVideoToolboxParavirtualizationUserClient::clientClose(void)
{
	IOLockLock(fLock);
	bool wasClosed = fClosed;
	fClosed = true;
	uint32_t cid = fClientId;
	fClientId = 0;
	for (uint32_t i = 0; i < kSurfaceCacheSlots; i++)
		fSurfaces[i].reset();
	OSSafeReleaseNULL(fTxMap);
	OSSafeReleaseNULL(fTxBuf);
	OSSafeReleaseNULL(fRxMap);
	IOLockUnlock(fLock);

	if (!wasClosed && cid && fDriver)
		fDriver->unregisterClient(cid, this);
	terminate();
	return kIOReturnSuccess;
}

void
AppleVideoToolboxParavirtualizationUserClient::free(void)
{
	for (uint32_t i = 0; i < kSurfaceCacheSlots; i++)
		fSurfaces[i].reset();
	OSSafeReleaseNULL(fTxMap);
	OSSafeReleaseNULL(fTxBuf);
	OSSafeReleaseNULL(fRxMap);
	OSSafeReleaseNULL(fRxQueue);
	if (fLock) {
		IOLockFree(fLock);
		fLock = nullptr;
	}
	IOUserClient::free();
}

IOReturn
AppleVideoToolboxParavirtualizationUserClient::registerNotificationPort(mach_port_t port,
    UInt32 type, io_user_reference_t refCon)
{
	if (!fRxQueue)
		return kIOReturnNotReady;
	fRxQueue->setNotificationPort(port);
	return kIOReturnSuccess;
}

void
AppleVideoToolboxParavirtualizationUserClient::deliverRxMessage(const void *data, uint32_t len)
{
	if (!data || !len)
		return;
	IOLockLock(fLock);
	if (!fClosed && fRxQueue) {
		for (int tries = 0; tries < 500; tries++) {
			if (fRxQueue->enqueue(const_cast<void *>(data), len))
				break;
			IOLockUnlock(fLock);
			IOSleep(1);
			IOLockLock(fLock);
			if (fClosed || !fRxQueue)
				break;
		}
	}
	IOLockUnlock(fLock);
}

void
AppleVideoToolboxParavirtualizationUserClient::releasePinnedSurface(uint32_t surface_id)
{
	IOSurface *surf = nullptr;
	IOBufferMemoryDescriptor *plist = nullptr;
	IOLockLock(fLock);
	for (uint32_t i = 0; i < kSurfaceCacheSlots; i++) {
		if (fSurfaces[i].surface_id == surface_id) {
			surf = fSurfaces[i].surface;
			plist = fSurfaces[i].pagelist;
			fSurfaces[i].surface = nullptr;
			fSurfaces[i].pagelist = nullptr;
			fSurfaces[i].surface_id = 0;
			fSurfaces[i].alloc_size = 0;
			fSurfaces[i].num_pages = 0;
			fSurfaces[i].list_pa = 0;
			break;
		}
	}
	IOLockUnlock(fLock);

	if (surf) {
		/*
		 * Host NVDEC wrote decoded Y/UV planes directly into this IOSurface's backing
		 * physical pages. Perform a non-readonly lock/unlock pair so IOSurface bumps
		 * its seed and invalidates any GPU/VTPixelTransfer/Metal texture caches keyed
		 * by (surfaceID, seed) before 'Demt' delivers the frame to VideoToolbox.
		 */
		unsigned int seed = 0;
		surf->lockSurface(0, &seed);
		surf->unlockSurface(0, &seed);
		surf->release();
	}
	if (plist)
		plist->release();
}

bool
AppleVideoToolboxParavirtualizationUserClient::pinSurface(uint32_t surface_id, beringia_vdec_surface_desc *out)
{
	if (!surface_id || !out || !fDriver)
		return false;

	for (uint32_t i = 0; i < kSurfaceCacheSlots; i++) {
		if (fSurfaces[i].surface_id == surface_id && fSurfaces[i].pagelist) {
			*out = fSurfaces[i].desc;
			return true;
		}
	}

	IOSurfaceRoot *root = fDriver->surfaceRoot();
	if (!root)
		return false;
	IOSurface *surf = root->lookupSurface(surface_id, fTask);
	if (!surf)
		return false;

	IOMemoryDescriptor *desc = surf->getMemoryDescriptor();
	if (!desc) {
		surf->release();
		return false;
	}
	uint32_t alloc_size = surf->getAllocSize();
	if (!alloc_size)
		alloc_size = static_cast<uint32_t>(desc->getLength());
	uint32_t num_pages = (alloc_size + PAGE_SIZE - 1u) / PAGE_SIZE;
	if (!num_pages || num_pages > 16384u) {
		surf->release();
		return false;
	}

	IOBufferMemoryDescriptor *plist = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOutIn,
	    static_cast<IOByteCount>(num_pages) * sizeof(uint64_t), ~(mach_vm_address_t)0);
	if (!plist) {
		surf->release();
		return false;
	}
	if (desc->prepare(kIODirectionOutIn) != kIOReturnSuccess) {
		plist->release();
		surf->release();
		return false;
	}

	uint64_t *entries = static_cast<uint64_t *>(plist->getBytesNoCopy());
	IOByteCount len = static_cast<IOByteCount>(num_pages) * PAGE_SIZE;
	IOByteCount actualLen = desc->getLength();
	if (actualLen < len)
		len = actualLen;
	for (IOByteCount off = 0; off < len;) {
		IOByteCount segLen = 0;
		IOPhysicalAddress seg = desc->getPhysicalSegment(off, &segLen, kIOMemoryMapperNone);
		if (!seg || !segLen) {
			desc->complete(kIODirectionOutIn);
			plist->release();
			surf->release();
			return false;
		}
		for (IOByteCount k = 0; k < segLen && off + k < len; k += PAGE_SIZE)
			entries[(off + k) / PAGE_SIZE] = static_cast<uint64_t>(seg + k);
		off += segLen;
	}
	desc->complete(kIODirectionOutIn);

	IOByteCount plSeg = 0;
	uint64_t listPa = plist->getPhysicalSegment(0, &plSeg, kIOMemoryMapperNone);
	if (!listPa) {
		plist->release();
		surf->release();
		return false;
	}

	uint32_t slot = kSurfaceCacheSlots;
	for (uint32_t i = 0; i < kSurfaceCacheSlots; i++) {
		if (!fSurfaces[i].pagelist) {
			slot = i;
			break;
		}
	}
	if (slot == kSurfaceCacheSlots) {
		slot = fSurfNextEvict % kSurfaceCacheSlots;
		fSurfNextEvict++;
		fSurfaces[slot].reset();
	}

	beringia_vdec_surface_desc sd{};
	sd.surface_id = surface_id;
	sd.width = surf->getWidth();
	sd.height = surf->getHeight();
	sd.pixel_format = surf->getPixelFormat();
	sd.plane_count = surf->getPlaneCount();
	sd.alloc_size = alloc_size;
	sd.base_offset = surf->getBaseOffset();
	sd.num_pages = num_pages;
	sd.pagelist_pa = listPa;
	if (sd.plane_count >= 1) {
		sd.plane_offset[0] = surf->getPlaneOffset(0);
		sd.plane_bpr[0] = surf->getPlaneBytesPerRow(0);
		sd.plane_width[0] = surf->getPlaneWidth(0);
		sd.plane_height[0] = surf->getPlaneHeight(0);
	}
	if (sd.plane_count >= 2) {
		sd.plane_offset[1] = surf->getPlaneOffset(1);
		sd.plane_bpr[1] = surf->getPlaneBytesPerRow(1);
		sd.plane_width[1] = surf->getPlaneWidth(1);
		sd.plane_height[1] = surf->getPlaneHeight(1);
	}

	fSurfaces[slot].surface_id = surface_id;
	fSurfaces[slot].alloc_size = alloc_size;
	fSurfaces[slot].num_pages = num_pages;
	fSurfaces[slot].list_pa = listPa;
	fSurfaces[slot].surface = surf; /* keeps IOSurface alive & wired */
	fSurfaces[slot].pagelist = plist;
	fSurfaces[slot].desc = sd;

	*out = sd;
	return true;
}

IOReturn
AppleVideoToolboxParavirtualizationUserClient::handleMapBuffers(IOExternalMethodArguments *args)
{
	if (args->scalarInputCount < 1 || args->scalarOutputCount < 3)
		return kIOReturnBadArgument;

	uint64_t reqSize = args->scalarInput[0];
	if (reqSize < kMinTxSize)
		reqSize = kMinTxSize;
	reqSize = (reqSize + PAGE_SIZE - 1u) & ~(uint64_t)(PAGE_SIZE - 1u);
	if (reqSize > kMaxTxSize)
		return kIOReturnNoMemory;

	IOLockLock(fLock);
	if (fClosed || !fRxQueue) {
		IOLockUnlock(fLock);
		return kIOReturnNotOpen;
	}

	if (!fTxBuf || reqSize > fTxSize) {
		OSSafeReleaseNULL(fTxMap);
		OSSafeReleaseNULL(fTxBuf);
		fTxBuf = IOBufferMemoryDescriptor::withOptions(
		    (IOOptionBits)kIODirectionInOut | (IOOptionBits)kIOMemoryKernelUserShared,
		    static_cast<vm_size_t>(reqSize), PAGE_SIZE);
		if (!fTxBuf) {
			IOLockUnlock(fLock);
			return kIOReturnNoMemory;
		}
		fTxMap = fTxBuf->createMappingInTask(fTask, 0, kIOMapAnywhere);
		if (!fTxMap) {
			OSSafeReleaseNULL(fTxBuf);
			IOLockUnlock(fLock);
			return kIOReturnNoMemory;
		}
		fTxSize = static_cast<uint32_t>(reqSize);
	}

	if (!fRxMap) {
		IOMemoryDescriptor *qmd = fRxQueue->getMemoryDescriptor();
		if (!qmd) {
			IOLockUnlock(fLock);
			return kIOReturnNoMemory;
		}
		fRxMap = qmd->createMappingInTask(fTask, 0, kIOMapAnywhere);
		qmd->release();
		if (!fRxMap) {
			IOLockUnlock(fLock);
			return kIOReturnNoMemory;
		}
	}

	args->scalarOutput[0] = fTxSize;
	args->scalarOutput[1] = fTxMap->getAddress();
	args->scalarOutput[2] = fRxMap->getAddress();
	args->scalarOutputCount = 3;
	IOLockUnlock(fLock);
	return kIOReturnSuccess;
}

IOReturn
AppleVideoToolboxParavirtualizationUserClient::handleRegUUID(bool reg, IOExternalMethodArguments *args)
{
	if (!args->structureInput || args->structureInputSize != 16)
		return kIOReturnBadArgument;
	if (!fDriver || !fClientId)
		return kIOReturnNotOpen;
	fDriver->sendRingMsg(reg ? BERINGIA_VDEC_TX_REG_UUID : BERINGIA_VDEC_TX_UNREG_UUID,
	    fClientId, nullptr, 0, args->structureInput, 16);
	return kIOReturnSuccess;
}

IOReturn
AppleVideoToolboxParavirtualizationUserClient::handleSendRaw(IOExternalMethodArguments *args)
{
	if (args->scalarInputCount < 6 || args->scalarOutputCount < 1)
		return kIOReturnBadArgument;

	uint64_t msgLen64 = args->scalarInput[0];
	IOLockLock(fLock);
	if (fClosed || !fTxBuf || msgLen64 == 0 || msgLen64 > fTxSize || msgLen64 > (kRingDataSize - 4096u)) {
		IOLockUnlock(fLock);
		return kIOReturnBadArgument;
	}
	uint32_t msgLen = static_cast<uint32_t>(msgLen64);
	beringia_vdec_surface_desc surfs[BERINGIA_VDEC_MAX_SURFACES]{};
	uint32_t numSurfs = 0;
	for (uint32_t i = 0; i < BERINGIA_VDEC_MAX_SURFACES; i++) {
		uint32_t sid = static_cast<uint32_t>(args->scalarInput[1 + i]);
		if (sid != 0) {
			if (pinSurface(sid, &surfs[numSurfs]))
				numSurfs++;
		}
	}
	const void *msgPtr = fTxBuf->getBytesNoCopy();
	uint32_t cid = fClientId;
	bool ok = fDriver && cid && fDriver->sendRingMsg(BERINGIA_VDEC_TX_RAW_MSG, cid, surfs, numSurfs, msgPtr, msgLen);
	IOLockUnlock(fLock);

	args->scalarOutput[0] = ok ? 0 : static_cast<uint64_t>(-12902);
	args->scalarOutputCount = 1;
	return ok ? kIOReturnSuccess : kIOReturnNotReady;
}

IOReturn
AppleVideoToolboxParavirtualizationUserClient::externalMethod(uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	switch (selector) {
	case 0:
		return handleMapBuffers(args);
	case 1:
		return handleRegUUID(true, args);
	case 2:
		return handleRegUUID(false, args);
	case 3:
		return handleSendRaw(args);
	case 4:
		/* AckHostToGuestQueue: RX queue drained by userspace */
		return kIOReturnSuccess;
	default:
		return kIOReturnUnsupported;
	}
}

extern "C" {
kern_return_t beringia_vdec_start(kmod_info_t *, void *) { return KERN_SUCCESS; }
kern_return_t beringia_vdec_stop(kmod_info_t *, void *) { return KERN_SUCCESS; }
}
KMOD_EXPLICIT_DECL(com.beringia.vdec, "1.0.0", beringia_vdec_start, beringia_vdec_stop)
