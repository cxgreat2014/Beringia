// SPDX-License-Identifier: GPL-2.0-or-later
//! Dynamic `XcmBackendDevice` (`_MTLDevice` subclass), `XnuCpuMetalDevice` (`IOGPUMetalDevice`
//! principal class), C entry points (`xnu_cpu_metal_open_device*`), and bundle load initializer.
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use block2::StackBlock;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{class, msg_send, sel};

use crate::buffer::{new_xcm_buffer, xcm_buffer_class, xcm_buffer_state_mut, xcm_range_is_fully_writable};
use crate::codegen::{codegen_request, compile_arguments};
use crate::command::{new_xcm_queue, xcm_command_buffer_class, xcm_queue_class};
use crate::encoders::{xcm_blit_encoder_class, xcm_compute_encoder_class, xcm_render_encoder_class};
use crate::format::{
    build_source_codegen_request, build_stitched_codegen_request, parse_missing_color_error, parse_missing_vattr_error,
};
use crate::library::{
    extract_constants, extract_xcm_function_bitcode, new_xcm_library, xcm_function_class, xcm_function_state,
    xcm_library_class, xcm_library_state,
};
use crate::m2v::{
    xm2v_buffer_contents, xm2v_buffer_new, xm2v_buffer_new_no_copy_dealloc, xm2v_buffer_new_page_aligned,
    xm2v_buffer_new_texture_with_iosurface_ycbcr, xm2v_command_buffer_commit, xm2v_command_buffer_new,
    xm2v_command_buffer_release, xm2v_command_buffer_wait_until_completed, xm2v_compute_pipeline_new,
    xm2v_compute_pipeline_new_with_linked, xm2v_compute_pipeline_new_with_stage_in, xm2v_depth_stencil_new,
    xm2v_device_max_buffer_length, xm2v_device_max_threads_per_threadgroup, xm2v_device_name, xm2v_device_open_direct,
    xm2v_device_supports_family, xm2v_event_new, xm2v_fence_new, xm2v_function_release, xm2v_last_error,
    xm2v_library_new_function_specialized_zero_rest, xm2v_library_new_with_data, xm2v_pixel_format_is_ycbcr,
    xm2v_queue_new, xm2v_queue_release, xm2v_render_pipeline_new, xm2v_sampler_new, xm2v_shared_event_new,
    xm2v_shared_event_new_with_handle, xm2v_texture_new, Xm2vDepthStencilDesc, Xm2vDevice, Xm2vFunction,
    Xm2vRenderPipelineDesc, Xm2vSamplerDesc, Xm2vStageInAttribute, Xm2vStageInDesc, Xm2vStageInLayout, Xm2vStencilDesc,
    Xm2vTextureDesc, Xm2vVertexAttribute, Xm2vVertexLayout, XM2V_STAGE_IN_MAX,
};
use crate::mtl_types::{
    add_method, class_addProtocol, class_copyIvarList, class_getInstanceMethod, class_getInstanceSize, confstr,
    dispatch_async_closure, dispatch_data_apply, dispatch_data_create_map, dispatch_data_get_size,
    dispatch_get_global_queue, is_kind_of_class, issetugid, ivar_getOffset, mach_task_self, mach_vm_remap,
    method_getImplementation, method_getNumberOfArguments, method_getTypeEncoding, ns_copy, ns_string, ns_string_cstr,
    ns_utf8, objc_allocateClassPair, objc_getClass, objc_getProtocol, objc_registerClassPair, object_getClassName,
    responds_to, sel_registerName, sysctlbyname, vm_page_size, write_error, xcm_error, xcm_error_with_ns_desc,
    CFGetTypeID, CFRelease, CFRetain, CFStringCreateWithCString, CFStringGetCString, CFStringGetTypeID, DispatchData,
    IOObjectRelease, IORegistryEntryGetRegistryEntryID, IOServiceGetMatchingService, IOServiceMatching,
    IOSurfaceCopyValue, IOSurfaceGetAllocSize, IOSurfaceGetBaseAddress, IOSurfaceGetBaseAddressOfPlane,
    IOSurfaceGetBytesPerRow, IOSurfaceGetBytesPerRowOfPlane, IOSurfaceGetHeight, IOSurfaceGetID,
    IOSurfaceGetPixelFormat, IOSurfaceGetPlaneCount, IOSurfaceGetSeed, IOSurfaceGetWidth, IOSurfaceLock, IOSurfaceRef,
    IOSurfaceUnlock, MTLLibraryErrorDomain, MTLSize, MTLSizeAndAlign, NSTemporaryDirectory, OwnedBlock, StrongObj,
    CS_DARWIN_USER_CACHE_DIR, CS_DARWIN_USER_TEMP_DIR, KERN_SUCCESS, K_CF_STRING_ENCODING_UTF8, K_IORETURN_SUCCESS,
    K_IOSURFACE_LOCK_READ_ONLY, K_IO_MAIN_PORT_DEFAULT, MTL_ARGUMENT_BUFFERS_TIER_2, MTL_ATTRIBUTE_FORMAT_INVALID,
    MTL_BUFFER_LAYOUT_STRIDE_DYNAMIC, MTL_COLOR_WRITE_MASK_ALL, MTL_LIBRARY_ERROR_COMPILE_FAILURE,
    MTL_LIBRARY_ERROR_COMPILE_WARNING, MTL_LIBRARY_ERROR_FILE_NOT_FOUND, MTL_LIBRARY_ERROR_INTERNAL,
    MTL_LIBRARY_ERROR_UNSUPPORTED, MTL_PIXEL_FORMAT_INVALID, MTL_PIXEL_FORMAT_RGBA16_FLOAT,
    MTL_READ_WRITE_TEXTURE_TIER_2, MTL_RESOURCE_STORAGE_MODE_SHARED, MTL_STEP_FUNCTION_THREAD_POSITION_IN_GRID_X,
    MTL_STORAGE_MODE_SHARED, MTL_VERTEX_FORMAT_FLOAT4, MTL_VERTEX_FORMAT_INVALID, MTL_VERTEX_STEP_FUNCTION_CONSTANT,
    NS_DATA_READING_MAPPED_IF_SAFE, QOS_CLASS_USER_INITIATED, VM_FLAGS_FIXED, VM_FLAGS_OVERWRITE, VM_INHERIT_NONE,
    VM_PROT_WRITE,
};
use crate::object::xcm_object_class;
use crate::oslog::{
    force_nocopy_fallback, last_m2v_error, maybe_log_nocopy_stats, os_log_error, os_log_info, perf_hook_hops,
    perf_record, progname, trace_on,
};
use crate::perf::{
    atomic_max, PerfKind, NOCOPY_ALIASED, NOCOPY_COMMIT_SYNC_BYTES, NOCOPY_COMMIT_SYNC_COPIES,
    NOCOPY_FALLBACK_NO_DEALLOC, NOCOPY_FALLBACK_READ_ONLY, NOCOPY_FALLBACK_REMAP_ERR, NOCOPY_FALLBACK_UNALIGNED,
    NOCOPY_MAX_ALIASED_LEN, NOCOPY_MAX_NO_DEALLOC_LEN,
};
use crate::pipeline::{
    new_xcm_compute_pipeline, new_xcm_depth_stencil, new_xcm_render_pipeline, new_xcm_sampler,
    xcm_argument_encoder_class, xcm_compute_pipeline_class, xcm_depth_stencil_class, xcm_render_pipeline_class,
    xcm_render_pipeline_state_mut, xcm_sampler_class,
};
use crate::sync::{
    new_xcm_event, new_xcm_fence, new_xcm_heap, new_xcm_shared_event, xcm_event_class, xcm_fence_class, xcm_heap_class,
    xcm_shared_event_class, xcm_shared_event_handle_class, xcm_shared_event_handle_state,
};
use crate::texture::{
    fill_texture_desc, new_surface_sync, new_xcm_texture, xcm_new_shared_surface_texture, xcm_record_surface_root,
    xcm_surface_sync_class, xcm_surface_sync_state_mut, xcm_take_recycled_surface_texture, xcm_texture_class,
    xcm_texture_state_mut,
};

extern "C" {
    #[link_name = "OBJC_CLASS_$_IOGPUMetalDevice"]
    static IOGPU_METAL_DEVICE_CLASS: AnyClass;
}

static G_XM2V_DEVICE: AtomicPtr<Xm2vDevice> = AtomicPtr::new(ptr::null_mut());
static G_REGISTRY_ID: AtomicU64 = AtomicU64::new(0x584e_5543_5055_0001);
static G_SINGLETON_DEVICE: OnceLock<Mutex<StrongObj>> = OnceLock::new();
static KEPT_DEVICES: OnceLock<Mutex<Vec<StrongObj>>> = OnceLock::new();
/// Set during NSApplicationWillTerminateNotification on in-process lavapipe so no new Vulkan submits race
/// LLVM's C++ static destructors inside exit() / __cxa_finalize_ranges().
pub(crate) static G_LAVAPIPE_EXITING: AtomicBool = AtomicBool::new(false);

fn remote_renderer_dead() -> bool {
    unsafe {
        let p = libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_remote_is_dead".as_ptr());
        if p.is_null() {
            return false;
        }
        let f: unsafe extern "C" fn() -> c_int = std::mem::transmute(p);
        f() != 0
    }
}

unsafe extern "C" fn on_app_will_terminate(_this: *mut AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    if G_LAVAPIPE_EXITING.swap(true, Ordering::SeqCst) {
        return;
    }
    let dev = xm2v_dev();
    if dev.is_null() {
        return;
    }
    // Drain the in-process lavapipe queue before AppKit calls exit(0) so vk_queue_submit_thread_func
    // finishes any in-flight gallivm/LLVM PassBuilder compilation while LLVM statics are still alive.
    let q = xm2v_queue_new(dev);
    if !q.is_null() {
        let cb = xm2v_command_buffer_new(q);
        if !cb.is_null() {
            xm2v_command_buffer_commit(cb);
            xm2v_command_buffer_wait_until_completed(cb, 5_000);
            xm2v_command_buffer_release(cb);
        }
        xm2v_queue_release(q);
    }
}

unsafe fn install_lavapipe_terminate_observer() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let base = objc_getClass(c"NSObject".as_ptr());
        if base.is_null() {
            return;
        }
        let cls: *const AnyClass = {
            let existing = objc_getClass(c"XcmTerminateObserver".as_ptr());
            if !existing.is_null() {
                existing
            } else {
                let new_cls = objc_allocateClassPair(base, c"XcmTerminateObserver".as_ptr(), 0);
                if new_cls.is_null() {
                    return;
                }
                add_method(
                    new_cls,
                    c"onAppWillTerminate:",
                    on_app_will_terminate as *const c_void,
                    c"v24@0:8@16",
                );
                objc_registerClassPair(new_cls);
                new_cls as *const AnyClass
            }
        };
        let alloc_obj: *mut AnyObject = msg_send![cls, alloc];
        let obs: *mut AnyObject = msg_send![alloc_obj, init];
        if obs.is_null() {
            return;
        }
        let nc_cls = objc_getClass(c"NSNotificationCenter".as_ptr());
        if nc_cls.is_null() {
            return;
        }
        let nc: *mut AnyObject = msg_send![nc_cls, defaultCenter];
        if nc.is_null() {
            return;
        }
        let name = ns_string("NSApplicationWillTerminateNotification");
        let _: () = msg_send![
            nc,
            addObserver: obs,
            selector: sel!(onAppWillTerminate:),
            name: name.as_ptr(),
            object: ptr::null_mut::<AnyObject>()
        ];
        // Intentionally leaked for process lifetime so the observer stays alive until exit().
        let _ = StrongObj::from_owned(obs).into_raw_owned();
    });
}

#[inline]
fn xm2v_dev() -> *mut Xm2vDevice {
    G_XM2V_DEVICE.load(Ordering::Acquire)
}

// ======================== Dynamic _MTLDevice Subclass IMPs ========================

unsafe extern "C" fn dev_name(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let dev = xm2v_dev();
    let mut buf = [0u8; 256];
    if !dev.is_null() && xm2v_device_name(dev, buf.as_mut_ptr() as *mut c_char, buf.len()) > 0 {
        return ns_string_cstr(buf.as_ptr() as *const c_char).to_autoreleased();
    }
    ns_string("XnuMetal").to_autoreleased()
}
unsafe extern "C" fn dev_registry_id(_this: *mut AnyObject, _cmd: Sel) -> u64 {
    G_REGISTRY_ID.load(Ordering::Relaxed)
}
unsafe extern "C" fn dev_no(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::NO
}
unsafe extern "C" fn dev_yes(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::YES
}
unsafe extern "C" fn dev_max_buffer_length(_this: *mut AnyObject, _cmd: Sel) -> usize {
    let dev = xm2v_dev();
    if dev.is_null() {
        256 * 1024 * 1024
    } else {
        xm2v_device_max_buffer_length(dev) as usize
    }
}
unsafe extern "C" fn dev_max_threads_per_tg(_this: *mut AnyObject, _cmd: Sel) -> MTLSize {
    let mut v = [256u64; 3];
    let dev = xm2v_dev();
    if !dev.is_null() {
        xm2v_device_max_threads_per_threadgroup(dev, v.as_mut_ptr());
    }
    MTLSize {
        width: v[0] as usize,
        height: v[1] as usize,
        depth: v[2] as usize,
    }
}
unsafe extern "C" fn dev_max_tex_2d(_this: *mut AnyObject, _cmd: Sel) -> usize {
    16384
}
unsafe extern "C" fn dev_max_tex_3d(_this: *mut AnyObject, _cmd: Sel) -> usize {
    2048
}
unsafe extern "C" fn dev_max_color_att(_this: *mut AnyObject, _cmd: Sel) -> usize {
    8
}
unsafe extern "C" fn dev_max_tg_mem(_this: *mut AnyObject, _cmd: Sel) -> usize {
    32768
}
unsafe extern "C" fn dev_align_16(_this: *mut AnyObject, _cmd: Sel) -> usize {
    16
}
unsafe extern "C" fn dev_align_16_fmt(_this: *mut AnyObject, _cmd: Sel, _fmt: usize) -> usize {
    16
}
unsafe extern "C" fn dev_rw_tex_tier(_this: *mut AnyObject, _cmd: Sel) -> usize {
    MTL_READ_WRITE_TEXTURE_TIER_2
}
unsafe extern "C" fn dev_arg_buf_tier(_this: *mut AnyObject, _cmd: Sel) -> usize {
    MTL_ARGUMENT_BUFFERS_TIER_2
}
unsafe extern "C" fn dev_max_tessellation_factor(_this: *mut AnyObject, _cmd: Sel) -> usize {
    64
}
unsafe extern "C" fn dev_supports_sample_count(_this: *mut AnyObject, _cmd: Sel, c: usize) -> Bool {
    Bool::new(c == 1)
}
unsafe extern "C" fn dev_supports_feature_set(_this: *mut AnyObject, _cmd: Sel, _fs: usize) -> Bool {
    Bool::YES
}
unsafe extern "C" fn dev_supports_family(_this: *mut AnyObject, _cmd: Sel, family: isize) -> Bool {
    #[derive(Clone, Copy, Default)]
    struct FamilyAnswer {
        device: usize,
        family: i64,
        supported: bool,
    }
    struct Cache {
        answers: [FamilyAnswer; 32],
        next: usize,
    }
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

    let dev = xm2v_dev();
    let dev_addr = dev as usize;
    let fam = family as i64;
    {
        let c = CACHE
            .get_or_init(|| {
                Mutex::new(Cache {
                    answers: [FamilyAnswer::default(); 32],
                    next: 0,
                })
            })
            .lock()
            .unwrap();
        for a in &c.answers {
            if a.device == dev_addr && a.family == fam {
                return Bool::new(a.supported);
            }
        }
    }
    let mut supported = !dev.is_null() && xm2v_device_supports_family(dev, fam);
    if !supported && matches!(fam, 1001 | 1002 | 2001 | 2002 | 3001 | 3002 | 3003) {
        supported = true;
    }
    {
        let mut c = CACHE.get().unwrap().lock().unwrap();
        let idx = c.next % c.answers.len();
        c.next = c.next.wrapping_add(1);
        c.answers[idx] = FamilyAnswer {
            device: dev_addr,
            family: fam,
            supported,
        };
    }
    Bool::new(supported)
}

unsafe extern "C" fn dev_new_command_queue(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() {
        return ptr::null_mut();
    }
    let q = xm2v_queue_new(dev);
    if q.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_queue(q, this).into_raw_owned()
    }
}
unsafe extern "C" fn dev_new_command_queue_max(this: *mut AnyObject, cmd: Sel, _max: usize) -> *mut AnyObject {
    dev_new_command_queue(this, cmd)
}

unsafe extern "C" fn dev_new_buffer_len(this: *mut AnyObject, _cmd: Sel, length: usize, opts: usize) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || length == 0 {
        return ptr::null_mut();
    }
    let b = xm2v_buffer_new(dev, length as u64, opts as u64, ptr::null());
    if trace_on() {
        eprintln!("XCM newBufferLen({length}, 0x{opts:x}) -> {b:p}");
    }
    if b.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_buffer(b, this, opts).into_raw_owned()
    }
}

unsafe extern "C" fn dev_new_buffer_bytes(
    this: *mut AnyObject,
    _cmd: Sel,
    pointer: *const c_void,
    length: usize,
    opts: usize,
) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || pointer.is_null() || length == 0 {
        return ptr::null_mut();
    }
    let b = xm2v_buffer_new(dev, length as u64, opts as u64, pointer);
    if b.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_buffer(b, this, opts).into_raw_owned()
    }
}

unsafe extern "C" fn buffer_dealloc_callback(ptr: *mut c_void, length: u64, ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let block = Box::from_raw(ctx as *mut OwnedBlock);
    block.invoke_dealloc(ptr, length as usize);
}

unsafe extern "C" fn dev_nocopy_stats(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let dict: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
    let entries = [
        ("aliased", NOCOPY_ALIASED.load(Ordering::Relaxed)),
        (
            "fallbackNoDeallocator",
            NOCOPY_FALLBACK_NO_DEALLOC.load(Ordering::Relaxed),
        ),
        ("fallbackUnaligned", NOCOPY_FALLBACK_UNALIGNED.load(Ordering::Relaxed)),
        ("fallbackReadOnly", NOCOPY_FALLBACK_READ_ONLY.load(Ordering::Relaxed)),
        ("fallbackRemapErr", NOCOPY_FALLBACK_REMAP_ERR.load(Ordering::Relaxed)),
        ("commitSyncCopies", NOCOPY_COMMIT_SYNC_COPIES.load(Ordering::Relaxed)),
        ("commitSyncBytes", NOCOPY_COMMIT_SYNC_BYTES.load(Ordering::Relaxed)),
        ("maxAliasedLen", NOCOPY_MAX_ALIASED_LEN.load(Ordering::Relaxed)),
        ("maxNoDeallocLen", NOCOPY_MAX_NO_DEALLOC_LEN.load(Ordering::Relaxed)),
    ];
    for (k, v) in entries {
        let ks = ns_string(k);
        let vn: *mut AnyObject = msg_send![class!(NSNumber), numberWithUnsignedLongLong: v];
        let _: () = msg_send![dict, setObject: vn, forKey: ks.as_ptr()];
    }
    dict
}

unsafe extern "C" fn dev_new_buffer_nocopy(
    this: *mut AnyObject,
    _cmd: Sel,
    pointer: *mut c_void,
    length: usize,
    opts: usize,
    deallocator: *const c_void,
) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || pointer.is_null() || length == 0 {
        return ptr::null_mut();
    }
    let force_fb = force_nocopy_fallback();
    let ctx = if !force_fb && !deallocator.is_null() {
        Box::into_raw(Box::new(OwnedBlock::copy_from(deallocator))) as *mut c_void
    } else {
        ptr::null_mut()
    };
    let b = if force_fb {
        ptr::null_mut()
    } else {
        xm2v_buffer_new_no_copy_dealloc(
            dev,
            pointer,
            length as u64,
            opts as u64,
            if ctx.is_null() {
                None
            } else {
                Some(buffer_dealloc_callback)
            },
            ctx,
        )
    };
    if b.is_null() {
        if !ctx.is_null() {
            drop(Box::from_raw(ctx as *mut OwnedBlock));
        }
        let page_sz = vm_page_size;
        let caller_aligned = page_sz > 0 && ((pointer as usize) & (page_sz - 1)) == 0 && (length & (page_sz - 1)) == 0;
        let fb = if caller_aligned {
            xm2v_buffer_new_page_aligned(dev, length as u64, opts as u64, pointer)
        } else {
            xm2v_buffer_new(dev, length as u64, opts as u64, pointer)
        };
        if fb.is_null() {
            return ptr::null_mut();
        }
        let buf = new_xcm_buffer(fb, this, opts);
        if buf.is_null() {
            return ptr::null_mut();
        }
        let Some(bst) = xcm_buffer_state_mut(buf.as_ptr()) else {
            return ptr::null_mut();
        };
        bst.fallback_ptr = pointer;
        bst.fallback_len = length;
        if !deallocator.is_null() {
            bst.fallback_deallocator = OwnedBlock::copy_from(deallocator);
        }

        let gpu_ptr = xm2v_buffer_contents(fb);
        let aligned = caller_aligned && !gpu_ptr.is_null() && ((gpu_ptr as usize) & (page_sz - 1)) == 0;
        if deallocator.is_null() {
            NOCOPY_FALLBACK_NO_DEALLOC.fetch_add(1, Ordering::Relaxed);
            atomic_max(&NOCOPY_MAX_NO_DEALLOC_LEN, length as u64);
            if aligned && !xcm_range_is_fully_writable(pointer, length) {
                bst.fallback_read_only = true;
                NOCOPY_FALLBACK_READ_ONLY.fetch_add(1, Ordering::Relaxed);
            }
            maybe_log_nocopy_stats();
        } else if !aligned {
            let n = NOCOPY_FALLBACK_UNALIGNED.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 5 || n.is_multiple_of(256) {
                os_log_info(&format!(
                    "XnuCpuMetal: NoCopy alias skipped (unaligned, count={n} ptr={pointer:p} len={length} gpu={gpu_ptr:p} page={page_sz})"
                ));
            }
        } else if !xcm_range_is_fully_writable(pointer, length) {
            bst.fallback_read_only = true;
            let n = NOCOPY_FALLBACK_READ_ONLY.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 5 || n.is_multiple_of(256) {
                os_log_info(&format!(
                    "XnuCpuMetal: NoCopy alias skipped (read-only mapping, count={n} ptr={pointer:p} len={length})"
                ));
            }
        } else {
            let mut target = pointer as usize as u64;
            let mut cur_prot = 0i32;
            let mut max_prot = 0i32;
            let kr = mach_vm_remap(
                mach_task_self(),
                &mut target,
                length as u64,
                0,
                VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                mach_task_self(),
                gpu_ptr as usize as u64,
                0,
                &mut cur_prot,
                &mut max_prot,
                VM_INHERIT_NONE,
            );
            if kr == KERN_SUCCESS && target == pointer as usize as u64 && (cur_prot & VM_PROT_WRITE) != 0 {
                bst.fallback_aliased = true;
                atomic_max(&NOCOPY_MAX_ALIASED_LEN, length as u64);
                let n = NOCOPY_ALIASED.fetch_add(1, Ordering::Relaxed) + 1;
                if n == 1 {
                    os_log_info(&format!(
                        "XnuCpuMetal: newBufferWithBytesNoCopy using mach_vm_remap physical-page aliasing (page={page_sz})"
                    ));
                }
                maybe_log_nocopy_stats();
            } else {
                let n = NOCOPY_FALLBACK_REMAP_ERR.fetch_add(1, Ordering::Relaxed) + 1;
                if n <= 10 || n.is_multiple_of(256) {
                    os_log_info(&format!(
                        "XnuCpuMetal: NoCopy mach_vm_remap failed (kr={kr} curProt=0x{cur_prot:x} count={n} ptr={pointer:p} len={length} gpu={gpu_ptr:p}), using bounded fallback"
                    ));
                }
            }
        }
        return buf.into_raw_owned();
    }
    new_xcm_buffer(b, this, opts).into_raw_owned()
}

unsafe extern "C" fn dev_new_texture(this: *mut AnyObject, _cmd: Sel, desc: *mut AnyObject) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    let mut td = Xm2vTextureDesc::default();
    fill_texture_desc(desc, &mut td);
    let t = xm2v_texture_new(dev, &td);
    if t.is_null() {
        let err = last_m2v_error();
        static FAIL_LOGS: AtomicU32 = AtomicU32::new(0);
        if FAIL_LOGS.fetch_add(1, Ordering::Relaxed) < 20 {
            os_log_error(&format!(
                "XnuCpuMetal: newTexture failed (fmt={} type={} {}x{}x{} mip={} samp={} arr={} usage=0x{:x} opts=0x{:x}): {err}",
                td.pixel_format, td.texture_type, td.width, td.height, td.depth,
                td.mipmap_level_count, td.sample_count, td.array_length, td.usage, td.resource_options
            ));
        }
        eprintln!(
            "XCM newTexture -> {t:p} fmt={} type={} {}x{}x{} mip={} usage=0x{:x} opts=0x{:x} err={err}",
            td.pixel_format,
            td.texture_type,
            td.width,
            td.height,
            td.depth,
            td.mipmap_level_count,
            td.usage,
            td.resource_options
        );
        return ptr::null_mut();
    }
    if trace_on() {
        eprintln!(
            "XCM newTexture -> {t:p} fmt={} type={} {}x{}x{} mip={} usage=0x{:x} opts=0x{:x} err=ok",
            td.pixel_format,
            td.texture_type,
            td.width,
            td.height,
            td.depth,
            td.mipmap_level_count,
            td.usage,
            td.resource_options
        );
    }
    new_xcm_texture(t, this, desc).into_raw_owned()
}

unsafe extern "C" fn dev_new_tiled_texture(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    offset: usize,
    bytes_per_row: usize,
) -> *mut AnyObject {
    if trace_on() {
        eprintln!("XCM newTiledTexture desc={desc:p} offset={offset} bpr={bytes_per_row}");
    }
    if desc.is_null() {
        return ptr::null_mut();
    }
    dev_new_texture(this, cmd, desc)
}

unsafe extern "C" fn dev_new_texture_iosurface(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    surface: IOSurfaceRef,
    plane: usize,
) -> *mut AnyObject {
    if trace_on() {
        eprintln!("XCM enter newTextureIOSurface desc={desc:p} surf={surface:p} plane={plane}");
    }
    let dev = xm2v_dev();
    if dev.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    let desc_fmt: usize = msg_send![desc, pixelFormat];
    if !surface.is_null()
        && xm2v_pixel_format_is_ycbcr(desc_fmt as u64)
        && IOSurfaceLock(surface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut()) == K_IORETURN_SUCCESS
    {
        let root_base = IOSurfaceGetBaseAddress(surface);
        let alloc_sz = IOSurfaceGetAllocSize(surface);
        let plane_count = IOSurfaceGetPlaneCount(surface);
        let surf_fmt = IOSurfaceGetPixelFormat(surface);
        let surf_w = IOSurfaceGetWidth(surface) as u64;
        let surf_h = IOSurfaceGetHeight(surface) as u64;
        let planar = plane_count > 1;
        let luma_base = if plane_count > 0 && plane < plane_count {
            IOSurfaceGetBaseAddressOfPlane(surface, plane)
        } else {
            root_base
        };
        let luma_bpr = if plane_count > 0 && plane < plane_count {
            IOSurfaceGetBytesPerRowOfPlane(surface, plane) as u64
        } else {
            IOSurfaceGetBytesPerRow(surface) as u64
        };
        let luma_off = if !root_base.is_null() && !luma_base.is_null() && (luma_base as usize) >= (root_base as usize) {
            (luma_base as usize - root_base as usize) as u64
        } else {
            0
        };
        let mut chroma_off = 0u64;
        let mut chroma_bpr = 0u64;
        if plane_count > 1 {
            let chroma_base = IOSurfaceGetBaseAddressOfPlane(surface, 1);
            chroma_bpr = IOSurfaceGetBytesPerRowOfPlane(surface, 1) as u64;
            if !root_base.is_null() && !chroma_base.is_null() && (chroma_base as usize) >= (root_base as usize) {
                chroma_off = (chroma_base as usize - root_base as usize) as u64;
            }
        }
        let mut mat_buf = [0u8; 64];
        let key_cf =
            CFStringCreateWithCString(ptr::null(), c"IOSurfaceYCbCrMatrix".as_ptr(), K_CF_STRING_ENCODING_UTF8);
        if !key_cf.is_null() {
            let mat_ref = IOSurfaceCopyValue(surface, key_cf);
            CFRelease(key_cf);
            if !mat_ref.is_null() {
                if CFGetTypeID(mat_ref) == CFStringGetTypeID() {
                    CFStringGetCString(
                        mat_ref,
                        mat_buf.as_mut_ptr() as *mut c_char,
                        mat_buf.len() as isize,
                        K_CF_STRING_ENCODING_UTF8,
                    );
                }
                CFRelease(mat_ref);
            }
        }
        let seed = IOSurfaceGetSeed(surface);
        let bh = if !root_base.is_null() && alloc_sz > 0 {
            xm2v_buffer_new(dev, alloc_sz as u64, MTL_RESOURCE_STORAGE_MODE_SHARED as u64, root_base)
        } else {
            ptr::null_mut()
        };
        IOSurfaceUnlock(surface, K_IOSURFACE_LOCK_READ_ONLY, ptr::null_mut());
        if !bh.is_null() {
            let backing_buf = new_xcm_buffer(bh, this, MTL_RESOURCE_STORAGE_MODE_SHARED);
            let copy = ns_copy(desc);
            let _: () = msg_send![copy.as_ptr(), setStorageMode: MTL_STORAGE_MODE_SHARED];
            let mut td = Xm2vTextureDesc::default();
            fill_texture_desc(copy.as_ptr(), &mut td);
            let t = xm2v_buffer_new_texture_with_iosurface_ycbcr(
                bh,
                &td,
                luma_off,
                luma_bpr,
                planar,
                surf_fmt,
                plane as u64,
                surf_w,
                surf_h,
                chroma_off,
                chroma_bpr,
                if mat_buf[0] != 0 {
                    mat_buf.as_ptr() as *const c_char
                } else {
                    ptr::null()
                },
            );
            if !t.is_null() {
                let tex = new_xcm_texture(t, this, copy.as_ptr());
                if let Some(tst) = xcm_texture_state_mut(tex.as_ptr()) {
                    CFRetain(surface);
                    tst.buffer = backing_buf;
                    tst.iosurface = surface;
                    tst.iosurface_plane = plane;
                    tst.sync = new_surface_sync();
                    if let Some(ss) = xcm_surface_sync_state_mut(tst.sync.as_ptr()) {
                        ss.seed = seed;
                        ss.synced_in = true;
                    }
                    tst.iosurface_is_ycbcr_backing = true;
                }
                return tex.into_raw_owned();
            } else {
                static YCBCR_FAIL: AtomicU32 = AtomicU32::new(0);
                if YCBCR_FAIL.fetch_add(1, Ordering::Relaxed) < 10 {
                    let mat_s = if mat_buf[0] != 0 {
                        CStr::from_ptr(mat_buf.as_ptr() as *const c_char)
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        "(none)".to_string()
                    };
                    os_log_error(&format!(
                            "XnuCpuMetal: newTextureIOSurface YCbCr failed (sid=0x{:x} surfFmt=0x{surf_fmt:x} plane={plane} descFmt={desc_fmt} {}x{} luma=({luma_off},{luma_bpr}) chroma=({chroma_off},{chroma_bpr}) mat={mat_s}): {}",
                            IOSurfaceGetID(surface), td.width, td.height, last_m2v_error()
                        ));
                }
            }
        }
    }

    let copy = ns_copy(desc);
    let _: () = msg_send![copy.as_ptr(), setStorageMode: MTL_STORAGE_MODE_SHARED];
    if !surface.is_null() {
        let shared = xcm_new_shared_surface_texture(surface, plane, copy.as_ptr());
        if !shared.is_null() {
            perf_record(PerfKind::SurfaceShared, 1);
            return shared.into_raw_owned();
        }
        let recycled = xcm_take_recycled_surface_texture(this, surface, plane, copy.as_ptr());
        if !recycled.is_null() {
            perf_record(PerfKind::SurfaceShared, 1);
            return recycled.into_raw_owned();
        }
    }
    let tex_raw = dev_new_texture(this, cmd, copy.as_ptr());
    if tex_raw.is_null() {
        static IOS_FAIL: AtomicU32 = AtomicU32::new(0);
        if IOS_FAIL.fetch_add(1, Ordering::Relaxed) < 20 {
            let sid = if surface.is_null() { 0 } else { IOSurfaceGetID(surface) };
            let pf = if surface.is_null() {
                0
            } else {
                IOSurfaceGetPixelFormat(surface)
            };
            let w: usize = msg_send![desc, width];
            let h: usize = msg_send![desc, height];
            let u: usize = msg_send![desc, usage];
            let ro: usize = msg_send![desc, resourceOptions];
            os_log_error(&format!(
                "XnuCpuMetal: newTextureIOSurface failed (sid=0x{sid:x} surfFmt=0x{pf:x} plane={plane} descFmt={desc_fmt} {w}x{h} usage=0x{u:x} origOpts=0x{ro:x})"
            ));
        }
    }
    if trace_on() {
        eprintln!("XCM newTextureIOSurface -> {tex_raw:p} surf={surface:p} plane={plane}");
    }
    if !tex_raw.is_null() && !surface.is_null() {
        if let Some(tst) = xcm_texture_state_mut(tex_raw) {
            CFRetain(surface);
            tst.iosurface = surface;
            tst.iosurface_plane = plane;
            tst.sync = new_surface_sync();
        }
        perf_record(PerfKind::SurfaceNew, 1);
        xcm_record_surface_root(surface, plane, tex_raw);
    }
    tex_raw
}

unsafe extern "C" fn dev_new_texture_iosurface_slice(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    surface: IOSurfaceRef,
    plane: usize,
    _slice: usize,
) -> *mut AnyObject {
    dev_new_texture_iosurface(this, cmd, desc, surface, plane)
}

unsafe fn dev_new_library_from_nsdata(
    this: *mut AnyObject,
    nsdata: *mut AnyObject,
    origin: &str,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let dev = xm2v_dev();
    let len: usize = if nsdata.is_null() { 0 } else { msg_send![nsdata, length] };
    if dev.is_null() || nsdata.is_null() || len == 0 {
        os_log_error(&format!(
            "XnuCpuMetal: newLibrary empty (origin={origin} data={nsdata:p} len={len})"
        ));
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "empty library data"),
        );
        return ptr::null_mut();
    }
    let bytes: *const c_void = msg_send![nsdata, bytes];
    let lib = xm2v_library_new_with_data(dev, bytes, len);
    if lib.is_null() {
        os_log_error(&format!(
            "XnuCpuMetal: xm2v_library_new_with_data failed (origin={origin} len={len}): {}",
            last_m2v_error()
        ));
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                "Library load failed",
            ),
        );
        return ptr::null_mut();
    }
    new_xcm_library(lib, this, nsdata).into_raw_owned()
}

unsafe extern "C" fn dev_new_library_with_data(
    this: *mut AnyObject,
    _cmd: Sel,
    data: DispatchData,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    if xm2v_dev().is_null() || data.is_null() {
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "Null library data"),
        );
        return ptr::null_mut();
    }
    let mut buf: *const c_void = ptr::null();
    let mut len = 0usize;
    let contig = StrongObj::from_owned(dispatch_data_create_map(data, &mut buf, &mut len));
    let nsdata = if !contig.is_null() && !buf.is_null() && len > 0 {
        contig
    } else {
        let total = dispatch_data_get_size(data);
        let cname = CStr::from_ptr(object_getClassName(data)).to_string_lossy();
        os_log_error(&format!(
            "XnuCpuMetal: newLibraryWithData map returned empty (data={data:p} cls={cname} total={total} buf={buf:p} len={len})"
        ));
        if total > 0 {
            let flat_raw: *mut AnyObject = msg_send![class!(NSMutableData), dataWithCapacity: total];
            let flat = StrongObj::retain(flat_raw);
            if !flat.is_null() {
                let flat_addr = flat.as_ptr() as usize;
                let applier = StackBlock::new(
                    move |_reg: DispatchData, _off: usize, ptr: *const c_void, sz: usize| -> Bool {
                        let f = flat_addr as *mut AnyObject;
                        let _: () = msg_send![f, appendBytes: ptr, length: sz];
                        Bool::YES
                    },
                );
                dispatch_data_apply(data, &*applier as *const _ as *const c_void);
            }
            flat
        } else {
            StrongObj::null()
        }
    };
    dev_new_library_from_nsdata(this, nsdata.as_ptr(), "dispatch_data", error)
}

unsafe extern "C" fn dev_new_library_with_url(
    this: *mut AnyObject,
    _cmd: Sel,
    url: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    if url.is_null() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FILE_NOT_FOUND,
                "Nil library URL",
            ),
        );
        return ptr::null_mut();
    }
    let mut read_err: *mut AnyObject = ptr::null_mut();
    let nsdata: *mut AnyObject = msg_send![
        class!(NSData),
        dataWithContentsOfURL: url,
        options: NS_DATA_READING_MAPPED_IF_SAFE,
        error: &mut read_err
    ];
    let path_obj: *mut AnyObject = msg_send![url, path];
    let path_s = ns_utf8(path_obj).unwrap_or_else(|| "url".to_string());
    if nsdata.is_null() {
        write_error(error, read_err);
        let desc = if !read_err.is_null() {
            let d: *mut AnyObject = msg_send![read_err, localizedDescription];
            ns_utf8(d).unwrap_or_else(|| "?".to_string())
        } else {
            "?".to_string()
        };
        os_log_error(&format!(
            "XnuCpuMetal: newLibraryWithURL read failed (url={path_s}): {desc}"
        ));
        return ptr::null_mut();
    }
    dev_new_library_from_nsdata(this, nsdata, &path_s, error)
}

unsafe extern "C" fn dev_new_library_with_file(
    this: *mut AnyObject,
    cmd: Sel,
    filepath: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: filepath];
    dev_new_library_with_url(this, cmd, url, error)
}

unsafe extern "C" fn dev_new_default_library_with_bundle(
    this: *mut AnyObject,
    cmd: Sel,
    bundle: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let name = ns_string("default");
    let ext = ns_string("metallib");
    let url: *mut AnyObject = msg_send![bundle, URLForResource: name.as_ptr(), withExtension: ext.as_ptr()];
    if url.is_null() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_FILE_NOT_FOUND,
                "Bundle has no default.metallib",
            ),
        );
        return ptr::null_mut();
    }
    dev_new_library_with_url(this, cmd, url, error)
}

unsafe extern "C" fn dev_new_default_library(this: *mut AnyObject, cmd: Sel) -> *mut AnyObject {
    let main_bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
    dev_new_default_library_with_bundle(this, cmd, main_bundle, ptr::null_mut())
}

unsafe extern "C" fn dev_new_library_with_source(
    this: *mut AnyObject,
    _cmd: Sel,
    source: *mut AnyObject,
    options: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let Some(src_str) = ns_utf8(source) else {
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_COMPILE_FAILURE, "Nil source"),
        );
        return ptr::null_mut();
    };
    let args = compile_arguments(options);
    let req = build_source_codegen_request(src_str.as_bytes(), &args);
    let out = codegen_request(13, &req);
    let Some(metallib) = out.metallib else {
        let fail = out
            .failure
            .unwrap_or_else(|| "Metal source compilation failed".to_string());
        if trace_on() {
            eprintln!("XCM newLibraryWithSource failed: {fail}");
        }
        let fail_ns = ns_string(&fail);
        write_error(
            error,
            xcm_error_with_ns_desc(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                fail_ns.as_ptr(),
            ),
        );
        return ptr::null_mut();
    };
    let lib = dev_new_library_from_nsdata(this, metallib.as_ptr(), "source", error);
    if !lib.is_null() {
        if let Some(w) = out.warnings {
            if !w.is_empty() && !error.is_null() {
                let w_ns = ns_string(&w);
                *error =
                    xcm_error_with_ns_desc(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_COMPILE_WARNING, w_ns.as_ptr());
            }
        }
    }
    lib
}

unsafe extern "C" fn dev_new_library_with_source_async(
    this: *mut AnyObject,
    cmd: Sel,
    source: *mut AnyObject,
    options: *mut AnyObject,
    handler: *const c_void,
) {
    let dev_ref = StrongObj::retain(this);
    let src_ref = StrongObj::retain(source);
    let opt_ref = StrongObj::retain(options);
    let h = OwnedBlock::copy_from(handler);
    dispatch_async_closure(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), move || {
        let mut err: *mut AnyObject = ptr::null_mut();
        let lib = StrongObj::from_owned(dev_new_library_with_source(
            dev_ref.as_ptr(),
            cmd,
            src_ref.as_ptr(),
            opt_ref.as_ptr(),
            &mut err,
        ));
        if !h.is_null() {
            h.invoke_2(lib.as_ptr(), err);
        }
    });
}

unsafe extern "C" fn dev_new_library_with_stitched(
    this: *mut AnyObject,
    _cmd: Sel,
    d: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let graphs: *mut AnyObject = if d.is_null() {
        ptr::null_mut()
    } else {
        msg_send![d, functionGraphs]
    };
    let functions: *mut AnyObject = if d.is_null() {
        ptr::null_mut()
    } else {
        msg_send![d, functions]
    };
    let g_count: usize = if graphs.is_null() { 0 } else { msg_send![graphs, count] };
    let f_count: usize = if functions.is_null() {
        0
    } else {
        msg_send![functions, count]
    };
    if g_count == 0 || f_count == 0 {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                "Stitched library needs graphs and functions",
            ),
        );
        return ptr::null_mut();
    }
    let dag_raw: *mut AnyObject = msg_send![this, newDagStringWithGraphs: graphs];
    let dag_obj = StrongObj::from_owned(dag_raw);
    let dag = ns_utf8(dag_obj.as_ptr()).unwrap_or_default();
    if dag.is_empty() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                "Empty stitching DAG text",
            ),
        );
        return ptr::null_mut();
    }
    let mut bitcodes: Vec<Vec<u8>> = Vec::with_capacity(f_count);
    for i in 0..f_count {
        let fn_obj: *mut AnyObject = msg_send![functions, objectAtIndex: i];
        let bc = if is_kind_of_class(fn_obj, xcm_function_class()) {
            extract_xcm_function_bitcode(fn_obj)
        } else {
            None
        };
        let Some(bc) = bc else {
            write_error(
                error,
                xcm_error(
                    MTLLibraryErrorDomain,
                    MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                    "Missing bitcode for stitched function",
                ),
            );
            return ptr::null_mut();
        };
        bitcodes.push(bc);
    }
    let refs: Vec<&[u8]> = bitcodes.iter().map(Vec::as_slice).collect();
    let req = build_stitched_codegen_request(&dag, &refs);
    let out = codegen_request(14, &req);
    let Some(metallib) = out.metallib else {
        let fail = out
            .failure
            .unwrap_or_else(|| "Stitched library compilation failed".to_string());
        let fail_ns = ns_string(&fail);
        write_error(
            error,
            xcm_error_with_ns_desc(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                fail_ns.as_ptr(),
            ),
        );
        return ptr::null_mut();
    };
    dev_new_library_from_nsdata(this, metallib.as_ptr(), "stitched", error)
}

unsafe extern "C" fn dev_new_library_with_stitched_archive(
    this: *mut AnyObject,
    cmd: Sel,
    d: *mut AnyObject,
    _archive: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    dev_new_library_with_stitched(this, cmd, d, error)
}

unsafe extern "C" fn dev_new_library_with_stitched_async(
    this: *mut AnyObject,
    cmd: Sel,
    d: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let lib = StrongObj::from_owned(dev_new_library_with_stitched(this, cmd, d, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(lib.as_ptr(), err);
    }
}

unsafe fn log_compute_refused(where_str: &str, fn_obj: *mut AnyObject) {
    let ours = is_kind_of_class(fn_obj, xcm_function_class());
    let name = if !fn_obj.is_null() && responds_to(fn_obj, sel!(name)) {
        let n: *mut AnyObject = msg_send![fn_obj, name];
        ns_utf8(n).unwrap_or_else(|| "?".to_string())
    } else {
        "?".to_string()
    };
    let cls_name = if fn_obj.is_null() {
        "nil".to_string()
    } else {
        CStr::from_ptr(object_getClassName(fn_obj))
            .to_string_lossy()
            .into_owned()
    };
    let has_handle = ours && xcm_function_state(fn_obj).is_some_and(|st| !st.handle.is_null());
    os_log_error(&format!(
        "XnuCpuMetal: {where_str} refused: device={} function={name} class={cls_name} handle={}",
        (!xm2v_dev().is_null()) as i32,
        has_handle as i32
    ));
}

unsafe extern "C" fn dev_new_compute_pso(
    this: *mut AnyObject,
    _cmd: Sel,
    fn_obj: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let dev = xm2v_dev();
    let fn_handle = if is_kind_of_class(fn_obj, xcm_function_class()) {
        xcm_function_state(fn_obj).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    if dev.is_null() || fn_handle.is_null() {
        log_compute_refused("newComputePSO", fn_obj);
        write_error(
            error,
            xcm_error(MTLLibraryErrorDomain, MTL_LIBRARY_ERROR_INTERNAL, "Invalid function"),
        );
        return ptr::null_mut();
    }
    let pso = xm2v_compute_pipeline_new(dev, fn_handle);
    let fn_name_obj: *mut AnyObject = msg_send![fn_obj, name];
    let fn_name = ns_utf8(fn_name_obj).unwrap_or_else(|| "?".to_string());
    if pso.is_null() {
        static CPSO_FAIL: AtomicU32 = AtomicU32::new(0);
        if CPSO_FAIL.fetch_add(1, Ordering::Relaxed) < 20 {
            os_log_error(&format!(
                "XnuCpuMetal: newComputePSO failed (fn={fn_name}): {}",
                last_m2v_error()
            ));
        }
    }
    if trace_on() || pso.is_null() {
        eprintln!(
            "XCM newComputePSO({fn_name}) -> {pso:p} err={}",
            if pso.is_null() {
                last_m2v_error()
            } else {
                "ok".to_string()
            }
        );
    }
    if pso.is_null() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                "Compute PSO failed",
            ),
        );
        return ptr::null_mut();
    }
    new_xcm_compute_pipeline(pso, this).into_raw_owned()
}

unsafe extern "C" fn dev_new_compute_pso_opts(
    this: *mut AnyObject,
    cmd: Sel,
    fn_obj: *mut AnyObject,
    _opts: usize,
    refl: *mut *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    write_error(refl, ptr::null_mut());
    dev_new_compute_pso(this, cmd, fn_obj, error)
}

unsafe fn collect_linked_functions(
    linked: *mut AnyObject,
    pub_out: &mut Vec<*mut Xm2vFunction>,
    priv_out: &mut Vec<*mut Xm2vFunction>,
) {
    if linked.is_null() {
        return;
    }
    let push = |arr: *mut AnyObject, dst: &mut Vec<*mut Xm2vFunction>| {
        if arr.is_null() {
            return;
        }
        let n: usize = msg_send![arr, count];
        for i in 0..n {
            let f: *mut AnyObject = msg_send![arr, objectAtIndex: i];
            if is_kind_of_class(f, xcm_function_class()) {
                if let Some(st) = xcm_function_state(f) {
                    if !st.handle.is_null() {
                        dst.push(st.handle);
                    }
                }
            }
        }
    };
    let funcs: *mut AnyObject = msg_send![linked, functions];
    let bins: *mut AnyObject = msg_send![linked, binaryFunctions];
    let privs: *mut AnyObject = msg_send![linked, privateFunctions];
    push(funcs, pub_out);
    push(bins, pub_out);
    push(privs, priv_out);
}

unsafe fn extract_stage_input(d: *mut AnyObject, out: &mut Xm2vStageInDesc) -> bool {
    *out = Xm2vStageInDesc::default();
    if d.is_null() {
        return false;
    }
    let mut used = [false; XM2V_STAGE_IN_MAX as usize];
    let attrs: *mut AnyObject = msg_send![d, attributes];
    for i in 0..XM2V_STAGE_IN_MAX {
        let a: *mut AnyObject = msg_send![attrs, objectAtIndexedSubscript: i as usize];
        if a.is_null() {
            continue;
        }
        let fmt: usize = msg_send![a, format];
        if fmt == MTL_ATTRIBUTE_FORMAT_INVALID {
            continue;
        }
        let offset: usize = msg_send![a, offset];
        let buf_idx: usize = msg_send![a, bufferIndex];
        let slot = out.attribute_count as usize;
        out.attributes[slot] = Xm2vStageInAttribute {
            index: i,
            format: fmt as u32,
            offset: offset as u32,
            buffer_index: buf_idx as u32,
        };
        out.attribute_count += 1;
        if buf_idx < XM2V_STAGE_IN_MAX as usize {
            used[buf_idx] = true;
        }
    }
    if out.attribute_count == 0 {
        return false;
    }
    let layouts: *mut AnyObject = msg_send![d, layouts];
    for i in 0..XM2V_STAGE_IN_MAX {
        if !used[i as usize] {
            continue;
        }
        let l: *mut AnyObject = msg_send![layouts, objectAtIndexedSubscript: i as usize];
        let (stride, step_fn, step_rate) = if !l.is_null() {
            let s: usize = msg_send![l, stride];
            let sf: usize = msg_send![l, stepFunction];
            let sr: usize = msg_send![l, stepRate];
            (s as u32, sf as u32, sr as u32)
        } else {
            (0, MTL_STEP_FUNCTION_THREAD_POSITION_IN_GRID_X as u32, 1)
        };
        let slot = out.layout_count as usize;
        out.layouts[slot] = Xm2vStageInLayout {
            index: i,
            stride,
            step_function: step_fn,
            step_rate,
        };
        out.layout_count += 1;
    }
    let index_type: usize = msg_send![d, indexType];
    let index_buf_idx: usize = msg_send![d, indexBufferIndex];
    out.index_type = index_type as u32;
    out.index_buffer_index = index_buf_idx as u32;
    true
}

unsafe extern "C" fn dev_new_compute_pso_desc(
    this: *mut AnyObject,
    _cmd: Sel,
    desc: *mut AnyObject,
    _opts: usize,
    refl: *mut *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    write_error(refl, ptr::null_mut());
    let dev = xm2v_dev();
    let compute_fn: *mut AnyObject = if desc.is_null() {
        ptr::null_mut()
    } else {
        msg_send![desc, computeFunction]
    };
    let fn_handle = if is_kind_of_class(compute_fn, xcm_function_class()) {
        xcm_function_state(compute_fn).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    if dev.is_null() || desc.is_null() || fn_handle.is_null() {
        log_compute_refused(
            if desc.is_null() {
                "newComputePSODesc (no descriptor)"
            } else {
                "newComputePSODesc"
            },
            compute_fn,
        );
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_INTERNAL,
                "Invalid compute pipeline descriptor",
            ),
        );
        return ptr::null_mut();
    }
    let linked: *mut AnyObject = msg_send![desc, linkedFunctions];
    let mut pub_linked = Vec::new();
    let mut priv_linked = Vec::new();
    collect_linked_functions(linked, &mut pub_linked, &mut priv_linked);

    let stage_in_obj: *mut AnyObject = msg_send![desc, stageInputDescriptor];
    let mut stage_in = Xm2vStageInDesc::default();
    let has_stage_in =
        pub_linked.is_empty() && priv_linked.is_empty() && extract_stage_input(stage_in_obj, &mut stage_in);

    let pso = if has_stage_in {
        xm2v_compute_pipeline_new_with_stage_in(dev, fn_handle, &stage_in)
    } else if pub_linked.is_empty() && priv_linked.is_empty() {
        xm2v_compute_pipeline_new(dev, fn_handle)
    } else {
        xm2v_compute_pipeline_new_with_linked(
            dev,
            fn_handle,
            if pub_linked.is_empty() {
                ptr::null()
            } else {
                pub_linked.as_ptr()
            },
            pub_linked.len() as u32,
            if priv_linked.is_empty() {
                ptr::null()
            } else {
                priv_linked.as_ptr()
            },
            priv_linked.len() as u32,
        )
    };
    let fn_name_obj: *mut AnyObject = msg_send![compute_fn, name];
    let fn_name = ns_utf8(fn_name_obj).unwrap_or_else(|| "?".to_string());
    if pso.is_null() {
        static CPSO_DESC_FAIL: AtomicU32 = AtomicU32::new(0);
        if CPSO_DESC_FAIL.fetch_add(1, Ordering::Relaxed) < 20 {
            os_log_error(&format!(
                "XnuCpuMetal: newComputePSODesc failed (fn={fn_name}): {}",
                last_m2v_error()
            ));
        }
    }
    if trace_on() || pso.is_null() {
        eprintln!(
            "XCM newComputePSODesc({fn_name}, linked={}+{}) -> {pso:p} err={}",
            pub_linked.len(),
            priv_linked.len(),
            if pso.is_null() {
                last_m2v_error()
            } else {
                "ok".to_string()
            }
        );
    }
    if pso.is_null() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                "Compute PSO failed",
            ),
        );
        return ptr::null_mut();
    }
    new_xcm_compute_pipeline(pso, this).into_raw_owned()
}

unsafe extern "C" fn dev_new_compute_pso_desc_err(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    dev_new_compute_pso_desc(this, cmd, desc, 0, ptr::null_mut(), error)
}
unsafe extern "C" fn dev_new_compute_pso_async(
    this: *mut AnyObject,
    cmd: Sel,
    fn_obj: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let pso = StrongObj::from_owned(dev_new_compute_pso(this, cmd, fn_obj, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(pso.as_ptr(), err);
    }
}
unsafe extern "C" fn dev_new_compute_pso_opts_async(
    this: *mut AnyObject,
    cmd: Sel,
    fn_obj: *mut AnyObject,
    opts: usize,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let mut refl: *mut AnyObject = ptr::null_mut();
    let pso = StrongObj::from_owned(dev_new_compute_pso_opts(this, cmd, fn_obj, opts, &mut refl, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_3(pso.as_ptr(), refl, err);
    }
}
unsafe extern "C" fn dev_new_compute_pso_desc_async(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let pso = StrongObj::from_owned(dev_new_compute_pso_desc(this, cmd, desc, 0, ptr::null_mut(), &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(pso.as_ptr(), err);
    }
}
unsafe extern "C" fn dev_new_compute_pso_desc_opts_async(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    opts: usize,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let mut refl: *mut AnyObject = ptr::null_mut();
    let pso = StrongObj::from_owned(dev_new_compute_pso_desc(this, cmd, desc, opts, &mut refl, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_3(pso.as_ptr(), refl, err);
    }
}

unsafe extern "C" fn dev_new_render_pso(
    this: *mut AnyObject,
    _cmd: Sel,
    desc: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    let dev = xm2v_dev();
    let vfn: *mut AnyObject = if desc.is_null() {
        ptr::null_mut()
    } else {
        msg_send![desc, vertexFunction]
    };
    let v_handle = if is_kind_of_class(vfn, xcm_function_class()) {
        xcm_function_state(vfn).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    if dev.is_null() || desc.is_null() || v_handle.is_null() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_INTERNAL,
                "Invalid render pipeline descriptor",
            ),
        );
        return ptr::null_mut();
    }
    let mut rd = Xm2vRenderPipelineDesc {
        vertex_function: v_handle,
        ..Default::default()
    };
    let ffn: *mut AnyObject = msg_send![desc, fragmentFunction];
    if is_kind_of_class(ffn, xcm_function_class()) {
        if let Some(fst) = xcm_function_state(ffn) {
            rd.fragment_function = fst.handle;
        }
    }
    let mut v_pub = Vec::new();
    let mut v_priv = Vec::new();
    let mut f_pub = Vec::new();
    let mut f_priv = Vec::new();
    let v_linked: *mut AnyObject = msg_send![desc, vertexLinkedFunctions];
    let f_linked: *mut AnyObject = msg_send![desc, fragmentLinkedFunctions];
    collect_linked_functions(v_linked, &mut v_pub, &mut v_priv);
    collect_linked_functions(f_linked, &mut f_pub, &mut f_priv);
    rd.vertex_linked_functions = if v_pub.is_empty() { ptr::null() } else { v_pub.as_ptr() };
    rd.vertex_linked_function_count = v_pub.len() as u32;
    rd.vertex_private_linked_functions = if v_priv.is_empty() {
        ptr::null()
    } else {
        v_priv.as_ptr()
    };
    rd.vertex_private_linked_function_count = v_priv.len() as u32;
    rd.fragment_linked_functions = if f_pub.is_empty() { ptr::null() } else { f_pub.as_ptr() };
    rd.fragment_linked_function_count = f_pub.len() as u32;
    rd.fragment_private_linked_functions = if f_priv.is_empty() {
        ptr::null()
    } else {
        f_priv.as_ptr()
    };
    rd.fragment_private_linked_function_count = f_priv.len() as u32;

    rd.color_attachment_count = 8;
    let color_atts: *mut AnyObject = msg_send![desc, colorAttachments];
    for (i, dst_ca) in rd.color_attachments.iter_mut().enumerate() {
        let ca: *mut AnyObject = msg_send![color_atts, objectAtIndexedSubscript: i];
        if ca.is_null() {
            continue;
        }
        let pf: usize = msg_send![ca, pixelFormat];
        if pf != MTL_PIXEL_FORMAT_INVALID {
            let blending: Bool = msg_send![ca, isBlendingEnabled];
            let rgb_op: usize = msg_send![ca, rgbBlendOperation];
            let alpha_op: usize = msg_send![ca, alphaBlendOperation];
            let src_rgb: usize = msg_send![ca, sourceRGBBlendFactor];
            let dst_rgb: usize = msg_send![ca, destinationRGBBlendFactor];
            let src_a: usize = msg_send![ca, sourceAlphaBlendFactor];
            let dst_a: usize = msg_send![ca, destinationAlphaBlendFactor];
            let mask: usize = msg_send![ca, writeMask];
            dst_ca.pixel_format = pf as u64;
            dst_ca.blending_enabled = blending.as_bool();
            dst_ca.rgb_blend_op = rgb_op as u64;
            dst_ca.alpha_blend_op = alpha_op as u64;
            dst_ca.src_rgb_blend = src_rgb as u64;
            dst_ca.dst_rgb_blend = dst_rgb as u64;
            dst_ca.src_alpha_blend = src_a as u64;
            dst_ca.dst_alpha_blend = dst_a as u64;
            dst_ca.write_mask = mask as u64;
        }
    }
    let depth_pf: usize = msg_send![desc, depthAttachmentPixelFormat];
    let stencil_pf: usize = msg_send![desc, stencilAttachmentPixelFormat];
    let sample_cnt: usize = msg_send![desc, rasterSampleCount];
    rd.depth_attachment_pixel_format = depth_pf as u64;
    rd.stencil_attachment_pixel_format = stencil_pf as u64;
    rd.sample_count = sample_cnt as u64;

    let mut vattrs = Vec::new();
    let mut vlayouts = Vec::new();
    let vd: *mut AnyObject = msg_send![desc, vertexDescriptor];
    if !vd.is_null() {
        let attrs: *mut AnyObject = msg_send![vd, attributes];
        let layouts: *mut AnyObject = msg_send![vd, layouts];
        for i in 0..31usize {
            let a: *mut AnyObject = msg_send![attrs, objectAtIndexedSubscript: i];
            if !a.is_null() {
                let fmt: usize = msg_send![a, format];
                if fmt != MTL_VERTEX_FORMAT_INVALID {
                    let off: usize = msg_send![a, offset];
                    let bidx: usize = msg_send![a, bufferIndex];
                    vattrs.push(Xm2vVertexAttribute {
                        index: i as u32,
                        format: fmt as u64,
                        offset: off as u32,
                        buffer_index: bidx as u32,
                    });
                }
            }
            let l: *mut AnyObject = msg_send![layouts, objectAtIndexedSubscript: i];
            if !l.is_null() {
                let stride: usize = msg_send![l, stride];
                if stride != 0 || stride == MTL_BUFFER_LAYOUT_STRIDE_DYNAMIC {
                    let dyn_stride = stride == MTL_BUFFER_LAYOUT_STRIDE_DYNAMIC;
                    let step_fn: usize = msg_send![l, stepFunction];
                    let step_rate: usize = msg_send![l, stepRate];
                    vlayouts.push(Xm2vVertexLayout {
                        index: i as u32,
                        stride: if dyn_stride { 0 } else { stride as u64 },
                        step_function: step_fn as u64,
                        step_rate: step_rate as u32,
                        dynamic_stride: dyn_stride,
                    });
                }
            }
        }
    }
    rd.vertex_attributes = if vattrs.is_empty() {
        ptr::null()
    } else {
        vattrs.as_ptr()
    };
    rd.vertex_attribute_count = vattrs.len() as u32;
    rd.vertex_layouts = if vlayouts.is_empty() {
        ptr::null()
    } else {
        vlayouts.as_ptr()
    };
    rd.vertex_layout_count = vlayouts.len() as u32;

    // Tessellation descriptor fields (read only for post-tessellation vertex functions).
    let max_tess: usize = msg_send![desc, maxTessellationFactor];
    let part_mode: usize = msg_send![desc, tessellationPartitionMode];
    let factor_fmt: usize = msg_send![desc, tessellationFactorFormat];
    let factor_step: usize = msg_send![desc, tessellationFactorStepFunction];
    let out_winding: usize = msg_send![desc, tessellationOutputWindingOrder];
    let cp_idx_type: usize = msg_send![desc, tessellationControlPointIndexType];
    let scale_enabled: Bool = msg_send![desc, isTessellationFactorScaleEnabled];
    rd.tessellation.present = 1;
    rd.tessellation.max_tessellation_factor = max_tess as u32;
    rd.tessellation.partition_mode = part_mode as u32;
    rd.tessellation.factor_format = factor_fmt as u32;
    rd.tessellation.factor_step_function = factor_step as u32;
    rd.tessellation.output_winding_order = out_winding as u32;
    rd.tessellation.control_point_index_type = cp_idx_type as u32;
    rd.tessellation.factor_scale_enabled = if scale_enabled.as_bool() { 1 } else { 0 };

    let mut pso = xm2v_render_pipeline_new(dev, &rd);
    if pso.is_null() {
        let rebuild_zero_rest = |fn_obj: *mut AnyObject| -> *mut Xm2vFunction {
            if !is_kind_of_class(fn_obj, xcm_function_class()) {
                return ptr::null_mut();
            }
            let Some(xf) = xcm_function_state(fn_obj) else {
                return ptr::null_mut();
            };
            let Some(lib_st) = xcm_library_state(xf.library.as_ptr()) else {
                return ptr::null_mut();
            };
            if lib_st.handle.is_null() {
                return ptr::null_mut();
            }
            let src_obj = if !xf.source_name.is_null() {
                xf.source_name.as_ptr()
            } else {
                xf.name.as_ptr()
            };
            let Some(src_str) = ns_utf8(src_obj) else {
                return ptr::null_mut();
            };
            let Ok(csrc) = CString::new(src_str) else {
                return ptr::null_mut();
            };
            let extracted = extract_constants(xf.constant_values.as_ptr());
            xm2v_library_new_function_specialized_zero_rest(
                lib_st.handle,
                csrc.as_ptr(),
                if extracted.constants.is_empty() {
                    ptr::null()
                } else {
                    extracted.constants.as_ptr()
                },
                extracted.constants.len() as u32,
            )
        };
        let zv = rebuild_zero_rest(vfn);
        let zf = if !ffn.is_null() {
            rebuild_zero_rest(ffn)
        } else {
            ptr::null_mut()
        };
        if !zv.is_null() || !zf.is_null() {
            let mut rd2 = rd;
            if !zv.is_null() {
                rd2.vertex_function = zv;
            }
            if !zf.is_null() {
                rd2.fragment_function = zf;
            }
            pso = xm2v_render_pipeline_new(dev, &rd2);
            if trace_on() {
                let vn = ns_utf8(msg_send![vfn, name]).unwrap_or_else(|| "?".to_string());
                let fnm = if ffn.is_null() {
                    "-".to_string()
                } else {
                    ns_utf8(msg_send![ffn, name]).unwrap_or_else(|| "-".to_string())
                };
                eprintln!(
                    "XCM newRenderPSO zeroRest retry(v={vn},f={fnm}) -> {pso:p} err={}",
                    if pso.is_null() {
                        last_m2v_error()
                    } else {
                        "ok".to_string()
                    }
                );
            }
            if !zv.is_null() {
                xm2v_function_release(zv);
            }
            if !zf.is_null() {
                xm2v_function_release(zf);
            }
        }
    }

    for _attempt in 0..8 {
        if !pso.is_null() {
            break;
        }
        let err_p = xm2v_last_error();
        if err_p.is_null() {
            break;
        }
        let err_s = CStr::from_ptr(err_p).to_string_lossy();
        if let Some(missing_idx) = parse_missing_vattr_error(&err_s) {
            if vattrs.iter().any(|a| a.index == missing_idx) {
                break;
            }
            let buf_idx = vlayouts.first().map_or(0, |l| l.index);
            if vlayouts.is_empty() {
                vlayouts.push(Xm2vVertexLayout {
                    index: 0,
                    stride: 16,
                    step_function: MTL_VERTEX_STEP_FUNCTION_CONSTANT as u64,
                    step_rate: 0,
                    dynamic_stride: false,
                });
            }
            vattrs.push(Xm2vVertexAttribute {
                index: missing_idx,
                format: MTL_VERTEX_FORMAT_FLOAT4 as u64,
                offset: 0,
                buffer_index: buf_idx,
            });
            rd.vertex_attributes = vattrs.as_ptr();
            rd.vertex_attribute_count = vattrs.len() as u32;
            rd.vertex_layouts = vlayouts.as_ptr();
            rd.vertex_layout_count = vlayouts.len() as u32;
            pso = xm2v_render_pipeline_new(dev, &rd);
            if trace_on() {
                eprintln!(
                    "XCM newRenderPSO missing-vattr({missing_idx}) retry -> {pso:p} err={}",
                    if pso.is_null() {
                        last_m2v_error()
                    } else {
                        "ok".to_string()
                    }
                );
            }
            continue;
        }
        if let Some(missing_idx) = parse_missing_color_error(&err_s) {
            let idx = missing_idx as usize;
            if rd.color_attachments[idx].pixel_format != 0 {
                break;
            }
            let fallback_fmt = if rd.color_attachments[0].pixel_format != 0 {
                rd.color_attachments[0].pixel_format
            } else {
                MTL_PIXEL_FORMAT_RGBA16_FLOAT as u64
            };
            rd.color_attachments[idx].pixel_format = fallback_fmt;
            rd.color_attachments[idx].write_mask = MTL_COLOR_WRITE_MASK_ALL as u64;
            pso = xm2v_render_pipeline_new(dev, &rd);
            if trace_on() {
                eprintln!(
                    "XCM newRenderPSO missing-color({missing_idx}) retry -> {pso:p} err={}",
                    if pso.is_null() {
                        last_m2v_error()
                    } else {
                        "ok".to_string()
                    }
                );
            }
            continue;
        }
        break;
    }

    let vn_obj: *mut AnyObject = msg_send![vfn, name];
    let fn_obj_name: *mut AnyObject = if ffn.is_null() {
        ptr::null_mut()
    } else {
        msg_send![ffn, name]
    };
    let vn = ns_utf8(vn_obj).unwrap_or_else(|| "?".to_string());
    let fnm = ns_utf8(fn_obj_name).unwrap_or_else(|| "-".to_string());

    if pso.is_null() {
        static PSO_FAIL: AtomicU32 = AtomicU32::new(0);
        if PSO_FAIL.fetch_add(1, Ordering::Relaxed) < 20 {
            os_log_error(&format!(
                "XnuCpuMetal: newRenderPSO failed (v={vn} f={fnm} fmt0={}): {}",
                rd.color_attachments[0].pixel_format,
                last_m2v_error()
            ));
        }
    }
    if trace_on() || pso.is_null() {
        let c0 = rd.color_attachments[0];
        eprintln!(
            "XCM newRenderPSO(v={vn},f={fnm}, fmt0={} blend={}[op={}/{} rgb={},{} a={},{}] mask=0x{:x}, vl={}+{}, fl={}+{}) -> {pso:p} err={}",
            c0.pixel_format, c0.blending_enabled as i32,
            c0.rgb_blend_op, c0.alpha_blend_op, c0.src_rgb_blend, c0.dst_rgb_blend,
            c0.src_alpha_blend, c0.dst_alpha_blend, c0.write_mask,
            v_pub.len(), v_priv.len(), f_pub.len(), f_priv.len(),
            if pso.is_null() { last_m2v_error() } else { "ok".to_string() }
        );
    }
    if pso.is_null() {
        write_error(
            error,
            xcm_error(
                MTLLibraryErrorDomain,
                MTL_LIBRARY_ERROR_COMPILE_FAILURE,
                "Render PSO failed",
            ),
        );
        return ptr::null_mut();
    }
    let rp = new_xcm_render_pipeline(pso, this);
    if let Some(rpst) = xcm_render_pipeline_state_mut(rp.as_ptr()) {
        rpst.v_name = ns_copy(vn_obj);
        rpst.f_name = ns_copy(fn_obj_name);
        rpst.blend_enabled = rd.color_attachments[0].blending_enabled;
        rpst.write_mask = rd.color_attachments[0].write_mask;
    }
    rp.into_raw_owned()
}

unsafe extern "C" fn dev_new_render_pso_opts(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    _opts: usize,
    refl: *mut *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    write_error(refl, ptr::null_mut());
    dev_new_render_pso(this, cmd, desc, error)
}
unsafe extern "C" fn dev_new_render_pso_async(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let pso = StrongObj::from_owned(dev_new_render_pso(this, cmd, desc, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(pso.as_ptr(), err);
    }
}
unsafe extern "C" fn dev_new_render_pso_opts_async(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    opts: usize,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let mut refl: *mut AnyObject = ptr::null_mut();
    let pso = StrongObj::from_owned(dev_new_render_pso_opts(this, cmd, desc, opts, &mut refl, &mut err));
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_3(pso.as_ptr(), refl, err);
    }
}

unsafe extern "C" fn dev_new_sampler(this: *mut AnyObject, _cmd: Sel, desc: *mut AnyObject) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    let min_f: usize = msg_send![desc, minFilter];
    let mag_f: usize = msg_send![desc, magFilter];
    let mip_f: usize = msg_send![desc, mipFilter];
    let s_addr: usize = msg_send![desc, sAddressMode];
    let t_addr: usize = msg_send![desc, tAddressMode];
    let r_addr: usize = msg_send![desc, rAddressMode];
    let max_aniso: usize = msg_send![desc, maxAnisotropy];
    let cmp: usize = msg_send![desc, compareFunction];
    let lod_min: f32 = msg_send![desc, lodMinClamp];
    let lod_max: f32 = msg_send![desc, lodMaxClamp];
    let norm: Bool = msg_send![desc, normalizedCoordinates];
    let sd = Xm2vSamplerDesc {
        min_filter: min_f as u64,
        mag_filter: mag_f as u64,
        mip_filter: mip_f as u64,
        s_address_mode: s_addr as u64,
        t_address_mode: t_addr as u64,
        r_address_mode: r_addr as u64,
        max_anisotropy: max_aniso as u64,
        compare_function: cmp as u64,
        lod_min_clamp: lod_min,
        lod_max_clamp: lod_max,
        normalized_coordinates: norm.as_bool(),
    };
    let s = xm2v_sampler_new(dev, &sd);
    if s.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_sampler(s, this).into_raw_owned()
    }
}

unsafe extern "C" fn dev_new_depth_stencil(this: *mut AnyObject, _cmd: Sel, desc: *mut AnyObject) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    let cmp: usize = msg_send![desc, depthCompareFunction];
    let write: Bool = msg_send![desc, isDepthWriteEnabled];
    let fill_stencil = |s: *mut AnyObject, dst: &mut Xm2vStencilDesc| {
        if s.is_null() {
            return;
        }
        let scmp: usize = msg_send![s, stencilCompareFunction];
        let sfail: usize = msg_send![s, stencilFailureOperation];
        let dfail: usize = msg_send![s, depthFailureOperation];
        let dpass: usize = msg_send![s, depthStencilPassOperation];
        let rmask: u32 = msg_send![s, readMask];
        let wmask: u32 = msg_send![s, writeMask];
        dst.enabled = true;
        dst.stencil_compare_function = scmp as u64;
        dst.stencil_failure_operation = sfail as u64;
        dst.depth_failure_operation = dfail as u64;
        dst.depth_stencil_pass_operation = dpass as u64;
        dst.read_mask = rmask;
        dst.write_mask = wmask;
    };
    let mut dsd = Xm2vDepthStencilDesc {
        depth_compare_function: cmp as u64,
        depth_write_enabled: write.as_bool(),
        ..Default::default()
    };
    let front: *mut AnyObject = msg_send![desc, frontFaceStencil];
    let back: *mut AnyObject = msg_send![desc, backFaceStencil];
    fill_stencil(front, &mut dsd.front_face_stencil);
    fill_stencil(back, &mut dsd.back_face_stencil);
    let ds = xm2v_depth_stencil_new(dev, &dsd);
    if ds.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_depth_stencil(ds, this).into_raw_owned()
    }
}

unsafe extern "C" fn dev_new_event(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() {
        return ptr::null_mut();
    }
    let ev = xm2v_event_new(dev);
    if ev.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_event(ev, this).into_raw_owned()
    }
}
unsafe extern "C" fn dev_new_shared_event(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() {
        return ptr::null_mut();
    }
    let ev = xm2v_shared_event_new(dev);
    if ev.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_shared_event(ev).into_raw_owned()
    }
}
unsafe extern "C" fn dev_new_shared_event_opts(this: *mut AnyObject, cmd: Sel, _opts: usize) -> *mut AnyObject {
    dev_new_shared_event(this, cmd)
}
unsafe extern "C" fn dev_new_shared_event_handle(
    _this: *mut AnyObject,
    _cmd: Sel,
    handle: *mut AnyObject,
) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() || !is_kind_of_class(handle, xcm_shared_event_handle_class()) {
        return ptr::null_mut();
    }
    let Some(hst) = xcm_shared_event_handle_state(handle) else {
        return ptr::null_mut();
    };
    let ev = xm2v_shared_event_new_with_handle(dev, hst.handle);
    if ev.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_shared_event(ev).into_raw_owned()
    }
}
unsafe extern "C" fn dev_new_fence(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    let dev = xm2v_dev();
    if dev.is_null() {
        return ptr::null_mut();
    }
    let f = xm2v_fence_new(dev);
    if f.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_fence(f, this).into_raw_owned()
    }
}
unsafe extern "C" fn dev_new_heap(this: *mut AnyObject, _cmd: Sel, desc: *mut AnyObject) -> *mut AnyObject {
    if trace_on() {
        let (sz, st): (usize, usize) = if desc.is_null() {
            (0, 0)
        } else {
            (msg_send![desc, size], msg_send![desc, storageMode])
        };
        eprintln!("XCM newHeap(size={sz} storage={st})");
    }
    if desc.is_null() {
        return ptr::null_mut();
    }
    new_xcm_heap(this, desc).into_raw_owned()
}
unsafe extern "C" fn dev_heap_tex_size_and_align(
    _this: *mut AnyObject,
    _cmd: Sel,
    desc: *mut AnyObject,
) -> MTLSizeAndAlign {
    let (w, h, d): (usize, usize, usize) = if desc.is_null() {
        (1, 1, 1)
    } else {
        let ww: usize = msg_send![desc, width];
        let hh: usize = msg_send![desc, height];
        let dd: usize = msg_send![desc, depth];
        (ww.max(1), hh.max(1), dd.max(1))
    };
    let sz = (w * h * d * 16 + 255) & !255usize;
    MTLSizeAndAlign { size: sz, align: 256 }
}
unsafe extern "C" fn dev_heap_buf_size_and_align(
    _this: *mut AnyObject,
    _cmd: Sel,
    len: usize,
    _opts: usize,
) -> MTLSizeAndAlign {
    MTLSizeAndAlign { size: len, align: 256 }
}

unsafe extern "C" fn dev_target_device_arch(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    static ARCH: OnceLock<StrongObj> = OnceLock::new();
    ARCH.get_or_init(|| {
        let mut ty: i32 = 0x0100_0017;
        let mut subtype: i32 = 0;
        if let Ok(v) = std::env::var("XNU_CPU_METAL_ARCH_TYPE") {
            if let Ok(n) = parse_int(&v) {
                ty = n as i32;
            }
        }
        if let Ok(v) = std::env::var("XNU_CPU_METAL_ARCH_SUBTYPE") {
            if let Ok(n) = parse_int(&v) {
                subtype = n as i32;
            }
        }
        let cls = objc_getClass(c"MTLTargetDeviceArchitecture".as_ptr());
        let obj = if !cls.is_null() {
            let a: *mut AnyObject = msg_send![cls, alloc];
            let a: *mut AnyObject = msg_send![a, init];
            let _: () = msg_send![a, setCpuType: ty as u32];
            let _: () = msg_send![a, setSubType: subtype as u32];
            let mut dv = 0u64;
            if let Ok(v) = std::env::var("XNU_CPU_METAL_DRIVER_VERSION") {
                if let Ok(n) = parse_u64(&v) {
                    dv = n;
                }
            }
            let _: () = msg_send![a, setDriverVersion: dv];
            StrongObj::from_owned(a)
        } else {
            StrongObj::null()
        };
        if trace_on() {
            eprintln!(
                "XCM targetDeviceArchitecture -> {:p} (0x{ty:x}/{subtype})",
                obj.as_ptr()
            );
        }
        obj
    })
    .to_autoreleased()
}

fn parse_int(s: &str) -> Result<i64, std::num::ParseIntError> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16)
    } else {
        s.parse()
    }
}

fn parse_u64(s: &str) -> Result<u64, std::num::ParseIntError> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16)
    } else {
        s.parse()
    }
}

unsafe extern "C" fn dev_noop(_this: *mut AnyObject, _cmd: Sel) {}
unsafe extern "C" fn dev_noop_bool(_this: *mut AnyObject, _cmd: Sel, _b: Bool) {}
unsafe extern "C" fn dev_noop_reserve(_this: *mut AnyObject, _cmd: Sel, _a: usize, _b: *mut usize, _c: usize) {}
unsafe extern "C" fn dev_zero_u(_this: *mut AnyObject, _cmd: Sel) -> usize {
    0
}
unsafe extern "C" fn dev_zero_u1(_this: *mut AnyObject, _cmd: Sel, _a: usize) -> usize {
    0
}
unsafe extern "C" fn dev_single_fp(_this: *mut AnyObject, _cmd: Sel) -> usize {
    0x54
}
unsafe extern "C" fn dev_half_fp(_this: *mut AnyObject, _cmd: Sel) -> usize {
    0xe
}
unsafe extern "C" fn dev_sparse_tile(_this: *mut AnyObject, _cmd: Sel, _a: usize, _b: usize, _c: usize) -> MTLSize {
    MTLSize::default()
}
unsafe extern "C" fn dev_sparse_tile_page(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: usize,
    _b: usize,
    _c: usize,
    _d: isize,
) -> MTLSize {
    MTLSize::default()
}
unsafe extern "C" fn dev_tile_size_sparse(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: isize,
    _b: usize,
    _c: usize,
    _d: usize,
) -> MTLSize {
    MTLSize::default()
}
unsafe extern "C" fn dev_nil1(_this: *mut AnyObject, _cmd: Sel, _a: *mut AnyObject) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn dev_nil_ptr1(_this: *mut AnyObject, _cmd: Sel, _a: *mut c_void) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn dev_nil2(_this: *mut AnyObject, _cmd: Sel, _a: *mut AnyObject, _b: Bool) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn dev_nil_res_grp(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: *const *mut AnyObject,
    _b: usize,
) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn dev_nil_icb(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: *mut AnyObject,
    _b: usize,
    _c: usize,
) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn dev_nil_tex_nocopy(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: *mut c_void,
    _b: usize,
    _c: *mut AnyObject,
    _d: *mut AnyObject,
) -> *mut AnyObject {
    ptr::null_mut()
}
unsafe extern "C" fn dev_no_map_sample(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: *mut c_void,
    _b: usize,
    _c: usize,
) -> Bool {
    Bool::NO
}
unsafe extern "C" fn dev_new_tile_pso(
    _this: *mut AnyObject,
    _cmd: Sel,
    _desc: *mut AnyObject,
    error: *mut *mut AnyObject,
) -> *mut AnyObject {
    write_error(
        error,
        xcm_error(
            MTLLibraryErrorDomain,
            MTL_LIBRARY_ERROR_UNSUPPORTED,
            "Tile render pipelines not supported on CPU device",
        ),
    );
    ptr::null_mut()
}
unsafe extern "C" fn dev_new_tile_pso_async(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
    handler: *const c_void,
) {
    let mut err: *mut AnyObject = ptr::null_mut();
    let pso = dev_new_tile_pso(this, cmd, desc, &mut err);
    if !handler.is_null() {
        OwnedBlock::copy_from(handler).invoke_2(pso, err);
    }
}
unsafe extern "C" fn dev_new_buffer_with_descriptor(
    this: *mut AnyObject,
    cmd: Sel,
    desc: *mut AnyObject,
) -> *mut AnyObject {
    if xm2v_dev().is_null() || desc.is_null() {
        return ptr::null_mut();
    }
    let len: usize = if responds_to(desc, sel!(length)) {
        msg_send![desc, length]
    } else {
        0
    };
    if len == 0 {
        return ptr::null_mut();
    }
    let opts: usize = if responds_to(desc, sel!(resourceOptions)) {
        msg_send![desc, resourceOptions]
    } else {
        MTL_RESOURCE_STORAGE_MODE_SHARED
    };
    let contents: *mut c_void = if responds_to(desc, sel!(contents)) {
        msg_send![desc, contents]
    } else {
        ptr::null_mut()
    };
    let no_copy = if responds_to(desc, sel!(noCopy)) {
        let b: Bool = msg_send![desc, noCopy];
        b.as_bool()
    } else {
        false
    };
    if !contents.is_null() && no_copy {
        let dealloc: *const c_void = if responds_to(desc, sel!(deallocator)) {
            msg_send![desc, deallocator]
        } else {
            ptr::null()
        };
        return dev_new_buffer_nocopy(this, cmd, contents, len, opts, dealloc);
    }
    if !contents.is_null() {
        return dev_new_buffer_bytes(this, cmd, contents, len, opts);
    }
    dev_new_buffer_len(this, cmd, len, opts)
}

fn create_backend_device_class() -> *const AnyClass {
    static CLS: OnceLock<usize> = OnceLock::new();
    *CLS.get_or_init(|| unsafe {
        let mut base = objc_getClass(c"_MTLDevice".as_ptr());
        if base.is_null() {
            base = class!(NSObject);
        }
        let cls = objc_allocateClassPair(base, c"XcmBackendDevice".as_ptr(), 0);
        if cls.is_null() {
            return objc_getClass(c"XcmBackendDevice".as_ptr()) as usize;
        }
        let entries: &[(&CStr, *const c_void, &CStr)] = &[
            (c"name", dev_name as *const c_void, c"@16@0:8"),
            (c"model", dev_name as *const c_void, c"@16@0:8"),
            (c"productName", dev_name as *const c_void, c"@16@0:8"),
            (
                c"targetDeviceArchitecture",
                dev_target_device_arch as *const c_void,
                c"@16@0:8",
            ),
            (c"registryID", dev_registry_id as *const c_void, c"Q16@0:8"),
            (c"isLowPower", dev_no as *const c_void, c"B16@0:8"),
            (c"isHeadless", dev_no as *const c_void, c"B16@0:8"),
            (c"isRemovable", dev_no as *const c_void, c"B16@0:8"),
            (c"hasUnifiedMemory", dev_no as *const c_void, c"B16@0:8"),
            (c"maxBufferLength", dev_max_buffer_length as *const c_void, c"Q16@0:8"),
            (
                c"maxThreadsPerThreadgroup",
                dev_max_threads_per_tg as *const c_void,
                c"{?=QQQ}16@0:8",
            ),
            (c"maxTextureWidth2D", dev_max_tex_2d as *const c_void, c"Q16@0:8"),
            (c"maxTextureHeight2D", dev_max_tex_2d as *const c_void, c"Q16@0:8"),
            (c"maxTextureWidth1D", dev_max_tex_2d as *const c_void, c"Q16@0:8"),
            (c"maxTextureWidth3D", dev_max_tex_3d as *const c_void, c"Q16@0:8"),
            (c"maxTextureHeight3D", dev_max_tex_3d as *const c_void, c"Q16@0:8"),
            (c"maxTextureDepth3D", dev_max_tex_3d as *const c_void, c"Q16@0:8"),
            (c"maxTextureLayers", dev_max_tex_3d as *const c_void, c"Q16@0:8"),
            (c"maxColorAttachments", dev_max_color_att as *const c_void, c"Q16@0:8"),
            (c"maxViewportCount", dev_align_16 as *const c_void, c"Q16@0:8"),
            (
                c"maxArgumentBufferSamplerCount",
                dev_align_16 as *const c_void,
                c"Q16@0:8",
            ),
            (
                c"maxThreadgroupMemoryLength",
                dev_max_tg_mem as *const c_void,
                c"Q16@0:8",
            ),
            (
                c"minimumLinearTextureAlignmentForPixelFormat:",
                dev_align_16_fmt as *const c_void,
                c"Q24@0:8Q16",
            ),
            (
                c"minimumTextureBufferAlignmentForPixelFormat:",
                dev_align_16_fmt as *const c_void,
                c"Q24@0:8Q16",
            ),
            (
                c"linearTextureAlignmentBytes",
                dev_align_16 as *const c_void,
                c"Q16@0:8",
            ),
            (
                c"iosurfaceTextureAlignmentBytes",
                dev_align_16 as *const c_void,
                c"Q16@0:8",
            ),
            (
                c"iosurfaceReadOnlyTextureAlignmentBytes",
                dev_align_16 as *const c_void,
                c"Q16@0:8",
            ),
            (
                c"deviceLinearTextureAlignmentBytes",
                dev_align_16 as *const c_void,
                c"Q16@0:8",
            ),
            (
                c"deviceLinearReadOnlyTextureAlignmentBytes",
                dev_align_16 as *const c_void,
                c"Q16@0:8",
            ),
            (c"readWriteTextureSupport", dev_rw_tex_tier as *const c_void, c"Q16@0:8"),
            (c"argumentBuffersSupport", dev_arg_buf_tier as *const c_void, c"Q16@0:8"),
            (c"supportsSharedStorageTextures", dev_yes as *const c_void, c"B16@0:8"),
            (c"supportsRenderToLinearTextures", dev_yes as *const c_void, c"B16@0:8"),
            (
                c"supportsLinearTextureFromSharedBuffer",
                dev_yes as *const c_void,
                c"B16@0:8",
            ),
            (c"supportsTextureSwizzle", dev_yes as *const c_void, c"B16@0:8"),
            (
                c"supportsNonPrivateDepthStencilTextures",
                dev_yes as *const c_void,
                c"B16@0:8",
            ),
            (c"supportsUnalignedVertexFetch", dev_yes as *const c_void, c"B16@0:8"),
            (
                c"supportsBaseVertexInstanceDrawing",
                dev_yes as *const c_void,
                c"B16@0:8",
            ),
            (c"supportsTessellation", dev_yes as *const c_void, c"B16@0:8"),
            (
                c"maxTessellationFactor",
                dev_max_tessellation_factor as *const c_void,
                c"Q16@0:8",
            ),
            (c"supportsDepthClipMode", dev_yes as *const c_void, c"B16@0:8"),
            (c"supportsTextureCubeArray", dev_yes as *const c_void, c"B16@0:8"),
            (
                c"supportsNonUniformThreadgroupSize",
                dev_yes as *const c_void,
                c"B16@0:8",
            ),
            (c"supportsProgrammableBlending", dev_yes as *const c_void, c"B16@0:8"),
            (c"isFramebufferReadSupported", dev_yes as *const c_void, c"B16@0:8"),
            (
                c"isDepth24Stencil8PixelFormatSupported",
                dev_no as *const c_void,
                c"B16@0:8",
            ),
            (
                c"sparseTileSizeWithTextureType:pixelFormat:sampleCount:",
                dev_sparse_tile as *const c_void,
                c"{?=QQQ}40@0:8Q16Q24Q32",
            ),
            (
                c"sparseTileSizeWithTextureType:pixelFormat:sampleCount:sparsePageSize:",
                dev_sparse_tile_page as *const c_void,
                c"{?=QQQ}48@0:8Q16Q24Q32q40",
            ),
            (
                c"tileSizeWithSparsePageSize:textureType:pixelFormat:sampleCount:",
                dev_tile_size_sparse as *const c_void,
                c"{?=QQQ}48@0:8q16Q24Q32Q40",
            ),
            (
                c"supportsTextureSampleCount:",
                dev_supports_sample_count as *const c_void,
                c"B24@0:8Q16",
            ),
            (
                c"supportsSampleCount:",
                dev_supports_sample_count as *const c_void,
                c"B24@0:8Q16",
            ),
            (
                c"supportsFeatureSet:",
                dev_supports_feature_set as *const c_void,
                c"B24@0:8Q16",
            ),
            (c"supportsFamily:", dev_supports_family as *const c_void, c"B24@0:8q16"),
            (c"singleFPConfig", dev_single_fp as *const c_void, c"Q16@0:8"),
            (c"doubleFPConfig", dev_zero_u as *const c_void, c"Q16@0:8"),
            (c"halfFPConfig", dev_half_fp as *const c_void, c"Q16@0:8"),
            (c"metalAssertionsEnabled", dev_no as *const c_void, c"B16@0:8"),
            (
                c"setMetalAssertionsEnabled:",
                dev_noop_bool as *const c_void,
                c"v20@0:8B16",
            ),
            (
                c"copyIOSurfaceSharedTextureProperties:",
                dev_nil1 as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"mapShaderSampleBufferWithBuffer:capacity:size:",
                dev_no_map_sample as *const c_void,
                c"B40@0:8^{?=III}16Q24Q32",
            ),
            (c"unmapShaderSampleBuffer", dev_noop as *const c_void, c"v16@0:8"),
            (
                c"newBufferWithDescriptor:",
                dev_new_buffer_with_descriptor as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"newBufferWithIOSurface:",
                dev_nil_ptr1 as *const c_void,
                c"@24@0:8^{__IOSurface=}16",
            ),
            (
                c"newIndirectCommandBufferWithDescriptor:maxCount:options:",
                dev_nil_icb as *const c_void,
                c"@40@0:8@16Q24Q32",
            ),
            (
                c"newIndirectComputeCommandEncoderWithBuffer:",
                dev_nil1 as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"newIndirectRenderCommandEncoderWithBuffer:",
                dev_nil1 as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"newRenderPipelineStateWithTileDescriptor:error:",
                dev_new_tile_pso as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newRenderPipelineStateWithTileDescriptor:completionHandler:",
                dev_new_tile_pso_async as *const c_void,
                c"v32@0:8@16@?24",
            ),
            (
                c"newResourceGroupFromResources:count:",
                dev_nil_res_grp as *const c_void,
                c"@32@0:8r^@16Q24",
            ),
            (
                c"newTextureLayoutWithDescriptor:isHeapOrBufferBacked:",
                dev_nil2 as *const c_void,
                c"@28@0:8@16B24",
            ),
            (
                c"newTextureWithBytesNoCopy:length:descriptor:deallocator:",
                dev_nil_tex_nocopy as *const c_void,
                c"@48@0:8^v16Q24@32@?40",
            ),
            (
                c"newVisibleFunctionTableWithDescriptor:",
                dev_nil1 as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"reserveResourceIndicesForResourceType:indices:indexCount:",
                dev_noop_reserve as *const c_void,
                c"v40@0:8Q16^Q24Q32",
            ),
            (
                c"resourcePatchingTypeForResourceType:",
                dev_zero_u1 as *const c_void,
                c"Q24@0:8Q16",
            ),
            (c"newCommandQueue", dev_new_command_queue as *const c_void, c"@16@0:8"),
            (
                c"newCommandQueueWithMaxCommandBufferCount:",
                dev_new_command_queue_max as *const c_void,
                c"@24@0:8Q16",
            ),
            (
                c"newBufferWithLength:options:",
                dev_new_buffer_len as *const c_void,
                c"@32@0:8Q16Q24",
            ),
            (
                c"newBufferWithBytes:length:options:",
                dev_new_buffer_bytes as *const c_void,
                c"@40@0:8^v16Q24Q32",
            ),
            (
                c"newBufferWithBytesNoCopy:length:options:deallocator:",
                dev_new_buffer_nocopy as *const c_void,
                c"@48@0:8^v16Q24Q32@?40",
            ),
            (c"xcmNoCopyStats", dev_nocopy_stats as *const c_void, c"@16@0:8"),
            (
                c"newTextureWithDescriptor:",
                dev_new_texture as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"newTiledTextureWithDescriptor:offset:bytesPerRow:",
                dev_new_tiled_texture as *const c_void,
                c"@40@0:8@16Q24Q32",
            ),
            (
                c"newTextureWithDescriptor:iosurface:plane:",
                dev_new_texture_iosurface as *const c_void,
                c"@40@0:8@16^{__IOSurface=}24Q32",
            ),
            (
                c"newTextureWithDescriptor:iosurface:plane:slice:",
                dev_new_texture_iosurface_slice as *const c_void,
                c"@48@0:8@16^{__IOSurface=}24Q32Q40",
            ),
            (
                c"newDefaultLibrary",
                dev_new_default_library as *const c_void,
                c"@16@0:8",
            ),
            (
                c"newDefaultLibraryWithBundle:error:",
                dev_new_default_library_with_bundle as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newLibraryWithSource:options:error:",
                dev_new_library_with_source as *const c_void,
                c"@40@0:8@16@24^@32",
            ),
            (
                c"newLibraryWithSource:options:completionHandler:",
                dev_new_library_with_source_async as *const c_void,
                c"v40@0:8@16@24@?32",
            ),
            (
                c"newLibraryWithData:error:",
                dev_new_library_with_data as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newLibraryWithURL:error:",
                dev_new_library_with_url as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newLibraryWithFile:error:",
                dev_new_library_with_file as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newLibraryWithStitchedDescriptor:error:",
                dev_new_library_with_stitched as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newLibraryWithStitchedDescriptor:destinationBinaryArchive:error:",
                dev_new_library_with_stitched_archive as *const c_void,
                c"@40@0:8@16@24^@32",
            ),
            (
                c"newLibraryWithStitchedDescriptor:completionHandler:",
                dev_new_library_with_stitched_async as *const c_void,
                c"v32@0:8@16@?24",
            ),
            (
                c"newComputePipelineStateWithFunction:error:",
                dev_new_compute_pso as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newComputePipelineStateWithFunction:options:reflection:error:",
                dev_new_compute_pso_opts as *const c_void,
                c"@48@0:8@16Q24^@32^@40",
            ),
            (
                c"newComputePipelineStateWithDescriptor:options:reflection:error:",
                dev_new_compute_pso_desc as *const c_void,
                c"@48@0:8@16Q24^@32^@40",
            ),
            (
                c"newComputePipelineStateWithFunction:completionHandler:",
                dev_new_compute_pso_async as *const c_void,
                c"v32@0:8@16@?24",
            ),
            (
                c"newComputePipelineStateWithFunction:options:completionHandler:",
                dev_new_compute_pso_opts_async as *const c_void,
                c"v40@0:8@16Q24@?32",
            ),
            (
                c"newComputePipelineStateWithDescriptor:error:",
                dev_new_compute_pso_desc_err as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newComputePipelineStateWithDescriptor:completionHandler:",
                dev_new_compute_pso_desc_async as *const c_void,
                c"v32@0:8@16@?24",
            ),
            (
                c"newComputePipelineStateWithDescriptor:options:completionHandler:",
                dev_new_compute_pso_desc_opts_async as *const c_void,
                c"v40@0:8@16Q24@?32",
            ),
            (
                c"newRenderPipelineStateWithDescriptor:completionHandler:",
                dev_new_render_pso_async as *const c_void,
                c"v32@0:8@16@?24",
            ),
            (
                c"newRenderPipelineStateWithDescriptor:options:completionHandler:",
                dev_new_render_pso_opts_async as *const c_void,
                c"v40@0:8@16Q24@?32",
            ),
            (
                c"newRenderPipelineStateWithDescriptor:error:",
                dev_new_render_pso as *const c_void,
                c"@32@0:8@16^@24",
            ),
            (
                c"newRenderPipelineStateWithDescriptor:options:reflection:error:",
                dev_new_render_pso_opts as *const c_void,
                c"@48@0:8@16Q24^@32^@40",
            ),
            (
                c"newSamplerStateWithDescriptor:",
                dev_new_sampler as *const c_void,
                c"@24@0:8@16",
            ),
            (
                c"newDepthStencilStateWithDescriptor:",
                dev_new_depth_stencil as *const c_void,
                c"@24@0:8@16",
            ),
            (c"newEvent", dev_new_event as *const c_void, c"@16@0:8"),
            (c"newSharedEvent", dev_new_shared_event as *const c_void, c"@16@0:8"),
            (
                c"newSharedEventWithOptions:",
                dev_new_shared_event_opts as *const c_void,
                c"@24@0:8Q16",
            ),
            (
                c"newSharedEventWithHandle:",
                dev_new_shared_event_handle as *const c_void,
                c"@24@0:8@16",
            ),
            (c"newFence", dev_new_fence as *const c_void, c"@16@0:8"),
            (c"newHeapWithDescriptor:", dev_new_heap as *const c_void, c"@24@0:8@16"),
            (
                c"heapTextureSizeAndAlignWithDescriptor:",
                dev_heap_tex_size_and_align as *const c_void,
                c"{?=QQ}24@0:8@16",
            ),
            (
                c"heapBufferSizeAndAlignWithLength:options:",
                dev_heap_buf_size_and_align as *const c_void,
                c"{?=QQ}32@0:8Q16Q24",
            ),
        ];
        for &(sel_name, imp, types) in entries {
            add_method(cls, sel_name, imp, types);
        }
        let mtl_dev = objc_getProtocol(c"MTLDevice".as_ptr());
        if !mtl_dev.is_null() {
            class_addProtocol(cls, mtl_dev);
        }
        let mtl_dev_spi = objc_getProtocol(c"MTLDeviceSPI".as_ptr());
        if mtl_dev_spi.is_null() {
            eprintln!("XnuCpuMetal: no MTLDeviceSPI protocol in the runtime");
        } else {
            class_addProtocol(cls, mtl_dev_spi);
        }
        objc_registerClassPair(cls);
        cls as usize
    }) as *const AnyClass
}

unsafe fn fill_base_limits(device: *mut AnyObject) {
    let base = objc_getClass(c"_MTLDevice".as_ptr());
    let limits_sel = sel!(limits);
    if base.is_null()
        || device.is_null()
        || !is_kind_of_class(device, base)
        || class_getInstanceMethod(base, limits_sel).is_null()
    {
        return;
    }
    let limits: *mut u8 = msg_send![device, limits];
    if limits.is_null() {
        return;
    }
    let at = (limits as isize) - (device as isize);
    let instance = class_getInstanceSize(base) as isize;
    if at <= 0 || at >= instance {
        return;
    }
    let mut end = instance;
    let mut found = false;
    let mut count = 0u32;
    let ivars = class_copyIvarList(base, &mut count);
    if !ivars.is_null() {
        for i in 0..count as usize {
            let off = ivar_getOffset(*ivars.add(i));
            if off == at {
                found = true;
            } else if off > at && off < end {
                end = off;
            }
        }
        libc::free(ivars as *mut c_void);
    }
    if !found || end - at < 8 {
        return;
    }
    let size = (end - at) as usize;
    let max_buf = dev_max_buffer_length(device, sel!(maxBufferLength)) as u64;
    let k_limits: &[(&CStr, u64)] = &[
        (c"maxTextureWidth1D", 16384),
        (c"maxTextureWidth2D", 16384),
        (c"maxTextureHeight2D", 16384),
        (c"maxTextureWidth3D", 2048),
        (c"maxTextureHeight3D", 2048),
        (c"maxTextureDepth3D", 2048),
        (c"maxTextureLayers", 2048),
        (c"maxColorAttachments", 8),
        (c"maxThreadgroupMemoryLength", 32768),
        (c"maxBufferLength", max_buf),
        (c"maxFramebufferStorageBits", 512),
        (c"maxTotalComputeThreadsPerThreadgroup", 1024),
        (c"maxComputeSamplers", 16),
        (c"maxFragmentSamplers", 16),
        (c"maxVertexSamplers", 16),
        (c"maxComputeTextures", 128),
        (c"maxFragmentTextures", 128),
        (c"maxVertexTextures", 128),
        (c"maxComputeBuffers", 31),
        (c"maxFragmentBuffers", 31),
        (c"maxVertexBuffers", 31),
        (c"maxVertexAttributes", 31),
        (c"maxInterpolants", 32),
        (c"maxViewports", 16),
        (c"maxCustomSamplePositions", 0),
        (c"linearTextureAlignmentBytes", 64),
        (c"linearTextureArrayAlignmentBytes", 16),
        (c"linearTextureArrayAlignmentSlice", 128),
        (c"minConstantBufferAlignmentBytes", 4),
        (c"minBufferNoCopyAlignmentBytes", 4096),
        (c"maxComputeThreadgroupMemoryAlignmentBytes", 16),
    ];
    for &(sel_name, val) in k_limits {
        let s = sel_registerName(sel_name.as_ptr());
        let orig = class_getInstanceMethod(base, s);
        if orig.is_null() || method_getNumberOfArguments(orig) != 2 {
            continue;
        }
        let ret_ch = *method_getTypeEncoding(orig) as u8;
        if ret_ch != b'Q' && ret_ch != b'I' {
            continue;
        }
        let getter: unsafe extern "C" fn(*mut AnyObject, Sel) -> usize =
            std::mem::transmute(method_getImplementation(orig));
        let mut off = 0usize;
        while off + 4 <= size {
            let saved = ptr::read_unaligned(limits.add(off) as *const u32);
            let marker = 0x5a17_c000u32 | ((off as u32) & 0xfff);
            ptr::write_unaligned(limits.add(off) as *mut u32, marker);
            let seen = getter(device, s);
            ptr::write_unaligned(limits.add(off) as *mut u32, saved);
            if (seen as u32) != marker || ((seen as u64) >> 32) != 0 {
                off += 4;
                continue;
            }
            let mut wide = false;
            if off + 8 <= size {
                let next = ptr::read_unaligned(limits.add(off + 4) as *const u32);
                ptr::write_unaligned(limits.add(off) as *mut u32, marker);
                ptr::write_unaligned(limits.add(off + 4) as *mut u32, 1u32);
                wide = ((getter(device, s) as u64) >> 32) == 1;
                ptr::write_unaligned(limits.add(off) as *mut u32, saved);
                ptr::write_unaligned(limits.add(off + 4) as *mut u32, next);
            }
            if wide {
                ptr::write_unaligned(limits.add(off) as *mut u64, val);
            } else {
                let narrow = val.min(u32::MAX as u64) as u32;
                ptr::write_unaligned(limits.add(off) as *mut u32, narrow);
            }
            break;
        }
    }
}

unsafe fn load_direct_driver(dylib_path: &str) -> *mut c_void {
    if dylib_path.is_empty() {
        return ptr::null_mut();
    }
    let Ok(cpath) = CString::new(dylib_path) else {
        return ptr::null_mut();
    };
    let handle = libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
    if handle.is_null() {
        let err = libc::dlerror();
        let es = if err.is_null() {
            "?".to_string()
        } else {
            CStr::from_ptr(err).to_string_lossy().into_owned()
        };
        os_log_error(&format!("XnuCpuMetal: dlopen({dylib_path}) failed: {es}"));
        return ptr::null_mut();
    }
    let mut ver = 7u32;
    let neg_ptr = libc::dlsym(handle, c"vk_icdNegotiateLoaderICDInterfaceVersion".as_ptr());
    if neg_ptr.is_null() {
        return ptr::null_mut();
    }
    let negotiate: unsafe extern "C" fn(*mut u32) -> i32 = std::mem::transmute(neg_ptr);
    if negotiate(&mut ver) != 0 || ver < 7 {
        return ptr::null_mut();
    }
    let pfn = libc::dlsym(handle, c"vk_icdGetInstanceProcAddr".as_ptr());
    if pfn.is_null() {
        os_log_error(&format!(
            "XnuCpuMetal: dlsym(vk_icdGetInstanceProcAddr) in {dylib_path} failed"
        ));
        return ptr::null_mut();
    }
    pfn
}

unsafe fn resolve_icd_library_path(icd_json_path: &str) -> String {
    if icd_json_path.is_empty() || icd_json_path.contains(':') {
        return String::new();
    }
    let ns_path = ns_string(icd_json_path);
    let data: *mut AnyObject = msg_send![class!(NSData), dataWithContentsOfFile: ns_path.as_ptr()];
    if data.is_null() {
        return String::new();
    }
    let mut err: *mut AnyObject = ptr::null_mut();
    let obj: *mut AnyObject = msg_send![
        class!(NSJSONSerialization),
        JSONObjectWithData: data,
        options: 0usize,
        error: &mut err
    ];
    if !is_kind_of_class(obj, class!(NSDictionary)) {
        return String::new();
    }
    let icd_k = ns_string("ICD");
    let icd: *mut AnyObject = msg_send![obj, objectForKey: icd_k.as_ptr()];
    if !is_kind_of_class(icd, class!(NSDictionary)) {
        return String::new();
    }
    let lp_k = ns_string("library_path");
    let lp_obj: *mut AnyObject = msg_send![icd, objectForKey: lp_k.as_ptr()];
    if !is_kind_of_class(lp_obj, class!(NSString)) {
        return String::new();
    }
    let Some(lp) = ns_utf8(lp_obj) else {
        return String::new();
    };
    if lp.is_empty() {
        return String::new();
    }
    if lp.starts_with('/') {
        return lp;
    }
    let dir: *mut AnyObject = msg_send![ns_path.as_ptr(), stringByDeletingLastPathComponent];
    let joined: *mut AnyObject = msg_send![dir, stringByAppendingPathComponent: lp_obj];
    let std_path: *mut AnyObject = msg_send![joined, stringByStandardizingPath];
    ns_utf8(std_path).unwrap_or_default()
}

// ======================== C Entry Points ========================

/// Open (or return the singleton) `XcmBackendDevice` using an optional direct Vulkan ICD entry point.
///
/// # Safety
/// `loader`, `icd_json`, and `cache_dir` must be valid NUL-terminated C strings or null.
#[no_mangle]
pub unsafe extern "C" fn xnu_cpu_metal_open_device_direct(
    loader: *const c_char,
    direct_driver_pfn: *mut c_void,
    icd_json: *const c_char,
    cache_dir: *const c_char,
    port: u32,
) -> *mut AnyObject {
    let lock = G_SINGLETON_DEVICE.get_or_init(|| Mutex::new(StrongObj::null()));
    let mut reconnecting = false;
    {
        let g = lock.lock().unwrap();
        if !g.is_null() {
            if !remote_renderer_dead() {
                return g.to_autoreleased();
            }
            reconnecting = true;
            os_log_error(&format!(
                "XnuCpuMetal: remote renderer died (prog={}); reconnecting a new Metal device",
                progname()
            ));
        }
    }
    let dev_h = xm2v_device_open_direct(loader, direct_driver_pfn, icd_json, cache_dir);
    if dev_h.is_null() {
        let err = last_m2v_error();
        let cache_s = if cache_dir.is_null() {
            "(null)".to_string()
        } else {
            CStr::from_ptr(cache_dir).to_string_lossy().into_owned()
        };
        eprintln!("XnuCpuMetal: xm2v_device_open failed (cache={cache_s}): {err}");
        os_log_error(&format!(
            "XnuCpuMetal: xm2v_device_open failed (prog={} uid={} cache={cache_s}): {err}",
            progname(),
            libc::getuid()
        ));
        return ptr::null_mut();
    }
    G_XM2V_DEVICE.store(dev_h, Ordering::Release);
    if port != 0 {
        let mut rid = 0u64;
        if IORegistryEntryGetRegistryEntryID(port, &mut rid) == KERN_SUCCESS && rid != 0 {
            G_REGISTRY_ID.store(rid, Ordering::Relaxed);
        }
    }
    let cls = create_backend_device_class();
    let alloc_obj: *mut AnyObject = msg_send![cls, alloc];
    let dev_obj: *mut AnyObject = msg_send![alloc_obj, init];
    let dev_strong = StrongObj::from_owned(dev_obj);
    fill_base_limits(dev_strong.as_ptr());
    crate::shim::install(dev_strong.as_ptr(), port);
    let ret = dev_strong.to_autoreleased();
    {
        let mut g = lock.lock().unwrap();
        if reconnecting && !g.is_null() {
            let old = std::mem::replace(&mut *g, dev_strong);
            KEPT_DEVICES
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap()
                .push(old);
        } else {
            *g = dev_strong;
        }
    }
    ret
}

/// Open (or return the singleton) `XcmBackendDevice` using manifest-based Vulkan ICD loading.
///
/// # Safety
/// `loader`, `icd_json`, and `cache_dir` must be valid NUL-terminated C strings or null.
#[no_mangle]
pub unsafe extern "C" fn xnu_cpu_metal_open_device(
    loader: *const c_char,
    icd_json: *const c_char,
    cache_dir: *const c_char,
    port: u32,
) -> *mut AnyObject {
    xnu_cpu_metal_open_device_direct(loader, ptr::null_mut(), icd_json, cache_dir, port)
}

// ======================== Bundle Principal Class: XnuCpuMetalDevice ========================

unsafe extern "C" fn principal_init_with_port_opts(
    this: *mut AnyObject,
    cmd: Sel,
    port: u32,
    _options: u64,
) -> *mut AnyObject {
    principal_init_with_port(this, cmd, port)
}

unsafe extern "C" fn principal_init_with_port(this: *mut AnyObject, _cmd: Sel, port: u32) -> *mut AnyObject {
    // Keep the principal class instance alive (consumes caller's +1 `alloc` ref on `this`).
    KEPT_DEVICES
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap()
        .push(StrongObj::from_owned(this));

    let mut dlinfo: libc::Dl_info = std::mem::zeroed();
    let mut contents_dir = String::new();
    if libc::dladdr(xnu_cpu_metal_open_device as *const c_void, &mut dlinfo) != 0 && !dlinfo.dli_fname.is_null() {
        let exec_path = CStr::from_ptr(dlinfo.dli_fname).to_string_lossy();
        if let Some(pos) = exec_path.rfind("/MacOS/") {
            contents_dir = exec_path[..pos].to_string();
        }
    }

    let mut loader = if contents_dir.is_empty() {
        "libvulkan.1.dylib".to_string()
    } else {
        format!("{contents_dir}/Frameworks/libvulkan.1.dylib")
    };
    let icd_arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "aarch64"
    };
    let lvp_icd = if contents_dir.is_empty() {
        String::new()
    } else {
        format!("{contents_dir}/Resources/lvp_icd.{icd_arch}.json")
    };
    let venus_icd = if contents_dir.is_empty() {
        String::new()
    } else {
        format!("{contents_dir}/Resources/virtio_icd.{icd_arch}.json")
    };
    let lvp_dylib = if contents_dir.is_empty() {
        String::new()
    } else {
        format!("{contents_dir}/Frameworks/libvulkan_lvp.dylib")
    };
    let venus_dylib = if contents_dir.is_empty() {
        String::new()
    } else {
        format!("{contents_dir}/Frameworks/libvulkan_virtio.dylib")
    };

    let xcm_env = |name: &str| -> Option<String> {
        if issetugid() != 0 {
            return None;
        }
        std::env::var(name).ok().filter(|v| !v.is_empty())
    };
    if let Some(v) = xcm_env("XNU_CPU_METAL_LOADER") {
        loader = v;
    }
    let env_driver = xcm_env("XNU_CPU_METAL_DRIVER");
    let env_icd = xcm_env("XNU_CPU_METAL_ICD");
    let env_backend = xcm_env("XNU_CPU_METAL_BACKEND");

    let mut use_venus = false;
    let mut forced_backend = false;
    let custom_driver = env_driver.is_some() || env_icd.is_some();
    let direct_dylib: String;
    let icd_json: String;

    if let Some(drv) = env_driver {
        direct_dylib = drv;
        icd_json = String::new();
    } else if let Some(icd) = env_icd {
        direct_dylib = resolve_icd_library_path(&icd);
        icd_json = icd;
    } else {
        if let Some(ref b) = env_backend {
            if b.eq_ignore_ascii_case("venus") {
                use_venus = true;
                forced_backend = true;
            } else if b.eq_ignore_ascii_case("lavapipe") {
                use_venus = false;
                forced_backend = true;
            }
        }
        if !forced_backend {
            let matching = IOServiceMatching(c"XnuDrm".as_ptr());
            let drm_svc = IOServiceGetMatchingService(K_IO_MAIN_PORT_DEFAULT, matching);
            if drm_svc != 0 {
                IOObjectRelease(drm_svc);
                if !venus_dylib.is_empty() && Path::new(&venus_dylib).exists() {
                    use_venus = true;
                }
            }
        }
        direct_dylib = if use_venus {
            venus_dylib.clone()
        } else {
            lvp_dylib.clone()
        };
        icd_json = if use_venus { venus_icd.clone() } else { lvp_icd.clone() };
    }

    // IOSurfaces read/written by this Metal device must be linear uncompressed rows.
    let ud: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let k_comp = ns_string("CAEnableIOSurfaceCompression");
    let no_num: *mut AnyObject = msg_send![class!(NSNumber), numberWithBool: Bool::NO];
    let defaults: *mut AnyObject =
        msg_send![class!(NSDictionary), dictionaryWithObject: no_num, forKey: k_comp.as_ptr()];
    let _: () = msg_send![ud, registerDefaults: defaults];

    let mut cache_dir = String::new();
    let try_cache_dir = |path: &str, out: &mut String| -> bool {
        if path.is_empty() {
            return false;
        }
        let Ok(cpath) = CString::new(path) else {
            return false;
        };
        libc::mkdir(cpath.as_ptr(), 0o700);
        let probe = format!("{path}/.xcm_probe_{}", libc::getpid());
        let Ok(cprobe) = CString::new(probe) else {
            return false;
        };
        let fd = libc::open(cprobe.as_ptr(), libc::O_CREAT | libc::O_WRONLY | libc::O_TRUNC, 0o600);
        if fd >= 0 {
            libc::close(fd);
            libc::unlink(cprobe.as_ptr());
            *out = path.to_string();
            return true;
        }
        false
    };

    let env_cache = std::env::var("XNU_CPU_METAL_CACHE_DIR").unwrap_or_default();
    if !try_cache_dir(&env_cache, &mut cache_dir) {
        let mut ok = false;
        let mut buf = [0u8; 512];
        if confstr(
            CS_DARWIN_USER_CACHE_DIR,
            buf.as_mut_ptr() as *mut c_char,
            buf.len() - 32,
        ) > 0
        {
            let base = CStr::from_ptr(buf.as_ptr() as *const c_char).to_string_lossy();
            ok = try_cache_dir(&format!("{base}xnu-cpu-metal-m2v"), &mut cache_dir);
        }
        if !ok && confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr() as *mut c_char, buf.len() - 32) > 0 {
            let base = CStr::from_ptr(buf.as_ptr() as *const c_char).to_string_lossy();
            ok = try_cache_dir(&format!("{base}xnu-cpu-metal-m2v"), &mut cache_dir);
        }
        if !ok {
            let tmp = NSTemporaryDirectory();
            if let Some(ts) = ns_utf8(tmp) {
                if !ts.is_empty() {
                    ok = try_cache_dir(&format!("{ts}/xnu-cpu-metal-{}", libc::getuid()), &mut cache_dir);
                }
            }
        }
        if !ok {
            ok = try_cache_dir(&format!("/var/tmp/xnu-cpu-metal-{}", libc::getuid()), &mut cache_dir);
        }
        if !ok {
            let _ = try_cache_dir(&format!("/tmp/xnu-cpu-metal-{}", libc::getuid()), &mut cache_dir);
        }
    }

    let configure_lavapipe_env = |cache: &str| {
        if !cache.is_empty() {
            let mesa_cache = format!("{cache}/mesa");
            if let Ok(cm) = CString::new(mesa_cache) {
                libc::mkdir(cm.as_ptr(), 0o700);
                libc::setenv(c"MESA_SHADER_CACHE_DIR".as_ptr(), cm.as_ptr(), 0);
            }
        }
        libc::setenv(c"MESA_SHADER_CACHE_MAX_SIZE".as_ptr(), c"256M".as_ptr(), 0);
        if std::env::var_os("LP_NUM_THREADS").is_none() {
            let mut ncpu: c_int = 1;
            let mut sz = std::mem::size_of::<c_int>();
            if sysctlbyname(
                c"hw.ncpu".as_ptr(),
                &mut ncpu as *mut c_int as *mut c_void,
                &mut sz,
                ptr::null_mut(),
                0,
            ) != 0
                || ncpu < 1
            {
                ncpu = 1;
            }
            let lp_threads = if ncpu <= 1 { 0 } else { ncpu.min(2) };
            if let Ok(cs) = CString::new(lp_threads.to_string()) {
                libc::setenv(c"LP_NUM_THREADS".as_ptr(), cs.as_ptr(), 0);
            }
        }
    };

    let switch_remote_ptr = libc::dlsym(libc::RTLD_DEFAULT, c"xm2v_switch_remote".as_ptr());
    let remote = if !custom_driver && !switch_remote_ptr.is_null() {
        let f: unsafe extern "C" fn() -> c_int = std::mem::transmute(switch_remote_ptr);
        f() != 0
    } else {
        false
    };

    if !custom_driver && !use_venus && !remote {
        configure_lavapipe_env(&cache_dir);
        install_lavapipe_terminate_observer();
    }

    let direct_pfn = if direct_dylib.is_empty() || remote {
        ptr::null_mut()
    } else {
        load_direct_driver(&direct_dylib)
    };

    let c_loader = CString::new(loader.as_str()).unwrap_or_default();
    let c_icd = CString::new(icd_json.as_str()).unwrap_or_default();
    let c_cache = CString::new(cache_dir.as_str()).unwrap_or_default();

    let mut dev = if !direct_pfn.is_null() || !icd_json.is_empty() {
        xnu_cpu_metal_open_device_direct(c_loader.as_ptr(), direct_pfn, c_icd.as_ptr(), c_cache.as_ptr(), port)
    } else {
        ptr::null_mut()
    };

    if dev.is_null() && use_venus && !forced_backend && !custom_driver && !lvp_dylib.is_empty() {
        os_log_error(&format!(
            "XnuCpuMetal: Venus backend open failed ({}), falling back to lavapipe",
            last_m2v_error()
        ));
        configure_lavapipe_env(&cache_dir);
        install_lavapipe_terminate_observer();
        let lvp_pfn = load_direct_driver(&lvp_dylib);
        let c_lvp_icd = CString::new(lvp_icd.as_str()).unwrap_or_default();
        dev = xnu_cpu_metal_open_device_direct(c_loader.as_ptr(), lvp_pfn, c_lvp_icd.as_ptr(), c_cache.as_ptr(), port);
    }

    // `init*` returns a +1 retained object per Objective-C ARC convention.
    StrongObj::retain(dev).into_raw_owned()
}

fn register_principal_class() {
    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| unsafe {
        let base = &IOGPU_METAL_DEVICE_CLASS as *const AnyClass;
        let cls = objc_allocateClassPair(base, c"XnuCpuMetalDevice".as_ptr(), 0);
        if cls.is_null() {
            return;
        }
        add_method(
            cls,
            c"initWithAcceleratorPort:",
            principal_init_with_port as *const c_void,
            c"@20@0:8I16",
        );
        add_method(
            cls,
            c"initWithAcceleratorPort:options:",
            principal_init_with_port_opts as *const c_void,
            c"@28@0:8I16Q20",
        );
        objc_registerClassPair(cls);
    });
}

fn register_all_xcm_classes() {
    let _ = xcm_object_class();
    let _ = xcm_buffer_class();
    let _ = xcm_surface_sync_class();
    let _ = xcm_texture_class();
    let _ = xcm_argument_encoder_class();
    let _ = xcm_function_class();
    let _ = xcm_library_class();
    let _ = xcm_compute_pipeline_class();
    let _ = xcm_render_pipeline_class();
    let _ = xcm_sampler_class();
    let _ = xcm_depth_stencil_class();
    let _ = xcm_event_class();
    let _ = xcm_shared_event_handle_class();
    let _ = xcm_shared_event_class();
    let _ = xcm_fence_class();
    let _ = xcm_heap_class();
    let _ = xcm_compute_encoder_class();
    let _ = xcm_render_encoder_class();
    let _ = xcm_blit_encoder_class();
    let _ = xcm_command_buffer_class();
    let _ = xcm_queue_class();
    register_principal_class();
}

extern "C" fn xcm_bundle_init() {
    register_all_xcm_classes();
    perf_hook_hops();
}

#[used]
#[link_section = "__DATA,__mod_init_func"]
static XCM_BUNDLE_CTOR: extern "C" fn() = xcm_bundle_init;
