// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmEvent`, `XcmSharedEventHandle`, `XcmSharedEvent`, `XcmFence`, and `XcmHeap`.
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::AtomicIsize;
use std::sync::OnceLock;

use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{class, msg_send};

use crate::m2v::{
    xm2v_event_release, xm2v_fence_release, xm2v_shared_event_handle_release, xm2v_shared_event_new_handle,
    xm2v_shared_event_notify, xm2v_shared_event_release, xm2v_shared_event_set_signaled_value,
    xm2v_shared_event_signaled_value, xm2v_shared_event_wait_until, Xm2vEvent, Xm2vFence, Xm2vSharedEvent,
    Xm2vSharedEventHandle,
};
use crate::mtl_types::{
    add_method, add_state_ivar, alloc_init_with_state, dispatch_async_closure, dispatch_get_global_queue, get_state,
    get_state_mut, ns_copy, objc_allocateClassPair, objc_registerClassPair, record_ivar_offset, super_dealloc,
    take_state, OwnedBlock, StrongObj, MTL_PURGEABLE_STATE_KEEP_CURRENT, MTL_PURGEABLE_STATE_NON_VOLATILE,
    MTL_RESOURCE_CPU_CACHE_MODE_SHIFT, MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT, MTL_RESOURCE_STORAGE_MODE_SHIFT,
    QOS_CLASS_DEFAULT,
};
use crate::object::xcm_object_class;
use crate::oslog::{last_m2v_error, os_log_error};

// ---- XcmEvent ----

pub struct EventState {
    pub handle: *mut Xm2vEvent,
    pub device: StrongObj,
}

static XCM_EVENT_CLASS: OnceLock<usize> = OnceLock::new();
static EVENT_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_event_class() -> *const AnyClass {
    *XCM_EVENT_CLASS.get_or_init(|| register_event() as usize) as *const AnyClass
}

pub unsafe fn xcm_event_state(obj: *mut AnyObject) -> Option<&'static EventState> {
    get_state::<EventState>(obj, &EVENT_IVAR_OFF)
}

pub unsafe fn new_xcm_event(handle: *mut Xm2vEvent, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_event_class(),
        &EVENT_IVAR_OFF,
        EventState {
            handle,
            device: StrongObj::retain(device),
        },
    )
}

unsafe extern "C" fn ev_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<EventState>(this, &EVENT_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_event_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn ev_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_event_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}

fn register_event() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmEvent".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmEvent");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", ev_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", ev_device as *const c_void, c"@16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &EVENT_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmSharedEventHandle ----

pub struct SharedEventHandleState {
    pub handle: *mut Xm2vSharedEventHandle,
    pub label: StrongObj,
}

static XCM_SHARED_EVENT_HANDLE_CLASS: OnceLock<usize> = OnceLock::new();
static SHARED_EVENT_HANDLE_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_shared_event_handle_class() -> *const AnyClass {
    *XCM_SHARED_EVENT_HANDLE_CLASS.get_or_init(|| register_shared_event_handle() as usize) as *const AnyClass
}

pub unsafe fn xcm_shared_event_handle_state(obj: *mut AnyObject) -> Option<&'static SharedEventHandleState> {
    get_state::<SharedEventHandleState>(obj, &SHARED_EVENT_HANDLE_IVAR_OFF)
}

pub unsafe fn new_xcm_shared_event_handle(handle: *mut Xm2vSharedEventHandle, label: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_shared_event_handle_class(),
        &SHARED_EVENT_HANDLE_IVAR_OFF,
        SharedEventHandleState {
            handle,
            label: ns_copy(label),
        },
    )
}

unsafe extern "C" fn seh_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<SharedEventHandleState>(this, &SHARED_EVENT_HANDLE_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_shared_event_handle_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, class!(NSObject));
}
unsafe extern "C" fn seh_label(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_shared_event_handle_state(this)
        .map(|st| st.label.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}

fn register_shared_event_handle() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(class!(NSObject), c"XcmSharedEventHandle".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmSharedEventHandle");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", seh_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"label", seh_label as *const c_void, c"@16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &SHARED_EVENT_HANDLE_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmSharedEvent ----

pub struct SharedEventState {
    pub handle: *mut Xm2vSharedEvent,
}

static XCM_SHARED_EVENT_CLASS: OnceLock<usize> = OnceLock::new();
static SHARED_EVENT_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_shared_event_class() -> *const AnyClass {
    *XCM_SHARED_EVENT_CLASS.get_or_init(|| register_shared_event() as usize) as *const AnyClass
}

pub unsafe fn xcm_shared_event_state(obj: *mut AnyObject) -> Option<&'static SharedEventState> {
    get_state::<SharedEventState>(obj, &SHARED_EVENT_IVAR_OFF)
}

pub unsafe fn new_xcm_shared_event(handle: *mut Xm2vSharedEvent) -> StrongObj {
    alloc_init_with_state(
        xcm_shared_event_class(),
        &SHARED_EVENT_IVAR_OFF,
        SharedEventState { handle },
    )
}

struct SharedEventNotifyJob {
    event: StrongObj,
    queue: StrongObj,
    block: OwnedBlock,
}

unsafe extern "C" fn shared_event_notified(ctx: *mut c_void, value: u64) {
    if ctx.is_null() {
        return;
    }
    let job = Box::from_raw(ctx as *mut SharedEventNotifyJob);
    let q = job.queue.as_ptr();
    dispatch_async_closure(q, move || {
        unsafe { job.block.invoke_shared_event(job.event.as_ptr(), value) };
    });
}

unsafe extern "C" fn se_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<SharedEventState>(this, &SHARED_EVENT_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_shared_event_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn se_device(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn se_signaled_value(this: *mut AnyObject, _cmd: Sel) -> u64 {
    xcm_shared_event_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_shared_event_signaled_value(st.handle))
        .unwrap_or(0)
}
unsafe extern "C" fn se_set_signaled_value(this: *mut AnyObject, _cmd: Sel, value: u64) {
    if let Some(st) = xcm_shared_event_state(this) {
        if !st.handle.is_null() {
            xm2v_shared_event_set_signaled_value(st.handle, value);
        }
    }
}
unsafe extern "C" fn se_wait_until(this: *mut AnyObject, _cmd: Sel, value: u64, milliseconds: u64) -> Bool {
    let ok = xcm_shared_event_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_shared_event_wait_until(st.handle, value, milliseconds))
        .unwrap_or(false);
    Bool::new(ok)
}
unsafe extern "C" fn se_notify_listener(
    this: *mut AnyObject,
    _cmd: Sel,
    listener: *mut AnyObject,
    value: u64,
    block: *const c_void,
) {
    let Some(st) = xcm_shared_event_state(this) else {
        return;
    };
    if st.handle.is_null() || block.is_null() {
        return;
    }
    let mut queue: *mut AnyObject = if listener.is_null() {
        ptr::null_mut()
    } else {
        msg_send![listener, dispatchQueue]
    };
    if queue.is_null() {
        queue = dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0);
    }
    let job = Box::new(SharedEventNotifyJob {
        event: StrongObj::retain(this),
        queue: StrongObj::retain(queue),
        block: OwnedBlock::copy_from(block),
    });
    let ctx = Box::into_raw(job) as *mut c_void;
    if !xm2v_shared_event_notify(st.handle, value, Some(shared_event_notified), ctx) {
        drop(Box::from_raw(ctx as *mut SharedEventNotifyJob));
        os_log_error(&format!(
            "XnuCpuMetal: shared event notifyListener failed: {}",
            last_m2v_error()
        ));
    }
}
unsafe extern "C" fn se_new_handle(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let Some(st) = xcm_shared_event_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let h = xm2v_shared_event_new_handle(st.handle);
    if h.is_null() {
        return ptr::null_mut();
    }
    let label: *mut AnyObject = msg_send![this, label];
    new_xcm_shared_event_handle(h, label).into_raw_owned()
}

fn register_shared_event() -> *const AnyClass {
    let _ = xcm_shared_event_handle_class();
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmSharedEvent".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmSharedEvent");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", se_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", se_device as *const c_void, c"@16@0:8");
        add_method(cls, c"signaledValue", se_signaled_value as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"setSignaledValue:",
            se_set_signaled_value as *const c_void,
            c"v24@0:8Q16",
        );
        add_method(
            cls,
            c"waitUntilSignaledValue:timeoutMS:",
            se_wait_until as *const c_void,
            c"B32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"notifyListener:atValue:block:",
            se_notify_listener as *const c_void,
            c"v40@0:8@16Q24@?32",
        );
        add_method(cls, c"newSharedEventHandle", se_new_handle as *const c_void, c"@16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &SHARED_EVENT_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmFence ----

pub struct FenceState {
    pub handle: *mut Xm2vFence,
    pub device: StrongObj,
}

static XCM_FENCE_CLASS: OnceLock<usize> = OnceLock::new();
static FENCE_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_fence_class() -> *const AnyClass {
    *XCM_FENCE_CLASS.get_or_init(|| register_fence() as usize) as *const AnyClass
}

pub unsafe fn xcm_fence_state(obj: *mut AnyObject) -> Option<&'static FenceState> {
    get_state::<FenceState>(obj, &FENCE_IVAR_OFF)
}

pub unsafe fn new_xcm_fence(handle: *mut Xm2vFence, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_fence_class(),
        &FENCE_IVAR_OFF,
        FenceState {
            handle,
            device: StrongObj::retain(device),
        },
    )
}

unsafe extern "C" fn fence_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<FenceState>(this, &FENCE_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_fence_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn fence_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_fence_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}

fn register_fence() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmFence".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmFence");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", fence_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", fence_device as *const c_void, c"@16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &FENCE_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmHeap ----

pub struct HeapState {
    pub device: StrongObj,
    pub size: usize,
    pub storage_mode: usize,
    pub cpu_cache_mode: usize,
    pub hazard_tracking_mode: usize,
    pub heap_type: isize,
    pub purgeable: usize,
}

static XCM_HEAP_CLASS: OnceLock<usize> = OnceLock::new();
static HEAP_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_heap_class() -> *const AnyClass {
    *XCM_HEAP_CLASS.get_or_init(|| register_heap() as usize) as *const AnyClass
}

pub unsafe fn new_xcm_heap(device: *mut AnyObject, desc: *mut AnyObject) -> StrongObj {
    let size: usize = msg_send![desc, size];
    let storage_mode: usize = msg_send![desc, storageMode];
    let cpu_cache_mode: usize = msg_send![desc, cpuCacheMode];
    let hazard_tracking_mode: usize = msg_send![desc, hazardTrackingMode];
    let heap_type: isize = msg_send![desc, type];
    alloc_init_with_state(
        xcm_heap_class(),
        &HEAP_IVAR_OFF,
        HeapState {
            device: StrongObj::retain(device),
            size,
            storage_mode,
            cpu_cache_mode,
            hazard_tracking_mode,
            heap_type,
            purgeable: MTL_PURGEABLE_STATE_NON_VOLATILE,
        },
    )
}

unsafe extern "C" fn heap_dealloc(this: *mut AnyObject, _cmd: Sel) {
    let _ = take_state::<HeapState>(this, &HEAP_IVAR_OFF);
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn heap_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn heap_size(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.size)
        .unwrap_or(0)
}
unsafe extern "C" fn heap_zero(_this: *mut AnyObject, _cmd: Sel) -> usize {
    0
}
unsafe extern "C" fn heap_storage_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.storage_mode)
        .unwrap_or(0)
}
unsafe extern "C" fn heap_cpu_cache_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.cpu_cache_mode)
        .unwrap_or(0)
}
unsafe extern "C" fn heap_hazard_mode(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.hazard_tracking_mode)
        .unwrap_or(0)
}
unsafe extern "C" fn heap_resource_options(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| {
            (st.storage_mode << MTL_RESOURCE_STORAGE_MODE_SHIFT)
                | (st.cpu_cache_mode << MTL_RESOURCE_CPU_CACHE_MODE_SHIFT)
                | (st.hazard_tracking_mode << MTL_RESOURCE_HAZARD_TRACKING_MODE_SHIFT)
        })
        .unwrap_or(0)
}
unsafe extern "C" fn heap_type(this: *mut AnyObject, _cmd: Sel) -> isize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.heap_type)
        .unwrap_or(0)
}
unsafe extern "C" fn heap_max_avail(this: *mut AnyObject, _cmd: Sel, _align: usize) -> usize {
    get_state::<HeapState>(this, &HEAP_IVAR_OFF)
        .map(|st| st.size)
        .unwrap_or(0)
}
unsafe extern "C" fn heap_set_purgeable(this: *mut AnyObject, _cmd: Sel, state: usize) -> usize {
    let Some(st) = get_state_mut::<HeapState>(this, &HEAP_IVAR_OFF) else {
        return MTL_PURGEABLE_STATE_NON_VOLATILE;
    };
    let prev = st.purgeable;
    if state != MTL_PURGEABLE_STATE_KEEP_CURRENT {
        st.purgeable = state;
    }
    prev
}
unsafe extern "C" fn heap_new_buffer(this: *mut AnyObject, _cmd: Sel, length: usize, options: usize) -> *mut AnyObject {
    let Some(st) = get_state::<HeapState>(this, &HEAP_IVAR_OFF) else {
        return ptr::null_mut();
    };
    msg_send![st.device.as_ptr(), newBufferWithLength: length, options: options]
}
unsafe extern "C" fn heap_new_buffer_offset(
    this: *mut AnyObject,
    cmd: Sel,
    length: usize,
    options: usize,
    _offset: usize,
) -> *mut AnyObject {
    heap_new_buffer(this, cmd, length, options)
}
unsafe extern "C" fn heap_new_texture(this: *mut AnyObject, _cmd: Sel, desc: *mut AnyObject) -> *mut AnyObject {
    let Some(st) = get_state::<HeapState>(this, &HEAP_IVAR_OFF) else {
        return ptr::null_mut();
    };
    msg_send![st.device.as_ptr(), newTextureWithDescriptor: desc]
}
unsafe extern "C" fn heap_new_texture_offset(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    _offset: usize,
) -> *mut AnyObject {
    heap_new_texture(this, cmd, desc)
}

fn register_heap() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmHeap".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmHeap");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", heap_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", heap_device as *const c_void, c"@16@0:8");
        add_method(cls, c"size", heap_size as *const c_void, c"Q16@0:8");
        add_method(cls, c"usedSize", heap_zero as *const c_void, c"Q16@0:8");
        add_method(cls, c"currentAllocatedSize", heap_size as *const c_void, c"Q16@0:8");
        add_method(cls, c"storageMode", heap_storage_mode as *const c_void, c"Q16@0:8");
        add_method(cls, c"cpuCacheMode", heap_cpu_cache_mode as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"hazardTrackingMode",
            heap_hazard_mode as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"resourceOptions",
            heap_resource_options as *const c_void,
            c"Q16@0:8",
        );
        add_method(cls, c"type", heap_type as *const c_void, c"q16@0:8");
        add_method(cls, c"protectionOptions", heap_zero as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"maxAvailableSizeWithAlignment:",
            heap_max_avail as *const c_void,
            c"Q24@0:8Q16",
        );
        add_method(
            cls,
            c"setPurgeableState:",
            heap_set_purgeable as *const c_void,
            c"Q24@0:8Q16",
        );
        add_method(
            cls,
            c"newBufferWithLength:options:",
            heap_new_buffer as *const c_void,
            c"@32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"newBufferWithLength:options:offset:",
            heap_new_buffer_offset as *const c_void,
            c"@40@0:8Q16Q24Q32",
        );
        add_method(
            cls,
            c"newTextureWithDescriptor:",
            heap_new_texture as *const c_void,
            c"@24@0:8@16",
        );
        add_method(
            cls,
            c"newTextureWithDescriptor:offset:",
            heap_new_texture_offset as *const c_void,
            c"@32@0:8@16Q24",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &HEAP_IVAR_OFF);
        cls as *const AnyClass
    }
}
