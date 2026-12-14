// SPDX-License-Identifier: GPL-2.0-only
/*
 * BeringiaAudio.driver: macOS's sound card in the hosted macOS (docs/superpowers/plans/2026-12-12-sound.md).
 *
 * An AudioServerPlugIn (CoreAudio/AudioServerPlugIn.h), which coreaudiod's driver host loads once the kernel driver
 * native/macos/kexts/BeringiaAudio has registered its service (Info.plist: AudioServerPlugIn_LoadingConditions). It publishes one
 * output device, "Beringia Audio", with one stream in one format (native/include/beringia/abi.h: 48 000 Hz, two 32-bit
 * floats a frame, interleaved), a volume and a mute control. CoreAudio mixes every client's sound into that format and
 * hands it over in WriteMix; the plug-in applies the volume and passes it, at most a page at a time, to the driver's
 * user client (method 0 write), which passes it to Linux. On Linux, beringia-audiod (crates/audiod) plays it, through the desktop window on Windows or on
 * PulseAudio.
 *
 * The device has no hardware and no clock of its own: it runs at exactly 48 000 frames a second of the host's time
 * (halcore.h), and CoreAudio's I/O thread wakes on that time, so the sound reaches Linux at the rate it is played.
 *
 * The plug-in talks to the driver only while I/O runs: it opens the user client in StartIO (the first client) and
 * closes it in StopIO (the last), which also tells Linux that what it has queued belongs to a stream that ended.
 *
 * Objects: the plug-in (1), the device (2), its output stream (3), the volume (4) and the mute (5) controls.
 */
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <IOKit/IOKitLib.h>
#include <mach/mach_time.h>
#include <os/log.h>
#include <pthread.h>
#include <stddef.h>
#include <stdbool.h>
#include <string.h>

#include "beringia/abi.h"
#include "halcore.h"

#define METHOD_WRITE    0
#define METHOD_RESET    1
#define CALL_BYTES      4096            /* the driver takes at most a page a call */
#define MIX_FRAMES      4096            /* the most frames converted at a time */

enum { OBJ_PLUGIN = kAudioObjectPlugInObject, OBJ_DEVICE = 2, OBJ_STREAM = 3, OBJ_VOLUME = 4, OBJ_MUTE = 5 };

#define DEVICE_UID      "com.beringia.audio.output"
#define MODEL_UID       "com.beringia.audio.model"

_Static_assert(BERINGIA_AUDIO_CHANNELS == HAL_CHANNELS, "one channel count");
_Static_assert(BERINGIA_AUDIO_FRAME_BYTES == HAL_CHANNELS * sizeof(float), "one frame size");

static struct {
	pthread_mutex_t lock;           /* everything below but the I/O buffer, which only the I/O thread uses */
	AudioServerPlugInHostRef host;
	UInt32 refs;
	UInt32 io_clients;              /* StartIO without StopIO yet */
	io_connect_t connection;
	uint64_t anchor;                /* host time I/O started */
	UInt64 seed;
	double ticks_per_frame;
	double volume;                  /* the volume control's scalar */
	bool muted;
	bool driver_failed;             /* logged once */
	float mix[MIX_FRAMES * HAL_CHANNELS];
} g = { .lock = PTHREAD_MUTEX_INITIALIZER, .connection = IO_OBJECT_NULL, .volume = 1.0, .seed = 1 };

static os_log_t logger(void)
{
	static os_log_t l;
	static dispatch_once_t once;
	dispatch_once(&once, ^{ l = os_log_create("com.beringia.audio", "plugin"); });
	return l;
}

/* ---- the driver: lock held ---- */

static void driver_open(void)
{
	io_service_t service;
	kern_return_t kr;

	if (g.connection != IO_OBJECT_NULL)
		return;
	service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("BeringiaAudio"));
	if (service == IO_OBJECT_NULL) {
		os_log_error(logger(), "no BeringiaAudio service: no sound");
		return;
	}
	kr = IOServiceOpen(service, mach_task_self(), 0, &g.connection);
	IOObjectRelease(service);
	if (kr != KERN_SUCCESS) {
		g.connection = IO_OBJECT_NULL;
		os_log_error(logger(), "IOServiceOpen of BeringiaAudio: %#x: no sound", kr);
		return;
	}
	g.driver_failed = false;
}

static void driver_close(void)
{
	if (g.connection == IO_OBJECT_NULL)
		return;
	IOConnectCallMethod(g.connection, METHOD_RESET, NULL, 0, NULL, 0, NULL, NULL, NULL, NULL);
	IOServiceClose(g.connection);
	g.connection = IO_OBJECT_NULL;
}

/* Whole frames, a page at a time. Linux's player being behind is not an error: the driver takes 0, the piece is
 * dropped there, and nothing here waits. */
static void driver_write(io_connect_t connection, const float *frames, UInt32 count)
{
	const uint8_t *p = (const uint8_t *)frames;
	size_t left = (size_t)count * BERINGIA_AUDIO_FRAME_BYTES;

	while (left) {
		size_t n = left < CALL_BYTES ? left : CALL_BYTES;
		uint64_t taken = 0;
		uint32_t outputs = 1;
		kern_return_t kr = IOConnectCallMethod(connection, METHOD_WRITE, NULL, 0, p, n, &taken, &outputs, NULL, NULL);

		if (kr != KERN_SUCCESS) {
			if (!g.driver_failed)
				os_log_error(logger(), "write to BeringiaAudio: %#x", kr);
			g.driver_failed = true;
			return;
		}
		p += n;
		left -= n;
	}
}

/* ---- properties ---- */

static AudioStreamBasicDescription stream_format(void)
{
	AudioStreamBasicDescription f = {
		.mSampleRate = BERINGIA_AUDIO_RATE,
		.mFormatID = kAudioFormatLinearPCM,
		.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
		.mBytesPerPacket = BERINGIA_AUDIO_FRAME_BYTES,
		.mFramesPerPacket = 1,
		.mBytesPerFrame = BERINGIA_AUDIO_FRAME_BYTES,
		.mChannelsPerFrame = BERINGIA_AUDIO_CHANNELS,
		.mBitsPerChannel = 32,
	};
	return f;
}

static bool is_output_or_global(AudioObjectPropertyScope s)
{
	return s == kAudioObjectPropertyScopeGlobal || s == kAudioObjectPropertyScopeOutput;
}

/* The size of a property's data, 0 when the object does not have it. */
static UInt32 property_size(AudioObjectID obj, const AudioObjectPropertyAddress *a)
{
	switch (a->mSelector) {
	case kAudioObjectPropertyBaseClass:
	case kAudioObjectPropertyClass:
		return sizeof(AudioClassID);
	case kAudioObjectPropertyOwner:
		return sizeof(AudioObjectID);
	}
	switch (obj) {
	case OBJ_PLUGIN:
		switch (a->mSelector) {
		case kAudioObjectPropertyManufacturer:
		case kAudioPlugInPropertyResourceBundle:
			return sizeof(CFStringRef);
		case kAudioObjectPropertyOwnedObjects:
		case kAudioPlugInPropertyDeviceList:
		case kAudioPlugInPropertyTranslateUIDToDevice:
		case kAudioPlugInPropertyTranslateUIDToBox:
		case kAudioPlugInPropertyTranslateUIDToClockDevice:
			return sizeof(AudioObjectID);
		}
		return 0;
	case OBJ_DEVICE:
		switch (a->mSelector) {
		case kAudioObjectPropertyName:
		case kAudioObjectPropertyManufacturer:
		case kAudioDevicePropertyDeviceUID:
		case kAudioDevicePropertyModelUID:
			return sizeof(CFStringRef);
		case kAudioObjectPropertyOwnedObjects:
			return a->mScope == kAudioObjectPropertyScopeInput ? 0 : 3 * sizeof(AudioObjectID);
		case kAudioDevicePropertyStreams:
			return a->mScope == kAudioObjectPropertyScopeInput ? 0 : sizeof(AudioObjectID);
		case kAudioObjectPropertyControlList:
			return 2 * sizeof(AudioObjectID);
		case kAudioDevicePropertyRelatedDevices:
			return sizeof(AudioObjectID);
		case kAudioDevicePropertyTransportType:
		case kAudioDevicePropertyClockDomain:
		case kAudioDevicePropertyDeviceIsAlive:
		case kAudioDevicePropertyDeviceIsRunning:
		case kAudioDevicePropertyDeviceCanBeDefaultDevice:
		case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
		case kAudioDevicePropertyLatency:
		case kAudioDevicePropertySafetyOffset:
		case kAudioDevicePropertyIsHidden:
		case kAudioDevicePropertyZeroTimeStampPeriod:
			return sizeof(UInt32);
		case kAudioDevicePropertyNominalSampleRate:
			return sizeof(Float64);
		case kAudioDevicePropertyAvailableNominalSampleRates:
			return sizeof(AudioValueRange);
		case kAudioDevicePropertyPreferredChannelsForStereo:
			return 2 * sizeof(UInt32);
		case kAudioDevicePropertyPreferredChannelLayout:
			return (UInt32)(offsetof(AudioChannelLayout, mChannelDescriptions) + HAL_CHANNELS * sizeof(AudioChannelDescription));
		case kAudioDevicePropertyClockAlgorithm:
		case kAudioDevicePropertyClockIsStable:
			return sizeof(UInt32);
		case kAudioDevicePropertyConfigurationApplication:
			return sizeof(CFStringRef);
		}
		return 0;
	case OBJ_STREAM:
		switch (a->mSelector) {
		case kAudioStreamPropertyIsActive:
		case kAudioStreamPropertyDirection:
		case kAudioStreamPropertyTerminalType:
		case kAudioStreamPropertyStartingChannel:
		case kAudioStreamPropertyLatency:
			return sizeof(UInt32);
		case kAudioStreamPropertyVirtualFormat:
		case kAudioStreamPropertyPhysicalFormat:
			return sizeof(AudioStreamBasicDescription);
		case kAudioStreamPropertyAvailableVirtualFormats:
		case kAudioStreamPropertyAvailablePhysicalFormats:
			return sizeof(AudioStreamRangedDescription);
		}
		return 0;
	case OBJ_VOLUME:
		switch (a->mSelector) {
		case kAudioControlPropertyScope:
		case kAudioControlPropertyElement:
			return sizeof(UInt32);
		case kAudioLevelControlPropertyScalarValue:
		case kAudioLevelControlPropertyDecibelValue:
		case kAudioLevelControlPropertyConvertScalarToDecibels:
		case kAudioLevelControlPropertyConvertDecibelsToScalar:
			return sizeof(Float32);
		case kAudioLevelControlPropertyDecibelRange:
			return sizeof(AudioValueRange);
		}
		return 0;
	case OBJ_MUTE:
		switch (a->mSelector) {
		case kAudioControlPropertyScope:
		case kAudioControlPropertyElement:
		case kAudioBooleanControlPropertyValue:
			return sizeof(UInt32);
		}
		return 0;
	}
	return 0;
}

/* Properties every object or the plug-in has whose value is an empty list here. */
static bool empty_list(AudioObjectID obj, const AudioObjectPropertyAddress *a)
{
	if (a->mSelector == kAudioObjectPropertyCustomPropertyInfoList)
		return true;
	if (obj == OBJ_PLUGIN)
		return a->mSelector == kAudioPlugInPropertyBoxList || a->mSelector == kAudioPlugInPropertyClockDeviceList;
	if (obj == OBJ_STREAM || obj == OBJ_VOLUME || obj == OBJ_MUTE)
		return a->mSelector == kAudioObjectPropertyOwnedObjects;
	/* the device has no input: its input streams and owned objects are empty lists, not missing properties
	 * (run 20261212-183507: CoreAudio asked for 'stm#' in scope 'inpt', got 'who?' and refused the device) */
	if (obj == OBJ_DEVICE && a->mScope == kAudioObjectPropertyScopeInput)
		return a->mSelector == kAudioDevicePropertyStreams || a->mSelector == kAudioObjectPropertyOwnedObjects;
	return false;
}

static bool has_property(AudioObjectID obj, const AudioObjectPropertyAddress *a)
{
	return empty_list(obj, a) || property_size(obj, a) != 0;
}

static UInt32 data_size(AudioObjectID obj, const AudioObjectPropertyAddress *a)
{
	return property_size(obj, a);   /* the stream's owned objects: an empty list */
}

#define PUT(type, value) do { \
		if (in_size < sizeof(type)) return kAudioHardwareBadPropertySizeError; \
		*(type *)out = (value); *out_size = sizeof(type); return kAudioHardwareNoError; \
	} while (0)

static OSStatus property_data(AudioObjectID obj, const AudioObjectPropertyAddress *a, UInt32 qual_size,
    const void *qual, UInt32 in_size, UInt32 *out_size, void *out)
{
	static const AudioClassID base[] = {
		[OBJ_PLUGIN] = kAudioObjectClassID, [OBJ_DEVICE] = kAudioObjectClassID, [OBJ_STREAM] = kAudioObjectClassID,
		[OBJ_VOLUME] = kAudioLevelControlClassID, [OBJ_MUTE] = kAudioBooleanControlClassID,
	};
	static const AudioClassID class[] = {
		[OBJ_PLUGIN] = kAudioPlugInClassID, [OBJ_DEVICE] = kAudioDeviceClassID, [OBJ_STREAM] = kAudioStreamClassID,
		[OBJ_VOLUME] = kAudioVolumeControlClassID, [OBJ_MUTE] = kAudioMuteControlClassID,
	};
	static const AudioObjectID owner[] = {
		[OBJ_PLUGIN] = kAudioObjectUnknown, [OBJ_DEVICE] = OBJ_PLUGIN, [OBJ_STREAM] = OBJ_DEVICE,
		[OBJ_VOLUME] = OBJ_DEVICE, [OBJ_MUTE] = OBJ_DEVICE,
	};

	if (obj < OBJ_PLUGIN || obj > OBJ_MUTE || !has_property(obj, a))
		return kAudioHardwareUnknownPropertyError;
	*out_size = 0;
	if (empty_list(obj, a))
		return kAudioHardwareNoError;
	switch (a->mSelector) {
	case kAudioObjectPropertyBaseClass:
		PUT(AudioClassID, base[obj]);
	case kAudioObjectPropertyClass:
		PUT(AudioClassID, class[obj]);
	case kAudioObjectPropertyOwner:
		PUT(AudioObjectID, owner[obj]);
	}
	switch (obj) {
	case OBJ_PLUGIN:
		switch (a->mSelector) {
		case kAudioObjectPropertyManufacturer:
			PUT(CFStringRef, CFSTR("Beringia"));
		case kAudioPlugInPropertyResourceBundle:
			PUT(CFStringRef, CFSTR(""));
		case kAudioObjectPropertyOwnedObjects:
		case kAudioPlugInPropertyDeviceList:
			if (in_size < sizeof(AudioObjectID)) {
				*out_size = 0;
				return kAudioHardwareNoError;
			}
			PUT(AudioObjectID, OBJ_DEVICE);
		case kAudioPlugInPropertyTranslateUIDToBox:
		case kAudioPlugInPropertyTranslateUIDToClockDevice:
			PUT(AudioObjectID, kAudioObjectUnknown);
		case kAudioPlugInPropertyTranslateUIDToDevice: {
			CFStringRef uid = qual_size == sizeof(CFStringRef) && qual ? *(const CFStringRef *)qual : NULL;
			PUT(AudioObjectID, uid && CFStringCompare(uid, CFSTR(DEVICE_UID), 0) == kCFCompareEqualTo ?
			    OBJ_DEVICE : kAudioObjectUnknown);
		}
		}
		break;
	case OBJ_DEVICE:
		switch (a->mSelector) {
		case kAudioObjectPropertyName:
			PUT(CFStringRef, CFSTR("Beringia Audio"));
		case kAudioObjectPropertyManufacturer:
			PUT(CFStringRef, CFSTR("Beringia"));
		case kAudioDevicePropertyDeviceUID:
			PUT(CFStringRef, CFSTR(DEVICE_UID));
		case kAudioDevicePropertyModelUID:
			PUT(CFStringRef, CFSTR(MODEL_UID));
		case kAudioObjectPropertyOwnedObjects:
		case kAudioObjectPropertyControlList:
		case kAudioDevicePropertyStreams: {
			AudioObjectID list[3];
			UInt32 n = 0, i;

			if (a->mSelector != kAudioObjectPropertyControlList && a->mScope != kAudioObjectPropertyScopeInput)
				list[n++] = OBJ_STREAM;
			if (a->mSelector != kAudioDevicePropertyStreams && a->mScope != kAudioObjectPropertyScopeInput) {
				list[n++] = OBJ_VOLUME;
				list[n++] = OBJ_MUTE;
			}
			for (i = 0; i < n && (i + 1) * sizeof(AudioObjectID) <= in_size; i++)
				((AudioObjectID *)out)[i] = list[i];
			*out_size = i * sizeof(AudioObjectID);
			return kAudioHardwareNoError;
		}
		case kAudioDevicePropertyRelatedDevices:
			PUT(AudioObjectID, OBJ_DEVICE);
		case kAudioDevicePropertyTransportType:
			PUT(UInt32, kAudioDeviceTransportTypeVirtual);
		case kAudioDevicePropertyClockDomain:
			PUT(UInt32, 0);
		case kAudioDevicePropertyDeviceIsAlive:
			PUT(UInt32, 1);
		case kAudioDevicePropertyDeviceIsRunning: {
			UInt32 running;

			pthread_mutex_lock(&g.lock);
			running = g.io_clients > 0;
			pthread_mutex_unlock(&g.lock);
			PUT(UInt32, running);
		}
		case kAudioDevicePropertyDeviceCanBeDefaultDevice:
		case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
			PUT(UInt32, is_output_or_global(a->mScope) ? 1 : 0);
		case kAudioDevicePropertyLatency:
		case kAudioDevicePropertySafetyOffset:
		case kAudioDevicePropertyIsHidden:
			PUT(UInt32, 0);
		case kAudioDevicePropertyZeroTimeStampPeriod:
			PUT(UInt32, HAL_PERIOD);
		case kAudioDevicePropertyNominalSampleRate:
			PUT(Float64, BERINGIA_AUDIO_RATE);
		case kAudioDevicePropertyAvailableNominalSampleRates: {
			AudioValueRange r = { BERINGIA_AUDIO_RATE, BERINGIA_AUDIO_RATE };
			PUT(AudioValueRange, r);
		}
		case kAudioDevicePropertyPreferredChannelsForStereo:
			if (in_size < 2 * sizeof(UInt32))
				return kAudioHardwareBadPropertySizeError;
			((UInt32 *)out)[0] = 1;
			((UInt32 *)out)[1] = 2;
			*out_size = 2 * sizeof(UInt32);
			return kAudioHardwareNoError;
		case kAudioDevicePropertyPreferredChannelLayout: {
			UInt32 n = property_size(obj, a);
			AudioChannelLayout *l = out;

			if (in_size < n)
				return kAudioHardwareBadPropertySizeError;
			memset(l, 0, n);
			l->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
			l->mNumberChannelDescriptions = HAL_CHANNELS;
			l->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Left;
			l->mChannelDescriptions[1].mChannelLabel = kAudioChannelLabel_Right;
			*out_size = n;
			return kAudioHardwareNoError;
		}
		case kAudioDevicePropertyClockAlgorithm:
			PUT(UInt32, kAudioDeviceClockAlgorithmRaw);
		case kAudioDevicePropertyClockIsStable:
			PUT(UInt32, 1);
		case kAudioDevicePropertyConfigurationApplication:
			PUT(CFStringRef, CFSTR("com.apple.audio.AudioMIDISetup"));
		}
		break;
	case OBJ_STREAM:
		switch (a->mSelector) {
		case kAudioObjectPropertyOwnedObjects:
			*out_size = 0;
			return kAudioHardwareNoError;
		case kAudioStreamPropertyIsActive:
			PUT(UInt32, 1);
		case kAudioStreamPropertyDirection:
			PUT(UInt32, 0);         /* output */
		case kAudioStreamPropertyTerminalType:
			PUT(UInt32, kAudioStreamTerminalTypeSpeaker);
		case kAudioStreamPropertyStartingChannel:
			PUT(UInt32, 1);
		case kAudioStreamPropertyLatency:
			PUT(UInt32, 0);
		case kAudioStreamPropertyVirtualFormat:
		case kAudioStreamPropertyPhysicalFormat:
			PUT(AudioStreamBasicDescription, stream_format());
		case kAudioStreamPropertyAvailableVirtualFormats:
		case kAudioStreamPropertyAvailablePhysicalFormats: {
			AudioStreamRangedDescription r = { stream_format(), { BERINGIA_AUDIO_RATE, BERINGIA_AUDIO_RATE } };
			PUT(AudioStreamRangedDescription, r);
		}
		}
		break;
	case OBJ_VOLUME:
		switch (a->mSelector) {
		case kAudioControlPropertyScope:
			PUT(UInt32, kAudioObjectPropertyScopeOutput);
		case kAudioControlPropertyElement:
			PUT(UInt32, kAudioObjectPropertyElementMain);
		case kAudioLevelControlPropertyScalarValue: {
			double v;

			pthread_mutex_lock(&g.lock);
			v = g.volume;
			pthread_mutex_unlock(&g.lock);
			PUT(Float32, (Float32)v);
		}
		case kAudioLevelControlPropertyDecibelValue: {
			double v;

			pthread_mutex_lock(&g.lock);
			v = g.volume;
			pthread_mutex_unlock(&g.lock);
			PUT(Float32, (Float32)hal_scalar_to_db(v));
		}
		case kAudioLevelControlPropertyDecibelRange: {
			AudioValueRange r = { HAL_DB_MIN, 0.0 };
			PUT(AudioValueRange, r);
		}
		case kAudioLevelControlPropertyConvertScalarToDecibels:
			if (in_size < sizeof(Float32))
				return kAudioHardwareBadPropertySizeError;
			PUT(Float32, (Float32)hal_scalar_to_db(*(Float32 *)out));
		case kAudioLevelControlPropertyConvertDecibelsToScalar:
			if (in_size < sizeof(Float32))
				return kAudioHardwareBadPropertySizeError;
			PUT(Float32, (Float32)hal_db_to_scalar(*(Float32 *)out));
		}
		break;
	case OBJ_MUTE:
		switch (a->mSelector) {
		case kAudioControlPropertyScope:
			PUT(UInt32, kAudioObjectPropertyScopeOutput);
		case kAudioControlPropertyElement:
			PUT(UInt32, kAudioObjectPropertyElementMain);
		case kAudioBooleanControlPropertyValue: {
			UInt32 m;

			pthread_mutex_lock(&g.lock);
			m = g.muted;
			pthread_mutex_unlock(&g.lock);
			PUT(UInt32, m);
		}
		}
		break;
	}
	return kAudioHardwareUnknownPropertyError;
}

static bool settable(AudioObjectID obj, const AudioObjectPropertyAddress *a)
{
	switch (obj) {
	case OBJ_DEVICE:
		return a->mSelector == kAudioDevicePropertyNominalSampleRate;
	case OBJ_STREAM:
		return a->mSelector == kAudioStreamPropertyVirtualFormat || a->mSelector == kAudioStreamPropertyPhysicalFormat;
	case OBJ_VOLUME:
		return a->mSelector == kAudioLevelControlPropertyScalarValue ||
		    a->mSelector == kAudioLevelControlPropertyDecibelValue;
	case OBJ_MUTE:
		return a->mSelector == kAudioBooleanControlPropertyValue;
	}
	return false;
}

/* ---- the driver interface ---- */

static HRESULT hal_query_interface(void *driver, REFIID uuid, LPVOID *out);
static ULONG hal_add_ref(void *driver);
static ULONG hal_release(void *driver);

static OSStatus hal_initialize(AudioServerPlugInDriverRef driver, AudioServerPlugInHostRef host)
{
	mach_timebase_info_data_t tb;

	(void)driver;
	mach_timebase_info(&tb);
	pthread_mutex_lock(&g.lock);
	g.host = host;
	g.ticks_per_frame = (1e9 / BERINGIA_AUDIO_RATE) * (double)tb.denom / (double)tb.numer;
	pthread_mutex_unlock(&g.lock);
	os_log(logger(), "Beringia Audio: %u Hz, %u channels", BERINGIA_AUDIO_RATE, BERINGIA_AUDIO_CHANNELS);
	return kAudioHardwareNoError;
}

static OSStatus hal_create_device(AudioServerPlugInDriverRef d, CFDictionaryRef desc,
    const AudioServerPlugInClientInfo *client, AudioObjectID *out)
{
	(void)d; (void)desc; (void)client; (void)out;
	return kAudioHardwareUnsupportedOperationError;
}

static OSStatus hal_destroy_device(AudioServerPlugInDriverRef d, AudioObjectID dev)
{
	(void)d; (void)dev;
	return kAudioHardwareUnsupportedOperationError;
}

static OSStatus hal_add_client(AudioServerPlugInDriverRef d, AudioObjectID dev, const AudioServerPlugInClientInfo *c)
{
	(void)d; (void)c;
	return dev == OBJ_DEVICE ? kAudioHardwareNoError : kAudioHardwareBadObjectError;
}

static OSStatus hal_remove_client(AudioServerPlugInDriverRef d, AudioObjectID dev, const AudioServerPlugInClientInfo *c)
{
	(void)d; (void)c;
	return dev == OBJ_DEVICE ? kAudioHardwareNoError : kAudioHardwareBadObjectError;
}

static OSStatus hal_perform_change(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt64 action, void *info)
{
	(void)d; (void)dev; (void)action; (void)info;
	return kAudioHardwareNoError;
}

static OSStatus hal_abort_change(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt64 action, void *info)
{
	(void)d; (void)dev; (void)action; (void)info;
	return kAudioHardwareNoError;
}

static Boolean hal_has_property(AudioServerPlugInDriverRef d, AudioObjectID obj, pid_t pid,
    const AudioObjectPropertyAddress *a)
{
	(void)d; (void)pid;
	return obj >= OBJ_PLUGIN && obj <= OBJ_MUTE && has_property(obj, a);
}

static OSStatus hal_is_settable(AudioServerPlugInDriverRef d, AudioObjectID obj, pid_t pid,
    const AudioObjectPropertyAddress *a, Boolean *out)
{
	(void)d; (void)pid;
	if (obj < OBJ_PLUGIN || obj > OBJ_MUTE)
		return kAudioHardwareBadObjectError;
	if (!has_property(obj, a))
		return kAudioHardwareUnknownPropertyError;
	*out = settable(obj, a);
	return kAudioHardwareNoError;
}

/* A property CoreAudio asked for that this plug-in does not have, in the log once each: the device is refused when a
 * property CoreAudio needs is missing, and its own log hides which one. */
static void unknown(const char *what, AudioObjectID obj, const AudioObjectPropertyAddress *a)
{
	char sel[5] = { (char)(a->mSelector >> 24), (char)(a->mSelector >> 16), (char)(a->mSelector >> 8), (char)a->mSelector, 0 };
	char scope[5] = { (char)(a->mScope >> 24), (char)(a->mScope >> 16), (char)(a->mScope >> 8), (char)a->mScope, 0 };

	os_log(logger(), "%{public}s: object %u has no property '%{public}s' (scope '%{public}s', element %u)", what,
	    (unsigned)obj, sel, scope, (unsigned)a->mElement);
}

static OSStatus hal_get_size(AudioServerPlugInDriverRef d, AudioObjectID obj, pid_t pid,
    const AudioObjectPropertyAddress *a, UInt32 qual_size, const void *qual, UInt32 *out)
{
	(void)d; (void)pid; (void)qual_size; (void)qual;
	if (obj < OBJ_PLUGIN || obj > OBJ_MUTE)
		return kAudioHardwareBadObjectError;
	if (!has_property(obj, a)) {
		unknown("GetPropertyDataSize", obj, a);
		return kAudioHardwareUnknownPropertyError;
	}
	*out = data_size(obj, a);
	return kAudioHardwareNoError;
}

static OSStatus hal_get_data(AudioServerPlugInDriverRef d, AudioObjectID obj, pid_t pid,
    const AudioObjectPropertyAddress *a, UInt32 qual_size, const void *qual, UInt32 in_size, UInt32 *out_size,
    void *out)
{
	(void)d; (void)pid;
	if (obj < OBJ_PLUGIN || obj > OBJ_MUTE)
		return kAudioHardwareBadObjectError;
	if (!has_property(obj, a))
		unknown("GetPropertyData", obj, a);
	return property_data(obj, a, qual_size, qual, in_size, out_size, out);
}

static void changed(AudioObjectID obj, AudioObjectPropertySelector sel)
{
	AudioObjectPropertyAddress a = { sel, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
	AudioServerPlugInHostRef host;

	pthread_mutex_lock(&g.lock);
	host = g.host;
	pthread_mutex_unlock(&g.lock);
	if (host)
		host->PropertiesChanged(host, obj, 1, &a);
}

static OSStatus hal_set_data(AudioServerPlugInDriverRef d, AudioObjectID obj, pid_t pid,
    const AudioObjectPropertyAddress *a, UInt32 qual_size, const void *qual, UInt32 in_size, const void *in)
{
	(void)d; (void)pid; (void)qual_size; (void)qual;
	if (obj < OBJ_PLUGIN || obj > OBJ_MUTE)
		return kAudioHardwareBadObjectError;
	if (!has_property(obj, a))
		return kAudioHardwareUnknownPropertyError;
	if (!settable(obj, a))
		return kAudioHardwareUnsupportedOperationError;
	switch (obj) {
	case OBJ_DEVICE:
		if (in_size < sizeof(Float64) || *(const Float64 *)in != BERINGIA_AUDIO_RATE)
			return kAudioDeviceUnsupportedFormatError;
		return kAudioHardwareNoError;
	case OBJ_STREAM: {
		const AudioStreamBasicDescription *f = in;
		AudioStreamBasicDescription want = stream_format();

		if (in_size < sizeof(*f) || f->mSampleRate != want.mSampleRate || f->mFormatID != want.mFormatID ||
		    f->mChannelsPerFrame != want.mChannelsPerFrame || f->mBitsPerChannel != want.mBitsPerChannel ||
		    (f->mFormatFlags & kAudioFormatFlagIsFloat) == 0)
			return kAudioDeviceUnsupportedFormatError;
		return kAudioHardwareNoError;
	}
	case OBJ_VOLUME: {
		double v;

		if (in_size < sizeof(Float32))
			return kAudioHardwareBadPropertySizeError;
		v = *(const Float32 *)in;
		if (a->mSelector == kAudioLevelControlPropertyDecibelValue)
			v = hal_db_to_scalar(v);
		v = v < 0.0 ? 0.0 : v > 1.0 ? 1.0 : v;
		pthread_mutex_lock(&g.lock);
		g.volume = v;
		pthread_mutex_unlock(&g.lock);
		changed(OBJ_VOLUME, kAudioLevelControlPropertyScalarValue);
		changed(OBJ_VOLUME, kAudioLevelControlPropertyDecibelValue);
		return kAudioHardwareNoError;
	}
	case OBJ_MUTE:
		if (in_size < sizeof(UInt32))
			return kAudioHardwareBadPropertySizeError;
		pthread_mutex_lock(&g.lock);
		g.muted = *(const UInt32 *)in != 0;
		pthread_mutex_unlock(&g.lock);
		changed(OBJ_MUTE, kAudioBooleanControlPropertyValue);
		return kAudioHardwareNoError;
	}
	return kAudioHardwareUnknownPropertyError;
}

static OSStatus hal_start_io(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt32 client)
{
	(void)d; (void)client;
	if (dev != OBJ_DEVICE)
		return kAudioHardwareBadObjectError;
	pthread_mutex_lock(&g.lock);
	if (g.io_clients++ == 0) {
		g.anchor = mach_absolute_time();
		g.seed++;
		driver_open();
	}
	pthread_mutex_unlock(&g.lock);
	return kAudioHardwareNoError;
}

static OSStatus hal_stop_io(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt32 client)
{
	(void)d; (void)client;
	if (dev != OBJ_DEVICE)
		return kAudioHardwareBadObjectError;
	pthread_mutex_lock(&g.lock);
	if (g.io_clients && --g.io_clients == 0)
		driver_close();
	pthread_mutex_unlock(&g.lock);
	return kAudioHardwareNoError;
}

static OSStatus hal_zero_timestamp(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt32 client,
    Float64 *sample_time, UInt64 *host_time, UInt64 *seed)
{
	(void)d; (void)client;
	if (dev != OBJ_DEVICE)
		return kAudioHardwareBadObjectError;
	pthread_mutex_lock(&g.lock);
	hal_zero_time(g.anchor, g.ticks_per_frame, mach_absolute_time(), sample_time, host_time);
	*seed = g.seed;
	pthread_mutex_unlock(&g.lock);
	return kAudioHardwareNoError;
}

static OSStatus hal_will_do(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt32 client, UInt32 op,
    Boolean *will_do, Boolean *in_place)
{
	(void)d; (void)dev; (void)client;
	*will_do = op == kAudioServerPlugInIOOperationWriteMix;
	*in_place = true;
	return kAudioHardwareNoError;
}

static OSStatus hal_begin_io(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt32 client, UInt32 op,
    UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle)
{
	(void)d; (void)dev; (void)client; (void)op; (void)frames; (void)cycle;
	return kAudioHardwareNoError;
}

/* WriteMix: the mixed output, ioMainBuffer, `frames` frames of the stream's format. */
static OSStatus hal_do_io(AudioServerPlugInDriverRef d, AudioObjectID dev, AudioObjectID stream, UInt32 client,
    UInt32 op, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle, void *main, void *secondary)
{
	io_connect_t connection;
	float gain;
	const float *in = main;

	(void)d; (void)client; (void)cycle; (void)secondary;
	if (dev != OBJ_DEVICE || stream != OBJ_STREAM || op != kAudioServerPlugInIOOperationWriteMix || !main)
		return kAudioHardwareNoError;
	pthread_mutex_lock(&g.lock);
	connection = g.connection;
	gain = hal_gain(g.volume, g.muted);
	pthread_mutex_unlock(&g.lock);
	if (connection == IO_OBJECT_NULL)
		return kAudioHardwareNoError;
	while (frames) {
		UInt32 n = frames < MIX_FRAMES ? frames : MIX_FRAMES;

		hal_apply_gain(g.mix, in, n * HAL_CHANNELS, gain);
		driver_write(connection, g.mix, n);
		in += n * HAL_CHANNELS;
		frames -= n;
	}
	return kAudioHardwareNoError;
}

static OSStatus hal_end_io(AudioServerPlugInDriverRef d, AudioObjectID dev, UInt32 client, UInt32 op,
    UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle)
{
	(void)d; (void)dev; (void)client; (void)op; (void)frames; (void)cycle;
	return kAudioHardwareNoError;
}

static AudioServerPlugInDriverInterface g_interface = {
	NULL, hal_query_interface, hal_add_ref, hal_release,
	hal_initialize, hal_create_device, hal_destroy_device, hal_add_client, hal_remove_client,
	hal_perform_change, hal_abort_change,
	hal_has_property, hal_is_settable, hal_get_size, hal_get_data, hal_set_data,
	hal_start_io, hal_stop_io, hal_zero_timestamp, hal_will_do, hal_begin_io, hal_do_io, hal_end_io,
};
static AudioServerPlugInDriverInterface *g_interface_ptr = &g_interface;
static AudioServerPlugInDriverRef g_driver = &g_interface_ptr;

static HRESULT hal_query_interface(void *driver, REFIID uuid, LPVOID *out)
{
	CFUUIDRef want = CFUUIDCreateFromUUIDBytes(NULL, uuid);
	HRESULT r = E_NOINTERFACE;

	if (driver != g_driver || !out) {
		if (want)
			CFRelease(want);
		return kAudioHardwareBadObjectError;
	}
	if (CFEqual(want, IUnknownUUID) || CFEqual(want, kAudioServerPlugInDriverInterfaceUUID)) {
		pthread_mutex_lock(&g.lock);
		g.refs++;
		pthread_mutex_unlock(&g.lock);
		*out = g_driver;
		r = S_OK;
	}
	CFRelease(want);
	return r;
}

static ULONG hal_add_ref(void *driver)
{
	ULONG n;

	if (driver != g_driver)
		return 0;
	pthread_mutex_lock(&g.lock);
	n = ++g.refs;
	pthread_mutex_unlock(&g.lock);
	return n;
}

static ULONG hal_release(void *driver)
{
	ULONG n;

	if (driver != g_driver)
		return 0;
	pthread_mutex_lock(&g.lock);
	n = g.refs ? --g.refs : 0;
	pthread_mutex_unlock(&g.lock);
	return n;
}

/* The factory (Info.plist CFPlugInFactories). */
void *BeringiaAudio_Create(CFAllocatorRef allocator, CFUUIDRef type);
void *BeringiaAudio_Create(CFAllocatorRef allocator, CFUUIDRef type)
{
	(void)allocator;
	return CFEqual(type, kAudioServerPlugInTypeUUID) ? g_driver : NULL;
}
