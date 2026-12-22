// SPDX-License-Identifier: GPL-2.0-only
//! BeringiaAudio.driver: macOS's sound card in the hosted macOS (docs/superpowers/plans/2026-12-12-sound.md).
//!
//! An AudioServerPlugIn (CoreAudio/AudioServerPlugIn.h), which coreaudiod's driver host loads once the kernel driver
//! native/macos/kexts/BeringiaAudio has registered its service (Info.plist: AudioServerPlugIn_LoadingConditions). It
//! publishes one output device, "Beringia Audio", with one stream in one format (native/include/beringia/abi.h:
//! 48 000 Hz, two 32-bit floats a frame, interleaved), a volume and a mute control. CoreAudio mixes every client's
//! sound into that format and hands it over in WriteMix; the plug-in applies the volume and passes it, at most a page
//! at a time, to the driver's user client (method 0 write), which passes it to Linux. On Linux, beringia-audiod
//! (crates/audiod) plays it, through the desktop window on Windows or on PulseAudio.
//!
//! Objects: the plug-in (1), the device (2), its output stream (3), the volume (4) and the mute (5) controls.
#![allow(non_upper_case_globals)]

pub mod halcore;
pub mod types;

use beringia_abi::{BERINGIA_AUDIO_CHANNELS, BERINGIA_AUDIO_FRAME_BYTES, BERINGIA_AUDIO_RATE};
use halcore::{apply_gain, db_to_scalar, gain, scalar_to_db, zero_time, HAL_CHANNELS, HAL_DB_MIN, HAL_PERIOD};
use std::ffi::{c_char, c_void};
use std::mem::{offset_of, size_of};
use std::ptr;
use std::sync::Mutex;
use types::*;

pub const METHOD_WRITE: u32 = 0;
pub const METHOD_RESET: u32 = 1;
pub const METHOD_READ: u32 = 2;
pub const METHOD_MIC_CONTROL: u32 = 3;
/// The driver takes at most a page a call (native/macos/kexts/BeringiaAudio/BeringiaAudio.cpp).
pub const CALL_BYTES: usize = 4096;
/// The most frames converted at a time.
pub const MIX_FRAMES: usize = 4096;

pub const OBJ_PLUGIN: AudioObjectID = kAudioObjectPlugInObject;
pub const OBJ_DEVICE: AudioObjectID = 2;
pub const OBJ_STREAM: AudioObjectID = 3;
pub const OBJ_VOLUME: AudioObjectID = 4;
pub const OBJ_MUTE: AudioObjectID = 5;
pub const OBJ_IN_STREAM: AudioObjectID = 6;

pub const DEVICE_UID: &str = "com.beringia.audio.output";
pub const MODEL_UID: &str = "com.beringia.audio.model";

const IO_OBJECT_NULL: u32 = 0;

struct State {
    host: usize,
    refs: u32,
    io_clients: u32,
    connection: u32,
    anchor: u64,
    seed: u64,
    ticks_per_frame: f64,
    volume: f64,
    muted: bool,
    mic_active: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    driver_failed: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            host: 0,
            refs: 0,
            io_clients: 0,
            connection: IO_OBJECT_NULL,
            anchor: 0,
            seed: 1,
            ticks_per_frame: 1e9 / BERINGIA_AUDIO_RATE as f64,
            volume: 1.0,
            muted: false,
            mic_active: false,
            driver_failed: false,
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());
/// Only the CoreAudio I/O thread uses the mix buffer during DoIOOperation.
static MIX_BUF: Mutex<[f32; MIX_FRAMES * HAL_CHANNELS as usize]> =
    Mutex::new([0.0; MIX_FRAMES * HAL_CHANNELS as usize]);

// ---- macOS platform bindings ----

#[cfg(target_os = "macos")]
mod sys {
    use super::*;
    use std::ffi::CString;
    use std::sync::OnceLock;

    const KERN_SUCCESS: i32 = 0;
    const KCF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const OS_LOG_TYPE_DEFAULT: u8 = 0x00;
    const OS_LOG_TYPE_ERROR: u8 = 0x10;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRetain(cf: *const c_void) -> *const c_void;
        fn CFStringCreateWithCString(alloc: CFAllocatorRef, c_str: *const c_char, enc: u32) -> CFStringRef;
        fn CFStringCompare(a: CFStringRef, b: CFStringRef, opts: usize) -> isize;
        fn CFUUIDGetUUIDBytes(uuid: CFUUIDRef) -> CFUUIDBytes;
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        static kIOMainPortDefault: u32;
        fn IOServiceMatching(name: *const c_char) -> CFDictionaryRef;
        fn IOServiceGetMatchingService(main_port: u32, matching: CFDictionaryRef) -> u32;
        fn IOServiceOpen(service: u32, owning_task: u32, kind: u32, connect: *mut u32) -> i32;
        fn IOServiceClose(connect: u32) -> i32;
        fn IOObjectRelease(object: u32) -> i32;
        fn IOConnectCallMethod(
            connection: u32,
            selector: u32,
            input: *const u64,
            input_cnt: u32,
            input_struct: *const c_void,
            input_struct_cnt: usize,
            output: *mut u64,
            output_cnt: *mut u32,
            output_struct: *mut c_void,
            output_struct_cnt: *mut usize,
        ) -> i32;
    }

    extern "C" {
        static __dso_handle: c_void;
        static mach_task_self_: u32;
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
        fn mach_absolute_time() -> u64;
        fn os_log_create(subsystem: *const c_char, category: *const c_char) -> *mut c_void;
        fn os_log_type_enabled(oslog: *mut c_void, kind: u8) -> bool;
        fn _os_log_impl(
            dso: *const c_void,
            log: *mut c_void,
            kind: u8,
            format: *const c_char,
            buf: *const u8,
            size: u32,
        );
    }

    #[link_section = "__TEXT,__oslogstring,cstring_literals"]
    static PUBLIC_STR_FMT: [u8; 11] = *b"%{public}s\0";

    struct LogPtr(*mut c_void);
    unsafe impl Send for LogPtr {}
    unsafe impl Sync for LogPtr {}

    fn logger() -> *mut c_void {
        static LOG: OnceLock<LogPtr> = OnceLock::new();
        LOG.get_or_init(|| {
            let p = unsafe { os_log_create(c"com.beringia.audio".as_ptr(), c"plugin".as_ptr()) };
            LogPtr(p)
        })
        .0
    }

    fn log_with_type(kind: u8, msg: &str) {
        let Ok(c) = CString::new(msg) else {
            return;
        };
        let l = logger();
        unsafe {
            if !os_log_type_enabled(l, kind) {
                return;
            }
            // Clang os_log format buffer: flags=0x02 (non-scalar), count=1, desc=0x22 (public C string), len=8, ptr.
            let mut buf = [0u8; 12];
            buf[0] = 0x02;
            buf[1] = 0x01;
            buf[2] = 0x22;
            buf[3] = 0x08;
            buf[4..12].copy_from_slice(&(c.as_ptr() as usize as u64).to_ne_bytes());
            _os_log_impl(
                &__dso_handle,
                l,
                kind,
                PUBLIC_STR_FMT.as_ptr() as *const c_char,
                buf.as_ptr(),
                buf.len() as u32,
            );
        }
    }

    pub fn log_info(msg: &str) {
        log_with_type(OS_LOG_TYPE_DEFAULT, msg);
    }

    pub fn log_error(msg: &str) {
        log_with_type(OS_LOG_TYPE_ERROR, msg);
    }

    pub fn ticks_per_frame() -> f64 {
        let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
        unsafe {
            mach_timebase_info(&mut tb);
        }
        (1e9 / BERINGIA_AUDIO_RATE as f64) * tb.denom as f64 / tb.numer as f64
    }

    pub fn now_ticks() -> u64 {
        unsafe { mach_absolute_time() }
    }

    struct CfRef(usize);
    unsafe impl Send for CfRef {}
    unsafe impl Sync for CfRef {}

    fn intern(cell: &'static OnceLock<CfRef>, s: &std::ffi::CStr) -> CFStringRef {
        cell.get_or_init(|| {
            let p = unsafe { CFStringCreateWithCString(ptr::null(), s.as_ptr(), KCF_STRING_ENCODING_UTF8) };
            CfRef(p as usize)
        })
        .0 as CFStringRef
    }

    /// CoreAudio's GetPropertyData owns the returned CFStringRef and calls CFRelease on it;
    /// unlike C's compile-time CFSTR(), a heap CFString must be retained for each caller.
    fn intern_retained(cell: &'static OnceLock<CfRef>, s: &std::ffi::CStr) -> CFStringRef {
        let p = intern(cell, s);
        if !p.is_null() {
            unsafe {
                CFRetain(p);
            }
        }
        p
    }

    static DEVICE_UID_CF: OnceLock<CfRef> = OnceLock::new();

    pub fn cf_beringia() -> CFStringRef {
        static S: OnceLock<CfRef> = OnceLock::new();
        intern_retained(&S, c"Beringia")
    }
    pub fn cf_empty() -> CFStringRef {
        static S: OnceLock<CfRef> = OnceLock::new();
        intern_retained(&S, c"")
    }
    pub fn cf_device_name() -> CFStringRef {
        static S: OnceLock<CfRef> = OnceLock::new();
        intern_retained(&S, c"Beringia Audio")
    }
    pub fn cf_device_uid() -> CFStringRef {
        intern_retained(&DEVICE_UID_CF, c"com.beringia.audio.output")
    }
    pub fn cf_model_uid() -> CFStringRef {
        static S: OnceLock<CfRef> = OnceLock::new();
        intern_retained(&S, c"com.beringia.audio.model")
    }
    pub fn cf_config_app() -> CFStringRef {
        static S: OnceLock<CfRef> = OnceLock::new();
        intern_retained(&S, c"com.apple.audio.AudioMIDISetup")
    }

    pub fn cf_str_eq_device_uid(s: CFStringRef) -> bool {
        let uid = intern(&DEVICE_UID_CF, c"com.beringia.audio.output");
        !s.is_null() && unsafe { CFStringCompare(s, uid, 0) == 0 }
    }

    pub fn uuid_matches_plugin_type(uuid: CFUUIDRef) -> bool {
        if uuid.is_null() {
            return false;
        }
        let b = unsafe { CFUUIDGetUUIDBytes(uuid) };
        b.bytes == AUDIO_SERVER_PLUGIN_TYPE_UUID_BYTES
    }

    pub fn driver_open(g: &mut State) {
        if g.connection != IO_OBJECT_NULL {
            return;
        }
        let service =
            unsafe { IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(c"BeringiaAudio".as_ptr())) };
        if service == IO_OBJECT_NULL {
            log_error("no BeringiaAudio service: no sound");
            return;
        }
        let mut conn: u32 = IO_OBJECT_NULL;
        let kr = unsafe { IOServiceOpen(service, mach_task_self_, 0, &mut conn) };
        unsafe { IOObjectRelease(service) };
        if kr != KERN_SUCCESS {
            g.connection = IO_OBJECT_NULL;
            log_error(&format!("IOServiceOpen of BeringiaAudio: {kr:#x}: no sound"));
            return;
        }
        g.connection = conn;
        g.driver_failed = false;
    }

    pub fn driver_close(g: &mut State) {
        if g.connection == IO_OBJECT_NULL {
            return;
        }
        if g.mic_active {
            driver_mic_control(g.connection, false);
            g.mic_active = false;
        }
        unsafe {
            IOConnectCallMethod(
                g.connection,
                METHOD_RESET,
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            IOServiceClose(g.connection);
        }
        g.connection = IO_OBJECT_NULL;
    }

    pub fn driver_mic_control(connection: u32, active: bool) {
        let arg: u64 = u64::from(active);
        unsafe {
            let _ = IOConnectCallMethod(
                connection,
                METHOD_MIC_CONTROL,
                &arg,
                1,
                ptr::null(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
        }
    }

    /// Reads whole frames from Linux's microphone ring, a page at a time; fills silence on underrun or error.
    pub fn driver_read(connection: u32, frames: &mut [f32], count: u32) {
        let total = count as usize * BERINGIA_AUDIO_FRAME_BYTES as usize;
        let bytes = unsafe { std::slice::from_raw_parts_mut(frames.as_mut_ptr() as *mut u8, total) };
        let mut off = 0;
        while off < bytes.len() {
            let n = (bytes.len() - off).min(CALL_BYTES);
            let want = n as u64;
            let mut out_len = n;
            let kr = unsafe {
                IOConnectCallMethod(
                    connection,
                    METHOD_READ,
                    &want,
                    1,
                    ptr::null(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    bytes[off..].as_mut_ptr() as *mut c_void,
                    &mut out_len,
                )
            };
            if kr != KERN_SUCCESS {
                bytes[off..].fill(0);
                return;
            }
            let got = out_len.min(n);
            if got < n {
                bytes[off + got..off + n].fill(0);
            }
            off += n;
        }
    }

    /// Whole frames, a page at a time. Linux's player being behind is not an error: the driver takes 0, the piece is
    /// dropped there, and nothing here waits.
    pub fn driver_write(connection: u32, frames: &[f32], count: u32) {
        let total = count as usize * BERINGIA_AUDIO_FRAME_BYTES as usize;
        let bytes = unsafe { std::slice::from_raw_parts(frames.as_ptr() as *const u8, total) };
        let mut off = 0;
        while off < bytes.len() {
            let n = (bytes.len() - off).min(CALL_BYTES);
            let mut taken: u64 = 0;
            let mut outputs: u32 = 1;
            let kr = unsafe {
                IOConnectCallMethod(
                    connection,
                    METHOD_WRITE,
                    ptr::null(),
                    0,
                    bytes[off..].as_ptr() as *const c_void,
                    n,
                    &mut taken,
                    &mut outputs,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if kr != KERN_SUCCESS {
                let mut g = STATE.lock().unwrap();
                if !g.driver_failed {
                    log_error(&format!("write to BeringiaAudio: {kr:#x}"));
                    g.driver_failed = true;
                }
                return;
            }
            off += n;
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    use super::*;

    pub fn log_info(_msg: &str) {}
    pub fn ticks_per_frame() -> f64 {
        1e9 / BERINGIA_AUDIO_RATE as f64
    }
    pub fn now_ticks() -> u64 {
        0
    }
    pub fn cf_beringia() -> CFStringRef {
        c"Beringia".as_ptr() as CFStringRef
    }
    pub fn cf_empty() -> CFStringRef {
        c"".as_ptr() as CFStringRef
    }
    pub fn cf_device_name() -> CFStringRef {
        c"Beringia Audio".as_ptr() as CFStringRef
    }
    pub fn cf_device_uid() -> CFStringRef {
        c"com.beringia.audio.output".as_ptr() as CFStringRef
    }
    pub fn cf_model_uid() -> CFStringRef {
        c"com.beringia.audio.model".as_ptr() as CFStringRef
    }
    pub fn cf_config_app() -> CFStringRef {
        c"com.apple.audio.AudioMIDISetup".as_ptr() as CFStringRef
    }
    pub fn cf_str_eq_device_uid(s: CFStringRef) -> bool {
        if s.is_null() {
            return false;
        }
        let cs = unsafe { std::ffi::CStr::from_ptr(s as *const c_char) };
        cs.to_bytes() == DEVICE_UID.as_bytes()
    }
    pub fn uuid_matches_plugin_type(uuid: CFUUIDRef) -> bool {
        if uuid.is_null() {
            return false;
        }
        let b = unsafe { *(uuid as *const CFUUIDBytes) };
        b.bytes == AUDIO_SERVER_PLUGIN_TYPE_UUID_BYTES
    }
    #[cfg(test)]
    pub static MIC_CONTROL_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    #[cfg(test)]
    pub static MIC_ACTIVE_STATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    #[cfg(test)]
    pub static READ_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    pub fn driver_open(g: &mut State) {
        if g.connection == IO_OBJECT_NULL {
            g.connection = 1;
        }
    }
    pub fn driver_close(g: &mut State) {
        if g.connection != IO_OBJECT_NULL && g.mic_active {
            driver_mic_control(g.connection, false);
            g.mic_active = false;
        }
        g.connection = IO_OBJECT_NULL;
    }
    pub fn driver_write(_connection: u32, _frames: &[f32], _count: u32) {}
    pub fn driver_mic_control(_connection: u32, active: bool) {
        #[cfg(test)]
        {
            MIC_CONTROL_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            MIC_ACTIVE_STATE.store(active, std::sync::atomic::Ordering::SeqCst);
        }
        #[cfg(not(test))]
        let _ = active;
    }
    pub fn driver_read(_connection: u32, frames: &mut [f32], _count: u32) {
        #[cfg(test)]
        READ_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        frames.fill(0.25);
    }
}

// ---- properties ----

pub fn stream_format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: BERINGIA_AUDIO_RATE as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
        mBytesPerPacket: BERINGIA_AUDIO_FRAME_BYTES,
        mFramesPerPacket: 1,
        mBytesPerFrame: BERINGIA_AUDIO_FRAME_BYTES,
        mChannelsPerFrame: BERINGIA_AUDIO_CHANNELS,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

fn is_output_or_global(s: AudioObjectPropertyScope) -> bool {
    s == kAudioObjectPropertyScopeGlobal || s == kAudioObjectPropertyScopeOutput
}

/// The size of a property's data, 0 when the object does not have it (or it is an empty list).
pub fn property_size(obj: AudioObjectID, a: &AudioObjectPropertyAddress) -> u32 {
    match a.mSelector {
        kAudioObjectPropertyBaseClass | kAudioObjectPropertyClass => return size_of::<AudioClassID>() as u32,
        kAudioObjectPropertyOwner => return size_of::<AudioObjectID>() as u32,
        _ => {}
    }
    match obj {
        OBJ_PLUGIN => match a.mSelector {
            kAudioObjectPropertyManufacturer | kAudioPlugInPropertyResourceBundle => size_of::<CFStringRef>() as u32,
            kAudioObjectPropertyOwnedObjects
            | kAudioPlugInPropertyDeviceList
            | kAudioPlugInPropertyTranslateUIDToDevice
            | kAudioPlugInPropertyTranslateUIDToBox
            | kAudioPlugInPropertyTranslateUIDToClockDevice => size_of::<AudioObjectID>() as u32,
            _ => 0,
        },
        OBJ_DEVICE => match a.mSelector {
            kAudioObjectPropertyName
            | kAudioObjectPropertyManufacturer
            | kAudioDevicePropertyDeviceUID
            | kAudioDevicePropertyModelUID
            | kAudioDevicePropertyConfigurationApplication => size_of::<CFStringRef>() as u32,
            kAudioObjectPropertyOwnedObjects => {
                if a.mScope == kAudioObjectPropertyScopeInput {
                    size_of::<AudioObjectID>() as u32
                } else if a.mScope == kAudioObjectPropertyScopeOutput {
                    (3 * size_of::<AudioObjectID>()) as u32
                } else {
                    (4 * size_of::<AudioObjectID>()) as u32
                }
            }
            kAudioDevicePropertyStreams => {
                if a.mScope == kAudioObjectPropertyScopeInput || a.mScope == kAudioObjectPropertyScopeOutput {
                    size_of::<AudioObjectID>() as u32
                } else {
                    (2 * size_of::<AudioObjectID>()) as u32
                }
            }
            kAudioObjectPropertyControlList => {
                if a.mScope == kAudioObjectPropertyScopeInput {
                    0
                } else {
                    (2 * size_of::<AudioObjectID>()) as u32
                }
            }
            kAudioDevicePropertyRelatedDevices => size_of::<AudioObjectID>() as u32,
            kAudioDevicePropertyTransportType
            | kAudioDevicePropertyClockDomain
            | kAudioDevicePropertyDeviceIsAlive
            | kAudioDevicePropertyDeviceIsRunning
            | kAudioDevicePropertyDeviceCanBeDefaultDevice
            | kAudioDevicePropertyDeviceCanBeDefaultSystemDevice
            | kAudioDevicePropertyLatency
            | kAudioDevicePropertySafetyOffset
            | kAudioDevicePropertyIsHidden
            | kAudioDevicePropertyZeroTimeStampPeriod
            | kAudioDevicePropertyClockAlgorithm
            | kAudioDevicePropertyClockIsStable => size_of::<u32>() as u32,
            kAudioDevicePropertyNominalSampleRate => size_of::<f64>() as u32,
            kAudioDevicePropertyAvailableNominalSampleRates => size_of::<AudioValueRange>() as u32,
            kAudioDevicePropertyPreferredChannelsForStereo => (2 * size_of::<u32>()) as u32,
            kAudioDevicePropertyPreferredChannelLayout => {
                (offset_of!(AudioChannelLayout2, mChannelDescriptions)
                    + HAL_CHANNELS as usize * size_of::<AudioChannelDescription>()) as u32
            }
            _ => 0,
        },
        OBJ_STREAM | OBJ_IN_STREAM => match a.mSelector {
            kAudioStreamPropertyIsActive
            | kAudioStreamPropertyDirection
            | kAudioStreamPropertyTerminalType
            | kAudioStreamPropertyStartingChannel
            | kAudioStreamPropertyLatency => size_of::<u32>() as u32,
            kAudioStreamPropertyVirtualFormat | kAudioStreamPropertyPhysicalFormat => {
                size_of::<AudioStreamBasicDescription>() as u32
            }
            kAudioStreamPropertyAvailableVirtualFormats | kAudioStreamPropertyAvailablePhysicalFormats => {
                size_of::<AudioStreamRangedDescription>() as u32
            }
            _ => 0,
        },
        OBJ_VOLUME => match a.mSelector {
            kAudioControlPropertyScope | kAudioControlPropertyElement => size_of::<u32>() as u32,
            kAudioLevelControlPropertyScalarValue
            | kAudioLevelControlPropertyDecibelValue
            | kAudioLevelControlPropertyConvertScalarToDecibels
            | kAudioLevelControlPropertyConvertDecibelsToScalar => size_of::<f32>() as u32,
            kAudioLevelControlPropertyDecibelRange => size_of::<AudioValueRange>() as u32,
            _ => 0,
        },
        OBJ_MUTE => match a.mSelector {
            kAudioControlPropertyScope | kAudioControlPropertyElement | kAudioBooleanControlPropertyValue => {
                size_of::<u32>() as u32
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// Properties every object or the plug-in has whose value is an empty list here.
pub fn empty_list(obj: AudioObjectID, a: &AudioObjectPropertyAddress) -> bool {
    if a.mSelector == kAudioObjectPropertyCustomPropertyInfoList {
        return true;
    }
    if obj == OBJ_PLUGIN {
        return a.mSelector == kAudioPlugInPropertyBoxList || a.mSelector == kAudioPlugInPropertyClockDeviceList;
    }
    if obj == OBJ_STREAM || obj == OBJ_IN_STREAM || obj == OBJ_VOLUME || obj == OBJ_MUTE {
        return a.mSelector == kAudioObjectPropertyOwnedObjects;
    }
    if obj == OBJ_DEVICE && a.mScope == kAudioObjectPropertyScopeInput {
        return a.mSelector == kAudioObjectPropertyControlList;
    }
    false
}

pub fn has_property(obj: AudioObjectID, a: &AudioObjectPropertyAddress) -> bool {
    (OBJ_PLUGIN..=OBJ_IN_STREAM).contains(&obj) && (empty_list(obj, a) || property_size(obj, a) != 0)
}

pub fn is_settable(obj: AudioObjectID, a: &AudioObjectPropertyAddress) -> bool {
    match obj {
        OBJ_DEVICE => a.mSelector == kAudioDevicePropertyNominalSampleRate,
        OBJ_STREAM | OBJ_IN_STREAM => {
            a.mSelector == kAudioStreamPropertyVirtualFormat || a.mSelector == kAudioStreamPropertyPhysicalFormat
        }
        OBJ_VOLUME => {
            a.mSelector == kAudioLevelControlPropertyScalarValue
                || a.mSelector == kAudioLevelControlPropertyDecibelValue
        }
        OBJ_MUTE => a.mSelector == kAudioBooleanControlPropertyValue,
        _ => false,
    }
}

fn fourcc_str(v: u32) -> String {
    let b = v.to_be_bytes();
    b.iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                '?'
            }
        })
        .collect()
}

fn log_unknown(what: &str, obj: AudioObjectID, a: &AudioObjectPropertyAddress) {
    sys::log_info(&format!(
        "{what}: object {obj} has no property '{}' (scope '{}', element {})",
        fourcc_str(a.mSelector),
        fourcc_str(a.mScope),
        a.mElement
    ));
}

unsafe fn put_val<T>(in_size: u32, out_size: *mut u32, out: *mut c_void, val: T) -> OSStatus {
    let need = size_of::<T>() as u32;
    if in_size < need {
        return kAudioHardwareBadPropertySizeError;
    }
    ptr::write_unaligned(out as *mut T, val);
    *out_size = need;
    kAudioHardwareNoError
}

unsafe fn property_data(
    obj: AudioObjectID,
    a: &AudioObjectPropertyAddress,
    qual_size: u32,
    qual: *const c_void,
    in_size: u32,
    out_size: *mut u32,
    out: *mut c_void,
) -> OSStatus {
    if !has_property(obj, a) {
        return kAudioHardwareUnknownPropertyError;
    }
    *out_size = 0;
    if empty_list(obj, a) {
        return kAudioHardwareNoError;
    }
    match a.mSelector {
        kAudioObjectPropertyBaseClass => {
            let v = match obj {
                OBJ_PLUGIN | OBJ_DEVICE | OBJ_STREAM | OBJ_IN_STREAM => kAudioObjectClassID,
                OBJ_VOLUME => kAudioLevelControlClassID,
                OBJ_MUTE => kAudioBooleanControlClassID,
                _ => kAudioObjectClassID,
            };
            return put_val(in_size, out_size, out, v);
        }
        kAudioObjectPropertyClass => {
            let v = match obj {
                OBJ_PLUGIN => kAudioPlugInClassID,
                OBJ_DEVICE => kAudioDeviceClassID,
                OBJ_STREAM | OBJ_IN_STREAM => kAudioStreamClassID,
                OBJ_VOLUME => kAudioVolumeControlClassID,
                OBJ_MUTE => kAudioMuteControlClassID,
                _ => kAudioObjectClassID,
            };
            return put_val(in_size, out_size, out, v);
        }
        kAudioObjectPropertyOwner => {
            let v = match obj {
                OBJ_PLUGIN => kAudioObjectUnknown,
                OBJ_DEVICE => OBJ_PLUGIN,
                OBJ_STREAM | OBJ_IN_STREAM | OBJ_VOLUME | OBJ_MUTE => OBJ_DEVICE,
                _ => kAudioObjectUnknown,
            };
            return put_val(in_size, out_size, out, v);
        }
        _ => {}
    }

    match obj {
        OBJ_PLUGIN => match a.mSelector {
            kAudioObjectPropertyManufacturer => put_val(in_size, out_size, out, sys::cf_beringia()),
            kAudioPlugInPropertyResourceBundle => put_val(in_size, out_size, out, sys::cf_empty()),
            kAudioObjectPropertyOwnedObjects | kAudioPlugInPropertyDeviceList => {
                if (in_size as usize) < size_of::<AudioObjectID>() {
                    *out_size = 0;
                    return kAudioHardwareNoError;
                }
                put_val(in_size, out_size, out, OBJ_DEVICE)
            }
            kAudioPlugInPropertyTranslateUIDToBox | kAudioPlugInPropertyTranslateUIDToClockDevice => {
                put_val(in_size, out_size, out, kAudioObjectUnknown)
            }
            kAudioPlugInPropertyTranslateUIDToDevice => {
                let uid = if qual_size as usize == size_of::<CFStringRef>() && !qual.is_null() {
                    ptr::read_unaligned(qual as *const CFStringRef)
                } else {
                    ptr::null()
                };
                let id = if sys::cf_str_eq_device_uid(uid) {
                    OBJ_DEVICE
                } else {
                    kAudioObjectUnknown
                };
                put_val(in_size, out_size, out, id)
            }
            _ => kAudioHardwareUnknownPropertyError,
        },
        OBJ_DEVICE => match a.mSelector {
            kAudioObjectPropertyName => put_val(in_size, out_size, out, sys::cf_device_name()),
            kAudioObjectPropertyManufacturer => put_val(in_size, out_size, out, sys::cf_beringia()),
            kAudioDevicePropertyDeviceUID => put_val(in_size, out_size, out, sys::cf_device_uid()),
            kAudioDevicePropertyModelUID => put_val(in_size, out_size, out, sys::cf_model_uid()),
            kAudioDevicePropertyConfigurationApplication => put_val(in_size, out_size, out, sys::cf_config_app()),
            kAudioObjectPropertyOwnedObjects | kAudioObjectPropertyControlList | kAudioDevicePropertyStreams => {
                let mut list = [0u32; 4];
                let mut n = 0usize;
                if a.mSelector != kAudioObjectPropertyControlList {
                    if a.mScope != kAudioObjectPropertyScopeInput {
                        list[n] = OBJ_STREAM;
                        n += 1;
                    }
                    if a.mScope != kAudioObjectPropertyScopeOutput {
                        list[n] = OBJ_IN_STREAM;
                        n += 1;
                    }
                }
                if a.mSelector != kAudioDevicePropertyStreams && a.mScope != kAudioObjectPropertyScopeInput {
                    list[n] = OBJ_VOLUME;
                    n += 1;
                    list[n] = OBJ_MUTE;
                    n += 1;
                }
                let mut written = 0usize;
                let dst = out as *mut AudioObjectID;
                for &item in &list[..n] {
                    if (written + 1) * size_of::<AudioObjectID>() > in_size as usize {
                        break;
                    }
                    ptr::write_unaligned(dst.add(written), item);
                    written += 1;
                }
                *out_size = (written * size_of::<AudioObjectID>()) as u32;
                kAudioHardwareNoError
            }
            kAudioDevicePropertyRelatedDevices => put_val(in_size, out_size, out, OBJ_DEVICE),
            kAudioDevicePropertyTransportType => put_val(in_size, out_size, out, kAudioDeviceTransportTypeVirtual),
            kAudioDevicePropertyClockDomain => put_val(in_size, out_size, out, 0u32),
            kAudioDevicePropertyDeviceIsAlive => put_val(in_size, out_size, out, 1u32),
            kAudioDevicePropertyDeviceIsRunning => {
                let running = u32::from(STATE.lock().unwrap().io_clients > 0);
                put_val(in_size, out_size, out, running)
            }
            kAudioDevicePropertyDeviceCanBeDefaultDevice => {
                let ok = is_output_or_global(a.mScope) || a.mScope == kAudioObjectPropertyScopeInput;
                put_val(in_size, out_size, out, u32::from(ok))
            }
            kAudioDevicePropertyDeviceCanBeDefaultSystemDevice => {
                put_val(in_size, out_size, out, u32::from(is_output_or_global(a.mScope)))
            }
            kAudioDevicePropertyLatency | kAudioDevicePropertySafetyOffset | kAudioDevicePropertyIsHidden => {
                put_val(in_size, out_size, out, 0u32)
            }
            kAudioDevicePropertyZeroTimeStampPeriod => put_val(in_size, out_size, out, HAL_PERIOD),
            kAudioDevicePropertyNominalSampleRate => put_val(in_size, out_size, out, BERINGIA_AUDIO_RATE as f64),
            kAudioDevicePropertyAvailableNominalSampleRates => put_val(
                in_size,
                out_size,
                out,
                AudioValueRange {
                    mMinimum: BERINGIA_AUDIO_RATE as f64,
                    mMaximum: BERINGIA_AUDIO_RATE as f64,
                },
            ),
            kAudioDevicePropertyPreferredChannelsForStereo => put_val(in_size, out_size, out, [1u32, 2u32]),
            kAudioDevicePropertyPreferredChannelLayout => {
                let mut layout = AudioChannelLayout2 {
                    mChannelLayoutTag: kAudioChannelLayoutTag_UseChannelDescriptions,
                    mChannelBitmap: 0,
                    mNumberChannelDescriptions: HAL_CHANNELS,
                    mChannelDescriptions: [AudioChannelDescription::default(); 2],
                };
                layout.mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Left;
                layout.mChannelDescriptions[1].mChannelLabel = kAudioChannelLabel_Right;
                put_val(in_size, out_size, out, layout)
            }
            kAudioDevicePropertyClockAlgorithm => put_val(in_size, out_size, out, kAudioDeviceClockAlgorithmRaw),
            kAudioDevicePropertyClockIsStable => put_val(in_size, out_size, out, 1u32),
            _ => kAudioHardwareUnknownPropertyError,
        },
        OBJ_STREAM | OBJ_IN_STREAM => match a.mSelector {
            kAudioObjectPropertyOwnedObjects => {
                *out_size = 0;
                kAudioHardwareNoError
            }
            kAudioStreamPropertyIsActive => put_val(in_size, out_size, out, 1u32),
            kAudioStreamPropertyDirection => put_val(in_size, out_size, out, u32::from(obj == OBJ_IN_STREAM)),
            kAudioStreamPropertyTerminalType => {
                let term = if obj == OBJ_IN_STREAM {
                    kAudioStreamTerminalTypeMicrophone
                } else {
                    kAudioStreamTerminalTypeSpeaker
                };
                put_val(in_size, out_size, out, term)
            }
            kAudioStreamPropertyStartingChannel => put_val(in_size, out_size, out, 1u32),
            kAudioStreamPropertyLatency => put_val(in_size, out_size, out, 0u32),
            kAudioStreamPropertyVirtualFormat | kAudioStreamPropertyPhysicalFormat => {
                put_val(in_size, out_size, out, stream_format())
            }
            kAudioStreamPropertyAvailableVirtualFormats | kAudioStreamPropertyAvailablePhysicalFormats => put_val(
                in_size,
                out_size,
                out,
                AudioStreamRangedDescription {
                    mFormat: stream_format(),
                    mSampleRateRange: AudioValueRange {
                        mMinimum: BERINGIA_AUDIO_RATE as f64,
                        mMaximum: BERINGIA_AUDIO_RATE as f64,
                    },
                },
            ),
            _ => kAudioHardwareUnknownPropertyError,
        },
        OBJ_VOLUME => match a.mSelector {
            kAudioControlPropertyScope => put_val(in_size, out_size, out, kAudioObjectPropertyScopeOutput),
            kAudioControlPropertyElement => put_val(in_size, out_size, out, kAudioObjectPropertyElementMain),
            kAudioLevelControlPropertyScalarValue => {
                let v = STATE.lock().unwrap().volume as f32;
                put_val(in_size, out_size, out, v)
            }
            kAudioLevelControlPropertyDecibelValue => {
                let v = STATE.lock().unwrap().volume;
                put_val(in_size, out_size, out, scalar_to_db(v) as f32)
            }
            kAudioLevelControlPropertyDecibelRange => put_val(
                in_size,
                out_size,
                out,
                AudioValueRange {
                    mMinimum: HAL_DB_MIN,
                    mMaximum: 0.0,
                },
            ),
            kAudioLevelControlPropertyConvertScalarToDecibels => {
                if (in_size as usize) < size_of::<f32>() {
                    return kAudioHardwareBadPropertySizeError;
                }
                let x = ptr::read_unaligned(out as *const f32);
                put_val(in_size, out_size, out, scalar_to_db(x as f64) as f32)
            }
            kAudioLevelControlPropertyConvertDecibelsToScalar => {
                if (in_size as usize) < size_of::<f32>() {
                    return kAudioHardwareBadPropertySizeError;
                }
                let x = ptr::read_unaligned(out as *const f32);
                put_val(in_size, out_size, out, db_to_scalar(x as f64) as f32)
            }
            _ => kAudioHardwareUnknownPropertyError,
        },
        OBJ_MUTE => match a.mSelector {
            kAudioControlPropertyScope => put_val(in_size, out_size, out, kAudioObjectPropertyScopeOutput),
            kAudioControlPropertyElement => put_val(in_size, out_size, out, kAudioObjectPropertyElementMain),
            kAudioBooleanControlPropertyValue => {
                let m = u32::from(STATE.lock().unwrap().muted);
                put_val(in_size, out_size, out, m)
            }
            _ => kAudioHardwareUnknownPropertyError,
        },
        _ => kAudioHardwareUnknownPropertyError,
    }
}

fn notify_changed(obj: AudioObjectID, sel: AudioObjectPropertySelector) {
    let a = AudioObjectPropertyAddress {
        mSelector: sel,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let host = STATE.lock().unwrap().host as AudioServerPlugInHostRef;
    if !host.is_null() {
        unsafe {
            if let Some(f) = (*host).PropertiesChanged {
                f(host, obj, 1, &a);
            }
        }
    }
}

// ---- the AudioServerPlugInDriverInterface callbacks ----

unsafe extern "C" fn hal_query_interface(driver: *mut c_void, uuid: CFUUIDBytes, out: *mut *mut c_void) -> HRESULT {
    let drv = driver_ref() as *mut c_void;
    if driver != drv || out.is_null() {
        return kAudioHardwareBadObjectError;
    }
    if uuid.bytes == IUNKNOWN_UUID_BYTES || uuid.bytes == AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID_BYTES {
        STATE.lock().unwrap().refs += 1;
        *out = drv;
        return S_OK;
    }
    E_NOINTERFACE
}

unsafe extern "C" fn hal_add_ref(driver: *mut c_void) -> ULONG {
    if driver != driver_ref() as *mut c_void {
        return 0;
    }
    let mut g = STATE.lock().unwrap();
    g.refs += 1;
    g.refs
}

unsafe extern "C" fn hal_release(driver: *mut c_void) -> ULONG {
    if driver != driver_ref() as *mut c_void {
        return 0;
    }
    let mut g = STATE.lock().unwrap();
    g.refs = g.refs.saturating_sub(1);
    g.refs
}

unsafe extern "C" fn hal_initialize(_driver: AudioServerPlugInDriverRef, host: AudioServerPlugInHostRef) -> OSStatus {
    let tpf = sys::ticks_per_frame();
    {
        let mut g = STATE.lock().unwrap();
        g.host = host as usize;
        g.ticks_per_frame = tpf;
    }
    sys::log_info(&format!(
        "Beringia Audio: {BERINGIA_AUDIO_RATE} Hz, {BERINGIA_AUDIO_CHANNELS} channels"
    ));
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_create_device(
    _d: AudioServerPlugInDriverRef,
    _desc: CFDictionaryRef,
    _client: *const AudioServerPlugInClientInfo,
    _out: *mut AudioObjectID,
) -> OSStatus {
    kAudioHardwareUnsupportedOperationError
}

unsafe extern "C" fn hal_destroy_device(_d: AudioServerPlugInDriverRef, _dev: AudioObjectID) -> OSStatus {
    kAudioHardwareUnsupportedOperationError
}

unsafe extern "C" fn hal_add_client(
    _d: AudioServerPlugInDriverRef,
    dev: AudioObjectID,
    _c: *const AudioServerPlugInClientInfo,
) -> OSStatus {
    if dev == OBJ_DEVICE {
        kAudioHardwareNoError
    } else {
        kAudioHardwareBadObjectError
    }
}

unsafe extern "C" fn hal_remove_client(
    _d: AudioServerPlugInDriverRef,
    dev: AudioObjectID,
    _c: *const AudioServerPlugInClientInfo,
) -> OSStatus {
    if dev == OBJ_DEVICE {
        kAudioHardwareNoError
    } else {
        kAudioHardwareBadObjectError
    }
}

unsafe extern "C" fn hal_perform_change(
    _d: AudioServerPlugInDriverRef,
    _dev: AudioObjectID,
    _action: u64,
    _info: *mut c_void,
) -> OSStatus {
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_abort_change(
    _d: AudioServerPlugInDriverRef,
    _dev: AudioObjectID,
    _action: u64,
    _info: *mut c_void,
) -> OSStatus {
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_has_property(
    _d: AudioServerPlugInDriverRef,
    obj: AudioObjectID,
    _pid: libc::pid_t,
    a: *const AudioObjectPropertyAddress,
) -> Boolean {
    if a.is_null() {
        return 0;
    }
    u8::from(has_property(obj, &*a))
}

unsafe extern "C" fn hal_is_settable(
    _d: AudioServerPlugInDriverRef,
    obj: AudioObjectID,
    _pid: libc::pid_t,
    a: *const AudioObjectPropertyAddress,
    out: *mut Boolean,
) -> OSStatus {
    if !(OBJ_PLUGIN..=OBJ_IN_STREAM).contains(&obj) {
        return kAudioHardwareBadObjectError;
    }
    let addr = &*a;
    if !has_property(obj, addr) {
        return kAudioHardwareUnknownPropertyError;
    }
    *out = u8::from(is_settable(obj, addr));
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_get_size(
    _d: AudioServerPlugInDriverRef,
    obj: AudioObjectID,
    _pid: libc::pid_t,
    a: *const AudioObjectPropertyAddress,
    _qual_size: u32,
    _qual: *const c_void,
    out: *mut u32,
) -> OSStatus {
    if !(OBJ_PLUGIN..=OBJ_IN_STREAM).contains(&obj) {
        return kAudioHardwareBadObjectError;
    }
    let addr = &*a;
    if !has_property(obj, addr) {
        log_unknown("GetPropertyDataSize", obj, addr);
        return kAudioHardwareUnknownPropertyError;
    }
    *out = property_size(obj, addr);
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_get_data(
    _d: AudioServerPlugInDriverRef,
    obj: AudioObjectID,
    _pid: libc::pid_t,
    a: *const AudioObjectPropertyAddress,
    qual_size: u32,
    qual: *const c_void,
    in_size: u32,
    out_size: *mut u32,
    out: *mut c_void,
) -> OSStatus {
    if !(OBJ_PLUGIN..=OBJ_IN_STREAM).contains(&obj) {
        return kAudioHardwareBadObjectError;
    }
    let addr = &*a;
    if !has_property(obj, addr) {
        log_unknown("GetPropertyData", obj, addr);
    }
    property_data(obj, addr, qual_size, qual, in_size, out_size, out)
}

unsafe extern "C" fn hal_set_data(
    _d: AudioServerPlugInDriverRef,
    obj: AudioObjectID,
    _pid: libc::pid_t,
    a: *const AudioObjectPropertyAddress,
    _qual_size: u32,
    _qual: *const c_void,
    in_size: u32,
    input: *const c_void,
) -> OSStatus {
    if !(OBJ_PLUGIN..=OBJ_IN_STREAM).contains(&obj) {
        return kAudioHardwareBadObjectError;
    }
    let addr = &*a;
    if !has_property(obj, addr) {
        return kAudioHardwareUnknownPropertyError;
    }
    if !is_settable(obj, addr) {
        return kAudioHardwareUnsupportedOperationError;
    }
    match obj {
        OBJ_DEVICE => {
            if (in_size as usize) < size_of::<f64>()
                || ptr::read_unaligned(input as *const f64) != BERINGIA_AUDIO_RATE as f64
            {
                return kAudioDeviceUnsupportedFormatError;
            }
            kAudioHardwareNoError
        }
        OBJ_STREAM | OBJ_IN_STREAM => {
            if (in_size as usize) < size_of::<AudioStreamBasicDescription>() {
                return kAudioDeviceUnsupportedFormatError;
            }
            let f = ptr::read_unaligned(input as *const AudioStreamBasicDescription);
            let want = stream_format();
            if f.mSampleRate != want.mSampleRate
                || f.mFormatID != want.mFormatID
                || f.mChannelsPerFrame != want.mChannelsPerFrame
                || f.mBitsPerChannel != want.mBitsPerChannel
                || (f.mFormatFlags & kAudioFormatFlagIsFloat) == 0
            {
                return kAudioDeviceUnsupportedFormatError;
            }
            kAudioHardwareNoError
        }
        OBJ_VOLUME => {
            if (in_size as usize) < size_of::<f32>() {
                return kAudioHardwareBadPropertySizeError;
            }
            let mut v = ptr::read_unaligned(input as *const f32) as f64;
            if addr.mSelector == kAudioLevelControlPropertyDecibelValue {
                v = db_to_scalar(v);
            }
            v = v.clamp(0.0, 1.0);
            STATE.lock().unwrap().volume = v;
            notify_changed(OBJ_VOLUME, kAudioLevelControlPropertyScalarValue);
            notify_changed(OBJ_VOLUME, kAudioLevelControlPropertyDecibelValue);
            kAudioHardwareNoError
        }
        OBJ_MUTE => {
            if (in_size as usize) < size_of::<u32>() {
                return kAudioHardwareBadPropertySizeError;
            }
            let m = ptr::read_unaligned(input as *const u32) != 0;
            STATE.lock().unwrap().muted = m;
            notify_changed(OBJ_MUTE, kAudioBooleanControlPropertyValue);
            kAudioHardwareNoError
        }
        _ => kAudioHardwareUnknownPropertyError,
    }
}

unsafe extern "C" fn hal_start_io(_d: AudioServerPlugInDriverRef, dev: AudioObjectID, _client: u32) -> OSStatus {
    if dev != OBJ_DEVICE {
        return kAudioHardwareBadObjectError;
    }
    let mut g = STATE.lock().unwrap();
    if g.io_clients == 0 {
        g.anchor = sys::now_ticks();
        g.seed += 1;
        sys::driver_open(&mut g);
    }
    g.io_clients += 1;
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_stop_io(_d: AudioServerPlugInDriverRef, dev: AudioObjectID, _client: u32) -> OSStatus {
    if dev != OBJ_DEVICE {
        return kAudioHardwareBadObjectError;
    }
    let mut g = STATE.lock().unwrap();
    if g.io_clients > 0 {
        g.io_clients -= 1;
        if g.io_clients == 0 {
            sys::driver_close(&mut g);
        }
    }
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_zero_timestamp(
    _d: AudioServerPlugInDriverRef,
    dev: AudioObjectID,
    _client: u32,
    sample_time: *mut f64,
    host_time: *mut u64,
    seed: *mut u64,
) -> OSStatus {
    if dev != OBJ_DEVICE {
        return kAudioHardwareBadObjectError;
    }
    let g = STATE.lock().unwrap();
    let (s, h) = zero_time(g.anchor, g.ticks_per_frame, sys::now_ticks());
    *sample_time = s;
    *host_time = h;
    *seed = g.seed;
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_will_do(
    _d: AudioServerPlugInDriverRef,
    _dev: AudioObjectID,
    _client: u32,
    op: u32,
    will_do: *mut Boolean,
    in_place: *mut Boolean,
) -> OSStatus {
    *will_do = u8::from(op == kAudioServerPlugInIOOperationWriteMix || op == kAudioServerPlugInIOOperationReadInput);
    *in_place = 1;
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_begin_io(
    _d: AudioServerPlugInDriverRef,
    _dev: AudioObjectID,
    _client: u32,
    _op: u32,
    _frames: u32,
    _cycle: *const AudioServerPlugInIOCycleInfo,
) -> OSStatus {
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_do_io(
    _d: AudioServerPlugInDriverRef,
    dev: AudioObjectID,
    stream: AudioObjectID,
    _client: u32,
    op: u32,
    mut frames: u32,
    _cycle: *const AudioServerPlugInIOCycleInfo,
    main: *mut c_void,
    _secondary: *mut c_void,
) -> OSStatus {
    if dev != OBJ_DEVICE || main.is_null() {
        return kAudioHardwareNoError;
    }
    if stream == OBJ_IN_STREAM && op == kAudioServerPlugInIOOperationReadInput {
        let samples = frames as usize * HAL_CHANNELS as usize;
        let out = std::slice::from_raw_parts_mut(main as *mut f32, samples);
        let (connection, activate) = {
            let mut g = STATE.lock().unwrap();
            if g.connection == IO_OBJECT_NULL {
                (IO_OBJECT_NULL, false)
            } else if !g.mic_active {
                g.mic_active = true;
                (g.connection, true)
            } else {
                (g.connection, false)
            }
        };
        if connection == IO_OBJECT_NULL {
            out.fill(0.0);
            return kAudioHardwareNoError;
        }
        if activate {
            sys::log_info("Beringia Audio: microphone input active");
            sys::driver_mic_control(connection, true);
        }
        sys::driver_read(connection, out, frames);
        return kAudioHardwareNoError;
    }
    if stream != OBJ_STREAM || op != kAudioServerPlugInIOOperationWriteMix {
        return kAudioHardwareNoError;
    }
    let (connection, g_val) = {
        let g = STATE.lock().unwrap();
        (g.connection, gain(g.volume, g.muted))
    };
    if connection == IO_OBJECT_NULL {
        return kAudioHardwareNoError;
    }
    let mut mix = MIX_BUF.lock().unwrap();
    let mut input = main as *const f32;
    while frames > 0 {
        let n = frames.min(MIX_FRAMES as u32);
        let samples = n as usize * HAL_CHANNELS as usize;
        let src = std::slice::from_raw_parts(input, samples);
        apply_gain(&mut mix[..samples], src, g_val);
        sys::driver_write(connection, &mix[..samples], n);
        input = input.add(samples);
        frames -= n;
    }
    kAudioHardwareNoError
}

unsafe extern "C" fn hal_end_io(
    _d: AudioServerPlugInDriverRef,
    _dev: AudioObjectID,
    _client: u32,
    _op: u32,
    _frames: u32,
    _cycle: *const AudioServerPlugInIOCycleInfo,
) -> OSStatus {
    kAudioHardwareNoError
}

static mut DRIVER_INTERFACE: AudioServerPlugInDriverInterface = AudioServerPlugInDriverInterface {
    _reserved: ptr::null_mut(),
    QueryInterface: hal_query_interface,
    AddRef: hal_add_ref,
    Release: hal_release,
    Initialize: hal_initialize,
    CreateDevice: hal_create_device,
    DestroyDevice: hal_destroy_device,
    AddDeviceClient: hal_add_client,
    RemoveDeviceClient: hal_remove_client,
    PerformDeviceConfigurationChange: hal_perform_change,
    AbortDeviceConfigurationChange: hal_abort_change,
    HasProperty: hal_has_property,
    IsPropertySettable: hal_is_settable,
    GetPropertyDataSize: hal_get_size,
    GetPropertyData: hal_get_data,
    SetPropertyData: hal_set_data,
    StartIO: hal_start_io,
    StopIO: hal_stop_io,
    GetZeroTimeStamp: hal_zero_timestamp,
    WillDoIOOperation: hal_will_do,
    BeginIOOperation: hal_begin_io,
    DoIOOperation: hal_do_io,
    EndIOOperation: hal_end_io,
};

static mut DRIVER_PTR: *mut AudioServerPlugInDriverInterface = ptr::addr_of_mut!(DRIVER_INTERFACE);

fn driver_ref() -> AudioServerPlugInDriverRef {
    ptr::addr_of_mut!(DRIVER_PTR)
}

/// The CFPlugIn factory exported by BeringiaAudio.driver (Info.plist CFPlugInFactories).
///
/// # Safety
/// `kind` must be a valid `CFUUIDRef` (or null) passed by CoreFoundation's CFPlugIn loader.
#[no_mangle]
pub unsafe extern "C" fn BeringiaAudio_Create(_allocator: CFAllocatorRef, kind: CFUUIDRef) -> *mut c_void {
    if sys::uuid_matches_plugin_type(kind) {
        driver_ref() as *mut c_void
    } else {
        ptr::null_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static CHANGED_COUNT: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn mock_changed(
        _host: AudioServerPlugInHostRef,
        _obj: AudioObjectID,
        n: u32,
        _addrs: *const AudioObjectPropertyAddress,
    ) -> OSStatus {
        CHANGED_COUNT.fetch_add(n, Ordering::SeqCst);
        kAudioHardwareNoError
    }

    fn addr(sel: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress {
            mSelector: sel,
            mScope: scope,
            mElement: kAudioObjectPropertyElementMain,
        }
    }

    #[test]
    fn vtable_factory_and_properties_work() {
        let uuid = CFUUIDBytes {
            bytes: AUDIO_SERVER_PLUGIN_TYPE_UUID_BYTES,
        };
        let drv =
            unsafe { BeringiaAudio_Create(ptr::null(), &uuid as *const _ as CFUUIDRef) } as AudioServerPlugInDriverRef;
        assert!(!drv.is_null());

        let bad_uuid = CFUUIDBytes { bytes: [0; 16] };
        assert!(unsafe { BeringiaAudio_Create(ptr::null(), &bad_uuid as *const _ as CFUUIDRef) }.is_null());

        let vtbl = unsafe { &*(*drv) };
        let mut qi_out: *mut c_void = ptr::null_mut();
        let driver_uuid = CFUUIDBytes {
            bytes: AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID_BYTES,
        };
        assert_eq!(
            unsafe { (vtbl.QueryInterface)(drv as *mut c_void, driver_uuid, &mut qi_out) },
            S_OK
        );
        assert_eq!(qi_out, drv as *mut c_void);
        assert_eq!(
            unsafe { (vtbl.QueryInterface)(drv as *mut c_void, bad_uuid, &mut qi_out) },
            E_NOINTERFACE
        );
        assert!(unsafe { (vtbl.AddRef)(drv as *mut c_void) } >= 2);
        unsafe { (vtbl.Release)(drv as *mut c_void) };

        let host = AudioServerPlugInHostInterface {
            PropertiesChanged: Some(mock_changed),
            CopyFromStorage: ptr::null(),
            WriteToStorage: ptr::null(),
            DeleteFromStorage: ptr::null(),
            RequestDeviceConfigurationChange: ptr::null(),
        };
        assert_eq!(unsafe { (vtbl.Initialize)(drv, &host) }, kAudioHardwareNoError);

        // Input streams on device: 1 stream (OBJ_IN_STREAM).
        let in_streams = addr(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput);
        assert_eq!(unsafe { (vtbl.HasProperty)(drv, OBJ_DEVICE, 0, &in_streams) }, 1);
        let mut sz = 99u32;
        assert_eq!(
            unsafe { (vtbl.GetPropertyDataSize)(drv, OBJ_DEVICE, 0, &in_streams, 0, ptr::null(), &mut sz) },
            kAudioHardwareNoError
        );
        assert_eq!(sz, 4);
        let mut in_stream_id = 0u32;
        let mut in_out_sz = 0u32;
        assert_eq!(
            unsafe {
                (vtbl.GetPropertyData)(
                    drv,
                    OBJ_DEVICE,
                    0,
                    &in_streams,
                    0,
                    ptr::null(),
                    size_of::<u32>() as u32,
                    &mut in_out_sz,
                    &mut in_stream_id as *mut u32 as *mut c_void,
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(in_out_sz, 4);
        assert_eq!(in_stream_id, OBJ_IN_STREAM);

        // Input stream reports direction=1 (input) and microphone terminal type.
        let dir_a = addr(kAudioStreamPropertyDirection, kAudioObjectPropertyScopeGlobal);
        let mut dir = 99u32;
        assert_eq!(
            unsafe {
                (vtbl.GetPropertyData)(
                    drv,
                    OBJ_IN_STREAM,
                    0,
                    &dir_a,
                    0,
                    ptr::null(),
                    size_of::<u32>() as u32,
                    &mut in_out_sz,
                    &mut dir as *mut u32 as *mut c_void,
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(dir, 1);
        let term_a = addr(kAudioStreamPropertyTerminalType, kAudioObjectPropertyScopeGlobal);
        let mut term = 0u32;
        assert_eq!(
            unsafe {
                (vtbl.GetPropertyData)(
                    drv,
                    OBJ_IN_STREAM,
                    0,
                    &term_a,
                    0,
                    ptr::null(),
                    size_of::<u32>() as u32,
                    &mut in_out_sz,
                    &mut term as *mut u32 as *mut c_void,
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(term, kAudioStreamTerminalTypeMicrophone);

        // Output streams: 1 stream (OBJ_STREAM).
        let out_streams = addr(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput);
        let mut stream_id = 0u32;
        let mut out_sz = 0u32;
        assert_eq!(
            unsafe {
                (vtbl.GetPropertyData)(
                    drv,
                    OBJ_DEVICE,
                    0,
                    &out_streams,
                    0,
                    ptr::null(),
                    size_of::<u32>() as u32,
                    &mut out_sz,
                    &mut stream_id as *mut u32 as *mut c_void,
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(out_sz, 4);
        assert_eq!(stream_id, OBJ_STREAM);

        // Required CoreAudio properties exist.
        for (obj, sel) in [
            (OBJ_PLUGIN, kAudioPlugInPropertyBoxList),
            (OBJ_PLUGIN, kAudioPlugInPropertyClockDeviceList),
            (OBJ_PLUGIN, kAudioPlugInPropertyTranslateUIDToBox),
            (OBJ_DEVICE, kAudioDevicePropertyPreferredChannelLayout),
            (OBJ_DEVICE, kAudioObjectPropertyCustomPropertyInfoList),
            (OBJ_DEVICE, kAudioDevicePropertyClockAlgorithm),
            (OBJ_DEVICE, kAudioDevicePropertyConfigurationApplication),
        ] {
            let a = addr(sel, kAudioObjectPropertyScopeGlobal);
            assert_eq!(
                unsafe { (vtbl.HasProperty)(drv, obj, 0, &a) },
                1,
                "obj={obj} sel={sel:#x}"
            );
        }

        // Volume set/get & notification.
        let before = CHANGED_COUNT.load(Ordering::SeqCst);
        let vol_a = addr(kAudioLevelControlPropertyScalarValue, kAudioObjectPropertyScopeGlobal);
        let new_vol = 0.5_f32;
        assert_eq!(
            unsafe {
                (vtbl.SetPropertyData)(
                    drv,
                    OBJ_VOLUME,
                    0,
                    &vol_a,
                    0,
                    ptr::null(),
                    size_of::<f32>() as u32,
                    &new_vol as *const f32 as *const c_void,
                )
            },
            kAudioHardwareNoError
        );
        assert!(CHANGED_COUNT.load(Ordering::SeqCst) >= before + 2);
        let mut got_vol = 0.0_f32;
        assert_eq!(
            unsafe {
                (vtbl.GetPropertyData)(
                    drv,
                    OBJ_VOLUME,
                    0,
                    &vol_a,
                    0,
                    ptr::null(),
                    size_of::<f32>() as u32,
                    &mut out_sz,
                    &mut got_vol as *mut f32 as *mut c_void,
                )
            },
            kAudioHardwareNoError
        );
        assert!((got_vol - 0.5).abs() < 1e-6);

        // StartIO / StopIO + WillDoIOOperation + lazy on-demand mic activation.
        sys::MIC_CONTROL_CALLS.store(0, Ordering::SeqCst);
        sys::MIC_ACTIVE_STATE.store(false, Ordering::SeqCst);
        sys::READ_CALLS.store(0, Ordering::SeqCst);
        assert_eq!(unsafe { (vtbl.StartIO)(drv, OBJ_DEVICE, 1) }, kAudioHardwareNoError);
        let mut will = 0u8;
        let mut in_place = 0u8;
        assert_eq!(
            unsafe {
                (vtbl.WillDoIOOperation)(
                    drv,
                    OBJ_DEVICE,
                    1,
                    kAudioServerPlugInIOOperationWriteMix,
                    &mut will,
                    &mut in_place,
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(will, 1);
        assert_eq!(in_place, 1);
        assert_eq!(
            unsafe {
                (vtbl.WillDoIOOperation)(
                    drv,
                    OBJ_DEVICE,
                    1,
                    kAudioServerPlugInIOOperationReadInput,
                    &mut will,
                    &mut in_place,
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(will, 1);

        // Playback-only WriteMix makes zero mic calls.
        let mut play_buf = [0.5_f32; 16];
        assert_eq!(
            unsafe {
                (vtbl.DoIOOperation)(
                    drv,
                    OBJ_DEVICE,
                    OBJ_STREAM,
                    1,
                    kAudioServerPlugInIOOperationWriteMix,
                    8,
                    ptr::null(),
                    play_buf.as_mut_ptr() as *mut c_void,
                    ptr::null_mut(),
                )
            },
            kAudioHardwareNoError
        );
        assert_eq!(sys::MIC_CONTROL_CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(sys::READ_CALLS.load(Ordering::SeqCst), 0);

        // First ReadInput lazily turns mic on and reads frames; second ReadInput does not re-notify.
        let mut rec_buf = [0.0_f32; 16];
        for _ in 0..2 {
            assert_eq!(
                unsafe {
                    (vtbl.DoIOOperation)(
                        drv,
                        OBJ_DEVICE,
                        OBJ_IN_STREAM,
                        1,
                        kAudioServerPlugInIOOperationReadInput,
                        8,
                        ptr::null(),
                        rec_buf.as_mut_ptr() as *mut c_void,
                        ptr::null_mut(),
                    )
                },
                kAudioHardwareNoError
            );
        }
        assert_eq!(sys::MIC_CONTROL_CALLS.load(Ordering::SeqCst), 1);
        assert!(sys::MIC_ACTIVE_STATE.load(Ordering::SeqCst));
        assert_eq!(sys::READ_CALLS.load(Ordering::SeqCst), 2);
        assert!((rec_buf[0] - 0.25).abs() < 1e-6);

        // StopIO turns mic back off once the last client stops.
        assert_eq!(unsafe { (vtbl.StopIO)(drv, OBJ_DEVICE, 1) }, kAudioHardwareNoError);
        assert_eq!(sys::MIC_CONTROL_CALLS.load(Ordering::SeqCst), 2);
        assert!(!sys::MIC_ACTIVE_STATE.load(Ordering::SeqCst));
    }
}
