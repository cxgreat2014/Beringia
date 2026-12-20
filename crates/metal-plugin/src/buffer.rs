// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmBuffer` (with `mach_vm_remap` NoCopy physical-page aliasing and `LinearTextures` category).
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};

use crate::m2v::{
    xm2v_buffer_contents, xm2v_buffer_did_modify_range, xm2v_buffer_gpu_address, xm2v_buffer_length,
    xm2v_buffer_new_linear_texture, xm2v_buffer_new_texture, xm2v_buffer_release, Xm2vBuffer, Xm2vTextureDesc,
};
use crate::mtl_types::{
    add_method, add_state_ivar, alloc_init_with_state, get_state, get_state_mut, mach_port_deallocate, mach_task_self,
    mach_vm_allocate, mach_vm_region, objc_allocateClassPair, objc_registerClassPair, record_ivar_offset,
    super_dealloc, take_state, NSRange, OwnedBlock, StrongObj, VmRegionBasicInfo64, KERN_SUCCESS, MACH_PORT_NULL,
    MTL_PURGEABLE_STATE_KEEP_CURRENT, MTL_PURGEABLE_STATE_NON_VOLATILE, MTL_RESOURCE_CPU_CACHE_MODE_MASK,
    MTL_RESOURCE_CPU_CACHE_MODE_SHIFT, MTL_RESOURCE_HAZARD_TRACKING_MODE_MASK, MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT,
    MTL_RESOURCE_STORAGE_MODE_MASK, MTL_RESOURCE_STORAGE_MODE_SHIFT, MTL_STORAGE_MODE_MANAGED, VM_FLAGS_FIXED,
    VM_FLAGS_OVERWRITE, VM_PROT_WRITE, VM_REGION_BASIC_INFO_64, VM_REGION_BASIC_INFO_COUNT_64,
};
use crate::object::xcm_object_class;
use crate::oslog::{last_m2v_error, maybe_log_nocopy_stats, os_log_error};
use crate::perf::{
    BUF_MODIFIED, BUF_MODIFIED_BYTES, BUF_NEW, BUF_NEW_BYTES, NOCOPY_COMMIT_SYNC_BYTES, NOCOPY_COMMIT_SYNC_COPIES,
};
use crate::texture::{fill_texture_desc, new_xcm_texture, xcm_texture_state_mut};

pub struct BufferState {
    pub handle: *mut Xm2vBuffer,
    pub device: StrongObj,
    pub options: usize,
    pub length: u64,
    pub purgeable: usize,
    pub fallback_deallocator: OwnedBlock,
    pub fallback_ptr: *mut c_void,
    pub fallback_len: usize,
    pub fallback_aliased: bool,
    pub fallback_read_only: bool,
    pub contents_accessed: bool,
}

static XCM_BUFFER_CLASS: OnceLock<usize> = OnceLock::new();
static BUFFER_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_buffer_class() -> *const AnyClass {
    *XCM_BUFFER_CLASS.get_or_init(|| register_xcm_buffer() as usize) as *const AnyClass
}

pub unsafe fn xcm_buffer_state(obj: *mut AnyObject) -> Option<&'static BufferState> {
    get_state::<BufferState>(obj, &BUFFER_IVAR_OFF)
}

pub unsafe fn xcm_buffer_state_mut(obj: *mut AnyObject) -> Option<&'static mut BufferState> {
    get_state_mut::<BufferState>(obj, &BUFFER_IVAR_OFF)
}

pub unsafe fn xcm_range_is_fully_writable(ptr: *mut c_void, len: usize) -> bool {
    if ptr.is_null() || len == 0 {
        return false;
    }
    let mut cur = ptr as usize as u64;
    let Some(end) = cur.checked_add(len as u64) else {
        return false;
    };
    while cur < end {
        let mut reg_addr = cur;
        let mut reg_size = 0u64;
        let mut info: VmRegionBasicInfo64 = std::mem::zeroed();
        let mut count = VM_REGION_BASIC_INFO_COUNT_64;
        let mut obj = MACH_PORT_NULL;
        let kr = mach_vm_region(
            mach_task_self(),
            &mut reg_addr,
            &mut reg_size,
            VM_REGION_BASIC_INFO_64,
            &mut info as *mut VmRegionBasicInfo64 as *mut c_void,
            &mut count,
            &mut obj,
        );
        if obj != MACH_PORT_NULL {
            mach_port_deallocate(mach_task_self(), obj);
        }
        if kr != KERN_SUCCESS || reg_size == 0 || reg_addr > cur {
            return false;
        }
        if (info.protection & VM_PROT_WRITE) == 0 {
            return false;
        }
        let next = reg_addr.saturating_add(reg_size);
        if next <= cur {
            return false;
        }
        cur = next;
    }
    true
}

pub unsafe fn new_xcm_buffer(handle: *mut Xm2vBuffer, device: *mut AnyObject, options: usize) -> StrongObj {
    let length = xm2v_buffer_length(handle);
    let mode = (options & MTL_RESOURCE_STORAGE_MODE_MASK) >> MTL_RESOURCE_STORAGE_MODE_SHIFT;
    if mode < 4 {
        BUF_NEW[mode].fetch_add(1, Ordering::Relaxed);
        BUF_NEW_BYTES[mode].fetch_add(length, Ordering::Relaxed);
    }
    let state = BufferState {
        handle,
        device: StrongObj::retain(device),
        options,
        length,
        purgeable: MTL_PURGEABLE_STATE_NON_VOLATILE,
        fallback_deallocator: OwnedBlock::null(),
        fallback_ptr: ptr::null_mut(),
        fallback_len: 0,
        fallback_aliased: false,
        fallback_read_only: false,
        contents_accessed: false,
    };
    alloc_init_with_state(xcm_buffer_class(), &BUFFER_IVAR_OFF, state)
}

pub unsafe fn buffer_sync_from_fallback(this: *mut AnyObject) {
    let Some(st) = xcm_buffer_state(this) else {
        return;
    };
    if st.fallback_aliased
        || st.fallback_read_only
        || st.fallback_ptr.is_null()
        || st.fallback_len == 0
        || st.handle.is_null()
        || st.contents_accessed
    {
        return;
    }
    let dst = xm2v_buffer_contents(st.handle);
    if !dst.is_null() && dst != st.fallback_ptr {
        ptr::copy_nonoverlapping(st.fallback_ptr as *const u8, dst as *mut u8, st.fallback_len);
        NOCOPY_COMMIT_SYNC_COPIES.fetch_add(1, Ordering::Relaxed);
        NOCOPY_COMMIT_SYNC_BYTES.fetch_add(st.fallback_len as u64, Ordering::Relaxed);
        maybe_log_nocopy_stats();
        let storage_mode = (st.options & MTL_RESOURCE_STORAGE_MODE_MASK) >> MTL_RESOURCE_STORAGE_MODE_SHIFT;
        if storage_mode == MTL_STORAGE_MODE_MANAGED {
            xm2v_buffer_did_modify_range(st.handle, 0, st.fallback_len as u64);
        }
    }
}

unsafe extern "C" fn buf_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<BufferState>(this, &BUFFER_IVAR_OFF) {
        if st.fallback_aliased
            && !st.fallback_deallocator.is_null()
            && !st.fallback_ptr.is_null()
            && st.fallback_len > 0
        {
            let mut addr = st.fallback_ptr as usize as u64;
            if xcm_range_is_fully_writable(st.fallback_ptr, st.fallback_len) {
                mach_vm_allocate(
                    mach_task_self(),
                    &mut addr,
                    st.fallback_len as u64,
                    VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                );
            }
            st.fallback_aliased = false;
        }
        if !st.handle.is_null() {
            xm2v_buffer_release(st.handle);
            st.handle = ptr::null_mut();
        }
        if !st.fallback_deallocator.is_null() {
            let dealloc = std::mem::replace(&mut st.fallback_deallocator, OwnedBlock::null());
            dealloc.invoke_dealloc(st.fallback_ptr, st.length as usize);
        }
    }
    super_dealloc(this, xcm_object_class());
}

unsafe extern "C" fn buf_sync_fallback(this: *mut AnyObject, _cmd: Sel) {
    buffer_sync_from_fallback(this);
}

unsafe extern "C" fn buf_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_buffer_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn buf_contents(this: *mut AnyObject, _cmd: Sel) -> *mut c_void {
    let Some(st) = xcm_buffer_state_mut(this) else {
        return ptr::null_mut();
    };
    if st.fallback_aliased {
        return st.fallback_ptr;
    }
    st.contents_accessed = true;
    if st.handle.is_null() {
        ptr::null_mut()
    } else {
        xm2v_buffer_contents(st.handle)
    }
}

unsafe extern "C" fn buf_length(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_buffer_state(this).map(|st| st.length as usize).unwrap_or(0)
}

unsafe extern "C" fn buf_gpu_address(this: *mut AnyObject, _cmd: Sel) -> u64 {
    xcm_buffer_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_buffer_gpu_address(st.handle))
        .unwrap_or(0)
}

unsafe extern "C" fn buf_did_modify_range(this: *mut AnyObject, _cmd: Sel, range: NSRange) {
    BUF_MODIFIED.fetch_add(1, Ordering::Relaxed);
    BUF_MODIFIED_BYTES.fetch_add(range.length as u64, Ordering::Relaxed);
    buffer_sync_from_fallback(this);
    if let Some(st) = xcm_buffer_state(this) {
        if !st.handle.is_null() {
            xm2v_buffer_did_modify_range(st.handle, range.location as u64, range.length as u64);
        }
    }
}

unsafe extern "C" fn buf_resource_options(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_buffer_state(this).map(|st| st.options).unwrap_or(0)
}

unsafe extern "C" fn buf_storage_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_buffer_state(this)
        .map(|st| (st.options & MTL_RESOURCE_STORAGE_MODE_MASK) >> MTL_RESOURCE_STORAGE_MODE_SHIFT)
        .unwrap_or(0)
}

unsafe extern "C" fn buf_cpu_cache_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_buffer_state(this)
        .map(|st| (st.options & MTL_RESOURCE_CPU_CACHE_MODE_MASK) >> MTL_RESOURCE_CPU_CACHE_MODE_SHIFT)
        .unwrap_or(0)
}

unsafe extern "C" fn buf_hazard_tracking_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_buffer_state(this)
        .map(|st| (st.options & MTL_RESOURCE_HAZARD_TRACKING_MODE_MASK) >> MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT)
        .unwrap_or(0)
}

unsafe extern "C" fn buf_set_purgeable(this: *mut AnyObject, _cmd: Sel, state: usize) -> usize {
    let Some(st) = xcm_buffer_state_mut(this) else {
        return MTL_PURGEABLE_STATE_NON_VOLATILE;
    };
    let prev = st.purgeable;
    if state != MTL_PURGEABLE_STATE_KEEP_CURRENT {
        st.purgeable = state;
    }
    prev
}

unsafe extern "C" fn buf_new_texture(
    this: *mut AnyObject,
    _cmd: Sel,
    desc: *mut AnyObject,
    offset: usize,
    bytes_per_row: usize,
) -> *mut AnyObject {
    let Some(st) = xcm_buffer_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    buffer_sync_from_fallback(this);
    let mut td = Xm2vTextureDesc::default();
    fill_texture_desc(desc, &mut td);
    let t = xm2v_buffer_new_texture(st.handle, &td, offset as u64, bytes_per_row as u64);
    if t.is_null() {
        let fmt: usize = msg_send![desc, pixelFormat];
        let w: usize = msg_send![desc, width];
        let h: usize = msg_send![desc, height];
        os_log_error(&format!(
            "XnuCpuMetal: buffer newTexture failed (fmt={fmt} {w}x{h} off={offset} bpr={bytes_per_row} len={}): {}",
            st.length,
            last_m2v_error()
        ));
        return ptr::null_mut();
    }
    let tex = new_xcm_texture(t, st.device.as_ptr(), desc);
    if let Some(tst) = xcm_texture_state_mut(tex.as_ptr()) {
        tst.buffer = StrongObj::retain(this);
        tst.buffer_offset = offset;
        tst.buffer_bytes_per_row = bytes_per_row;
    }
    tex.into_raw_owned()
}

unsafe extern "C" fn buf_new_tiled_texture(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    offset: usize,
    bytes_per_row: usize,
) -> *mut AnyObject {
    buf_new_texture(this, cmd, desc, offset, bytes_per_row)
}

unsafe extern "C" fn buf_new_linear_texture(
    this: *mut AnyObject,
    _cmd: Sel,
    desc: *mut AnyObject,
    offset: usize,
    bytes_per_row: usize,
    bytes_per_image: usize,
) -> *mut AnyObject {
    let Some(st) = xcm_buffer_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    buffer_sync_from_fallback(this);
    let mut td = Xm2vTextureDesc::default();
    fill_texture_desc(desc, &mut td);
    let t = xm2v_buffer_new_linear_texture(
        st.handle,
        &td,
        offset as u64,
        bytes_per_row as u64,
        bytes_per_image as u64,
    );
    if t.is_null() {
        let fmt: usize = msg_send![desc, pixelFormat];
        let w: usize = msg_send![desc, width];
        let h: usize = msg_send![desc, height];
        os_log_error(&format!(
            "XnuCpuMetal: buffer newLinearTexture failed (fmt={fmt} {w}x{h} off={offset} bpr={bytes_per_row} bpi={bytes_per_image} len={}): {}",
            st.length,
            last_m2v_error()
        ));
        return ptr::null_mut();
    }
    let tex = new_xcm_texture(t, st.device.as_ptr(), desc);
    if let Some(tst) = xcm_texture_state_mut(tex.as_ptr()) {
        tst.buffer = StrongObj::retain(this);
        tst.buffer_offset = offset;
        tst.buffer_bytes_per_row = bytes_per_row;
    }
    tex.into_raw_owned()
}

fn register_xcm_buffer() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmBuffer".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmBuffer");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", buf_dealloc as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"syncFromFallbackHostMemory",
            buf_sync_fallback as *const c_void,
            c"v16@0:8",
        );
        add_method(cls, c"device", buf_device as *const c_void, c"@16@0:8");
        add_method(cls, c"contents", buf_contents as *const c_void, c"^v16@0:8");
        add_method(cls, c"length", buf_length as *const c_void, c"Q16@0:8");
        add_method(cls, c"gpuAddress", buf_gpu_address as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"didModifyRange:",
            buf_did_modify_range as *const c_void,
            c"v32@0:8{_NSRange=QQ}16",
        );
        add_method(
            cls,
            c"resourceOptions",
            buf_resource_options as *const c_void,
            c"Q16@0:8",
        );
        add_method(cls, c"storageMode", buf_storage_mode as *const c_void, c"Q16@0:8");
        add_method(cls, c"cpuCacheMode", buf_cpu_cache_mode as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"hazardTrackingMode",
            buf_hazard_tracking_mode as *const c_void,
            c"Q16@0:8",
        );
        add_method(cls, c"allocatedSize", buf_length as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"setPurgeableState:",
            buf_set_purgeable as *const c_void,
            c"Q24@0:8Q16",
        );
        add_method(
            cls,
            c"newTextureWithDescriptor:offset:bytesPerRow:",
            buf_new_texture as *const c_void,
            c"@40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"newTiledTextureWithDescriptor:offset:bytesPerRow:",
            buf_new_tiled_texture as *const c_void,
            c"@40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"newLinearTextureWithDescriptor:offset:bytesPerRow:bytesPerImage:",
            buf_new_linear_texture as *const c_void,
            c"@48@0:8@16Q24Q32Q40",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &BUFFER_IVAR_OFF);
        let _ = Bool::YES;
        cls as *const AnyClass
    }
}
