// SPDX-License-Identifier: GPL-2.0-only
//! CoreAudio AudioServerPlugIn ABI types and FourCC constants (verified against MacOSX26.1.sdk
//! CoreAudio/AudioServerPlugIn.h, CoreAudio/AudioHardwareBase.h and CoreFoundation/CFPlugInCOM.h).
#![allow(non_upper_case_globals, non_snake_case, dead_code)]

use std::ffi::c_void;

pub type OSStatus = i32;
pub type HRESULT = i32;
pub type ULONG = u32;
pub type Boolean = u8;
pub type AudioObjectID = u32;
pub type AudioClassID = u32;
pub type AudioObjectPropertySelector = u32;
pub type AudioObjectPropertyScope = u32;
pub type AudioObjectPropertyElement = u32;
pub type AudioFormatID = u32;
pub type AudioFormatFlags = u32;
pub type AudioChannelLayoutTag = u32;
pub type AudioChannelLabel = u32;
pub type AudioChannelFlags = u32;

pub type CFAllocatorRef = *const c_void;
pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFUUIDRef = *const c_void;

pub const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CFUUIDBytes {
    pub bytes: [u8; 16],
}

pub const IUNKNOWN_UUID_BYTES: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
pub const AUDIO_SERVER_PLUGIN_TYPE_UUID_BYTES: [u8; 16] = [
    0x44, 0x3A, 0xBA, 0xB8, 0xE7, 0xB3, 0x49, 0x1A, 0xB9, 0x85, 0xBE, 0xB9, 0x18, 0x70, 0x30, 0xDB,
];
pub const AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID_BYTES: [u8; 16] = [
    0xEE, 0xA5, 0x77, 0x3D, 0xCC, 0x43, 0x49, 0xF1, 0x8E, 0x00, 0x8F, 0x96, 0xE7, 0xD2, 0x3B, 0x17,
];

pub const S_OK: HRESULT = 0;
pub const E_NOINTERFACE: HRESULT = -2_147_483_644; // 0x80000004

pub const kAudioHardwareNoError: OSStatus = 0;
pub const kAudioHardwareBadObjectError: OSStatus = fourcc(b"!obj") as OSStatus;
pub const kAudioHardwareBadPropertySizeError: OSStatus = fourcc(b"!siz") as OSStatus;
pub const kAudioHardwareUnknownPropertyError: OSStatus = fourcc(b"who?") as OSStatus;
pub const kAudioHardwareUnsupportedOperationError: OSStatus = fourcc(b"unop") as OSStatus;
pub const kAudioDeviceUnsupportedFormatError: OSStatus = fourcc(b"!dat") as OSStatus;

pub const kAudioObjectUnknown: AudioObjectID = 0;
pub const kAudioObjectPlugInObject: AudioObjectID = 1;

pub const kAudioObjectClassID: AudioClassID = fourcc(b"aobj");
pub const kAudioPlugInClassID: AudioClassID = fourcc(b"aplg");
pub const kAudioDeviceClassID: AudioClassID = fourcc(b"adev");
pub const kAudioStreamClassID: AudioClassID = fourcc(b"astr");
pub const kAudioLevelControlClassID: AudioClassID = fourcc(b"levl");
pub const kAudioVolumeControlClassID: AudioClassID = fourcc(b"vlme");
pub const kAudioBooleanControlClassID: AudioClassID = fourcc(b"togl");
pub const kAudioMuteControlClassID: AudioClassID = fourcc(b"mute");

pub const kAudioObjectPropertyScopeGlobal: AudioObjectPropertyScope = fourcc(b"glob");
pub const kAudioObjectPropertyScopeInput: AudioObjectPropertyScope = fourcc(b"inpt");
pub const kAudioObjectPropertyScopeOutput: AudioObjectPropertyScope = fourcc(b"outp");
pub const kAudioObjectPropertyElementMain: AudioObjectPropertyElement = 0;

pub const kAudioObjectPropertyBaseClass: AudioObjectPropertySelector = fourcc(b"bcls");
pub const kAudioObjectPropertyClass: AudioObjectPropertySelector = fourcc(b"clas");
pub const kAudioObjectPropertyOwner: AudioObjectPropertySelector = fourcc(b"stdv");
pub const kAudioObjectPropertyName: AudioObjectPropertySelector = fourcc(b"lnam");
pub const kAudioObjectPropertyManufacturer: AudioObjectPropertySelector = fourcc(b"lmak");
pub const kAudioObjectPropertyOwnedObjects: AudioObjectPropertySelector = fourcc(b"ownd");
pub const kAudioObjectPropertyControlList: AudioObjectPropertySelector = fourcc(b"ctrl");
pub const kAudioObjectPropertyCustomPropertyInfoList: AudioObjectPropertySelector = fourcc(b"cust");

pub const kAudioPlugInPropertyResourceBundle: AudioObjectPropertySelector = fourcc(b"rsrc");
pub const kAudioPlugInPropertyDeviceList: AudioObjectPropertySelector = fourcc(b"dev#");
pub const kAudioPlugInPropertyTranslateUIDToDevice: AudioObjectPropertySelector = fourcc(b"uidd");
pub const kAudioPlugInPropertyBoxList: AudioObjectPropertySelector = fourcc(b"box#");
pub const kAudioPlugInPropertyTranslateUIDToBox: AudioObjectPropertySelector = fourcc(b"uidb");
pub const kAudioPlugInPropertyClockDeviceList: AudioObjectPropertySelector = fourcc(b"clk#");
pub const kAudioPlugInPropertyTranslateUIDToClockDevice: AudioObjectPropertySelector = fourcc(b"uidc");

pub const kAudioDevicePropertyDeviceUID: AudioObjectPropertySelector = fourcc(b"uid ");
pub const kAudioDevicePropertyModelUID: AudioObjectPropertySelector = fourcc(b"muid");
pub const kAudioDevicePropertyTransportType: AudioObjectPropertySelector = fourcc(b"tran");
pub const kAudioDevicePropertyRelatedDevices: AudioObjectPropertySelector = fourcc(b"akin");
pub const kAudioDevicePropertyClockDomain: AudioObjectPropertySelector = fourcc(b"clkd");
pub const kAudioDevicePropertyDeviceIsAlive: AudioObjectPropertySelector = fourcc(b"livn");
pub const kAudioDevicePropertyDeviceIsRunning: AudioObjectPropertySelector = fourcc(b"goin");
pub const kAudioDevicePropertyDeviceCanBeDefaultDevice: AudioObjectPropertySelector = fourcc(b"dflt");
pub const kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: AudioObjectPropertySelector = fourcc(b"sflt");
pub const kAudioDevicePropertyLatency: AudioObjectPropertySelector = fourcc(b"ltnc");
pub const kAudioDevicePropertyStreams: AudioObjectPropertySelector = fourcc(b"stm#");
pub const kAudioDevicePropertySafetyOffset: AudioObjectPropertySelector = fourcc(b"saft");
pub const kAudioDevicePropertyNominalSampleRate: AudioObjectPropertySelector = fourcc(b"nsrt");
pub const kAudioDevicePropertyAvailableNominalSampleRates: AudioObjectPropertySelector = fourcc(b"nsr#");
pub const kAudioDevicePropertyIsHidden: AudioObjectPropertySelector = fourcc(b"hidn");
pub const kAudioDevicePropertyPreferredChannelsForStereo: AudioObjectPropertySelector = fourcc(b"dch2");
pub const kAudioDevicePropertyPreferredChannelLayout: AudioObjectPropertySelector = fourcc(b"srnd");
pub const kAudioDevicePropertyZeroTimeStampPeriod: AudioObjectPropertySelector = fourcc(b"ring");
pub const kAudioDevicePropertyClockAlgorithm: AudioObjectPropertySelector = fourcc(b"clok");
pub const kAudioDevicePropertyClockIsStable: AudioObjectPropertySelector = fourcc(b"cstb");
pub const kAudioDevicePropertyConfigurationApplication: AudioObjectPropertySelector = fourcc(b"capp");

pub const kAudioStreamPropertyIsActive: AudioObjectPropertySelector = fourcc(b"sact");
pub const kAudioStreamPropertyDirection: AudioObjectPropertySelector = fourcc(b"sdir");
pub const kAudioStreamPropertyTerminalType: AudioObjectPropertySelector = fourcc(b"term");
pub const kAudioStreamPropertyStartingChannel: AudioObjectPropertySelector = fourcc(b"schn");
pub const kAudioStreamPropertyLatency: AudioObjectPropertySelector = fourcc(b"ltnc");
pub const kAudioStreamPropertyVirtualFormat: AudioObjectPropertySelector = fourcc(b"sfmt");
pub const kAudioStreamPropertyAvailableVirtualFormats: AudioObjectPropertySelector = fourcc(b"sfma");
pub const kAudioStreamPropertyPhysicalFormat: AudioObjectPropertySelector = fourcc(b"pft ");
pub const kAudioStreamPropertyAvailablePhysicalFormats: AudioObjectPropertySelector = fourcc(b"pfta");

pub const kAudioControlPropertyScope: AudioObjectPropertySelector = fourcc(b"cscp");
pub const kAudioControlPropertyElement: AudioObjectPropertySelector = fourcc(b"celm");
pub const kAudioLevelControlPropertyScalarValue: AudioObjectPropertySelector = fourcc(b"lcsv");
pub const kAudioLevelControlPropertyDecibelValue: AudioObjectPropertySelector = fourcc(b"lcdv");
pub const kAudioLevelControlPropertyDecibelRange: AudioObjectPropertySelector = fourcc(b"lcdr");
pub const kAudioLevelControlPropertyConvertScalarToDecibels: AudioObjectPropertySelector = fourcc(b"lcsd");
pub const kAudioLevelControlPropertyConvertDecibelsToScalar: AudioObjectPropertySelector = fourcc(b"lcds");
pub const kAudioBooleanControlPropertyValue: AudioObjectPropertySelector = fourcc(b"bcvl");

pub const kAudioFormatLinearPCM: AudioFormatID = fourcc(b"lpcm");
pub const kAudioFormatFlagIsFloat: AudioFormatFlags = 1;
pub const kAudioFormatFlagsNativeEndian: AudioFormatFlags = 0;
pub const kAudioFormatFlagIsPacked: AudioFormatFlags = 8;

pub const kAudioDeviceTransportTypeVirtual: u32 = fourcc(b"virt");
pub const kAudioChannelLayoutTag_UseChannelDescriptions: AudioChannelLayoutTag = 0;
pub const kAudioChannelLabel_Left: AudioChannelLabel = 1;
pub const kAudioChannelLabel_Right: AudioChannelLabel = 2;
pub const kAudioDeviceClockAlgorithmRaw: u32 = fourcc(b"raww");
pub const kAudioStreamTerminalTypeSpeaker: u32 = fourcc(b"spkr");
pub const kAudioStreamTerminalTypeMicrophone: u32 = fourcc(b"micr");
pub const kAudioServerPlugInIOOperationWriteMix: u32 = fourcc(b"rite");
pub const kAudioServerPlugInIOOperationReadInput: u32 = fourcc(b"read");

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioObjectPropertyAddress {
    pub mSelector: AudioObjectPropertySelector,
    pub mScope: AudioObjectPropertyScope,
    pub mElement: AudioObjectPropertyElement,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioValueRange {
    pub mMinimum: f64,
    pub mMaximum: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioStreamBasicDescription {
    pub mSampleRate: f64,
    pub mFormatID: AudioFormatID,
    pub mFormatFlags: AudioFormatFlags,
    pub mBytesPerPacket: u32,
    pub mFramesPerPacket: u32,
    pub mBytesPerFrame: u32,
    pub mChannelsPerFrame: u32,
    pub mBitsPerChannel: u32,
    pub mReserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioStreamRangedDescription {
    pub mFormat: AudioStreamBasicDescription,
    pub mSampleRateRange: AudioValueRange,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioChannelDescription {
    pub mChannelLabel: AudioChannelLabel,
    pub mChannelFlags: AudioChannelFlags,
    pub mCoordinates: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioChannelLayout2 {
    pub mChannelLayoutTag: AudioChannelLayoutTag,
    pub mChannelBitmap: u32,
    pub mNumberChannelDescriptions: u32,
    pub mChannelDescriptions: [AudioChannelDescription; 2],
}

#[repr(C)]
pub struct AudioServerPlugInClientInfo {
    pub mClientID: u32,
    pub mProcessID: libc::pid_t,
    pub mIsNativeEndian: Boolean,
    pub mBundleID: CFStringRef,
}

#[repr(C)]
pub struct AudioServerPlugInIOCycleInfo {
    _opaque: [u8; 0],
}

pub type AudioServerPlugInHostRef = *const AudioServerPlugInHostInterface;
pub type AudioServerPlugInDriverRef = *mut *mut AudioServerPlugInDriverInterface;

#[repr(C)]
pub struct AudioServerPlugInHostInterface {
    pub PropertiesChanged: Option<
        unsafe extern "C" fn(
            inHost: AudioServerPlugInHostRef,
            inObjectID: AudioObjectID,
            inNumberAddresses: u32,
            inAddresses: *const AudioObjectPropertyAddress,
        ) -> OSStatus,
    >,
    pub CopyFromStorage: *const c_void,
    pub WriteToStorage: *const c_void,
    pub DeleteFromStorage: *const c_void,
    pub RequestDeviceConfigurationChange: *const c_void,
}

#[repr(C)]
pub struct AudioServerPlugInDriverInterface {
    pub _reserved: *mut c_void,
    pub QueryInterface: unsafe extern "C" fn(driver: *mut c_void, uuid: CFUUIDBytes, out: *mut *mut c_void) -> HRESULT,
    pub AddRef: unsafe extern "C" fn(driver: *mut c_void) -> ULONG,
    pub Release: unsafe extern "C" fn(driver: *mut c_void) -> ULONG,
    pub Initialize:
        unsafe extern "C" fn(driver: AudioServerPlugInDriverRef, host: AudioServerPlugInHostRef) -> OSStatus,
    pub CreateDevice: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        desc: CFDictionaryRef,
        client: *const AudioServerPlugInClientInfo,
        out: *mut AudioObjectID,
    ) -> OSStatus,
    pub DestroyDevice: unsafe extern "C" fn(driver: AudioServerPlugInDriverRef, dev: AudioObjectID) -> OSStatus,
    pub AddDeviceClient: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        client: *const AudioServerPlugInClientInfo,
    ) -> OSStatus,
    pub RemoveDeviceClient: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        client: *const AudioServerPlugInClientInfo,
    ) -> OSStatus,
    pub PerformDeviceConfigurationChange: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        action: u64,
        info: *mut c_void,
    ) -> OSStatus,
    pub AbortDeviceConfigurationChange: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        action: u64,
        info: *mut c_void,
    ) -> OSStatus,
    pub HasProperty: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        obj: AudioObjectID,
        pid: libc::pid_t,
        a: *const AudioObjectPropertyAddress,
    ) -> Boolean,
    pub IsPropertySettable: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        obj: AudioObjectID,
        pid: libc::pid_t,
        a: *const AudioObjectPropertyAddress,
        out: *mut Boolean,
    ) -> OSStatus,
    pub GetPropertyDataSize: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        obj: AudioObjectID,
        pid: libc::pid_t,
        a: *const AudioObjectPropertyAddress,
        qual_size: u32,
        qual: *const c_void,
        out: *mut u32,
    ) -> OSStatus,
    pub GetPropertyData: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        obj: AudioObjectID,
        pid: libc::pid_t,
        a: *const AudioObjectPropertyAddress,
        qual_size: u32,
        qual: *const c_void,
        in_size: u32,
        out_size: *mut u32,
        out: *mut c_void,
    ) -> OSStatus,
    pub SetPropertyData: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        obj: AudioObjectID,
        pid: libc::pid_t,
        a: *const AudioObjectPropertyAddress,
        qual_size: u32,
        qual: *const c_void,
        in_size: u32,
        input: *const c_void,
    ) -> OSStatus,
    pub StartIO: unsafe extern "C" fn(driver: AudioServerPlugInDriverRef, dev: AudioObjectID, client: u32) -> OSStatus,
    pub StopIO: unsafe extern "C" fn(driver: AudioServerPlugInDriverRef, dev: AudioObjectID, client: u32) -> OSStatus,
    pub GetZeroTimeStamp: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        client: u32,
        sample_time: *mut f64,
        host_time: *mut u64,
        seed: *mut u64,
    ) -> OSStatus,
    pub WillDoIOOperation: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        client: u32,
        op: u32,
        will_do: *mut Boolean,
        in_place: *mut Boolean,
    ) -> OSStatus,
    pub BeginIOOperation: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        client: u32,
        op: u32,
        frames: u32,
        cycle: *const AudioServerPlugInIOCycleInfo,
    ) -> OSStatus,
    pub DoIOOperation: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        stream: AudioObjectID,
        client: u32,
        op: u32,
        frames: u32,
        cycle: *const AudioServerPlugInIOCycleInfo,
        main: *mut c_void,
        secondary: *mut c_void,
    ) -> OSStatus,
    pub EndIOOperation: unsafe extern "C" fn(
        driver: AudioServerPlugInDriverRef,
        dev: AudioObjectID,
        client: u32,
        op: u32,
        frames: u32,
        cycle: *const AudioServerPlugInIOCycleInfo,
    ) -> OSStatus,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn structs_match_macos_sdk_layouts() {
        assert_eq!(size_of::<AudioObjectPropertyAddress>(), 12);
        assert_eq!(size_of::<AudioValueRange>(), 16);
        assert_eq!(size_of::<AudioStreamBasicDescription>(), 40);
        assert_eq!(size_of::<AudioStreamRangedDescription>(), 56);
        assert_eq!(size_of::<AudioChannelDescription>(), 20);
        assert_eq!(offset_of!(AudioChannelLayout2, mChannelDescriptions), 12);
        assert_eq!(size_of::<AudioChannelLayout2>(), 12 + 2 * 20);
        assert_eq!(
            size_of::<AudioServerPlugInDriverInterface>(),
            23 * size_of::<*const c_void>()
        );
        assert_eq!(
            size_of::<AudioServerPlugInHostInterface>(),
            5 * size_of::<*const c_void>()
        );
        assert_eq!(size_of::<CFUUIDBytes>(), 16);
    }
}
