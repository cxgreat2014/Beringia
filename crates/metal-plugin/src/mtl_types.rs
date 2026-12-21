// SPDX-License-Identifier: GPL-2.0-or-later
//! Verified macOS 26.1 SDK constants, Metal/Foundation C structs implementing `objc2::Encode`,
//! system framework FFI bindings, and ObjC ARC / weak / block / `@synchronized` RAII helpers.
#![allow(dead_code)]
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};

use objc2::encode::{Encode, Encoding};
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, Sel};
use objc2::{class, msg_send};

// ---- Verified MacOSX26.1.sdk constants (probed via clang-21) ----

pub const MTL_RESOURCE_CPU_CACHE_MODE_SHIFT: usize = 0;
pub const MTL_RESOURCE_CPU_CACHE_MODE_MASK: usize = 0xf;
pub const MTL_RESOURCE_STORAGE_MODE_SHIFT: usize = 4;
pub const MTL_RESOURCE_STORAGE_MODE_MASK: usize = 0xf0;
pub const MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT: usize = 8;
pub const MTL_RESOURCE_HAZARD_TRACKING_MODE_MASK: usize = 0x300;
pub const MTL_RESOURCE_STORAGE_MODE_SHARED: usize = 0;

pub const MTL_STORAGE_MODE_SHARED: usize = 0;
pub const MTL_STORAGE_MODE_MANAGED: usize = 1;

pub const MTL_PURGEABLE_STATE_KEEP_CURRENT: usize = 1;
pub const MTL_PURGEABLE_STATE_NON_VOLATILE: usize = 2;

pub const MTL_TEXTURE_USAGE_UNKNOWN: usize = 0;
pub const MTL_TEXTURE_USAGE_SHADER_WRITE: usize = 2;
pub const MTL_TEXTURE_USAGE_PIXEL_FORMAT_VIEW: usize = 16;

pub const MTL_RESOURCE_USAGE_READ: usize = 1;
pub const MTL_RESOURCE_USAGE_WRITE: usize = 2;
pub const MTL_RESOURCE_USAGE_SAMPLE: usize = 4;

pub const MTL_RENDER_STAGE_VERTEX: usize = 1;
pub const MTL_RENDER_STAGE_FRAGMENT: usize = 2;

pub const MTL_LOAD_ACTION_LOAD: usize = 1;
pub const MTL_LOAD_ACTION_CLEAR: usize = 2;
pub const MTL_STORE_ACTION_DONT_CARE: usize = 0;

pub const MTL_COMMAND_BUFFER_STATUS_ERROR: usize = 5;
pub const MTL_COMMAND_BUFFER_ERROR_INTERNAL: isize = 1;

pub const MTL_LIBRARY_TYPE_EXECUTABLE: usize = 0;
pub const MTL_LIBRARY_ERROR_UNSUPPORTED: isize = 1;
pub const MTL_LIBRARY_ERROR_INTERNAL: isize = 2;
pub const MTL_LIBRARY_ERROR_COMPILE_FAILURE: isize = 3;
pub const MTL_LIBRARY_ERROR_COMPILE_WARNING: isize = 4;
pub const MTL_LIBRARY_ERROR_FUNCTION_NOT_FOUND: isize = 5;
pub const MTL_LIBRARY_ERROR_FILE_NOT_FOUND: isize = 6;

pub const MTL_FUNCTION_TYPE_KERNEL: usize = 3;
pub const MTL_READ_WRITE_TEXTURE_TIER_2: usize = 2;
pub const MTL_ARGUMENT_BUFFERS_TIER_2: usize = 1;

pub const MTL_LANGUAGE_VERSION_3_1: usize = 0x30001;
pub const MTL_MATH_MODE_SAFE: isize = 0;
pub const MTL_MATH_MODE_RELAXED: isize = 1;
pub const MTL_MATH_MODE_FAST: isize = 2;
pub const MTL_MATH_FP_FUNCTIONS_FAST: isize = 0;
pub const MTL_MATH_FP_FUNCTIONS_PRECISE: isize = 1;
pub const MTL_LIBRARY_OPTIMIZATION_LEVEL_SIZE: isize = 1;

pub const MTL_ATTRIBUTE_FORMAT_INVALID: usize = 0;
pub const MTL_STEP_FUNCTION_THREAD_POSITION_IN_GRID_X: usize = 5;
pub const MTL_VERTEX_FORMAT_INVALID: usize = 0;
pub const MTL_VERTEX_FORMAT_FLOAT4: usize = 31;
pub const MTL_VERTEX_STEP_FUNCTION_CONSTANT: usize = 0;
pub const MTL_BUFFER_LAYOUT_STRIDE_DYNAMIC: usize = usize::MAX;
pub const MTL_COLOR_WRITE_MASK_ALL: usize = 15;
pub const MTL_PIXEL_FORMAT_INVALID: usize = 0;
pub const MTL_PIXEL_FORMAT_RGBA16_FLOAT: usize = 115;

pub const MTL_TEXTURE_SWIZZLE_RED: u8 = 2;
pub const MTL_TEXTURE_SWIZZLE_GREEN: u8 = 3;
pub const MTL_TEXTURE_SWIZZLE_BLUE: u8 = 4;
pub const MTL_TEXTURE_SWIZZLE_ALPHA: u8 = 5;

pub const K_IOSURFACE_LOCK_READ_ONLY: u32 = 1;
pub const K_IORETURN_SUCCESS: i32 = 0;
pub const K_IO_MAIN_PORT_DEFAULT: u32 = 0;
pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

pub const VM_PROT_WRITE: i32 = 2;
pub const VM_FLAGS_FIXED: i32 = 0;
pub const VM_FLAGS_OVERWRITE: i32 = 0x4000;
pub const VM_INHERIT_NONE: u32 = 2;
pub const VM_REGION_BASIC_INFO_64: i32 = 9;
pub const VM_REGION_BASIC_INFO_COUNT_64: u32 = 9;
pub const KERN_SUCCESS: i32 = 0;
pub const MACH_PORT_NULL: u32 = 0;

pub const QOS_CLASS_DEFAULT: isize = 21;
pub const QOS_CLASS_USER_INITIATED: isize = 25;
pub const CLOCK_MONOTONIC_RAW: u32 = 4;
pub const CS_DARWIN_USER_CACHE_DIR: c_int = 65538;
pub const CS_DARWIN_USER_TEMP_DIR: c_int = 65537;

pub const NS_UTF8_STRING_ENCODING: usize = 4;
pub const NS_DATA_READING_MAPPED_IF_SAFE: usize = 1;
pub const NS_NOT_FOUND: usize = isize::MAX as usize;
pub const OBJC_ASSOCIATION_RETAIN_NONATOMIC: usize = 1;
pub const CC_SHA256_DIGEST_LENGTH: usize = 32;
pub const DISPATCH_TIME_FOREVER: u64 = u64::MAX;

// ---- ObjC / Metal structs ----

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NSRange {
    pub location: usize,
    pub length: usize,
}
unsafe impl Encode for NSRange {
    const ENCODING: Encoding = Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLSize {
    pub width: usize,
    pub height: usize,
    pub depth: usize,
}
unsafe impl Encode for MTLSize {
    const ENCODING: Encoding = Encoding::Struct("?", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLOrigin {
    pub x: usize,
    pub y: usize,
    pub z: usize,
}
unsafe impl Encode for MTLOrigin {
    const ENCODING: Encoding = Encoding::Struct("?", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLRegion {
    pub origin: MTLOrigin,
    pub size: MTLSize,
}
unsafe impl Encode for MTLRegion {
    const ENCODING: Encoding = Encoding::Struct("?", &[MTLOrigin::ENCODING, MTLSize::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLClearColor {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}
unsafe impl Encode for MTLClearColor {
    const ENCODING: Encoding = Encoding::Struct("?", &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLViewport {
    pub origin_x: f64,
    pub origin_y: f64,
    pub width: f64,
    pub height: f64,
    pub znear: f64,
    pub zfar: f64,
}
unsafe impl Encode for MTLViewport {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[
            f64::ENCODING,
            f64::ENCODING,
            f64::ENCODING,
            f64::ENCODING,
            f64::ENCODING,
            f64::ENCODING,
        ],
    );
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLScissorRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}
unsafe impl Encode for MTLScissorRect {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[usize::ENCODING, usize::ENCODING, usize::ENCODING, usize::ENCODING],
    );
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLSizeAndAlign {
    pub size: usize,
    pub align: usize,
}
unsafe impl Encode for MTLSizeAndAlign {
    const ENCODING: Encoding = Encoding::Struct("?", &[usize::ENCODING, usize::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLResourceID {
    pub _impl: u64,
}
unsafe impl Encode for MTLResourceID {
    const ENCODING: Encoding = Encoding::Struct("MTLResourceID", &[u64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MTLTextureSwizzleChannels {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}
unsafe impl Encode for MTLTextureSwizzleChannels {
    const ENCODING: Encoding = Encoding::Struct("?", &[u8::ENCODING, u8::ENCODING, u8::ENCODING, u8::ENCODING]);
}

#[repr(C)]
pub struct ObjcSuper {
    pub receiver: *mut AnyObject,
    pub super_class: *const AnyClass,
}

#[repr(C)]
pub struct VmRegionBasicInfo64 {
    pub protection: i32,
    pub max_protection: i32,
    pub inheritance: u32,
    pub shared: u32,
    pub reserved: u32,
    pub offset: u64,
    pub behavior: i32,
    pub user_wired_count: u16,
    pub _pad: u16,
}

#[repr(C)]
pub struct BlockLiteral {
    pub isa: *const c_void,
    pub flags: i32,
    pub reserved: i32,
    pub invoke: *const c_void,
    pub descriptor: *const c_void,
}

pub type IOSurfaceRef = *mut c_void;
pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type DispatchQueue = *mut AnyObject;
pub type DispatchGroup = *mut AnyObject;
pub type DispatchData = *mut AnyObject;

// ---- System FFI declarations ----

extern "C" {
    pub fn objc_retain(obj: *mut AnyObject) -> *mut AnyObject;
    pub fn objc_release(obj: *mut AnyObject);
    pub fn objc_autorelease(obj: *mut AnyObject) -> *mut AnyObject;
    pub fn objc_autoreleaseReturnValue(obj: *mut AnyObject) -> *mut AnyObject;
    pub fn objc_retainAutoreleaseReturnValue(obj: *mut AnyObject) -> *mut AnyObject;
    pub fn objc_autoreleasePoolPush() -> *mut c_void;
    pub fn objc_autoreleasePoolPop(pool: *mut c_void);
    pub fn objc_initWeak(location: *mut *mut AnyObject, val: *mut AnyObject) -> *mut AnyObject;
    pub fn objc_storeWeak(location: *mut *mut AnyObject, val: *mut AnyObject) -> *mut AnyObject;
    pub fn objc_loadWeakRetained(location: *mut *mut AnyObject) -> *mut AnyObject;
    pub fn objc_destroyWeak(location: *mut *mut AnyObject);
    pub fn objc_sync_enter(obj: *mut AnyObject) -> c_int;
    pub fn objc_sync_exit(obj: *mut AnyObject) -> c_int;

    pub fn objc_allocateClassPair(
        superclass: *const AnyClass,
        name: *const c_char,
        extra_bytes: usize,
    ) -> *mut AnyClass;
    pub fn objc_registerClassPair(cls: *mut AnyClass);
    pub fn objc_getClass(name: *const c_char) -> *const AnyClass;
    pub fn objc_getProtocol(name: *const c_char) -> *const AnyProtocol;
    pub fn object_getClass(obj: *const AnyObject) -> *const AnyClass;
    pub fn object_getClassName(obj: *const AnyObject) -> *const c_char;
    pub fn class_addIvar(
        cls: *mut AnyClass,
        name: *const c_char,
        size: usize,
        alignment: u8,
        types: *const c_char,
    ) -> bool;
    pub fn class_addMethod(cls: *mut AnyClass, sel: Sel, imp: *const c_void, types: *const c_char) -> bool;
    pub fn class_addProtocol(cls: *mut AnyClass, protocol: *const AnyProtocol) -> bool;
    pub fn class_getSuperclass(cls: *const AnyClass) -> *const AnyClass;
    pub fn class_getName(cls: *const AnyClass) -> *const c_char;
    pub fn class_getInstanceMethod(cls: *const AnyClass, sel: Sel) -> *const c_void;
    pub fn class_getInstanceSize(cls: *const AnyClass) -> usize;
    pub fn class_copyIvarList(cls: *const AnyClass, out_count: *mut c_uint) -> *mut *const c_void;
    pub fn class_getInstanceVariable(cls: *const AnyClass, name: *const c_char) -> *const c_void;
    pub fn ivar_getOffset(ivar: *const c_void) -> isize;
    pub fn method_getTypeEncoding(m: *const c_void) -> *const c_char;
    pub fn method_getNumberOfArguments(m: *const c_void) -> c_uint;
    pub fn method_getImplementation(m: *const c_void) -> *const c_void;
    pub fn sel_registerName(name: *const c_char) -> Sel;
    pub fn sel_getName(sel: Sel) -> *const c_char;
    pub fn objc_getAssociatedObject(obj: *const AnyObject, key: *const c_void) -> *mut AnyObject;
    pub fn objc_setAssociatedObject(obj: *mut AnyObject, key: *const c_void, value: *mut AnyObject, policy: usize);
    pub fn objc_msgSendSuper(sup: *const ObjcSuper, sel: Sel, ...);

    pub fn _Block_copy(block: *const c_void) -> *mut c_void;
    pub fn _Block_release(block: *const c_void);

    // CoreFoundation
    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub fn CFStringGetTypeID() -> usize;
    pub fn CFStringCreateWithCString(alloc: CFTypeRef, cstr: *const c_char, encoding: u32) -> CFStringRef;
    pub fn CFStringGetCString(the_string: CFStringRef, buffer: *mut c_char, buffer_size: isize, encoding: u32) -> bool;

    // IOSurface
    pub fn IOSurfaceGetID(buffer: IOSurfaceRef) -> u32;
    pub fn IOSurfaceGetSeed(buffer: IOSurfaceRef) -> u32;
    pub fn IOSurfaceIsInUse(buffer: IOSurfaceRef) -> bool;
    pub fn IOSurfaceGetUseCount(buffer: IOSurfaceRef) -> i32;
    pub fn IOSurfaceGetWidth(buffer: IOSurfaceRef) -> usize;
    pub fn IOSurfaceGetHeight(buffer: IOSurfaceRef) -> usize;
    pub fn IOSurfaceGetBytesPerRow(buffer: IOSurfaceRef) -> usize;
    pub fn IOSurfaceGetAllocSize(buffer: IOSurfaceRef) -> usize;
    pub fn IOSurfaceGetBaseAddress(buffer: IOSurfaceRef) -> *mut c_void;
    pub fn IOSurfaceGetPixelFormat(buffer: IOSurfaceRef) -> u32;
    pub fn IOSurfaceGetPlaneCount(buffer: IOSurfaceRef) -> usize;
    pub fn IOSurfaceGetBaseAddressOfPlane(buffer: IOSurfaceRef, plane: usize) -> *mut c_void;
    pub fn IOSurfaceGetBytesPerRowOfPlane(buffer: IOSurfaceRef, plane: usize) -> usize;
    pub fn IOSurfaceLock(buffer: IOSurfaceRef, options: u32, seed: *mut u32) -> i32;
    pub fn IOSurfaceUnlock(buffer: IOSurfaceRef, options: u32, seed: *mut u32) -> i32;
    pub fn IOSurfaceCopyValue(buffer: IOSurfaceRef, key: CFStringRef) -> CFTypeRef;
    pub fn IOSurfaceCopyAllValues(buffer: IOSurfaceRef) -> CFDictionaryRef;

    // IOKit
    pub fn IOObjectRetain(object: u32) -> i32;
    pub fn IOObjectRelease(object: u32) -> i32;
    pub fn IORegistryEntryGetRegistryEntryID(entry: u32, entry_id: *mut u64) -> i32;
    pub fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    pub fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;

    // Mach VM
    pub static mach_task_self_: u32;
    pub static vm_page_size: usize;
    pub fn mach_port_deallocate(task: u32, name: u32) -> i32;
    pub fn mach_vm_region(
        target_task: u32,
        address: *mut u64,
        size: *mut u64,
        flavor: i32,
        info: *mut c_void,
        info_cnt: *mut u32,
        object_name: *mut u32,
    ) -> i32;
    pub fn mach_vm_allocate(target: u32, address: *mut u64, size: u64, flags: i32) -> i32;
    pub fn mach_vm_remap(
        target_task: u32,
        target_address: *mut u64,
        size: u64,
        mask: u64,
        flags: i32,
        src_task: u32,
        src_address: u64,
        copy: i32,
        cur_protection: *mut i32,
        max_protection: *mut i32,
        inheritance: u32,
    ) -> i32;

    // libdispatch
    pub static _dispatch_queue_attr_concurrent: u8;
    pub fn dispatch_get_global_queue(identifier: isize, flags: usize) -> DispatchQueue;
    pub fn dispatch_queue_create(label: *const c_char, attr: *const u8) -> DispatchQueue;
    pub fn dispatch_async_f(queue: DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
    pub fn dispatch_time(when: u64, delta: i64) -> u64;
    pub fn dispatch_after_f(when: u64, queue: DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
    pub fn dispatch_group_create() -> DispatchGroup;
    pub fn dispatch_group_enter(group: DispatchGroup);
    pub fn dispatch_group_leave(group: DispatchGroup);
    pub fn dispatch_group_wait(group: DispatchGroup, timeout: u64) -> isize;
    pub fn dispatch_data_create_map(
        data: DispatchData,
        buffer_ptr: *mut *const c_void,
        size_ptr: *mut usize,
    ) -> DispatchData;
    pub fn dispatch_data_get_size(data: DispatchData) -> usize;
    pub fn dispatch_data_apply(data: DispatchData, applier: *const c_void) -> bool;

    // CommonCrypto & dyld & Darwin libc
    pub fn CC_SHA256(data: *const c_void, len: u32, md: *mut u8) -> *mut u8;
    pub fn _dyld_image_count() -> u32;
    pub fn _dyld_get_image_name(image_index: u32) -> *const c_char;
    pub fn _dyld_get_image_header(image_index: u32) -> *const c_void;
    pub fn getsectiondata(
        mhp: *const c_void,
        segname: *const c_char,
        sectname: *const c_char,
        size: *mut usize,
    ) -> *const u8;
    pub fn issetugid() -> c_int;
    pub fn confstr(name: c_int, buf: *mut c_char, len: usize) -> usize;
    pub fn sysctlbyname(
        name: *const c_char,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *mut c_void,
        newlen: usize,
    ) -> c_int;

    // Foundation / Metal extern globals
    pub fn NSTemporaryDirectory() -> *mut AnyObject;
    pub static NSLocalizedDescriptionKey: *mut AnyObject;
    pub static MTLLibraryErrorDomain: *mut AnyObject;
    pub static MTLCommandBufferErrorDomain: *mut AnyObject;
}

#[inline]
pub fn mach_task_self() -> u32 {
    unsafe { mach_task_self_ }
}

// ---- RAII Ownership Wrappers ----

/// Strong (+1 retained) Objective-C object reference.
pub struct StrongObj(*mut AnyObject);

unsafe impl Send for StrongObj {}
unsafe impl Sync for StrongObj {}

impl StrongObj {
    pub const fn null() -> Self {
        Self(ptr::null_mut())
    }

    /// Retain a borrowed (+0) pointer.
    pub unsafe fn retain(ptr: *mut AnyObject) -> Self {
        if ptr.is_null() {
            Self(ptr::null_mut())
        } else {
            Self(objc_retain(ptr))
        }
    }

    /// Take ownership of an already +1 retained pointer (e.g. from `alloc`/`new`/`copy`).
    pub const unsafe fn from_owned(ptr: *mut AnyObject) -> Self {
        Self(ptr)
    }

    #[inline]
    pub fn as_ptr(&self) -> *mut AnyObject {
        self.0
    }

    #[inline]
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    /// Transfer +1 ownership to an ObjC caller (for `new*`/`copy*`/`alloc*` return values).
    #[inline]
    pub fn into_raw_owned(self) -> *mut AnyObject {
        let p = self.0;
        std::mem::forget(self);
        p
    }

    /// Consume a +1 owned reference and return it as +0 autoreleased (for non-owning factory
    /// methods like `commandBuffer`, `computeCommandEncoder`, `renderCommandEncoderWithDescriptor:`).
    #[inline]
    pub unsafe fn into_autoreleased(self) -> *mut AnyObject {
        let p = self.into_raw_owned();
        if p.is_null() {
            ptr::null_mut()
        } else {
            objc_autoreleaseReturnValue(p)
        }
    }

    /// Return a +0 autoreleased reference suitable for non-owning ObjC getters.
    #[inline]
    pub unsafe fn to_autoreleased(&self) -> *mut AnyObject {
        if self.0.is_null() {
            ptr::null_mut()
        } else {
            objc_retainAutoreleaseReturnValue(self.0)
        }
    }
}

impl Clone for StrongObj {
    fn clone(&self) -> Self {
        unsafe { Self::retain(self.0) }
    }
}

impl Drop for StrongObj {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { objc_release(self.0) };
        }
    }
}

/// Zeroing weak Objective-C object reference at a stable heap address.
pub struct WeakObj(Box<*mut AnyObject>);

unsafe impl Send for WeakObj {}
unsafe impl Sync for WeakObj {}

impl WeakObj {
    pub unsafe fn new(obj: *mut AnyObject) -> Self {
        let mut slot = Box::new(ptr::null_mut());
        objc_initWeak(&mut *slot, obj);
        Self(slot)
    }

    pub unsafe fn store(&mut self, obj: *mut AnyObject) {
        objc_storeWeak(&mut *self.0, obj);
    }

    pub unsafe fn load_strong(&self) -> StrongObj {
        let p = objc_loadWeakRetained(&*self.0 as *const *mut AnyObject as *mut *mut AnyObject);
        StrongObj::from_owned(p)
    }
}

impl Drop for WeakObj {
    fn drop(&mut self) {
        unsafe { objc_destroyWeak(&mut *self.0) };
    }
}

/// Heap-copied Objective-C block (`_Block_copy` / `_Block_release`).
pub struct OwnedBlock(*mut c_void);

unsafe impl Send for OwnedBlock {}
unsafe impl Sync for OwnedBlock {}

impl OwnedBlock {
    pub const fn null() -> Self {
        Self(ptr::null_mut())
    }

    pub unsafe fn copy_from(block: *const c_void) -> Self {
        if block.is_null() {
            Self(ptr::null_mut())
        } else {
            Self(_Block_copy(block))
        }
    }

    #[inline]
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    #[inline]
    pub fn as_ptr(&self) -> *mut c_void {
        self.0
    }

    pub unsafe fn invoke_1(&self, a1: *mut AnyObject) {
        if self.0.is_null() {
            return;
        }
        let lit = &*(self.0 as *const BlockLiteral);
        let f: extern "C" fn(*mut c_void, *mut AnyObject) = std::mem::transmute(lit.invoke);
        f(self.0, a1);
    }

    pub unsafe fn invoke_2(&self, a1: *mut AnyObject, a2: *mut AnyObject) {
        if self.0.is_null() {
            return;
        }
        let lit = &*(self.0 as *const BlockLiteral);
        let f: extern "C" fn(*mut c_void, *mut AnyObject, *mut AnyObject) = std::mem::transmute(lit.invoke);
        f(self.0, a1, a2);
    }

    pub unsafe fn invoke_3(&self, a1: *mut AnyObject, a2: *mut AnyObject, a3: *mut AnyObject) {
        if self.0.is_null() {
            return;
        }
        let lit = &*(self.0 as *const BlockLiteral);
        let f: extern "C" fn(*mut c_void, *mut AnyObject, *mut AnyObject, *mut AnyObject) =
            std::mem::transmute(lit.invoke);
        f(self.0, a1, a2, a3);
    }

    pub unsafe fn invoke_dealloc(&self, ptr: *mut c_void, len: usize) {
        if self.0.is_null() {
            return;
        }
        let lit = &*(self.0 as *const BlockLiteral);
        let f: extern "C" fn(*mut c_void, *mut c_void, usize) = std::mem::transmute(lit.invoke);
        f(self.0, ptr, len);
    }

    pub unsafe fn invoke_shared_event(&self, event: *mut AnyObject, value: u64) {
        if self.0.is_null() {
            return;
        }
        let lit = &*(self.0 as *const BlockLiteral);
        let f: extern "C" fn(*mut c_void, *mut AnyObject, u64) = std::mem::transmute(lit.invoke);
        f(self.0, event, value);
    }
}

impl Clone for OwnedBlock {
    fn clone(&self) -> Self {
        unsafe { Self::copy_from(self.0) }
    }
}

impl Drop for OwnedBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { _Block_release(self.0) };
        }
    }
}

/// RAII `@autoreleasepool` guard.
pub struct AutoreleasePool(*mut c_void);

impl AutoreleasePool {
    pub fn push() -> Self {
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

/// RAII `@synchronized(obj)` guard.
pub struct ObjCSync(*mut AnyObject);

impl ObjCSync {
    pub unsafe fn lock(obj: *mut AnyObject) -> Self {
        if !obj.is_null() {
            objc_sync_enter(obj);
        }
        Self(obj)
    }
}

impl Drop for ObjCSync {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { objc_sync_exit(self.0) };
        }
    }
}

// ---- ObjC Helpers ----

pub unsafe fn ns_string(s: &str) -> StrongObj {
    let Ok(cs) = CString::new(s.replace('\0', "")) else {
        return StrongObj::null();
    };
    let p: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: cs.as_ptr()];
    StrongObj::retain(p)
}

pub unsafe fn ns_string_cstr(s: *const c_char) -> StrongObj {
    if s.is_null() {
        return StrongObj::null();
    }
    let p: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: s];
    StrongObj::retain(p)
}

pub unsafe fn ns_utf8(s: *mut AnyObject) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let p: *const c_char = msg_send![s, UTF8String];
    if p.is_null() {
        None
    } else {
        Some(CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

pub unsafe fn ns_copy(obj: *mut AnyObject) -> StrongObj {
    if obj.is_null() {
        return StrongObj::null();
    }
    let p: *mut AnyObject = msg_send![obj, copy];
    StrongObj::from_owned(p)
}

pub unsafe fn is_kind_of_class(obj: *mut AnyObject, cls: *const AnyClass) -> bool {
    if obj.is_null() || cls.is_null() {
        return false;
    }
    let b: Bool = msg_send![obj, isKindOfClass: cls];
    b.as_bool()
}

pub unsafe fn responds_to(obj: *mut AnyObject, sel: Sel) -> bool {
    if obj.is_null() {
        return false;
    }
    let b: Bool = msg_send![obj, respondsToSelector: sel];
    b.as_bool()
}

pub unsafe fn xcm_error(domain: *mut AnyObject, code: isize, fallback: &str) -> *mut AnyObject {
    let m2v = crate::m2v::xm2v_last_error();
    let desc = if !m2v.is_null() && *m2v != 0 {
        ns_string_cstr(m2v)
    } else {
        ns_string(fallback)
    };
    xcm_error_with_ns_desc(domain, code, desc.as_ptr())
}

pub unsafe fn xcm_error_with_ns_desc(domain: *mut AnyObject, code: isize, desc: *mut AnyObject) -> *mut AnyObject {
    let d = if desc.is_null() {
        ns_string("XnuCpuMetal error")
    } else {
        StrongObj::retain(desc)
    };
    let dict: *mut AnyObject = msg_send![
        class!(NSDictionary),
        dictionaryWithObject: d.as_ptr(),
        forKey: NSLocalizedDescriptionKey
    ];
    let err: *mut AnyObject = msg_send![
        class!(NSError),
        errorWithDomain: domain,
        code: code,
        userInfo: dict
    ];
    err
}

#[inline]
pub unsafe fn write_error(out: *mut *mut AnyObject, err: *mut AnyObject) {
    if !out.is_null() {
        *out = err;
    }
}

pub unsafe fn super_init(this: *mut AnyObject, super_cls: *const AnyClass) -> *mut AnyObject {
    let sup = ObjcSuper {
        receiver: this,
        super_class: super_cls,
    };
    let f: unsafe extern "C" fn(*const ObjcSuper, Sel) -> *mut AnyObject =
        std::mem::transmute(objc_msgSendSuper as *const c_void);
    f(&sup, objc2::sel!(init))
}

pub unsafe fn super_dealloc(this: *mut AnyObject, super_cls: *const AnyClass) {
    let sup = ObjcSuper {
        receiver: this,
        super_class: super_cls,
    };
    let f: unsafe extern "C" fn(*const ObjcSuper, Sel) = std::mem::transmute(objc_msgSendSuper as *const c_void);
    f(&sup, objc2::sel!(dealloc));
}

pub unsafe fn add_state_ivar(cls: *mut AnyClass, name: &CStr) {
    class_addIvar(
        cls,
        name.as_ptr(),
        std::mem::size_of::<*mut c_void>(),
        3, // log2(8)
        c"^v".as_ptr(),
    );
}

pub unsafe fn record_ivar_offset(cls: *const AnyClass, name: &CStr, slot: &AtomicIsize) {
    let ivar = class_getInstanceVariable(cls, name.as_ptr());
    if !ivar.is_null() {
        slot.store(ivar_getOffset(ivar), Ordering::Release);
    }
}

#[inline]
pub unsafe fn state_slot_ptr(this: *mut AnyObject, off: &AtomicIsize) -> *mut *mut c_void {
    let o = off.load(Ordering::Acquire);
    (this as *mut u8).offset(o) as *mut *mut c_void
}

#[inline]
pub unsafe fn get_state<T>(this: *mut AnyObject, off: &AtomicIsize) -> Option<&'static T> {
    if this.is_null() {
        return None;
    }
    let p = *state_slot_ptr(this, off) as *const T;
    if p.is_null() {
        None
    } else {
        Some(&*p)
    }
}

#[inline]
pub unsafe fn get_state_mut<T>(this: *mut AnyObject, off: &AtomicIsize) -> Option<&'static mut T> {
    if this.is_null() {
        return None;
    }
    let p = *state_slot_ptr(this, off) as *mut T;
    if p.is_null() {
        None
    } else {
        Some(&mut *p)
    }
}

#[inline]
pub unsafe fn set_state<T>(this: *mut AnyObject, off: &AtomicIsize, val: T) {
    let slot = state_slot_ptr(this, off);
    let old = *slot as *mut T;
    *slot = Box::into_raw(Box::new(val)) as *mut c_void;
    if !old.is_null() {
        drop(Box::from_raw(old));
    }
}

#[inline]
pub unsafe fn take_state<T>(this: *mut AnyObject, off: &AtomicIsize) -> Option<Box<T>> {
    if this.is_null() {
        return None;
    }
    let slot = state_slot_ptr(this, off);
    let old = *slot as *mut T;
    *slot = ptr::null_mut();
    if old.is_null() {
        None
    } else {
        Some(Box::from_raw(old))
    }
}

pub unsafe fn alloc_init_with_state<T>(cls: *const AnyClass, off: &AtomicIsize, state: T) -> StrongObj {
    let obj: *mut AnyObject = msg_send![cls, alloc];
    let obj: *mut AnyObject = msg_send![obj, init];
    if obj.is_null() {
        return StrongObj::null();
    }
    set_state(obj, off, state);
    StrongObj::from_owned(obj)
}

#[inline]
pub unsafe fn add_method(cls: *mut AnyClass, name: &CStr, imp: *const c_void, types: &CStr) {
    class_addMethod(cls, sel_registerName(name.as_ptr()), imp, types.as_ptr());
}

pub unsafe fn dispatch_async_closure<F>(queue: DispatchQueue, f: F)
where
    F: FnOnce() + Send + 'static,
{
    extern "C" fn trampoline<F: FnOnce() + Send + 'static>(ctx: *mut c_void) {
        let _pool = AutoreleasePool::push();
        let boxed = unsafe { Box::from_raw(ctx as *mut F) };
        boxed();
    }
    let ctx = Box::into_raw(Box::new(f)) as *mut c_void;
    dispatch_async_f(queue, ctx, trampoline::<F>);
}

pub unsafe fn dispatch_after_closure<F>(delay_ns: i64, queue: DispatchQueue, f: F)
where
    F: FnOnce() + Send + 'static,
{
    extern "C" fn trampoline<F: FnOnce() + Send + 'static>(ctx: *mut c_void) {
        let _pool = AutoreleasePool::push();
        let boxed = unsafe { Box::from_raw(ctx as *mut F) };
        boxed();
    }
    let ctx = Box::into_raw(Box::new(f)) as *mut c_void;
    dispatch_after_f(dispatch_time(0, delay_ns), queue, ctx, trampoline::<F>);
}

pub fn rdtsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::x86_64::_rdtsc()
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        crate::oslog::now_monotonic_raw_ns()
    }
}
