// SPDX-License-Identifier: GPL-2.0-only
//! Shared macOS C/ObjC definitions for `beringia-guest-probes` binaries.

/// Platform-independent IOKit status codes and geometry helpers shared with probe binaries and unit tests.
pub mod common {
    pub const fn iokit_common_err(code: u32) -> i32 {
        (0xe000_0000u32 | code) as i32
    }

    pub const KERN_SUCCESS: i32 = 0;
    pub const KERN_FAILURE: i32 = 5;
    pub const KIO_RETURN_BAD_ARGUMENT: i32 = iokit_common_err(0x2c2);
    pub const KIO_RETURN_EXCLUSIVE_ACCESS: i32 = iokit_common_err(0x2c5);
    pub const KIO_RETURN_UNSUPPORTED: i32 = iokit_common_err(0x2c7);
    pub const KIO_RETURN_NOT_OPEN: i32 = iokit_common_err(0x2cd);
    pub const KIO_RETURN_TIMEOUT: i32 = iokit_common_err(0x2d6);
    pub const KIO_MAP_ANYWHERE: u32 = 1;

    /// Validate BGRX pixel buffer stride and size for `metaltest --iosurface` and framebuffer probes.
    pub fn valid_bgrx_surface(width: u32, height: u32, stride: u32) -> bool {
        width > 0
            && height > 0
            && stride >= width.saturating_mul(4)
            && (stride as u64).saturating_mul(height as u64) <= (256u64 << 20)
    }
}

#[cfg(target_os = "macos")]
#[allow(non_upper_case_globals, dead_code)]
pub mod mac {
    pub use crate::common::{
        iokit_common_err, KERN_FAILURE, KERN_SUCCESS, KIO_MAP_ANYWHERE, KIO_RETURN_BAD_ARGUMENT,
        KIO_RETURN_EXCLUSIVE_ACCESS, KIO_RETURN_NOT_OPEN, KIO_RETURN_TIMEOUT, KIO_RETURN_UNSUPPORTED,
    };
    use objc2::encode::{Encode, Encoding};
    use std::ffi::{c_char, c_void, CStr};

    pub type Ref = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    pub const KCF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    pub const KCF_NUMBER_SINT32_TYPE: isize = 3;
    pub const KCF_NUMBER_LONG_TYPE: isize = 10;
    pub const KCF_NUMBER_DOUBLE_TYPE: isize = 13;

    /// # Safety
    /// `s` must be a valid `CFStringRef` or null.
    pub unsafe fn cf_str_to_string(s: Ref) -> Option<String> {
        if s.is_null() {
            return None;
        }
        let mut buf = [0u8; 512];
        let ok = unsafe {
            CFStringGetCString(
                s,
                buf.as_mut_ptr() as *mut c_char,
                buf.len() as isize,
                KCF_STRING_ENCODING_UTF8,
            )
        };
        if !ok {
            return None;
        }
        Some(unsafe {
            CStr::from_ptr(buf.as_ptr() as *const c_char)
                .to_string_lossy()
                .into_owned()
        })
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub static kCFBooleanTrue: Ref;
        pub fn CFRelease(cf: Ref);
        pub fn CFShow(cf: Ref);
        pub fn CFGetTypeID(cf: Ref) -> usize;
        pub fn CFStringGetTypeID() -> usize;
        pub fn CFNumberGetTypeID() -> usize;
        pub fn CFArrayGetCount(arr: Ref) -> isize;
        pub fn CFArrayGetValueAtIndex(arr: Ref, idx: isize) -> Ref;
        pub fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
        pub fn CFDictionarySetValue(dict: *mut c_void, key: Ref, val: Ref);
        pub fn CFNumberGetValue(num: Ref, kind: isize, out: *mut c_void) -> bool;
        pub fn CFBooleanGetValue(b: Ref) -> bool;
        pub fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, enc: u32) -> Ref;
        pub fn CFStringGetCString(s: Ref, buf: *mut c_char, len: isize, enc: u32) -> bool;
        pub fn CFURLCreateFromFileSystemRepresentation(alloc: Ref, buf: *const u8, len: isize, is_dir: bool) -> Ref;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub static kCGWindowNumber: Ref;
        pub static kCGWindowOwnerPID: Ref;
        pub static kCGWindowLayer: Ref;
        pub static kCGWindowOwnerName: Ref;
        pub static kCGWindowName: Ref;
        pub static kCGWindowBounds: Ref;
        pub static kCGWindowAlpha: Ref;
        pub static kCGWindowIsOnscreen: Ref;
        pub fn CGMainDisplayID() -> u32;
        pub fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        pub fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        pub fn CGDisplayBounds(display: u32) -> CGRect;
        pub fn CGDisplayIsMain(display: u32) -> u32;
        pub fn CGDisplayIsOnline(display: u32) -> u32;
        pub fn CGDisplayIsActive(display: u32) -> u32;
        pub fn CGDisplayIsAsleep(display: u32) -> u32;
        pub fn CGDisplayIsBuiltin(display: u32) -> u32;
        pub fn CGDisplayVendorNumber(display: u32) -> u32;
        pub fn CGDisplayModelNumber(display: u32) -> u32;
        pub fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
        pub fn CGDisplayModeGetWidth(mode: Ref) -> usize;
        pub fn CGDisplayModeGetHeight(mode: Ref) -> usize;
        pub fn CGDisplayModeRelease(mode: Ref);
        pub fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> Ref;
        pub fn CGRectMakeWithDictionaryRepresentation(dict: Ref, rect: *mut CGRect) -> bool;
        pub fn CGImageGetWidth(img: Ref) -> usize;
        pub fn CGImageGetHeight(img: Ref) -> usize;
        pub fn CGImageRelease(img: Ref);
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        pub static kIOMainPortDefault: u32;
        pub fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        pub fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
        pub fn IOServiceGetMatchingServices(main_port: u32, matching: *mut c_void, iter: *mut u32) -> i32;
        pub fn IOIteratorNext(iter: u32) -> u32;
        pub fn IOObjectGetClass(obj: u32, class_name: *mut c_char) -> i32;
        pub fn IORegistryEntryGetRegistryEntryID(entry: u32, id: *mut u64) -> i32;
        pub fn IORegistryEntryCreateCFProperty(entry: u32, key: Ref, alloc: Ref, opts: u32) -> Ref;
        pub fn IOServiceOpen(service: u32, owning_task: u32, kind: u32, connect: *mut u32) -> i32;
        pub fn IOServiceClose(connect: u32) -> i32;
        pub fn IOObjectRelease(obj: u32) -> i32;
        pub fn IOConnectCallScalarMethod(
            conn: u32,
            selector: u32,
            input: *const u64,
            input_cnt: u32,
            output: *mut u64,
            output_cnt: *mut u32,
        ) -> i32;
        pub fn IOConnectMapMemory64(
            conn: u32,
            mem_type: u32,
            into_task: u32,
            at_addr: *mut u64,
            of_size: *mut u64,
            options: u32,
        ) -> i32;
        pub fn IOConnectUnmapMemory64(conn: u32, mem_type: u32, from_task: u32, at_addr: u64) -> i32;
    }

    extern "C" {
        pub static mach_task_self_: u32;
    }
}

#[cfg(test)]
mod tests {
    use crate::common::*;

    #[test]
    fn iokit_error_codes_match_darwin_constants() {
        assert_eq!(KERN_SUCCESS, 0);
        assert_eq!(KERN_FAILURE, 5);
        assert_eq!(KIO_RETURN_BAD_ARGUMENT as u32, 0xe000_02c2);
        assert_eq!(KIO_RETURN_EXCLUSIVE_ACCESS as u32, 0xe000_02c5);
        assert_eq!(KIO_RETURN_UNSUPPORTED as u32, 0xe000_02c7);
        assert_eq!(KIO_RETURN_NOT_OPEN as u32, 0xe000_02cd);
        assert_eq!(KIO_RETURN_TIMEOUT as u32, 0xe000_02d6);
    }

    #[test]
    fn bgrx_surface_validation_covers_1080p_and_rejects_bad_geometry() {
        assert!(valid_bgrx_surface(1920, 1080, 1920 * 4));
        assert!(valid_bgrx_surface(1280, 800, 5120));
        assert!(!valid_bgrx_surface(0, 1080, 7680));
        assert!(!valid_bgrx_surface(1920, 1080, 1920 * 3));
        assert!(!valid_bgrx_surface(16384, 16384, 16384 * 4));
    }
}
