// SPDX-License-Identifier: APSL-2.0
/*
 * BeringiaAudio: the driver end of macOS's sound card (docs/superpowers/plans/2026-12-12-sound.md).
 *
 * The sound card itself is a plug-in in user space (tools/audio/hal, BeringiaAudio.driver), which coreaudiod's driver
 * host loads when this service is registered (its AudioServerPlugIn_LoadingConditions match IOProviderClass
 * BeringiaAudio). The plug-in runs in a sandbox that lets it open only the user client classes its Info.plist names
 * (AudioServerPlugIn_IOKitUserClients): BeringiaAudioUserClient. Through it the plug-in hands each mixed piece of
 * sound to this driver, which passes it on to Linux with one host call, BERINGIA_CALL_AUDIO_WRITE
 * (native/include/beringia/abi.h), from a physically contiguous page. Linux's /dev/beringia-audio (native/linux/host/audio.c) gives
 * it to beringia-audiod (crates/audiod), which hands it to the desktop window's player on Windows.
 *
 * The host call never waits: when Linux's player is behind it takes nothing (0) and the piece is dropped there, so
 * the plug-in's I/O thread is never held up by Linux.
 *
 * Methods of the user client (one at a time: one client is let in, and the page is under fLock):
 *   0 write: structure input = whole frames (BERINGIA_AUDIO_FRAME_BYTES each), at most 4096 bytes; scalar output 0 =
 *     the bytes the host took (all, or 0).
 *   1 reset: the stream stopped or starts again; what Linux has not played is dropped. A close does the same.
 *
 * Without the host call (a loader older than call 48 answers -ENOSYS to the probe) the service is not registered and
 * the plug-in is never loaded: macOS has no sound card, as before.
 */
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IOService.h>
#include <IOKit/IOUserClient.h>
#include <mach/kmod.h>
#include <pexpert/pexpert.h>

extern "C" {
#include <beringia/abi.h>
}

namespace {
constexpr uint32_t pageBytes = 4096;            // one host call moves at most a page

// SysV host-call stub, the convention of native/include/beringia/abi.h (as BeringiaNet, BeringiaChannel).
long hostCall(UInt64 hook, unsigned long nr, unsigned long a1, unsigned long a2)
{
	long result;

	__asm__ volatile("call *%[hook]"
	    : "=a"(result), "+D"(nr), "+S"(a1), "+d"(a2)
	    : [hook] "r"(hook)
	    : "rcx", "r8", "r9", "r10", "r11", "memory", "cc");
	return result;
}
}

class BeringiaAudio : public IOService {
	OSDeclareDefaultStructors(BeringiaAudio)

	UInt64 fHostCall = 0;
	IOLock *fLock = nullptr;                // the output page and fClient
	IOLock *fInLock = nullptr;              // the input page and fMicActive
	IOBufferMemoryDescriptor *fPage = nullptr;
	uint8_t *fPageVA = nullptr;
	UInt64 fPagePA = 0;
	IOBufferMemoryDescriptor *fInPage = nullptr;
	uint8_t *fInPageVA = nullptr;
	UInt64 fInPagePA = 0;
	OSObject *fClient = nullptr;            // the one user client (not retained: it clears this when it closes)
	bool fBroken = false;                   // an output host call failed: no more playback this boot
	bool fHasInput = false;                 // host supports BERINGIA_CALL_AUDIO_READ
	bool fMicActive = false;

public:
	bool start(IOService *provider) override;
	void free() override;

	bool attachClient(OSObject *client);
	void detachClient(OSObject *client);
	long write(const void *bytes, uint32_t length);
	void reset();
	long read(void *bytes, uint32_t length);
	void micControl(bool active);
};

OSDefineMetaClassAndStructors(BeringiaAudio, IOService)

class BeringiaAudioUserClient : public IOUserClient {
	OSDeclareDefaultStructors(BeringiaAudioUserClient)

	BeringiaAudio *fAudio = nullptr;

	static IOReturn methodWrite(OSObject *target, void *reference, IOExternalMethodArguments *args);
	static IOReturn methodReset(OSObject *target, void *reference, IOExternalMethodArguments *args);
	static IOReturn methodRead(OSObject *target, void *reference, IOExternalMethodArguments *args);
	static IOReturn methodMicControl(OSObject *target, void *reference, IOExternalMethodArguments *args);

public:
	bool start(IOService *provider) override;
	IOReturn clientClose() override;
	IOReturn externalMethod(uint32_t selector, IOExternalMethodArguments *args, IOExternalMethodDispatch *dispatch,
	    OSObject *target, void *reference) override;
};

OSDefineMetaClassAndStructors(BeringiaAudioUserClient, IOUserClient)

// ---- the service ----

bool BeringiaAudio::start(IOService *provider)
{
	IOByteCount length = 0;

	if (!IOService::start(provider))
		return false;
	if (!PE_parse_boot_argn(BERINGIA_HOSTCALL_BOOT_ARG, &fHostCall, sizeof(fHostCall)) || !fHostCall) {
		IOLog("BeringiaAudio: no %s boot argument; no sound\n", BERINGIA_HOSTCALL_BOOT_ARG);
		return false;
	}
	fLock = IOLockAlloc();
	fInLock = IOLockAlloc();
	fPage = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionOut, pageBytes, ~(mach_vm_address_t)0);
	if (fPage) {
		fPageVA = static_cast<uint8_t *>(fPage->getBytesNoCopy());
		fPagePA = fPage->getPhysicalSegment(0, &length, kIOMemoryMapperNone);
	}
	IOByteCount inLength = 0;
	fInPage = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    (IOOptionBits)kIOMemoryPhysicallyContiguous | (IOOptionBits)kIODirectionIn, pageBytes, ~(mach_vm_address_t)0);
	if (fInPage) {
		fInPageVA = static_cast<uint8_t *>(fInPage->getBytesNoCopy());
		fInPagePA = fInPage->getPhysicalSegment(0, &inLength, kIOMemoryMapperNone);
	}
	if (!fLock || !fInLock || !fPageVA || !fPagePA || length < pageBytes || !fInPageVA || !fInPagePA ||
	    inLength < pageBytes) {
		IOLog("BeringiaAudio: no memory for the pages\n");
		return false;
	}
	// (0, 0) is a reset and the probe: a loader without sound answers -ENOSYS (and logs the unknown call once)
	long probe = hostCall(fHostCall, BERINGIA_CALL_AUDIO_WRITE, 0, 0);
	if (probe < 0) {
		IOLog("BeringiaAudio: the host has no sound (%ld)\n", probe);
		return false;
	}
	fHasInput = hostCall(fHostCall, BERINGIA_CALL_AUDIO_READ, 0, 0) >= 0;
	registerService();      // the plug-in's loading condition
	IOLog("BeringiaAudio: %u Hz, %u channels, to the host's /dev/beringia-audio (input=%d)\n", BERINGIA_AUDIO_RATE,
	    BERINGIA_AUDIO_CHANNELS, fHasInput ? 1 : 0);
	return true;
}

void BeringiaAudio::free()
{
	OSSafeReleaseNULL(fPage);
	OSSafeReleaseNULL(fInPage);
	if (fLock)
		IOLockFree(fLock);
	if (fInLock)
		IOLockFree(fInLock);
	fLock = nullptr;
	fInLock = nullptr;
	IOService::free();
}

bool BeringiaAudio::attachClient(OSObject *client)
{
	bool ok;

	IOLockLock(fLock);
	ok = !fClient;
	if (ok)
		fClient = client;
	IOLockUnlock(fLock);
	return ok;
}

void BeringiaAudio::detachClient(OSObject *client)
{
	bool hadClient = false;
	IOLockLock(fLock);
	if (fClient == client) {
		fClient = nullptr;
		hadClient = true;
		if (!fBroken)
			hostCall(fHostCall, BERINGIA_CALL_AUDIO_WRITE, 0, 0);   // what it left queued is not played
	}
	IOLockUnlock(fLock);
	if (hadClient)
		micControl(false);
}

// The bytes the host took (length or 0), or -1 once the host call has failed.
long BeringiaAudio::write(const void *bytes, uint32_t length)
{
	long r = -1;

	IOLockLock(fLock);
	if (!fBroken) {
		memcpy(fPageVA, bytes, length);
		r = hostCall(fHostCall, BERINGIA_CALL_AUDIO_WRITE, fPagePA, length);
		if (r < 0 || r > (long)length) {
			IOLog("BeringiaAudio: write host call failed (%ld): no more sound\n", r);
			fBroken = true;
			r = -1;
		}
	}
	IOLockUnlock(fLock);
	return r;
}

void BeringiaAudio::reset()
{
	IOLockLock(fLock);
	if (!fBroken)
		hostCall(fHostCall, BERINGIA_CALL_AUDIO_WRITE, 0, 0);
	IOLockUnlock(fLock);
}

long BeringiaAudio::read(void *bytes, uint32_t length)
{
	long r = 0;

	IOLockLock(fInLock);
	if (fHasInput) {
		r = hostCall(fHostCall, BERINGIA_CALL_AUDIO_READ, fInPagePA, length);
		if (r < 0 || r > (long)length) {
			IOLog("BeringiaAudio: read host call failed (%ld): disabling input\n", r);
			fHasInput = false;
			fMicActive = false;
			r = 0;
		} else if (r > 0) {
			memcpy(bytes, fInPageVA, (size_t)r);
		}
	}
	IOLockUnlock(fInLock);
	return r;
}

void BeringiaAudio::micControl(bool active)
{
	IOLockLock(fInLock);
	if (fHasInput && fMicActive != active) {
		long r = hostCall(fHostCall, BERINGIA_CALL_AUDIO_READ, 0, active ? 1 : 0);
		if (r < 0) {
			IOLog("BeringiaAudio: micControl(%d) failed (%ld): disabling input\n", active ? 1 : 0, r);
			fHasInput = false;
			fMicActive = false;
		} else {
			fMicActive = active;
		}
	}
	IOLockUnlock(fInLock);
}

// ---- the user client ----

bool BeringiaAudioUserClient::start(IOService *provider)
{
	BeringiaAudio *audio = OSDynamicCast(BeringiaAudio, provider);

	if (!audio || !IOUserClient::start(provider))
		return false;
	if (!audio->attachClient(this)) {
		IOLog("BeringiaAudio: refused a second client\n");
		return false;
	}
	fAudio = audio;
	return true;
}

IOReturn BeringiaAudioUserClient::clientClose()
{
	if (fAudio) {
		fAudio->detachClient(this);
		fAudio = nullptr;
	}
	terminate();
	return kIOReturnSuccess;
}

IOReturn BeringiaAudioUserClient::methodWrite(OSObject *target, void *, IOExternalMethodArguments *args)
{
	BeringiaAudioUserClient *self = static_cast<BeringiaAudioUserClient *>(target);
	uint32_t length = args->structureInputSize;
	long r;

	if (!self->fAudio || args->structureInputDescriptor || !args->structureInput)
		return kIOReturnBadArgument;
	if (!length || length > pageBytes || length % BERINGIA_AUDIO_FRAME_BYTES)
		return kIOReturnBadArgument;
	r = self->fAudio->write(args->structureInput, length);
	if (r < 0)
		return kIOReturnIOError;
	args->scalarOutput[0] = (uint64_t)r;
	return kIOReturnSuccess;
}

IOReturn BeringiaAudioUserClient::methodReset(OSObject *target, void *, IOExternalMethodArguments *)
{
	BeringiaAudioUserClient *self = static_cast<BeringiaAudioUserClient *>(target);

	if (!self->fAudio)
		return kIOReturnNotOpen;
	self->fAudio->reset();
	return kIOReturnSuccess;
}

IOReturn BeringiaAudioUserClient::methodRead(OSObject *target, void *, IOExternalMethodArguments *args)
{
	BeringiaAudioUserClient *self = static_cast<BeringiaAudioUserClient *>(target);
	uint32_t cap = args->structureOutputSize;
	uint32_t want;
	long r;

	if (!self->fAudio || args->structureOutputDescriptor || !args->structureOutput)
		return kIOReturnBadArgument;
	want = args->scalarInput[0] <= cap ? (uint32_t)args->scalarInput[0] : cap;
	if (!want || want > pageBytes || want % BERINGIA_AUDIO_FRAME_BYTES)
		return kIOReturnBadArgument;
	r = self->fAudio->read(args->structureOutput, want);
	args->structureOutputSize = r > 0 ? (uint32_t)r : 0;
	return kIOReturnSuccess;
}

IOReturn BeringiaAudioUserClient::methodMicControl(OSObject *target, void *, IOExternalMethodArguments *args)
{
	BeringiaAudioUserClient *self = static_cast<BeringiaAudioUserClient *>(target);

	if (!self->fAudio)
		return kIOReturnNotOpen;
	self->fAudio->micControl(args->scalarInput[0] != 0);
	return kIOReturnSuccess;
}

IOReturn BeringiaAudioUserClient::externalMethod(uint32_t selector, IOExternalMethodArguments *args,
    IOExternalMethodDispatch *dispatch, OSObject *target, void *reference)
{
	// checkScalarInputCount, checkStructureInputSize, checkScalarOutputCount, checkStructureOutputSize
	static const IOExternalMethodDispatch methods[] = {
		{ &BeringiaAudioUserClient::methodWrite, 0, kIOUCVariableStructureSize, 1, 0 },
		{ &BeringiaAudioUserClient::methodReset, 0, 0, 0, 0 },
		{ &BeringiaAudioUserClient::methodRead, 1, 0, 0, kIOUCVariableStructureSize },
		{ &BeringiaAudioUserClient::methodMicControl, 1, 0, 0, 0 },
	};

	if (selector >= sizeof(methods) / sizeof(methods[0]))
		return kIOReturnUnsupported;
	return IOUserClient::externalMethod(selector, args, const_cast<IOExternalMethodDispatch *>(&methods[selector]),
	    this, reference);
}

// The kext's identity for the kernel collection's linker (kcinject refuses a kext without kmod_info), as the other
// Beringia kexts declare it.
extern "C" {
kern_return_t beringia_audio_start(kmod_info_t *, void *) { return KERN_SUCCESS; }
kern_return_t beringia_audio_stop(kmod_info_t *, void *) { return KERN_SUCCESS; }
}
KMOD_EXPLICIT_DECL(com.beringia.audio, "1.0.0", beringia_audio_start, beringia_audio_stop)
