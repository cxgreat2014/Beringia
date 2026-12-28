// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmCommandBuffer` (async completion, superseded IOSurface copy flushing, uncommitted display 2
//! canvas cleanup, handler dispatch, and hang resource parking) and `XcmQueue`.
use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};

use crate::buffer::{buffer_sync_from_fallback, xcm_buffer_class};
use crate::encoders::{
    new_xcm_blit_encoder, new_xcm_compute_encoder, new_xcm_render_encoder, xcm_render_encoder_state_mut,
};
use crate::m2v::{
    xm2v_blit_encoder_new, xm2v_command_buffer_commit, xm2v_command_buffer_encode_signal_event,
    xm2v_command_buffer_encode_signal_event_scheduled, xm2v_command_buffer_encode_signal_shared_event,
    xm2v_command_buffer_encode_signal_shared_event_scheduled, xm2v_command_buffer_encode_wait_event,
    xm2v_command_buffer_encode_wait_shared_event, xm2v_command_buffer_error, xm2v_command_buffer_new,
    xm2v_command_buffer_release, xm2v_command_buffer_status, xm2v_command_buffer_wait_until_completed,
    xm2v_compute_encoder_new, xm2v_queue_release, xm2v_render_encoder_new, Xm2vCommandBuffer, Xm2vQueue,
    Xm2vRenderPassDesc,
};
use crate::mtl_types::{
    _dispatch_queue_attr_concurrent, add_method, add_state_ivar, alloc_init_with_state, dispatch_after_closure,
    dispatch_async_closure, dispatch_get_global_queue, dispatch_group_create, dispatch_group_enter,
    dispatch_group_leave, dispatch_group_wait, dispatch_queue_create, get_state, get_state_mut, is_kind_of_class,
    objc_allocateClassPair, objc_registerClassPair, rdtsc, record_ivar_offset, super_dealloc, take_state, xcm_error,
    DispatchQueue, IOSurfaceGetAllocSize, IOSurfaceGetBytesPerRow, IOSurfaceGetHeight, IOSurfaceGetID,
    IOSurfaceGetPixelFormat, IOSurfaceGetSeed, IOSurfaceGetWidth, IOSurfaceLock, IOSurfaceUnlock, MTLClearColor,
    MTLCommandBufferErrorDomain, ObjCSync, OwnedBlock, StrongObj, WeakObj, DISPATCH_TIME_FOREVER, K_IORETURN_SUCCESS,
    MTL_COMMAND_BUFFER_ERROR_INTERNAL, MTL_COMMAND_BUFFER_STATUS_ERROR, MTL_LOAD_ACTION_CLEAR, MTL_LOAD_ACTION_LOAD,
    MTL_STORE_ACTION_DONT_CARE,
};
use crate::object::xcm_object_class;
use crate::oslog::{
    flush_trace_on, last_m2v_error, os_log_error, perf_elapsed, perf_record, perf_start, trace_on,
    window_label_trace_on,
};
use crate::perf::PerfKind;
use crate::sync::{xcm_event_class, xcm_event_state, xcm_shared_event_class, xcm_shared_event_state};
use crate::texture::{
    present_v2_active, texture_is_coredisplay_surface, texture_is_display2_canvas, texture_note_display2_frame,
    texture_sync_for_render_load, texture_sync_to_iosurface_unless_superseded, xcm_iosurface_plane_layout,
    xcm_later_writer_copies, xcm_record_iosurface_writer, xcm_surface_sync_state, xcm_surface_sync_state_mut,
    xcm_texture_class, xcm_texture_state,
};

type FusedWaitDisplayFn =
    unsafe extern "C" fn(*mut Xm2vCommandBuffer, *const crate::m2v::Xm2vTexture, u32, u64, u32, u32, u32, u32) -> bool;

fn fused_wait_display_fn() -> Option<FusedWaitDisplayFn> {
    static FN: OnceLock<Option<FusedWaitDisplayFn>> = OnceLock::new();
    *FN.get_or_init(|| unsafe {
        let p = libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_wait_and_display_register".as_ptr());
        if p.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*mut c_void, FusedWaitDisplayFn>(p))
        }
    })
}

static NEXT_CB_SEQ: AtomicU64 = AtomicU64::new(1);

// ======================== XcmCommandBuffer ========================

pub struct CommandBufferState {
    pub handle: *mut Xm2vCommandBuffer,
    pub device: StrongObj,
    pub queue: StrongObj,
    pub scheduled_handlers: Vec<OwnedBlock>,
    pub completed_handlers: Vec<OwnedBlock>,
    pub dirty_iosurface_textures: Vec<StrongObj>,
    pub skipped_iosurface_textures: Vec<WeakObj>,
    pub retained_resources: Vec<StrongObj>,
    pub handlers_group: StrongObj,
    pub handlers_thread: Option<libc::pthread_t>,
    pub committed: AtomicBool,
    pub handlers_fired: bool,
    pub iosurface_flushed: bool,
    pub iosurface_flush_done: AtomicBool,
    pub retained_released: bool,
    pub had_handlers: bool,
    pub had_shared_event: bool,
    pub cb_seq: u64,
    pub protection_options: usize,
}

static XCM_CMD_BUF_CLASS: OnceLock<usize> = OnceLock::new();
static CMD_BUF_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);
static PARKED_RESOURCES: OnceLock<Mutex<Vec<StrongObj>>> = OnceLock::new();
static WAIT_QUEUE: OnceLock<usize> = OnceLock::new();

fn wait_queue() -> DispatchQueue {
    *WAIT_QUEUE.get_or_init(|| unsafe {
        dispatch_queue_create(c"xcm.cb.wait".as_ptr(), &_dispatch_queue_attr_concurrent) as usize
    }) as DispatchQueue
}

pub fn xcm_command_buffer_class() -> *const AnyClass {
    *XCM_CMD_BUF_CLASS.get_or_init(|| register_command_buffer() as usize) as *const AnyClass
}

pub unsafe fn xcm_command_buffer_state(obj: *mut AnyObject) -> Option<&'static CommandBufferState> {
    get_state::<CommandBufferState>(obj, &CMD_BUF_IVAR_OFF)
}

pub unsafe fn xcm_command_buffer_state_mut(obj: *mut AnyObject) -> Option<&'static mut CommandBufferState> {
    get_state_mut::<CommandBufferState>(obj, &CMD_BUF_IVAR_OFF)
}

pub unsafe fn new_xcm_command_buffer(
    handle: *mut Xm2vCommandBuffer,
    device: *mut AnyObject,
    queue: *mut AnyObject,
) -> StrongObj {
    let state = CommandBufferState {
        handle,
        device: StrongObj::retain(device),
        queue: StrongObj::retain(queue),
        scheduled_handlers: Vec::new(),
        completed_handlers: Vec::new(),
        dirty_iosurface_textures: Vec::new(),
        skipped_iosurface_textures: Vec::new(),
        retained_resources: Vec::new(),
        handlers_group: StrongObj::from_owned(dispatch_group_create()),
        handlers_thread: None,
        committed: AtomicBool::new(false),
        handlers_fired: false,
        iosurface_flushed: false,
        iosurface_flush_done: AtomicBool::new(false),
        retained_released: false,
        had_handlers: false,
        had_shared_event: false,
        cb_seq: NEXT_CB_SEQ.fetch_add(1, Ordering::Relaxed),
        protection_options: 0,
    };
    alloc_init_with_state(xcm_command_buffer_class(), &CMD_BUF_IVAR_OFF, state)
}

pub unsafe fn cmd_buf_retain_resource(cb: *mut AnyObject, obj: *mut AnyObject) {
    if cb.is_null() || obj.is_null() {
        return;
    }
    let _lock = ObjCSync::lock(cb);
    if let Some(st) = xcm_command_buffer_state_mut(cb) {
        if !st.retained_released {
            st.retained_resources.push(StrongObj::retain(obj));
        }
    }
}

pub unsafe fn cmd_buf_mark_dirty_iosurface(cb: *mut AnyObject, tex: *mut AnyObject) {
    if cb.is_null() || tex.is_null() {
        return;
    }
    let Some(tst) = xcm_texture_state(tex) else {
        return;
    };
    if tst.iosurface.is_null() {
        return;
    }
    let mut added = false;
    {
        let _lock = ObjCSync::lock(cb);
        if let Some(st) = xcm_command_buffer_state_mut(cb) {
            if !st.iosurface_flushed && !st.dirty_iosurface_textures.iter().any(|t| t.as_ptr() == tex) {
                st.dirty_iosurface_textures.push(StrongObj::retain(tex));
                added = true;
            }
        }
    }
    if let Some(sync_st) = xcm_surface_sync_state(tst.sync.as_ptr()) {
        let _ = sync_st
            .composed_at
            .compare_exchange(0, rdtsc(), Ordering::SeqCst, Ordering::SeqCst);
    }
    if added {
        xcm_record_iosurface_writer(tst.iosurface, cb, tst.sync.as_ptr());
    }
}

unsafe fn cmd_buf_flush_iosurfaces_once(this: *mut AnyObject, may_skip: bool) {
    let perf = perf_start();
    {
        let _lock = ObjCSync::lock(this);
        let Some(st) = xcm_command_buffer_state_mut(this) else {
            return;
        };
        if !may_skip {
            let skipped = std::mem::take(&mut st.skipped_iosurface_textures);
            for w in skipped {
                let tex = w.load_strong();
                if !tex.is_null() {
                    texture_sync_to_iosurface_unless_superseded(tex.as_ptr(), false);
                }
            }
        }
        if st.iosurface_flushed {
            return;
        }
        st.iosurface_flushed = true;
        let had_handlers = st.had_handlers;
        let had_shared_event = st.had_shared_event;
        let this_cb_seq = st.cb_seq;
        let dirty = std::mem::take(&mut st.dirty_iosurface_textures);
        for tex in dirty {
            if flush_trace_on() {
                let (sid, sz, w, h) = xcm_texture_state(tex.as_ptr())
                    .filter(|t| !t.iosurface.is_null())
                    .map(|t| {
                        (
                            IOSurfaceGetID(t.iosurface),
                            IOSurfaceGetAllocSize(t.iosurface),
                            t.width,
                            t.height,
                        )
                    })
                    .unwrap_or((0, 0, 0, 0));
                let lbl_obj: *mut AnyObject = msg_send![tex.as_ptr(), label];
                let lbl = crate::mtl_types::ns_utf8(lbl_obj).unwrap_or_default();
                os_log_error(&format!(
                    "XCM FLUSH cb=0x{:x} sid=0x{sid:x} {w}x{h} bytes={sz} skip={} lbl={lbl}",
                    this as usize, may_skip as u8
                ));
            }
            let mut skip_flush = false;
            if may_skip {
                let is_d2 = texture_is_display2_canvas(tex.as_ptr());
                let is_cd = texture_is_coredisplay_surface(tex.as_ptr());
                if let Some(tst) = xcm_texture_state(tex.as_ptr()) {
                    if let Some(sync_st) = xcm_surface_sync_state(tst.sync.as_ptr()) {
                        // 1. A later command buffer on the same remote texture already supersedes these pixels.
                        //    Display 2 canvases always defer CB1 -> CB2 (even when MTLSharedEvent is encoded on the
                        //    compositor CB) and never skip twice in a row to prevent starving frames.
                        let later_exists = xcm_later_writer_copies(tst.iosurface, this, tst.sync.as_ptr());
                        let allow_later = if is_d2 {
                            later_exists && !sync_st.left_to_later.swap(true, Ordering::SeqCst)
                        } else {
                            !had_shared_event && !had_handlers && later_exists
                        };
                        if allow_later {
                            sync_st.left_to_later.store(true, Ordering::SeqCst);
                            st.skipped_iosurface_textures.push(WeakObj::new(tex.as_ptr()));
                            skip_flush = true;
                        } else if !had_shared_event
                            && (sync_st.gpu_consumed_seq.load(Ordering::Acquire) == this_cb_seq
                                || sync_st.ever_gpu_consumed.load(Ordering::Acquire))
                        {
                            // 2. This surface is consumed on the GPU by a later pass in this process
                            //    (writer_same): skip async readback for Display 1 compositor back-buffers under
                            //    beringia_present=2 and for private staging surfaces not in use externally.
                            let safe_intermediate = (is_cd && !is_d2 && present_v2_active())
                                || (!is_cd
                                    && !tst.iosurface.is_null()
                                    && !crate::mtl_types::IOSurfaceIsInUse(tst.iosurface));
                            if safe_intermediate {
                                st.skipped_iosurface_textures.push(WeakObj::new(tex.as_ptr()));
                                skip_flush = true;
                            }
                        }
                    }
                }
            }
            if skip_flush {
                continue;
            }
            if !texture_sync_to_iosurface_unless_superseded(tex.as_ptr(), may_skip) {
                st.skipped_iosurface_textures.push(WeakObj::new(tex.as_ptr()));
            }
        }
        st.iosurface_flush_done.store(true, Ordering::SeqCst);
    }
    perf_record(PerfKind::FlushIosurfaces, perf_elapsed(perf));
}

unsafe fn cmd_buf_fire_handlers_once(this: *mut AnyObject) {
    let mut sched = Vec::new();
    let mut comp = Vec::new();
    let mut should_run = false;
    let group;
    {
        let _lock = ObjCSync::lock(this);
        let Some(st) = xcm_command_buffer_state_mut(this) else {
            return;
        };
        group = st.handlers_group.as_ptr();
        if !st.handlers_fired {
            st.handlers_fired = true;
            sched = std::mem::take(&mut st.scheduled_handlers);
            comp = std::mem::take(&mut st.completed_handlers);
            if !sched.is_empty() || !comp.is_empty() {
                should_run = true;
                st.handlers_thread = Some(libc::pthread_self());
                dispatch_group_enter(group);
            }
        }
    }
    if should_run {
        for h in &sched {
            h.invoke_1(this);
        }
        for h in &comp {
            h.invoke_1(this);
        }
        {
            let _lock = ObjCSync::lock(this);
            if let Some(st) = xcm_command_buffer_state_mut(this) {
                st.handlers_thread = None;
            }
        }
        dispatch_group_leave(group);
    } else {
        let is_same_thread = {
            let _lock = ObjCSync::lock(this);
            xcm_command_buffer_state(this)
                .and_then(|st| st.handlers_thread)
                .is_some_and(|t| libc::pthread_equal(t, libc::pthread_self()) != 0)
        };
        if !is_same_thread && !group.is_null() {
            dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
        }
    }
}

unsafe fn cmd_buf_release_retained_once(this: *mut AnyObject) {
    let to_release;
    let handle;
    {
        let _lock = ObjCSync::lock(this);
        let Some(st) = xcm_command_buffer_state_mut(this) else {
            return;
        };
        if st.retained_released {
            return;
        }
        st.retained_released = true;
        to_release = std::mem::take(&mut st.retained_resources);
        handle = st.handle;
    }
    if !to_release.is_empty()
        && !handle.is_null()
        && xm2v_command_buffer_status(handle) as usize == MTL_COMMAND_BUFFER_STATUS_ERROR
    {
        let mut ebuf = [0u8; 256];
        if xm2v_command_buffer_error(handle, ebuf.as_mut_ptr() as *mut c_char, ebuf.len()) > 0 {
            let msg = CStr::from_ptr(ebuf.as_ptr() as *const c_char).to_string_lossy();
            if msg.contains("GpuHang") || msg.contains("DeviceLost") {
                PARKED_RESOURCES
                    .get_or_init(|| Mutex::new(Vec::new()))
                    .lock()
                    .unwrap()
                    .extend(to_release);
                return;
            }
        }
    }
    drop(to_release);
}

unsafe extern "C" fn cb_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<CommandBufferState>(this, &CMD_BUF_IVAR_OFF) {
        if !st.iosurface_flushed {
            for tex in &st.dirty_iosurface_textures {
                if let Some(tst) = xcm_texture_state(tex.as_ptr()) {
                    if let Some(sync_st) = xcm_surface_sync_state(tst.sync.as_ptr()) {
                        if sync_st.left_to_later.load(Ordering::SeqCst) {
                            texture_sync_to_iosurface_unless_superseded(tex.as_ptr(), false);
                        }
                    }
                }
            }
        }
        if !st.handle.is_null() {
            xm2v_command_buffer_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn cb_retain_resource(this: *mut AnyObject, _cmd: Sel, obj: *mut AnyObject) {
    cmd_buf_retain_resource(this, obj);
}
unsafe extern "C" fn cb_mark_dirty(this: *mut AnyObject, _cmd: Sel, tex: *mut AnyObject) {
    cmd_buf_mark_dirty_iosurface(this, tex);
}
unsafe extern "C" fn cb_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_command_buffer_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn cb_queue(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_command_buffer_state(this)
        .map(|st| st.queue.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn cb_retained_references(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::YES
}
unsafe extern "C" fn cb_protection_options(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_command_buffer_state(this)
        .map(|st| st.protection_options)
        .unwrap_or(0)
}
unsafe extern "C" fn cb_set_protection_options(this: *mut AnyObject, _cmd: Sel, opts: usize) {
    if let Some(st) = xcm_command_buffer_state_mut(this) {
        st.protection_options = opts;
    }
}
unsafe extern "C" fn cb_zero_time(_this: *mut AnyObject, _cmd: Sel) -> f64 {
    0.0
}
unsafe extern "C" fn cb_status(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_command_buffer_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_command_buffer_status(st.handle) as usize)
        .unwrap_or(MTL_COMMAND_BUFFER_STATUS_ERROR)
}
unsafe extern "C" fn cb_error(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    if cb_status(this, objc2::sel!(status)) == MTL_COMMAND_BUFFER_STATUS_ERROR {
        if let Some(st) = xcm_command_buffer_state(this) {
            if !st.handle.is_null() {
                let mut buf = [0u8; 512];
                if xm2v_command_buffer_error(st.handle, buf.as_mut_ptr() as *mut c_char, buf.len()) > 0 {
                    let msg = CStr::from_ptr(buf.as_ptr() as *const c_char)
                        .to_string_lossy()
                        .into_owned();
                    os_log_error(&format!("XnuCpuMetal: command buffer error (cb={this:p}): {msg}"));
                    return xcm_error(MTLCommandBufferErrorDomain, MTL_COMMAND_BUFFER_ERROR_INTERNAL, &msg);
                }
            }
        }
        return xcm_error(
            MTLCommandBufferErrorDomain,
            MTL_COMMAND_BUFFER_ERROR_INTERNAL,
            "Command buffer failed",
        );
    }
    ptr::null_mut()
}
unsafe extern "C" fn cb_enqueue(_this: *mut AnyObject, _cmd: Sel) {}
unsafe extern "C" fn cb_add_scheduled_handler(this: *mut AnyObject, _cmd: Sel, block: *const c_void) {
    if block.is_null() {
        return;
    }
    let _lock = ObjCSync::lock(this);
    if let Some(st) = xcm_command_buffer_state_mut(this) {
        if !st.handlers_fired {
            st.scheduled_handlers.push(OwnedBlock::copy_from(block));
        }
    }
}
unsafe extern "C" fn cb_add_completed_handler(this: *mut AnyObject, _cmd: Sel, block: *const c_void) {
    if block.is_null() {
        return;
    }
    let _lock = ObjCSync::lock(this);
    if let Some(st) = xcm_command_buffer_state_mut(this) {
        if !st.handlers_fired {
            st.completed_handlers.push(OwnedBlock::copy_from(block));
        }
    }
}
unsafe extern "C" fn cb_flush_iosurfaces_once(this: *mut AnyObject, _cmd: Sel, may_skip: Bool) {
    cmd_buf_flush_iosurfaces_once(this, may_skip.as_bool());
}
unsafe extern "C" fn cb_xcm_committed(this: *mut AnyObject, _cmd: Sel) -> Bool {
    let v = xcm_command_buffer_state(this)
        .map(|st| st.committed.load(Ordering::SeqCst))
        .unwrap_or(false);
    Bool::new(v)
}
unsafe extern "C" fn cb_xcm_flush_done(this: *mut AnyObject, _cmd: Sel) -> Bool {
    let v = xcm_command_buffer_state(this)
        .map(|st| st.iosurface_flush_done.load(Ordering::SeqCst))
        .unwrap_or(false);
    Bool::new(v)
}
unsafe extern "C" fn cb_fire_handlers_once(this: *mut AnyObject, _cmd: Sel) {
    cmd_buf_fire_handlers_once(this);
}
unsafe extern "C" fn cb_release_retained_once(this: *mut AnyObject, _cmd: Sel) {
    cmd_buf_release_retained_once(this);
}

unsafe extern "C" fn cb_commit(this: *mut AnyObject, _cmd: Sel) {
    let (needs_wait, defer_to_utility, n_sched, n_comp, n_dirty, n_ret, ret_snapshot, handle) = {
        let _lock = ObjCSync::lock(this);
        let Some(st) = xcm_command_buffer_state_mut(this) else {
            return;
        };
        if st.committed.swap(true, Ordering::SeqCst) {
            return;
        }
        if crate::device::G_LAVAPIPE_EXITING.load(Ordering::Acquire) {
            drop(_lock);
            cmd_buf_fire_handlers_once(this);
            cmd_buf_release_retained_once(this);
            return;
        }
        let n_sched = st.scheduled_handlers.len();
        let n_comp = st.completed_handlers.len();
        if n_sched > 0 || n_comp > 0 {
            st.had_handlers = true;
        }
        let n_dirty = st.dirty_iosurface_textures.len();
        let n_ret = st.retained_resources.len();
        let snap = if n_ret > 0 {
            st.retained_resources.clone()
        } else {
            Vec::new()
        };
        let defer_to_utility = n_sched == 0
            && n_comp == 0
            && !st.had_shared_event
            && n_dirty == 1
            && present_v2_active()
            && texture_is_coredisplay_surface(st.dirty_iosurface_textures[0].as_ptr())
            && !texture_is_display2_canvas(st.dirty_iosurface_textures[0].as_ptr());
        let needs_wait = n_sched > 0 || n_comp > 0 || n_dirty > 0 || n_ret > 0;
        (
            needs_wait,
            defer_to_utility,
            n_sched,
            n_comp,
            n_dirty,
            n_ret,
            snap,
            st.handle,
        )
    };

    for res in &ret_snapshot {
        if is_kind_of_class(res.as_ptr(), xcm_buffer_class()) {
            buffer_sync_from_fallback(res.as_ptr());
        } else if is_kind_of_class(res.as_ptr(), xcm_texture_class()) {
            if let Some(tst) = xcm_texture_state(res.as_ptr()) {
                if !tst.buffer.is_null() {
                    buffer_sync_from_fallback(tst.buffer.as_ptr());
                }
            }
        }
    }
    if trace_on() {
        eprintln!("XCM commit cb={this:p} sched={n_sched} comp={n_comp} dirty={n_dirty} ret={n_ret}");
    }
    if !handle.is_null() && !xm2v_command_buffer_commit(handle) {
        eprintln!("XCM commit FAILED cb={this:p} err={}", last_m2v_error());
    }
    if needs_wait {
        let cb_ref = StrongObj::retain(this);
        let handle_addr = handle as usize;
        // Bare CoreDisplay Display 1 CBs are normally waited on immediately by RunFullDisplayPipe
        // via fused wait+display_register; defer the fallback async waiter by 1 ms on UTILITY QoS
        // so the caller's USER_INTERACTIVE waitUntilCompleted reliably wins the 1-round-trip path
        // while any non-waited CB is still flushed promptly.
        let run_waiter = move || {
            let h = handle_addr as *mut Xm2vCommandBuffer;
            if !h.is_null() {
                let perf = perf_start();
                let wok = xm2v_command_buffer_wait_until_completed(h, 0);
                perf_record(PerfKind::WaitAsync, perf_elapsed(perf));
                let st_code = xm2v_command_buffer_status(h);
                if !wok || trace_on() {
                    let mut ebuf = [0u8; 256];
                    if !wok {
                        xm2v_command_buffer_error(h, ebuf.as_mut_ptr() as *mut c_char, ebuf.len());
                    }
                    let err_msg = if ebuf[0] != 0 {
                        CStr::from_ptr(ebuf.as_ptr() as *const c_char)
                            .to_string_lossy()
                            .into_owned()
                    } else if wok {
                        "ok".to_string()
                    } else {
                        last_m2v_error()
                    };
                    eprintln!(
                        "XCM cb-done cb={:p} wok={} status={st_code} err={err_msg}",
                        cb_ref.as_ptr(),
                        wok as i32
                    );
                }
            }
            cmd_buf_flush_iosurfaces_once(cb_ref.as_ptr(), true);
            cmd_buf_fire_handlers_once(cb_ref.as_ptr());
            cmd_buf_release_retained_once(cb_ref.as_ptr());
        };
        if defer_to_utility {
            dispatch_after_closure(1_000_000, dispatch_get_global_queue(0x11, 0), run_waiter);
        } else {
            dispatch_async_closure(wait_queue(), run_waiter);
        }
    }
}

unsafe extern "C" fn cb_commit_and_wait(this: *mut AnyObject, cmd: Sel) {
    cb_commit(this, cmd);
}
unsafe extern "C" fn cb_wait_until_scheduled(this: *mut AnyObject, cmd: Sel) {
    cb_wait_until_completed(this, cmd);
}
unsafe extern "C" fn cb_wait_until_completed(this: *mut AnyObject, _cmd: Sel) {
    // Fast path (Task 7 Step 2): for a single CoreDisplay BGRA surface under beringia_present=2,
    // collapse wait_until_completed + mode-3 register-only display_readback into one RPC round-trip.
    if present_v2_active() {
        if let Some(fused_fn) = fused_wait_display_fn() {
            let candidate = {
                let _lock = ObjCSync::lock(this);
                xcm_command_buffer_state(this).and_then(|st| {
                    if !st.handle.is_null() && !st.iosurface_flushed && st.dirty_iosurface_textures.len() == 1 {
                        let tex = st.dirty_iosurface_textures[0].as_ptr();
                        if texture_is_coredisplay_surface(tex) {
                            Some((st.handle, StrongObj::retain(tex)))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
            };
            if let Some((cb_handle, tex)) = candidate {
                if let Some(tst) = xcm_texture_state(tex.as_ptr()) {
                    let sid = IOSurfaceGetID(tst.iosurface);
                    let pf = IOSurfaceGetPixelFormat(tst.iosurface);
                    let w = IOSurfaceGetWidth(tst.iosurface) as u32;
                    let h = IOSurfaceGetHeight(tst.iosurface) as u32;
                    let surface_bpr = IOSurfaceGetBytesPerRow(tst.iosurface);
                    if sid != 0
                        && pf == 0x4247_5241
                        && w as usize == tst.width
                        && h as usize == tst.height
                        && w > 0
                        && h > 0
                        && surface_bpr <= u32::MAX as usize
                        && xcm_iosurface_plane_layout(tst.iosurface, 0, tst.width, tst.height, tst.pixel_format)
                            .is_some_and(|(_, bpr)| bpr == surface_bpr)
                    {
                        let reg_seed = IOSurfaceGetSeed(tst.iosurface);
                        let perf = perf_start();
                        let ok = fused_fn(
                            cb_handle,
                            tst.handle,
                            sid,
                            reg_seed as u64,
                            w,
                            h,
                            pf,
                            surface_bpr as u32,
                        );
                        if ok {
                            perf_record(PerfKind::WaitExplicit, perf_elapsed(perf));
                            let is_d2 = texture_is_display2_canvas(tex.as_ptr());
                            let mut defer_d2_note = false;
                            let mut composed = 0u64;
                            if !tst.sync.is_null() {
                                let _sl = ObjCSync::lock(tst.sync.as_ptr());
                                if IOSurfaceLock(tst.iosurface, 0, ptr::null_mut()) == K_IORETURN_SUCCESS {
                                    IOSurfaceUnlock(tst.iosurface, 0, ptr::null_mut());
                                }
                                if let Some(sync_st) = xcm_surface_sync_state_mut(tst.sync.as_ptr()) {
                                    // If a later CB is already rendering into this Display 2 canvas (CB1 -> CB2),
                                    // preserve `composed_at` and let CB2 publish the complete frame instead of
                                    // emitting a half-rendered / 2-frame-old Display 2 canvas.
                                    if is_d2
                                        && xcm_later_writer_copies(tst.iosurface, this, tst.sync.as_ptr())
                                        && !sync_st.left_to_later.swap(true, Ordering::SeqCst)
                                    {
                                        defer_d2_note = true;
                                    } else {
                                        let c = sync_st.composed_at.swap(0, Ordering::SeqCst);
                                        if c != 0 {
                                            sync_st.composed_last = c;
                                        }
                                        composed = sync_st.composed_last;
                                        sync_st.left_to_later.store(false, Ordering::SeqCst);
                                    }
                                    sync_st.seed = IOSurfaceGetSeed(tst.iosurface);
                                    sync_st.synced_in = true;
                                }
                            }
                            {
                                let _lock = ObjCSync::lock(this);
                                if let Some(st) = xcm_command_buffer_state_mut(this) {
                                    st.iosurface_flushed = true;
                                    st.dirty_iosurface_textures.clear();
                                    st.iosurface_flush_done.store(true, Ordering::SeqCst);
                                }
                            }
                            if !defer_d2_note {
                                texture_note_display2_frame(tex.as_ptr(), reg_seed, composed);
                            }
                            cmd_buf_fire_handlers_once(this);
                            cmd_buf_release_retained_once(this);
                            return;
                        }
                    }
                }
            }
        }
    }
    if let Some(st) = xcm_command_buffer_state(this) {
        if !st.handle.is_null() {
            let perf = perf_start();
            xm2v_command_buffer_wait_until_completed(st.handle, 0);
            perf_record(PerfKind::WaitExplicit, perf_elapsed(perf));
        }
    }
    cmd_buf_flush_iosurfaces_once(this, false);
    cmd_buf_fire_handlers_once(this);
    cmd_buf_release_retained_once(this);
}

unsafe extern "C" fn cb_compute_encoder(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let Some(st) = xcm_command_buffer_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let eh = xm2v_compute_encoder_new(st.handle);
    if trace_on() {
        eprintln!("XCM computeCommandEncoder -> {eh:p}");
    }
    if eh.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_compute_encoder(eh, st.device.as_ptr(), this).into_autoreleased()
    }
}
unsafe extern "C" fn cb_compute_encoder_dispatch_type(
    this: *mut AnyObject,
    cmd: Sel,
    _dispatch_type: usize,
) -> *mut AnyObject {
    cb_compute_encoder(this, cmd)
}

unsafe extern "C" fn cb_render_encoder(this: *mut AnyObject, _cmd: Sel, desc: *mut AnyObject) -> *mut AnyObject {
    let Some(st) = xcm_command_buffer_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    let mut rd = Xm2vRenderPassDesc {
        color_attachment_count: 8,
        ..Default::default()
    };
    let color_atts: *mut AnyObject = msg_send![desc, colorAttachments];
    for (i, dst_ca) in rd.color_attachments.iter_mut().enumerate() {
        let ca: *mut AnyObject = msg_send![color_atts, objectAtIndexedSubscript: i];
        if ca.is_null() {
            continue;
        }
        let tex: *mut AnyObject = msg_send![ca, texture];
        if !tex.is_null() && is_kind_of_class(tex, xcm_texture_class()) {
            cmd_buf_retain_resource(this, tex);
            let load_action: usize = msg_send![ca, loadAction];
            let store_action: usize = msg_send![ca, storeAction];
            let will_store = store_action != MTL_STORE_ACTION_DONT_CARE;
            let clear_zero = load_action == MTL_LOAD_ACTION_LOAD && texture_sync_for_render_load(tex, will_store);
            if let Some(tst) = xcm_texture_state(tex) {
                if !tst.iosurface.is_null() && store_action != MTL_STORE_ACTION_DONT_CARE {
                    cmd_buf_mark_dirty_iosurface(this, tex);
                }
                let level: usize = msg_send![ca, level];
                let slice: usize = msg_send![ca, slice];
                let clear: MTLClearColor = msg_send![ca, clearColor];
                dst_ca.texture = tst.handle;
                dst_ca.level = level as u64;
                dst_ca.slice = slice as u64;
                if clear_zero {
                    dst_ca.load_action = MTL_LOAD_ACTION_CLEAR as u64;
                    dst_ca.clear_r = 0.0;
                    dst_ca.clear_g = 0.0;
                    dst_ca.clear_b = 0.0;
                    dst_ca.clear_a = 0.0;
                } else {
                    dst_ca.load_action = load_action as u64;
                    dst_ca.clear_r = clear.red;
                    dst_ca.clear_g = clear.green;
                    dst_ca.clear_b = clear.blue;
                    dst_ca.clear_a = clear.alpha;
                }
                dst_ca.store_action = store_action as u64;
            }
        }
    }
    let depth_att: *mut AnyObject = msg_send![desc, depthAttachment];
    if !depth_att.is_null() {
        let dtex: *mut AnyObject = msg_send![depth_att, texture];
        if !dtex.is_null() && is_kind_of_class(dtex, xcm_texture_class()) {
            cmd_buf_retain_resource(this, dtex);
            if let Some(tst) = xcm_texture_state(dtex) {
                let la: usize = msg_send![depth_att, loadAction];
                let sa: usize = msg_send![depth_att, storeAction];
                let cd: f64 = msg_send![depth_att, clearDepth];
                rd.depth_texture = tst.handle;
                rd.depth_load_action = la as u64;
                rd.depth_store_action = sa as u64;
                rd.clear_depth = cd;
            }
        }
    }
    let stencil_att: *mut AnyObject = msg_send![desc, stencilAttachment];
    if !stencil_att.is_null() {
        let stex: *mut AnyObject = msg_send![stencil_att, texture];
        if !stex.is_null() && is_kind_of_class(stex, xcm_texture_class()) {
            cmd_buf_retain_resource(this, stex);
            if let Some(tst) = xcm_texture_state(stex) {
                let la: usize = msg_send![stencil_att, loadAction];
                let sa: usize = msg_send![stencil_att, storeAction];
                let cs: u32 = msg_send![stencil_att, clearStencil];
                rd.stencil_texture = tst.handle;
                rd.stencil_load_action = la as u64;
                rd.stencil_store_action = sa as u64;
                rd.clear_stencil = cs;
            }
        }
    }

    let eh = xm2v_render_encoder_new(st.handle, &rd);
    if trace_on() {
        let ca0: *mut AnyObject = msg_send![color_atts, objectAtIndexedSubscript: 0usize];
        let t0: *mut AnyObject = if ca0.is_null() {
            ptr::null_mut()
        } else {
            msg_send![ca0, texture]
        };
        let (w, h): (usize, usize) = if t0.is_null() {
            (0, 0)
        } else {
            (msg_send![t0, width], msg_send![t0, height])
        };
        let (la, sa, clr) = if ca0.is_null() {
            (0usize, 0usize, MTLClearColor::default())
        } else {
            (
                msg_send![ca0, loadAction],
                msg_send![ca0, storeAction],
                msg_send![ca0, clearColor],
            )
        };
        let dtex: *mut AnyObject = if depth_att.is_null() {
            ptr::null_mut()
        } else {
            msg_send![depth_att, texture]
        };
        let stex: *mut AnyObject = if stencil_att.is_null() {
            ptr::null_mut()
        } else {
            msg_send![stencil_att, texture]
        };
        eprintln!(
            "XCM renderEncoder -> {eh:p} c0={t0:p}({w}x{h} load={la} store={sa} clear={:.2},{:.2},{:.2},{:.2}) d={dtex:p} s={stex:p}",
            clr.red, clr.green, clr.blue, clr.alpha
        );
    }
    if eh.is_null() {
        return ptr::null_mut();
    }
    let enc = new_xcm_render_encoder(eh, st.device.as_ptr(), this);
    if window_label_trace_on() {
        let ca0: *mut AnyObject = msg_send![color_atts, objectAtIndexedSubscript: 0usize];
        if !ca0.is_null() {
            let t0: *mut AnyObject = msg_send![ca0, texture];
            if !t0.is_null() && is_kind_of_class(t0, xcm_texture_class()) {
                if let (Some(tst), Some(est)) = (xcm_texture_state(t0), xcm_render_encoder_state_mut(enc.as_ptr())) {
                    est.w_target_sid = if tst.iosurface.is_null() {
                        0
                    } else {
                        IOSurfaceGetID(tst.iosurface)
                    };
                    est.w_target_w = tst.width;
                    est.w_target_h = tst.height;
                }
            }
        }
    }
    enc.into_autoreleased()
}

unsafe extern "C" fn cb_blit_encoder(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let Some(st) = xcm_command_buffer_state(this) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let eh = xm2v_blit_encoder_new(st.handle);
    if eh.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_blit_encoder(eh, st.device.as_ptr(), this).into_autoreleased()
    }
}

unsafe extern "C" fn cb_encode_signal(this: *mut AnyObject, _cmd: Sel, event: *mut AnyObject, value: u64) {
    let Some(st) = xcm_command_buffer_state(this) else {
        return;
    };
    if st.handle.is_null() || event.is_null() {
        return;
    }
    cmd_buf_retain_resource(this, event);
    if is_kind_of_class(event, xcm_shared_event_class()) {
        {
            let _lock = ObjCSync::lock(this);
            if let Some(stm) = xcm_command_buffer_state_mut(this) {
                stm.had_shared_event = true;
            }
        }
        if let Some(ev) = xcm_shared_event_state(event) {
            if !xm2v_command_buffer_encode_signal_shared_event(st.handle, ev.handle, value) {
                os_log_error(&format!(
                    "XnuCpuMetal: encodeSignalEvent(shared) failed: {}",
                    last_m2v_error()
                ));
            }
        }
    } else if is_kind_of_class(event, xcm_event_class()) {
        if let Some(ev) = xcm_event_state(event) {
            if !xm2v_command_buffer_encode_signal_event(st.handle, ev.handle, value) {
                os_log_error(&format!("XnuCpuMetal: encodeSignalEvent failed: {}", last_m2v_error()));
            }
        }
    }
}
unsafe extern "C" fn cb_encode_signal_scheduled(this: *mut AnyObject, _cmd: Sel, event: *mut AnyObject, value: u64) {
    let Some(st) = xcm_command_buffer_state(this) else {
        return;
    };
    if st.handle.is_null() || event.is_null() {
        return;
    }
    cmd_buf_retain_resource(this, event);
    if is_kind_of_class(event, xcm_shared_event_class()) {
        {
            let _lock = ObjCSync::lock(this);
            if let Some(stm) = xcm_command_buffer_state_mut(this) {
                stm.had_shared_event = true;
            }
        }
        if let Some(ev) = xcm_shared_event_state(event) {
            xm2v_command_buffer_encode_signal_shared_event_scheduled(st.handle, ev.handle, value);
        }
    } else if is_kind_of_class(event, xcm_event_class()) {
        if let Some(ev) = xcm_event_state(event) {
            xm2v_command_buffer_encode_signal_event_scheduled(st.handle, ev.handle, value);
        }
    }
}
unsafe extern "C" fn cb_encode_wait(this: *mut AnyObject, _cmd: Sel, event: *mut AnyObject, value: u64) {
    let Some(st) = xcm_command_buffer_state(this) else {
        return;
    };
    if st.handle.is_null() || event.is_null() {
        return;
    }
    cmd_buf_retain_resource(this, event);
    if is_kind_of_class(event, xcm_shared_event_class()) {
        {
            let _lock = ObjCSync::lock(this);
            if let Some(stm) = xcm_command_buffer_state_mut(this) {
                stm.had_shared_event = true;
            }
        }
        if let Some(ev) = xcm_shared_event_state(event) {
            if !xm2v_command_buffer_encode_wait_shared_event(st.handle, ev.handle, value) {
                os_log_error(&format!(
                    "XnuCpuMetal: encodeWaitForEvent(shared) failed: {}",
                    last_m2v_error()
                ));
            }
        }
    } else if is_kind_of_class(event, xcm_event_class()) {
        if let Some(ev) = xcm_event_state(event) {
            if !xm2v_command_buffer_encode_wait_event(st.handle, ev.handle, value) {
                os_log_error(&format!("XnuCpuMetal: encodeWaitForEvent failed: {}", last_m2v_error()));
            }
        }
    }
}
unsafe extern "C" fn cb_push_debug(_this: *mut AnyObject, _cmd: Sel, _s: *mut AnyObject) {}
unsafe extern "C" fn cb_pop_debug(_this: *mut AnyObject, _cmd: Sel) {}

fn register_command_buffer() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmCommandBuffer".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmCommandBuffer");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", cb_dealloc as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"retainResource:",
            cb_retain_resource as *const c_void,
            c"v24@0:8@16",
        );
        add_method(
            cls,
            c"markDirtyIOSurfaceTexture:",
            cb_mark_dirty as *const c_void,
            c"v24@0:8@16",
        );
        add_method(cls, c"device", cb_device as *const c_void, c"@16@0:8");
        add_method(cls, c"commandQueue", cb_queue as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"retainedReferences",
            cb_retained_references as *const c_void,
            c"B16@0:8",
        );
        add_method(
            cls,
            c"protectionOptions",
            cb_protection_options as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"setProtectionOptions:",
            cb_set_protection_options as *const c_void,
            c"v24@0:8Q16",
        );
        add_method(cls, c"GPUStartTime", cb_zero_time as *const c_void, c"d16@0:8");
        add_method(cls, c"GPUEndTime", cb_zero_time as *const c_void, c"d16@0:8");
        add_method(cls, c"kernelStartTime", cb_zero_time as *const c_void, c"d16@0:8");
        add_method(cls, c"kernelEndTime", cb_zero_time as *const c_void, c"d16@0:8");
        add_method(cls, c"status", cb_status as *const c_void, c"Q16@0:8");
        add_method(cls, c"error", cb_error as *const c_void, c"@16@0:8");
        add_method(cls, c"enqueue", cb_enqueue as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"addScheduledHandler:",
            cb_add_scheduled_handler as *const c_void,
            c"v24@0:8@?16",
        );
        add_method(
            cls,
            c"addCompletedHandler:",
            cb_add_completed_handler as *const c_void,
            c"v24@0:8@?16",
        );
        add_method(
            cls,
            c"_flushIOSurfacesOnce:",
            cb_flush_iosurfaces_once as *const c_void,
            c"v20@0:8B16",
        );
        add_method(cls, c"xcmCommitted", cb_xcm_committed as *const c_void, c"B16@0:8");
        add_method(
            cls,
            c"xcmIOSurfaceFlushDone",
            cb_xcm_flush_done as *const c_void,
            c"B16@0:8",
        );
        add_method(
            cls,
            c"_fireHandlersOnce",
            cb_fire_handlers_once as *const c_void,
            c"v16@0:8",
        );
        add_method(
            cls,
            c"_releaseRetainedResourcesOnce",
            cb_release_retained_once as *const c_void,
            c"v16@0:8",
        );
        add_method(cls, c"commit", cb_commit as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"commitAndWaitUntilSubmitted",
            cb_commit_and_wait as *const c_void,
            c"v16@0:8",
        );
        add_method(
            cls,
            c"waitUntilScheduled",
            cb_wait_until_scheduled as *const c_void,
            c"v16@0:8",
        );
        add_method(
            cls,
            c"waitUntilCompleted",
            cb_wait_until_completed as *const c_void,
            c"v16@0:8",
        );
        add_method(
            cls,
            c"computeCommandEncoder",
            cb_compute_encoder as *const c_void,
            c"@16@0:8",
        );
        add_method(
            cls,
            c"computeCommandEncoderWithDispatchType:",
            cb_compute_encoder_dispatch_type as *const c_void,
            c"@24@0:8Q16",
        );
        add_method(
            cls,
            c"renderCommandEncoderWithDescriptor:",
            cb_render_encoder as *const c_void,
            c"@24@0:8@16",
        );
        add_method(cls, c"blitCommandEncoder", cb_blit_encoder as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"encodeSignalEvent:value:",
            cb_encode_signal as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"encodeSignalEventScheduled:value:",
            cb_encode_signal_scheduled as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"encodeWaitForEvent:value:",
            cb_encode_wait as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(cls, c"pushDebugGroup:", cb_push_debug as *const c_void, c"v24@0:8@16");
        add_method(cls, c"popDebugGroup", cb_pop_debug as *const c_void, c"v16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &CMD_BUF_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ======================== XcmQueue ========================

pub struct QueueState {
    pub handle: *mut Xm2vQueue,
    pub device: StrongObj,
    pub gpu_priority: usize,
    pub bg_gpu_priority: usize,
    pub submission_queue: StrongObj,
    pub completion_queue: StrongObj,
}

static XCM_QUEUE_CLASS: OnceLock<usize> = OnceLock::new();
static QUEUE_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_queue_class() -> *const AnyClass {
    *XCM_QUEUE_CLASS.get_or_init(|| register_queue() as usize) as *const AnyClass
}

pub unsafe fn new_xcm_queue(handle: *mut Xm2vQueue, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_queue_class(),
        &QUEUE_IVAR_OFF,
        QueueState {
            handle,
            device: StrongObj::retain(device),
            gpu_priority: 1,
            bg_gpu_priority: 2,
            submission_queue: StrongObj::null(),
            completion_queue: StrongObj::null(),
        },
    )
}

unsafe extern "C" fn q_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<QueueState>(this, &QUEUE_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_queue_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn q_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    get_state::<QueueState>(this, &QUEUE_IVAR_OFF)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn q_set_submission_queue(this: *mut AnyObject, _cmd: Sel, q: *mut AnyObject) {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.submission_queue = StrongObj::retain(q);
    }
}
unsafe extern "C" fn q_set_completion_queue(this: *mut AnyObject, _cmd: Sel, q: *mut AnyObject) {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.completion_queue = StrongObj::retain(q);
    }
}
unsafe extern "C" fn q_get_gpu_priority(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<QueueState>(this, &QUEUE_IVAR_OFF)
        .map(|st| st.gpu_priority)
        .unwrap_or(1)
}
unsafe extern "C" fn q_get_bg_gpu_priority(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<QueueState>(this, &QUEUE_IVAR_OFF)
        .map(|st| st.bg_gpu_priority)
        .unwrap_or(2)
}
unsafe extern "C" fn q_set_gpu_priority(this: *mut AnyObject, _cmd: Sel, p: usize) -> Bool {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.gpu_priority = p;
    }
    Bool::YES
}
unsafe extern "C" fn q_set_gpu_priority_off(this: *mut AnyObject, _cmd: Sel, p: usize, _o: u16) -> Bool {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.gpu_priority = p;
    }
    Bool::YES
}
unsafe extern "C" fn q_set_bg_gpu_priority(this: *mut AnyObject, _cmd: Sel, p: usize) -> Bool {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.bg_gpu_priority = p;
    }
    Bool::YES
}
unsafe extern "C" fn q_set_bg_gpu_priority_off(this: *mut AnyObject, _cmd: Sel, p: usize, _o: u16) -> Bool {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.bg_gpu_priority = p;
    }
    Bool::YES
}
unsafe extern "C" fn q_set_both_priorities(this: *mut AnyObject, _cmd: Sel, p: usize, b: usize) -> Bool {
    if let Some(st) = get_state_mut::<QueueState>(this, &QUEUE_IVAR_OFF) {
        st.gpu_priority = p;
        st.bg_gpu_priority = b;
    }
    Bool::YES
}
unsafe extern "C" fn q_command_buffer(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let Some(st) = get_state::<QueueState>(this, &QUEUE_IVAR_OFF) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let cb = xm2v_command_buffer_new(st.handle);
    if cb.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_command_buffer(cb, st.device.as_ptr(), this).into_autoreleased()
    }
}
unsafe extern "C" fn q_command_buffer_unretained(this: *mut AnyObject, cmd: Sel) -> *mut AnyObject {
    q_command_buffer(this, cmd)
}
unsafe extern "C" fn q_command_buffer_desc(this: *mut AnyObject, cmd: Sel, _desc: *mut AnyObject) -> *mut AnyObject {
    q_command_buffer(this, cmd)
}

fn register_queue() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmQueue".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmQueue");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", q_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", q_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"setSubmissionQueue:",
            q_set_submission_queue as *const c_void,
            c"v24@0:8@16",
        );
        add_method(
            cls,
            c"setCompletionQueue:",
            q_set_completion_queue as *const c_void,
            c"v24@0:8@16",
        );
        add_method(cls, c"getGPUPriority", q_get_gpu_priority as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"getBackgroundGPUPriority",
            q_get_bg_gpu_priority as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"setGPUPriority:",
            q_set_gpu_priority as *const c_void,
            c"B24@0:8Q16",
        );
        add_method(
            cls,
            c"setGPUPriority:offset:",
            q_set_gpu_priority_off as *const c_void,
            c"B28@0:8Q16S24",
        );
        add_method(
            cls,
            c"setBackgroundGPUPriority:",
            q_set_bg_gpu_priority as *const c_void,
            c"B24@0:8Q16",
        );
        add_method(
            cls,
            c"setBackgroundGPUPriority:offset:",
            q_set_bg_gpu_priority_off as *const c_void,
            c"B28@0:8Q16S24",
        );
        add_method(
            cls,
            c"_setGPUPriority:backgroundPriority:",
            q_set_both_priorities as *const c_void,
            c"B32@0:8Q16Q24",
        );
        add_method(cls, c"commandBuffer", q_command_buffer as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"commandBufferWithUnretainedReferences",
            q_command_buffer_unretained as *const c_void,
            c"@16@0:8",
        );
        add_method(
            cls,
            c"commandBufferWithDescriptor:",
            q_command_buffer_desc as *const c_void,
            c"@24@0:8@16",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &QUEUE_IVAR_OFF);
        cls as *const AnyClass
    }
}
