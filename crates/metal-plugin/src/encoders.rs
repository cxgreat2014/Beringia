// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmComputeEncoder`, `XcmRenderEncoder` (with tessellation + trace), and `XcmBlitEncoder` (with `options:` forms).
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::runtime::{AnyClass, AnyObject, Sel};

use crate::buffer::{xcm_buffer_class, xcm_buffer_state};
use crate::command::{cmd_buf_mark_dirty_iosurface, cmd_buf_retain_resource};
use crate::m2v::{
    xm2v_blit_encoder_copy_buffer_to_buffer, xm2v_blit_encoder_copy_buffer_to_texture,
    xm2v_blit_encoder_copy_texture_to_buffer, xm2v_blit_encoder_copy_texture_to_texture, xm2v_blit_encoder_end,
    xm2v_blit_encoder_fill_buffer, xm2v_blit_encoder_generate_mipmaps, xm2v_blit_encoder_synchronize_buffer,
    xm2v_blit_encoder_synchronize_texture, xm2v_blit_encoder_update_fence, xm2v_blit_encoder_wait_fence,
    xm2v_buffer_contents, xm2v_compute_encoder_dispatch_threadgroups, xm2v_compute_encoder_dispatch_threads,
    xm2v_compute_encoder_end, xm2v_compute_encoder_set_buffer, xm2v_compute_encoder_set_bytes,
    xm2v_compute_encoder_set_pipeline, xm2v_compute_encoder_set_sampler, xm2v_compute_encoder_set_stage_in_region,
    xm2v_compute_encoder_set_texture, xm2v_compute_encoder_set_threadgroup_memory_length,
    xm2v_compute_encoder_update_fence, xm2v_compute_encoder_use_buffer, xm2v_compute_encoder_use_texture,
    xm2v_compute_encoder_wait_fence, xm2v_render_encoder_draw_indexed_patches,
    xm2v_render_encoder_draw_indexed_primitives, xm2v_render_encoder_draw_patches, xm2v_render_encoder_draw_primitives,
    xm2v_render_encoder_end, xm2v_render_encoder_set_blend_color, xm2v_render_encoder_set_cull_mode,
    xm2v_render_encoder_set_depth_stencil, xm2v_render_encoder_set_fragment_buffer,
    xm2v_render_encoder_set_fragment_bytes, xm2v_render_encoder_set_fragment_sampler,
    xm2v_render_encoder_set_fragment_sampler_lod, xm2v_render_encoder_set_fragment_texture,
    xm2v_render_encoder_set_front_facing_winding, xm2v_render_encoder_set_pipeline, xm2v_render_encoder_set_scissor,
    xm2v_render_encoder_set_stencil_reference_values, xm2v_render_encoder_set_tessellation_factor_buffer,
    xm2v_render_encoder_set_tessellation_factor_scale, xm2v_render_encoder_set_vertex_buffer,
    xm2v_render_encoder_set_vertex_bytes, xm2v_render_encoder_set_vertex_sampler,
    xm2v_render_encoder_set_vertex_sampler_lod, xm2v_render_encoder_set_vertex_texture,
    xm2v_render_encoder_set_viewport, xm2v_render_encoder_update_fence, xm2v_render_encoder_use_buffer,
    xm2v_render_encoder_use_texture, xm2v_render_encoder_wait_fence, Xm2vBlitEncoder, Xm2vComputeEncoder,
    Xm2vRenderEncoder,
};
use crate::mtl_types::{
    add_method, add_state_ivar, alloc_init_with_state, get_state, get_state_mut, is_kind_of_class, ns_utf8,
    objc_allocateClassPair, objc_registerClassPair, record_ivar_offset, super_dealloc, take_state, IOSurfaceGetID,
    MTLOrigin, MTLRegion, MTLScissorRect, MTLSize, MTLViewport, NSRange, StrongObj, MTL_RENDER_STAGE_FRAGMENT,
    MTL_RENDER_STAGE_VERTEX, MTL_RESOURCE_USAGE_READ, MTL_RESOURCE_USAGE_SAMPLE, MTL_RESOURCE_USAGE_WRITE,
    MTL_TEXTURE_USAGE_SHADER_WRITE,
};
use crate::object::{window_surfaces, xcm_object_class};
use crate::oslog::{last_m2v_error, os_log_error, trace_on, window_label_trace_on};
use crate::pipeline::{
    xcm_compute_pipeline_class, xcm_compute_pipeline_state, xcm_depth_stencil_class, xcm_depth_stencil_state,
    xcm_render_pipeline_class, xcm_render_pipeline_state, xcm_sampler_class, xcm_sampler_state,
};
use crate::sync::{xcm_fence_class, xcm_fence_state};
use crate::texture::{texture_sync_from_iosurface_if_needed, xcm_texture_class, xcm_texture_state};

// ======================== XcmComputeEncoder ========================

pub struct ComputeEncoderState {
    pub handle: *mut Xm2vComputeEncoder,
    pub device: StrongObj,
    pub cmd_buf: StrongObj,
    pub bound_buffers: [StrongObj; 31],
}

static XCM_COMPUTE_ENC_CLASS: OnceLock<usize> = OnceLock::new();
static COMPUTE_ENC_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_compute_encoder_class() -> *const AnyClass {
    *XCM_COMPUTE_ENC_CLASS.get_or_init(|| register_compute_encoder() as usize) as *const AnyClass
}

pub unsafe fn new_xcm_compute_encoder(
    handle: *mut Xm2vComputeEncoder,
    device: *mut AnyObject,
    cmd_buf: *mut AnyObject,
) -> StrongObj {
    let state = ComputeEncoderState {
        handle,
        device: StrongObj::retain(device),
        cmd_buf: StrongObj::retain(cmd_buf),
        bound_buffers: std::array::from_fn(|_| StrongObj::null()),
    };
    alloc_init_with_state(xcm_compute_encoder_class(), &COMPUTE_ENC_IVAR_OFF, state)
}

unsafe extern "C" fn cenc_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_end(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn cenc_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn cenc_set_pipeline(this: *mut AnyObject, _cmd: Sel, state: *mut AnyObject) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(state, xcm_compute_pipeline_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), state);
    if let Some(pst) = xcm_compute_pipeline_state(state) {
        xm2v_compute_encoder_set_pipeline(st.handle, pst.handle);
    }
}
unsafe extern "C" fn cenc_set_buffer(
    this: *mut AnyObject,
    _cmd: Sel,
    buf: *mut AnyObject,
    offset: usize,
    index: usize,
) {
    let Some(st) = get_state_mut::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    if index < 31 {
        st.bound_buffers[index] = StrongObj::retain(buf);
    }
    let bh = if is_kind_of_class(buf, xcm_buffer_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), buf);
        xcm_buffer_state(buf).map_or(ptr::null_mut(), |b| b.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_compute_encoder_set_buffer(st.handle, bh, offset as u64, index as u32);
}
unsafe extern "C" fn cenc_set_buffers(
    this: *mut AnyObject,
    cmd: Sel,
    buffers: *const *mut AnyObject,
    offsets: *const usize,
    range: NSRange,
) {
    if buffers.is_null() || offsets.is_null() {
        return;
    }
    for i in 0..range.length {
        cenc_set_buffer(this, cmd, *buffers.add(i), *offsets.add(i), range.location + i);
    }
}
unsafe extern "C" fn cenc_set_buffer_offset(this: *mut AnyObject, cmd: Sel, offset: usize, index: usize) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if index < 31 && !st.bound_buffers[index].is_null() {
        let b = st.bound_buffers[index].as_ptr();
        cenc_set_buffer(this, cmd, b, offset, index);
    }
}
unsafe extern "C" fn cenc_set_bytes(
    this: *mut AnyObject,
    _cmd: Sel,
    bytes: *const c_void,
    length: usize,
    index: usize,
) {
    if let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_set_bytes(st.handle, bytes, length, index as u32);
        }
    }
}
unsafe extern "C" fn cenc_set_texture(this: *mut AnyObject, _cmd: Sel, tex: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let th = if is_kind_of_class(tex, xcm_texture_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), tex);
        texture_sync_from_iosurface_if_needed(tex);
        if let Some(tst) = xcm_texture_state(tex) {
            if !tst.iosurface.is_null() && (tst.usage & MTL_TEXTURE_USAGE_SHADER_WRITE) != 0 {
                cmd_buf_mark_dirty_iosurface(st.cmd_buf.as_ptr(), tex);
            }
            tst.handle
        } else {
            ptr::null_mut()
        }
    } else {
        ptr::null_mut()
    };
    xm2v_compute_encoder_set_texture(st.handle, th, index as u32);
}
unsafe extern "C" fn cenc_set_textures(
    this: *mut AnyObject,
    cmd: Sel,
    textures: *const *mut AnyObject,
    range: NSRange,
) {
    if textures.is_null() {
        return;
    }
    for i in 0..range.length {
        cenc_set_texture(this, cmd, *textures.add(i), range.location + i);
    }
}
unsafe extern "C" fn cenc_set_sampler(this: *mut AnyObject, _cmd: Sel, sampler: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let sh = if is_kind_of_class(sampler, xcm_sampler_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), sampler);
        xcm_sampler_state(sampler).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_compute_encoder_set_sampler(st.handle, sh, index as u32);
}
unsafe extern "C" fn cenc_set_samplers(
    this: *mut AnyObject,
    cmd: Sel,
    samplers: *const *mut AnyObject,
    range: NSRange,
) {
    if samplers.is_null() {
        return;
    }
    for i in 0..range.length {
        cenc_set_sampler(this, cmd, *samplers.add(i), range.location + i);
    }
}
unsafe extern "C" fn cenc_set_tg_mem(this: *mut AnyObject, _cmd: Sel, length: usize, index: usize) {
    if let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_set_threadgroup_memory_length(st.handle, length as u32, index as u32);
        }
    }
}
unsafe extern "C" fn cenc_set_stage_in_region(this: *mut AnyObject, _cmd: Sel, region: MTLRegion) {
    if let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_set_stage_in_region(
                st.handle,
                region.origin.x as u64,
                region.origin.y as u64,
                region.origin.z as u64,
                region.size.width as u64,
                region.size.height as u64,
                region.size.depth as u64,
            );
        }
    }
}
unsafe extern "C" fn cenc_set_stage_in_region_indirect(
    _this: *mut AnyObject,
    _cmd: Sel,
    _buf: *mut AnyObject,
    _offset: usize,
) {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        os_log_error("XnuCpuMetal: setStageInRegionWithIndirectBuffer is not carried");
    }
}
unsafe extern "C" fn cenc_use_resource(this: *mut AnyObject, _cmd: Sel, resource: *mut AnyObject, usage: usize) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || resource.is_null() {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), resource);
    if is_kind_of_class(resource, xcm_buffer_class()) {
        if let Some(bst) = xcm_buffer_state(resource) {
            xm2v_compute_encoder_use_buffer(st.handle, bst.handle, usage as u64);
        }
    } else if is_kind_of_class(resource, xcm_texture_class()) {
        if (usage & (MTL_RESOURCE_USAGE_READ | MTL_RESOURCE_USAGE_SAMPLE)) != 0 {
            texture_sync_from_iosurface_if_needed(resource);
        }
        if let Some(tst) = xcm_texture_state(resource) {
            if (usage & MTL_RESOURCE_USAGE_WRITE) != 0 && !tst.iosurface.is_null() {
                cmd_buf_mark_dirty_iosurface(st.cmd_buf.as_ptr(), resource);
            }
            xm2v_compute_encoder_use_texture(st.handle, tst.handle, usage as u64);
        }
    }
}
unsafe extern "C" fn cenc_use_resources(
    this: *mut AnyObject,
    cmd: Sel,
    resources: *const *mut AnyObject,
    count: usize,
    usage: usize,
) {
    if resources.is_null() {
        return;
    }
    for i in 0..count {
        cenc_use_resource(this, cmd, *resources.add(i), usage);
    }
}
unsafe extern "C" fn cenc_dispatch_threadgroups(this: *mut AnyObject, _cmd: Sel, groups: MTLSize, threads: MTLSize) {
    if let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_dispatch_threadgroups(
                st.handle,
                groups.width as u64,
                groups.height as u64,
                groups.depth as u64,
                threads.width as u64,
                threads.height as u64,
                threads.depth as u64,
            );
        }
    }
}
unsafe extern "C" fn cenc_dispatch_threads(
    this: *mut AnyObject,
    _cmd: Sel,
    threads_per_grid: MTLSize,
    threads_per_tg: MTLSize,
) {
    if let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_dispatch_threads(
                st.handle,
                threads_per_grid.width as u64,
                threads_per_grid.height as u64,
                threads_per_grid.depth as u64,
                threads_per_tg.width as u64,
                threads_per_tg.height as u64,
                threads_per_tg.depth as u64,
            );
        }
    }
}
unsafe extern "C" fn cenc_update_fence(this: *mut AnyObject, _cmd: Sel, fence: *mut AnyObject) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(fence, xcm_fence_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), fence);
    if let Some(fst) = xcm_fence_state(fence) {
        xm2v_compute_encoder_update_fence(st.handle, fst.handle);
    }
}
unsafe extern "C" fn cenc_wait_fence(this: *mut AnyObject, _cmd: Sel, fence: *mut AnyObject) {
    let Some(st) = get_state::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(fence, xcm_fence_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), fence);
    if let Some(fst) = xcm_fence_state(fence) {
        xm2v_compute_encoder_wait_fence(st.handle, fst.handle);
    }
}
unsafe extern "C" fn cenc_end_encoding(this: *mut AnyObject, _cmd: Sel) {
    if let Some(st) = get_state_mut::<ComputeEncoderState>(this, &COMPUTE_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_encoder_end(st.handle);
            st.handle = ptr::null_mut();
        }
    }
}

unsafe extern "C" fn enc_noop(_this: *mut AnyObject, _cmd: Sel) {}
unsafe extern "C" fn enc_noop_obj(_this: *mut AnyObject, _cmd: Sel, _a: *mut AnyObject) {}
unsafe extern "C" fn enc_noop_obj_u(_this: *mut AnyObject, _cmd: Sel, _a: *mut AnyObject, _b: usize) {}
unsafe extern "C" fn enc_noop_ptr_u(_this: *mut AnyObject, _cmd: Sel, _a: *const c_void, _b: usize) {}
unsafe extern "C" fn enc_noop_ptr_u_u(_this: *mut AnyObject, _cmd: Sel, _a: *const c_void, _b: usize, _c: usize) {}
unsafe extern "C" fn enc_noop_u(_this: *mut AnyObject, _cmd: Sel, _a: usize) {}
unsafe extern "C" fn enc_noop_u_u(_this: *mut AnyObject, _cmd: Sel, _a: usize, _b: usize) {}
unsafe extern "C" fn enc_noop_u3(_this: *mut AnyObject, _cmd: Sel, _a: usize, _b: usize, _c: usize) {}
unsafe extern "C" fn enc_noop_f3(_this: *mut AnyObject, _cmd: Sel, _a: f32, _b: f32, _c: f32) {}
unsafe extern "C" fn enc_noop_ptr_u3(
    _this: *mut AnyObject,
    _cmd: Sel,
    _a: *const c_void,
    _b: usize,
    _c: usize,
    _d: usize,
) {
}

fn register_compute_encoder() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmComputeEncoder".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmComputeEncoder");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", cenc_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", cenc_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"setComputePipelineState:",
            cenc_set_pipeline as *const c_void,
            c"v24@0:8@16",
        );
        add_method(
            cls,
            c"setBuffer:offset:atIndex:",
            cenc_set_buffer as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"setBuffers:offsets:withRange:",
            cenc_set_buffers as *const c_void,
            c"v48@0:8r^@16r^Q24{_NSRange=QQ}32",
        );
        add_method(
            cls,
            c"setBufferOffset:atIndex:",
            cenc_set_buffer_offset as *const c_void,
            c"v32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"setBytes:length:atIndex:",
            cenc_set_bytes as *const c_void,
            c"v40@0:8r^v16Q24Q32",
        );
        add_method(
            cls,
            c"setTexture:atIndex:",
            cenc_set_texture as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setTextures:withRange:",
            cenc_set_textures as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setSamplerState:atIndex:",
            cenc_set_sampler as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setSamplerStates:withRange:",
            cenc_set_samplers as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setThreadgroupMemoryLength:atIndex:",
            cenc_set_tg_mem as *const c_void,
            c"v32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"setStageInRegion:",
            cenc_set_stage_in_region as *const c_void,
            c"v64@0:8{?={?=QQQ}{?=QQQ}}16",
        );
        add_method(
            cls,
            c"setStageInRegionWithIndirectBuffer:indirectBufferOffset:",
            cenc_set_stage_in_region_indirect as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"useResource:usage:",
            cenc_use_resource as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"useResources:count:usage:",
            cenc_use_resources as *const c_void,
            c"v40@0:8r^@16Q24Q32",
        );
        add_method(cls, c"useHeap:", enc_noop_obj as *const c_void, c"v24@0:8@16");
        add_method(
            cls,
            c"useHeaps:count:",
            enc_noop_ptr_u as *const c_void,
            c"v32@0:8r^@16Q24",
        );
        add_method(
            cls,
            c"dispatchThreadgroups:threadsPerThreadgroup:",
            cenc_dispatch_threadgroups as *const c_void,
            c"v64@0:8{?=QQQ}16{?=QQQ}40",
        );
        add_method(
            cls,
            c"dispatchThreads:threadsPerThreadgroup:",
            cenc_dispatch_threads as *const c_void,
            c"v64@0:8{?=QQQ}16{?=QQQ}40",
        );
        add_method(cls, c"updateFence:", cenc_update_fence as *const c_void, c"v24@0:8@16");
        add_method(cls, c"waitForFence:", cenc_wait_fence as *const c_void, c"v24@0:8@16");
        add_method(cls, c"endEncoding", cenc_end_encoding as *const c_void, c"v16@0:8");
        add_method(cls, c"pushDebugGroup:", enc_noop_obj as *const c_void, c"v24@0:8@16");
        add_method(cls, c"popDebugGroup", enc_noop as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"insertDebugSignpost:",
            enc_noop_obj as *const c_void,
            c"v24@0:8@16",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &COMPUTE_ENC_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ======================== XcmRenderEncoder ========================

pub struct RenderEncoderState {
    pub handle: *mut Xm2vRenderEncoder,
    pub device: StrongObj,
    pub cmd_buf: StrongObj,
    pub vbufs: HashMap<usize, StrongObj>,
    pub fbufs: HashMap<usize, StrongObj>,
    pub has_pipeline: bool,
    pub cur_pso: StrongObj,
    pub t_vbuf_mask: u32,
    pub t_fbuf_mask: u32,
    pub t_ftex_mask: u32,
    pub t_fsamp_mask: u32,
    pub t_fbytes_len: usize,
    pub t_fbytes_slot: u32,
    pub t_fbytes_head: [u8; 16],
    pub t_has_vp: bool,
    pub t_has_scissor: bool,
    pub t_vp: MTLViewport,
    pub t_scissor: MTLScissorRect,
    pub w_ftex_sid: [u32; 8],
    pub w_vb_off: [usize; 4],
    pub w_vbytes: [[u8; 96]; 4],
    pub w_vbytes_len: [usize; 4],
    pub w_has_vp: bool,
    pub w_has_scissor: bool,
    pub w_vp: MTLViewport,
    pub w_scissor: MTLScissorRect,
    pub w_target_sid: u32,
    pub w_target_w: usize,
    pub w_target_h: usize,
}

static XCM_RENDER_ENC_CLASS: OnceLock<usize> = OnceLock::new();
static RENDER_ENC_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_render_encoder_class() -> *const AnyClass {
    *XCM_RENDER_ENC_CLASS.get_or_init(|| register_render_encoder() as usize) as *const AnyClass
}

pub unsafe fn xcm_render_encoder_state_mut(obj: *mut AnyObject) -> Option<&'static mut RenderEncoderState> {
    get_state_mut::<RenderEncoderState>(obj, &RENDER_ENC_IVAR_OFF)
}

pub unsafe fn new_xcm_render_encoder(
    handle: *mut Xm2vRenderEncoder,
    device: *mut AnyObject,
    cmd_buf: *mut AnyObject,
) -> StrongObj {
    let state = RenderEncoderState {
        handle,
        device: StrongObj::retain(device),
        cmd_buf: StrongObj::retain(cmd_buf),
        vbufs: HashMap::new(),
        fbufs: HashMap::new(),
        has_pipeline: false,
        cur_pso: StrongObj::null(),
        t_vbuf_mask: 0,
        t_fbuf_mask: 0,
        t_ftex_mask: 0,
        t_fsamp_mask: 0,
        t_fbytes_len: 0,
        t_fbytes_slot: 0,
        t_fbytes_head: [0; 16],
        t_has_vp: false,
        t_has_scissor: false,
        t_vp: MTLViewport::default(),
        t_scissor: MTLScissorRect::default(),
        w_ftex_sid: [0; 8],
        w_vb_off: [0; 4],
        w_vbytes: [[0; 96]; 4],
        w_vbytes_len: [0; 4],
        w_has_vp: false,
        w_has_scissor: false,
        w_vp: MTLViewport::default(),
        w_scissor: MTLScissorRect::default(),
        w_target_sid: 0,
        w_target_w: 0,
        w_target_h: 0,
    };
    alloc_init_with_state(xcm_render_encoder_class(), &RENDER_ENC_IVAR_OFF, state)
}

unsafe fn render_window_draw(st: &RenderEncoderState, kind: &str, count: usize) {
    if !window_label_trace_on() {
        return;
    }
    static LINES: AtomicU32 = AtomicU32::new(0);
    static PER: OnceLock<Mutex<HashMap<u32, u32>>> = OnceLock::new();
    for (i, &sid) in st.w_ftex_sid.iter().enumerate() {
        if sid == 0 {
            continue;
        }
        if !window_surfaces().lock().unwrap().contains(&sid) {
            continue;
        }
        {
            let mut per = PER.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
            let c = per.entry(sid).or_insert(0);
            let prev = *c;
            *c += 1;
            if prev >= 8 || LINES.load(Ordering::Relaxed) >= 1500 {
                return;
            }
        }
        LINES.fetch_add(1, Ordering::Relaxed);
        let mut v = String::new();
        for k in 0..4usize {
            let mut slice_buf: &[u8] = &[];
            if st.w_vbytes_len[k] > 0 {
                let n = st.w_vbytes_len[k].min(st.w_vbytes[k].len());
                slice_buf = &st.w_vbytes[k][..n];
            } else if let Some(b) = st.vbufs.get(&k) {
                if is_kind_of_class(b.as_ptr(), xcm_buffer_class()) {
                    if let Some(bst) = xcm_buffer_state(b.as_ptr()) {
                        if !bst.handle.is_null() {
                            let base = xm2v_buffer_contents(bst.handle) as *const u8;
                            let len = bst.length as usize;
                            if !base.is_null() && st.w_vb_off[k] < len {
                                let n = 64usize.min(len - st.w_vb_off[k]);
                                slice_buf = std::slice::from_raw_parts(base.add(st.w_vb_off[k]), n);
                            }
                        }
                    }
                }
            }
            if slice_buf.len() < 4 {
                continue;
            }
            v.push_str(&format!(" v{k}="));
            let mut j = 0;
            while j + 4 <= slice_buf.len() && j < 64 {
                let f = f32::from_ne_bytes(slice_buf[j..j + 4].try_into().unwrap());
                v.push_str(&format!("{f},"));
                j += 4;
            }
        }
        let (vx, vy, vw, vh) = if st.w_has_vp {
            (st.w_vp.origin_x, st.w_vp.origin_y, st.w_vp.width, st.w_vp.height)
        } else {
            (-1.0, -1.0, -1.0, -1.0)
        };
        let (sx, sy, sw, sh) = if st.w_has_scissor {
            (st.w_scissor.x, st.w_scissor.y, st.w_scissor.width, st.w_scissor.height)
        } else {
            (0, 0, 0, 0)
        };
        os_log_error(&format!(
            "XCM WDRAW {kind} n={count} sid=0x{sid:x} slot={i} target=0x{:x} {}x{} vp={vx:.0},{vy:.0},{vw:.0},{vh:.0} sc={sx},{sy},{sw},{sh}{v}",
            st.w_target_sid, st.w_target_w, st.w_target_h
        ));
    }
}

unsafe fn render_trace_draw(st: &RenderEncoderState, kind: &str, prim: usize, start: usize, count: usize, inst: usize) {
    if !trace_on() {
        return;
    }
    let fb_hex = if st.t_fbytes_len > 0 {
        let n = st.t_fbytes_len.min(16);
        let mut s = String::with_capacity(n * 2);
        for b in &st.t_fbytes_head[..n] {
            s.push_str(&format!("{b:02x}"));
        }
        s
    } else {
        "-".to_string()
    };
    let (v_name, f_name, blend, mask) = if let Some(pso) = xcm_render_pipeline_state(st.cur_pso.as_ptr()) {
        (
            ns_utf8(pso.v_name.as_ptr()).unwrap_or_else(|| "?".to_string()),
            ns_utf8(pso.f_name.as_ptr()).unwrap_or_else(|| "?".to_string()),
            pso.blend_enabled as i32,
            pso.write_mask,
        )
    } else {
        ("?".to_string(), "?".to_string(), -1, 0)
    };
    let (vx, vy, vw, vh) = if st.t_has_vp {
        (st.t_vp.origin_x, st.t_vp.origin_y, st.t_vp.width, st.t_vp.height)
    } else {
        (-1.0, -1.0, 0.0, 0.0)
    };
    let (sx, sy, sw, sh) = if st.t_has_scissor {
        (st.t_scissor.x, st.t_scissor.y, st.t_scissor.width, st.t_scissor.height)
    } else {
        (0, 0, 0, 0)
    };
    eprintln!(
        "XCM {kind}(prim={prim} start={start} cnt={count} inst={inst} pso={v_name}/{f_name} blend={blend} mask=0x{mask:x} vb=0x{:x} fb=0x{:x} ft=0x{:x} fs=0x{:x} fbytes[{}]={}:{fb_hex} vp={vx:.0},{vy:.0},{vw:.0}x{vh:.0} sc={sx},{sy},{sw}x{sh})",
        st.t_vbuf_mask, st.t_fbuf_mask, st.t_ftex_mask, st.t_fsamp_mask, st.t_fbytes_slot, st.t_fbytes_len
    );
}

unsafe extern "C" fn renc_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_render_encoder_end(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn renc_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn renc_set_pipeline(this: *mut AnyObject, _cmd: Sel, pso: *mut AnyObject) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let handle = if is_kind_of_class(pso, xcm_render_pipeline_class()) {
        xcm_render_pipeline_state(pso).map_or(ptr::null_mut(), |p| p.handle)
    } else {
        ptr::null_mut()
    };
    if handle.is_null() {
        st.has_pipeline = false;
        st.cur_pso = StrongObj::null();
        return;
    }
    st.has_pipeline = true;
    st.cur_pso = StrongObj::retain(pso);
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), pso);
    if !xm2v_render_encoder_set_pipeline(st.handle, handle) {
        eprintln!("XCM setRenderPipelineState FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_set_depth_stencil(this: *mut AnyObject, _cmd: Sel, ds: *mut AnyObject) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let h = if is_kind_of_class(ds, xcm_depth_stencil_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), ds);
        xcm_depth_stencil_state(ds).map_or(ptr::null_mut(), |d| d.handle)
    } else {
        ptr::null_mut()
    };
    if trace_on() {
        eprintln!("XCM setDepthStencil({h:p})");
    }
    xm2v_render_encoder_set_depth_stencil(st.handle, h);
}
unsafe extern "C" fn renc_set_viewport(this: *mut AnyObject, _cmd: Sel, vp: MTLViewport) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if trace_on() {
        st.t_has_vp = true;
        st.t_vp = vp;
    }
    if window_label_trace_on() {
        st.w_has_vp = true;
        st.w_vp = vp;
    }
    if !st.handle.is_null() {
        xm2v_render_encoder_set_viewport(
            st.handle,
            vp.origin_x,
            vp.origin_y,
            vp.width,
            vp.height,
            vp.znear,
            vp.zfar,
        );
    }
}
unsafe extern "C" fn renc_set_scissor(this: *mut AnyObject, _cmd: Sel, r: MTLScissorRect) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if trace_on() {
        st.t_has_scissor = true;
        st.t_scissor = r;
    }
    if window_label_trace_on() {
        st.w_has_scissor = true;
        st.w_scissor = r;
    }
    if !st.handle.is_null() {
        xm2v_render_encoder_set_scissor(st.handle, r.x as u64, r.y as u64, r.width as u64, r.height as u64);
    }
}
unsafe extern "C" fn renc_set_cull_mode(this: *mut AnyObject, _cmd: Sel, mode: usize) {
    if let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            if trace_on() {
                eprintln!("XCM setCullMode({mode})");
            }
            xm2v_render_encoder_set_cull_mode(st.handle, mode as u64);
        }
    }
}
unsafe extern "C" fn renc_set_winding(this: *mut AnyObject, _cmd: Sel, winding: usize) {
    if let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_render_encoder_set_front_facing_winding(st.handle, winding as u64);
        }
    }
}
unsafe extern "C" fn renc_set_vertex_buffer(
    this: *mut AnyObject,
    _cmd: Sel,
    buf: *mut AnyObject,
    offset: usize,
    index: usize,
) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    if !buf.is_null() {
        st.vbufs.insert(index, StrongObj::retain(buf));
    } else {
        st.vbufs.remove(&index);
    }
    let bh = if is_kind_of_class(buf, xcm_buffer_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), buf);
        xcm_buffer_state(buf).map_or(ptr::null_mut(), |b| b.handle)
    } else {
        ptr::null_mut()
    };
    if trace_on() && index < 32 {
        if !bh.is_null() {
            st.t_vbuf_mask |= 1u32 << index;
        } else {
            st.t_vbuf_mask &= !(1u32 << index);
        }
    }
    if index < 4 {
        st.w_vb_off[index] = offset;
        st.w_vbytes_len[index] = 0;
    }
    xm2v_render_encoder_set_vertex_buffer(st.handle, bh, offset as u64, index as u32);
}
unsafe extern "C" fn renc_set_vertex_bytes(
    this: *mut AnyObject,
    _cmd: Sel,
    bytes: *const c_void,
    length: usize,
    index: usize,
) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if trace_on() && index < 32 {
        st.t_vbuf_mask |= 1u32 << index;
    }
    if index < 4 && window_label_trace_on() && !bytes.is_null() {
        st.w_vbytes_len[index] = length;
        let n = length.min(st.w_vbytes[index].len());
        ptr::copy_nonoverlapping(bytes as *const u8, st.w_vbytes[index].as_mut_ptr(), n);
    }
    if !st.handle.is_null() {
        xm2v_render_encoder_set_vertex_bytes(st.handle, bytes, length, index as u32);
    }
}
unsafe extern "C" fn renc_set_vertex_texture(this: *mut AnyObject, _cmd: Sel, tex: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let th = if is_kind_of_class(tex, xcm_texture_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), tex);
        texture_sync_from_iosurface_if_needed(tex);
        xcm_texture_state(tex).map_or(ptr::null_mut(), |t| t.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_render_encoder_set_vertex_texture(st.handle, th, index as u32);
}
unsafe extern "C" fn renc_set_vertex_sampler(this: *mut AnyObject, _cmd: Sel, sampler: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let sh = if is_kind_of_class(sampler, xcm_sampler_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), sampler);
        xcm_sampler_state(sampler).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_render_encoder_set_vertex_sampler(st.handle, sh, index as u32);
}
unsafe extern "C" fn renc_set_fragment_buffer(
    this: *mut AnyObject,
    _cmd: Sel,
    buf: *mut AnyObject,
    offset: usize,
    index: usize,
) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    if !buf.is_null() {
        st.fbufs.insert(index, StrongObj::retain(buf));
    } else {
        st.fbufs.remove(&index);
    }
    let bh = if is_kind_of_class(buf, xcm_buffer_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), buf);
        xcm_buffer_state(buf).map_or(ptr::null_mut(), |b| b.handle)
    } else {
        ptr::null_mut()
    };
    if trace_on() && index < 32 {
        if !bh.is_null() {
            st.t_fbuf_mask |= 1u32 << index;
        } else {
            st.t_fbuf_mask &= !(1u32 << index);
        }
    }
    if !xm2v_render_encoder_set_fragment_buffer(st.handle, bh, offset as u64, index as u32) {
        eprintln!("XCM setFragmentBuffer({index}) FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_set_fragment_bytes(
    this: *mut AnyObject,
    _cmd: Sel,
    bytes: *const c_void,
    length: usize,
    index: usize,
) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if trace_on() {
        if index < 32 {
            st.t_fbuf_mask |= 1u32 << index;
        }
        st.t_fbytes_slot = index as u32;
        st.t_fbytes_len = length;
        st.t_fbytes_head = [0; 16];
        if !bytes.is_null() && length > 0 {
            let n = length.min(16);
            ptr::copy_nonoverlapping(bytes as *const u8, st.t_fbytes_head.as_mut_ptr(), n);
        }
    }
    if !st.handle.is_null() {
        xm2v_render_encoder_set_fragment_bytes(st.handle, bytes, length, index as u32);
    }
}
unsafe extern "C" fn renc_set_fragment_texture(this: *mut AnyObject, _cmd: Sel, tex: *mut AnyObject, index: usize) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let mut sid = 0u32;
    let th = if is_kind_of_class(tex, xcm_texture_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), tex);
        texture_sync_from_iosurface_if_needed(tex);
        if let Some(tst) = xcm_texture_state(tex) {
            if !tst.handle.is_null() && !tst.iosurface.is_null() {
                sid = IOSurfaceGetID(tst.iosurface);
            }
            tst.handle
        } else {
            ptr::null_mut()
        }
    } else {
        ptr::null_mut()
    };
    if trace_on() && index < 32 {
        if !th.is_null() {
            st.t_ftex_mask |= 1u32 << index;
        } else {
            st.t_ftex_mask &= !(1u32 << index);
        }
    }
    if index < 8 {
        st.w_ftex_sid[index] = sid;
    }
    if !xm2v_render_encoder_set_fragment_texture(st.handle, th, index as u32) {
        eprintln!("XCM setFragmentTexture({index}) FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_set_fragment_textures(
    this: *mut AnyObject,
    cmd: Sel,
    textures: *const *mut AnyObject,
    range: NSRange,
) {
    if textures.is_null() {
        return;
    }
    for i in 0..range.length {
        renc_set_fragment_texture(this, cmd, *textures.add(i), range.location + i);
    }
}
unsafe extern "C" fn renc_set_fragment_sampler(this: *mut AnyObject, _cmd: Sel, sampler: *mut AnyObject, index: usize) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let sh = if is_kind_of_class(sampler, xcm_sampler_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), sampler);
        xcm_sampler_state(sampler).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    if trace_on() && index < 32 {
        if !sh.is_null() {
            st.t_fsamp_mask |= 1u32 << index;
        } else {
            st.t_fsamp_mask &= !(1u32 << index);
        }
    }
    xm2v_render_encoder_set_fragment_sampler(st.handle, sh, index as u32);
}
unsafe extern "C" fn renc_set_fragment_samplers(
    this: *mut AnyObject,
    cmd: Sel,
    samplers: *const *mut AnyObject,
    range: NSRange,
) {
    if samplers.is_null() {
        return;
    }
    for i in 0..range.length {
        renc_set_fragment_sampler(this, cmd, *samplers.add(i), range.location + i);
    }
}
unsafe extern "C" fn renc_set_frag_tex_samp(
    this: *mut AnyObject,
    cmd: Sel,
    tex: *mut AnyObject,
    tex_idx: usize,
    samp: *mut AnyObject,
    samp_idx: usize,
) {
    renc_set_fragment_texture(this, cmd, tex, tex_idx);
    renc_set_fragment_sampler(this, cmd, samp, samp_idx);
}
unsafe extern "C" fn renc_set_frag_samp_lod(
    this: *mut AnyObject,
    _cmd: Sel,
    sampler: *mut AnyObject,
    lod_min: f32,
    lod_max: f32,
    index: usize,
) {
    let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let sh = if is_kind_of_class(sampler, xcm_sampler_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), sampler);
        xcm_sampler_state(sampler).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    if trace_on() && index < 32 {
        if !sh.is_null() {
            st.t_fsamp_mask |= 1u32 << index;
        } else {
            st.t_fsamp_mask &= !(1u32 << index);
        }
    }
    xm2v_render_encoder_set_fragment_sampler_lod(st.handle, sh, lod_min, lod_max, index as u32);
}
unsafe extern "C" fn renc_set_vert_samp_lod(
    this: *mut AnyObject,
    _cmd: Sel,
    sampler: *mut AnyObject,
    lod_min: f32,
    lod_max: f32,
    index: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let sh = if is_kind_of_class(sampler, xcm_sampler_class()) {
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), sampler);
        xcm_sampler_state(sampler).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_render_encoder_set_vertex_sampler_lod(st.handle, sh, lod_min, lod_max, index as u32);
}
unsafe extern "C" fn renc_set_frag_tex_samp_lod(
    this: *mut AnyObject,
    cmd: Sel,
    tex: *mut AnyObject,
    tex_idx: usize,
    samp: *mut AnyObject,
    lod_min: f32,
    lod_max: f32,
    samp_idx: usize,
) {
    renc_set_fragment_texture(this, cmd, tex, tex_idx);
    renc_set_frag_samp_lod(this, cmd, samp, lod_min, lod_max, samp_idx);
}
unsafe extern "C" fn renc_set_vert_tex_samp(
    this: *mut AnyObject,
    cmd: Sel,
    tex: *mut AnyObject,
    tex_idx: usize,
    samp: *mut AnyObject,
    samp_idx: usize,
) {
    renc_set_vertex_texture(this, cmd, tex, tex_idx);
    renc_set_vertex_sampler(this, cmd, samp, samp_idx);
}
unsafe extern "C" fn renc_set_vert_tex_samp_lod(
    this: *mut AnyObject,
    cmd: Sel,
    tex: *mut AnyObject,
    tex_idx: usize,
    samp: *mut AnyObject,
    lod_min: f32,
    lod_max: f32,
    samp_idx: usize,
) {
    renc_set_vertex_texture(this, cmd, tex, tex_idx);
    renc_set_vert_samp_lod(this, cmd, samp, lod_min, lod_max, samp_idx);
}
unsafe extern "C" fn renc_set_vertex_buffer_offset(this: *mut AnyObject, cmd: Sel, offset: usize, index: usize) {
    let b = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF)
        .and_then(|st| st.vbufs.get(&index))
        .map(|o| o.as_ptr());
    if let Some(b) = b {
        renc_set_vertex_buffer(this, cmd, b, offset, index);
    }
}
unsafe extern "C" fn renc_set_fragment_buffer_offset(this: *mut AnyObject, cmd: Sel, offset: usize, index: usize) {
    let b = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF)
        .and_then(|st| st.fbufs.get(&index))
        .map(|o| o.as_ptr());
    if let Some(b) = b {
        renc_set_fragment_buffer(this, cmd, b, offset, index);
    }
}
unsafe extern "C" fn renc_set_vertex_buffers(
    this: *mut AnyObject,
    cmd: Sel,
    buffers: *const *mut AnyObject,
    offsets: *const usize,
    range: NSRange,
) {
    if buffers.is_null() || offsets.is_null() {
        return;
    }
    for i in 0..range.length {
        renc_set_vertex_buffer(this, cmd, *buffers.add(i), *offsets.add(i), range.location + i);
    }
}
unsafe extern "C" fn renc_set_fragment_buffers(
    this: *mut AnyObject,
    cmd: Sel,
    buffers: *const *mut AnyObject,
    offsets: *const usize,
    range: NSRange,
) {
    if buffers.is_null() || offsets.is_null() {
        return;
    }
    for i in 0..range.length {
        renc_set_fragment_buffer(this, cmd, *buffers.add(i), *offsets.add(i), range.location + i);
    }
}
unsafe extern "C" fn renc_set_vertex_textures(
    this: *mut AnyObject,
    cmd: Sel,
    textures: *const *mut AnyObject,
    range: NSRange,
) {
    if textures.is_null() {
        return;
    }
    for i in 0..range.length {
        renc_set_vertex_texture(this, cmd, *textures.add(i), range.location + i);
    }
}
unsafe extern "C" fn renc_set_vertex_samplers(
    this: *mut AnyObject,
    cmd: Sel,
    samplers: *const *mut AnyObject,
    range: NSRange,
) {
    if samplers.is_null() {
        return;
    }
    for i in 0..range.length {
        renc_set_vertex_sampler(this, cmd, *samplers.add(i), range.location + i);
    }
}
unsafe extern "C" fn renc_set_viewports(this: *mut AnyObject, cmd: Sel, viewports: *const MTLViewport, count: usize) {
    if count > 0 && !viewports.is_null() {
        renc_set_viewport(this, cmd, *viewports);
    }
}
unsafe extern "C" fn renc_set_scissors(this: *mut AnyObject, cmd: Sel, rects: *const MTLScissorRect, count: usize) {
    if count > 0 && !rects.is_null() {
        renc_set_scissor(this, cmd, *rects);
    }
}
unsafe extern "C" fn renc_set_blend_color(this: *mut AnyObject, _cmd: Sel, r: f32, g: f32, b: f32, a: f32) {
    if let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_render_encoder_set_blend_color(st.handle, r, g, b, a);
        }
    }
}
unsafe extern "C" fn renc_set_stencil_ref(this: *mut AnyObject, _cmd: Sel, v: u32) {
    if let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_render_encoder_set_stencil_reference_values(st.handle, v, v);
        }
    }
}
unsafe extern "C" fn renc_set_stencil_front_back(this: *mut AnyObject, _cmd: Sel, front: u32, back: u32) {
    if let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_render_encoder_set_stencil_reference_values(st.handle, front, back);
        }
    }
}
unsafe extern "C" fn renc_use_resource_stages(
    this: *mut AnyObject,
    _cmd: Sel,
    r: *mut AnyObject,
    u: usize,
    stages: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || r.is_null() {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), r);
    if is_kind_of_class(r, xcm_buffer_class()) {
        if let Some(bst) = xcm_buffer_state(r) {
            xm2v_render_encoder_use_buffer(st.handle, bst.handle, u as u64, stages as u64);
        }
    } else if is_kind_of_class(r, xcm_texture_class()) {
        if (u & (MTL_RESOURCE_USAGE_READ | MTL_RESOURCE_USAGE_SAMPLE)) != 0 {
            texture_sync_from_iosurface_if_needed(r);
        }
        if let Some(tst) = xcm_texture_state(r) {
            if (u & MTL_RESOURCE_USAGE_WRITE) != 0 && !tst.iosurface.is_null() {
                cmd_buf_mark_dirty_iosurface(st.cmd_buf.as_ptr(), r);
            }
            xm2v_render_encoder_use_texture(st.handle, tst.handle, u as u64, stages as u64);
        }
    }
}
unsafe extern "C" fn renc_use_resource(this: *mut AnyObject, cmd: Sel, r: *mut AnyObject, u: usize) {
    renc_use_resource_stages(this, cmd, r, u, MTL_RENDER_STAGE_VERTEX | MTL_RENDER_STAGE_FRAGMENT);
}
unsafe extern "C" fn renc_use_resources_stages(
    this: *mut AnyObject,
    cmd: Sel,
    r: *const *mut AnyObject,
    n: usize,
    u: usize,
    stages: usize,
) {
    if r.is_null() {
        return;
    }
    for i in 0..n {
        renc_use_resource_stages(this, cmd, *r.add(i), u, stages);
    }
}
unsafe extern "C" fn renc_use_resources(this: *mut AnyObject, cmd: Sel, r: *const *mut AnyObject, n: usize, u: usize) {
    renc_use_resources_stages(this, cmd, r, n, u, MTL_RENDER_STAGE_VERTEX | MTL_RENDER_STAGE_FRAGMENT);
}
unsafe extern "C" fn renc_draw_primitives_full(
    this: *mut AnyObject,
    _cmd: Sel,
    prim: usize,
    start: usize,
    count: usize,
    inst_count: usize,
    base_inst: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if !st.handle.is_null() && st.has_pipeline {
        render_trace_draw(st, "draw", prim, start, count, inst_count);
        render_window_draw(st, "draw", count);
        if !xm2v_render_encoder_draw_primitives(
            st.handle,
            prim as u64,
            start as u64,
            count as u64,
            inst_count as u64,
            base_inst as u64,
        ) {
            eprintln!("XCM drawPrimitives FAILED: {}", last_m2v_error());
        }
    }
}
unsafe extern "C" fn renc_draw_primitives(this: *mut AnyObject, cmd: Sel, prim: usize, start: usize, count: usize) {
    renc_draw_primitives_full(this, cmd, prim, start, count, 1, 0);
}
unsafe extern "C" fn renc_draw_primitives_inst(
    this: *mut AnyObject,
    cmd: Sel,
    prim: usize,
    start: usize,
    count: usize,
    inst_count: usize,
) {
    renc_draw_primitives_full(this, cmd, prim, start, count, inst_count, 0);
}
unsafe extern "C" fn renc_set_tessellation_factor_buffer(
    this: *mut AnyObject,
    _cmd: Sel,
    buffer: *mut AnyObject,
    offset: usize,
    instance_stride: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let b = if !buffer.is_null() {
        if !is_kind_of_class(buffer, xcm_buffer_class()) {
            return;
        }
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), buffer);
        xcm_buffer_state(buffer).map_or(ptr::null_mut(), |x| x.handle)
    } else {
        ptr::null_mut()
    };
    if !xm2v_render_encoder_set_tessellation_factor_buffer(st.handle, b, offset as u64, instance_stride as u64) {
        eprintln!("XCM setTessellationFactorBuffer FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_set_tessellation_factor_scale(this: *mut AnyObject, _cmd: Sel, scale: f32) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    if !xm2v_render_encoder_set_tessellation_factor_scale(st.handle, scale) {
        eprintln!("XCM setTessellationFactorScale FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_draw_patches(
    this: *mut AnyObject,
    _cmd: Sel,
    num_cp: usize,
    patch_start: usize,
    patch_count: usize,
    patch_index_buffer: *mut AnyObject,
    patch_index_buffer_offset: usize,
    instance_count: usize,
    base_instance: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !st.has_pipeline {
        return;
    }
    let pi = if !patch_index_buffer.is_null() {
        if !is_kind_of_class(patch_index_buffer, xcm_buffer_class()) {
            return;
        }
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), patch_index_buffer);
        xcm_buffer_state(patch_index_buffer).map_or(ptr::null_mut(), |x| x.handle)
    } else {
        ptr::null_mut()
    };
    render_trace_draw(st, "drawPatches", num_cp, patch_start, patch_count, instance_count);
    render_window_draw(st, "drawPatches", patch_count);
    if !xm2v_render_encoder_draw_patches(
        st.handle,
        num_cp as u64,
        patch_start as u64,
        patch_count as u64,
        pi,
        patch_index_buffer_offset as u64,
        instance_count as u64,
        base_instance as u64,
    ) {
        eprintln!("XCM drawPatches FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_draw_indexed_patches(
    this: *mut AnyObject,
    _cmd: Sel,
    num_cp: usize,
    patch_start: usize,
    patch_count: usize,
    patch_index_buffer: *mut AnyObject,
    patch_index_buffer_offset: usize,
    cp_index_buffer: *mut AnyObject,
    cp_index_buffer_offset: usize,
    instance_count: usize,
    base_instance: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null()
        || !st.has_pipeline
        || cp_index_buffer.is_null()
        || !is_kind_of_class(cp_index_buffer, xcm_buffer_class())
    {
        return;
    }
    let pi = if !patch_index_buffer.is_null() {
        if !is_kind_of_class(patch_index_buffer, xcm_buffer_class()) {
            return;
        }
        cmd_buf_retain_resource(st.cmd_buf.as_ptr(), patch_index_buffer);
        xcm_buffer_state(patch_index_buffer).map_or(ptr::null_mut(), |x| x.handle)
    } else {
        ptr::null_mut()
    };
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), cp_index_buffer);
    let cpi = xcm_buffer_state(cp_index_buffer).map_or(ptr::null_mut(), |x| x.handle);
    render_trace_draw(st, "drawIdxPatches", num_cp, patch_start, patch_count, instance_count);
    render_window_draw(st, "drawIdxPatches", patch_count);
    if !xm2v_render_encoder_draw_indexed_patches(
        st.handle,
        num_cp as u64,
        patch_start as u64,
        patch_count as u64,
        pi,
        patch_index_buffer_offset as u64,
        cpi,
        cp_index_buffer_offset as u64,
        instance_count as u64,
        base_instance as u64,
    ) {
        eprintln!("XCM drawIndexedPatches FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_draw_indexed_full(
    this: *mut AnyObject,
    _cmd: Sel,
    prim: usize,
    index_count: usize,
    index_type: usize,
    index_buffer: *mut AnyObject,
    index_buffer_offset: usize,
    inst_count: usize,
    base_vertex: isize,
    base_inst: usize,
) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null()
        || !st.has_pipeline
        || index_buffer.is_null()
        || !is_kind_of_class(index_buffer, xcm_buffer_class())
    {
        return;
    }
    render_trace_draw(st, "drawIdx", prim, index_buffer_offset, index_count, inst_count);
    render_window_draw(st, "drawIdx", index_count);
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), index_buffer);
    let ibh = xcm_buffer_state(index_buffer).map_or(ptr::null_mut(), |b| b.handle);
    if !xm2v_render_encoder_draw_indexed_primitives(
        st.handle,
        prim as u64,
        index_count as u64,
        index_type as u64,
        ibh,
        index_buffer_offset as u64,
        inst_count as u64,
        base_vertex as i64,
        base_inst as u64,
    ) {
        eprintln!("XCM drawIndexedPrimitives FAILED: {}", last_m2v_error());
    }
}
unsafe extern "C" fn renc_draw_indexed(
    this: *mut AnyObject,
    cmd: Sel,
    prim: usize,
    index_count: usize,
    index_type: usize,
    index_buffer: *mut AnyObject,
    index_buffer_offset: usize,
) {
    renc_draw_indexed_full(
        this,
        cmd,
        prim,
        index_count,
        index_type,
        index_buffer,
        index_buffer_offset,
        1,
        0,
        0,
    );
}
unsafe extern "C" fn renc_draw_indexed_inst(
    this: *mut AnyObject,
    cmd: Sel,
    prim: usize,
    index_count: usize,
    index_type: usize,
    index_buffer: *mut AnyObject,
    index_buffer_offset: usize,
    inst_count: usize,
) {
    renc_draw_indexed_full(
        this,
        cmd,
        prim,
        index_count,
        index_type,
        index_buffer,
        index_buffer_offset,
        inst_count,
        0,
        0,
    );
}
unsafe extern "C" fn renc_update_fence(this: *mut AnyObject, _cmd: Sel, fence: *mut AnyObject, stages: usize) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(fence, xcm_fence_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), fence);
    if let Some(fst) = xcm_fence_state(fence) {
        xm2v_render_encoder_update_fence(st.handle, fst.handle, stages as u64);
    }
}
unsafe extern "C" fn renc_wait_fence(this: *mut AnyObject, _cmd: Sel, fence: *mut AnyObject, stages: usize) {
    let Some(st) = get_state::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(fence, xcm_fence_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), fence);
    if let Some(fst) = xcm_fence_state(fence) {
        xm2v_render_encoder_wait_fence(st.handle, fst.handle, stages as u64);
    }
}
unsafe extern "C" fn renc_end_encoding(this: *mut AnyObject, _cmd: Sel) {
    if let Some(st) = get_state_mut::<RenderEncoderState>(this, &RENDER_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            if !xm2v_render_encoder_end(st.handle) {
                eprintln!("XCM render endEncoding FAILED: {}", last_m2v_error());
            }
            st.handle = ptr::null_mut();
        }
    }
}

fn register_render_encoder() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmRenderEncoder".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmRenderEncoder");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", renc_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", renc_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"setRenderPipelineState:",
            renc_set_pipeline as *const c_void,
            c"v24@0:8@16",
        );
        add_method(
            cls,
            c"setDepthStencilState:",
            renc_set_depth_stencil as *const c_void,
            c"v24@0:8@16",
        );
        add_method(
            cls,
            c"setViewport:",
            renc_set_viewport as *const c_void,
            c"v64@0:8{?=dddddd}16",
        );
        add_method(
            cls,
            c"setScissorRect:",
            renc_set_scissor as *const c_void,
            c"v48@0:8{?=QQQQ}16",
        );
        add_method(cls, c"setCullMode:", renc_set_cull_mode as *const c_void, c"v24@0:8Q16");
        add_method(
            cls,
            c"setFrontFacingWinding:",
            renc_set_winding as *const c_void,
            c"v24@0:8Q16",
        );
        add_method(
            cls,
            c"setVertexBuffer:offset:atIndex:",
            renc_set_vertex_buffer as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"setVertexBytes:length:atIndex:",
            renc_set_vertex_bytes as *const c_void,
            c"v40@0:8r^v16Q24Q32",
        );
        add_method(
            cls,
            c"setVertexTexture:atIndex:",
            renc_set_vertex_texture as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setVertexSamplerState:atIndex:",
            renc_set_vertex_sampler as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setFragmentBuffer:offset:atIndex:",
            renc_set_fragment_buffer as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"setFragmentBytes:length:atIndex:",
            renc_set_fragment_bytes as *const c_void,
            c"v40@0:8r^v16Q24Q32",
        );
        add_method(
            cls,
            c"setFragmentTexture:atIndex:",
            renc_set_fragment_texture as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setFragmentTextures:withRange:",
            renc_set_fragment_textures as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setFragmentSamplerState:atIndex:",
            renc_set_fragment_sampler as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setFragmentSamplerStates:withRange:",
            renc_set_fragment_samplers as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setFragmentTexture:atTextureIndex:samplerState:atSamplerIndex:",
            renc_set_frag_tex_samp as *const c_void,
            c"v48@0:8@16Q24@32Q40",
        );
        add_method(
            cls,
            c"setFragmentSamplerState:lodMinClamp:lodMaxClamp:atIndex:",
            renc_set_frag_samp_lod as *const c_void,
            c"v40@0:8@16f24f28Q32",
        );
        add_method(
            cls,
            c"setVertexSamplerState:lodMinClamp:lodMaxClamp:atIndex:",
            renc_set_vert_samp_lod as *const c_void,
            c"v40@0:8@16f24f28Q32",
        );
        add_method(
            cls,
            c"setFragmentTexture:atTextureIndex:samplerState:lodMinClamp:lodMaxClamp:atSamplerIndex:",
            renc_set_frag_tex_samp_lod as *const c_void,
            c"v56@0:8@16Q24@32f40f44Q48",
        );
        add_method(
            cls,
            c"setVertexTexture:atTextureIndex:samplerState:atSamplerIndex:",
            renc_set_vert_tex_samp as *const c_void,
            c"v48@0:8@16Q24@32Q40",
        );
        add_method(
            cls,
            c"setVertexTexture:atTextureIndex:samplerState:lodMinClamp:lodMaxClamp:atSamplerIndex:",
            renc_set_vert_tex_samp_lod as *const c_void,
            c"v56@0:8@16Q24@32f40f44Q48",
        );
        add_method(
            cls,
            c"setVertexBufferOffset:atIndex:",
            renc_set_vertex_buffer_offset as *const c_void,
            c"v32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"setFragmentBufferOffset:atIndex:",
            renc_set_fragment_buffer_offset as *const c_void,
            c"v32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"setVertexBuffers:offsets:withRange:",
            renc_set_vertex_buffers as *const c_void,
            c"v48@0:8r^@16r^Q24{_NSRange=QQ}32",
        );
        add_method(
            cls,
            c"setFragmentBuffers:offsets:withRange:",
            renc_set_fragment_buffers as *const c_void,
            c"v48@0:8r^@16r^Q24{_NSRange=QQ}32",
        );
        add_method(
            cls,
            c"setVertexTextures:withRange:",
            renc_set_vertex_textures as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setVertexSamplerStates:withRange:",
            renc_set_vertex_samplers as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setViewports:count:",
            renc_set_viewports as *const c_void,
            c"v32@0:8r^{?=dddddd}16Q24",
        );
        add_method(
            cls,
            c"setScissorRects:count:",
            renc_set_scissors as *const c_void,
            c"v32@0:8r^{?=QQQQ}16Q24",
        );
        add_method(cls, c"setTriangleFillMode:", enc_noop_u as *const c_void, c"v24@0:8Q16");
        add_method(cls, c"setDepthClipMode:", enc_noop_u as *const c_void, c"v24@0:8Q16");
        add_method(
            cls,
            c"setDepthBias:slopeScale:clamp:",
            enc_noop_f3 as *const c_void,
            c"v28@0:8f16f20f24",
        );
        add_method(
            cls,
            c"setBlendColorRed:green:blue:alpha:",
            renc_set_blend_color as *const c_void,
            c"v32@0:8f16f20f24f28",
        );
        add_method(
            cls,
            c"setStencilReferenceValue:",
            renc_set_stencil_ref as *const c_void,
            c"v20@0:8I16",
        );
        add_method(
            cls,
            c"setStencilFrontReferenceValue:backReferenceValue:",
            renc_set_stencil_front_back as *const c_void,
            c"v24@0:8I16I20",
        );
        add_method(
            cls,
            c"setVisibilityResultMode:offset:",
            enc_noop_u_u as *const c_void,
            c"v32@0:8Q16Q24",
        );
        add_method(
            cls,
            c"useResource:usage:stages:",
            renc_use_resource_stages as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"useResource:usage:",
            renc_use_resource as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"useResources:count:usage:stages:",
            renc_use_resources_stages as *const c_void,
            c"v48@0:8r^@16Q24Q32Q40",
        );
        add_method(
            cls,
            c"useResources:count:usage:",
            renc_use_resources as *const c_void,
            c"v40@0:8r^@16Q24Q32",
        );
        add_method(cls, c"useHeap:", enc_noop_obj as *const c_void, c"v24@0:8@16");
        add_method(
            cls,
            c"useHeap:stages:",
            enc_noop_obj_u as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"useHeaps:count:",
            enc_noop_ptr_u as *const c_void,
            c"v32@0:8r^@16Q24",
        );
        add_method(
            cls,
            c"useHeaps:count:stages:",
            enc_noop_ptr_u_u as *const c_void,
            c"v40@0:8r^@16Q24Q32",
        );
        add_method(cls, c"textureBarrier", enc_noop as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"memoryBarrierWithScope:afterStages:beforeStages:",
            enc_noop_u3 as *const c_void,
            c"v40@0:8Q16Q24Q32",
        );
        add_method(
            cls,
            c"memoryBarrierWithResources:count:afterStages:beforeStages:",
            enc_noop_ptr_u3 as *const c_void,
            c"v48@0:8r^@16Q24Q32Q40",
        );
        add_method(
            cls,
            c"drawPrimitives:vertexStart:vertexCount:instanceCount:baseInstance:",
            renc_draw_primitives_full as *const c_void,
            c"v56@0:8Q16Q24Q32Q40Q48",
        );
        add_method(
            cls,
            c"drawPrimitives:vertexStart:vertexCount:",
            renc_draw_primitives as *const c_void,
            c"v40@0:8Q16Q24Q32",
        );
        add_method(
            cls,
            c"drawPrimitives:vertexStart:vertexCount:instanceCount:",
            renc_draw_primitives_inst as *const c_void,
            c"v48@0:8Q16Q24Q32Q40",
        );
        add_method(
            cls,
            c"setTessellationFactorBuffer:offset:instanceStride:",
            renc_set_tessellation_factor_buffer as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"setTessellationFactorScale:",
            renc_set_tessellation_factor_scale as *const c_void,
            c"v20@0:8f16",
        );
        add_method(
            cls,
            c"drawPatches:patchStart:patchCount:patchIndexBuffer:patchIndexBufferOffset:instanceCount:baseInstance:",
            renc_draw_patches as *const c_void,
            c"v72@0:8Q16Q24Q32@40Q48Q56Q64",
        );
        add_method(
            cls,
            c"drawIndexedPatches:patchStart:patchCount:patchIndexBuffer:patchIndexBufferOffset:controlPointIndexBuffer:controlPointIndexBufferOffset:instanceCount:baseInstance:",
            renc_draw_indexed_patches as *const c_void,
            c"v88@0:8Q16Q24Q32@40Q48@56Q64Q72Q80",
        );
        add_method(
            cls,
            c"drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:baseVertex:baseInstance:",
            renc_draw_indexed_full as *const c_void,
            c"v80@0:8Q16Q24Q32@40Q48Q56q64Q72",
        );
        add_method(
            cls,
            c"drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:",
            renc_draw_indexed as *const c_void,
            c"v56@0:8Q16Q24Q32@40Q48",
        );
        add_method(
            cls,
            c"drawIndexedPrimitives:indexCount:indexType:indexBuffer:indexBufferOffset:instanceCount:",
            renc_draw_indexed_inst as *const c_void,
            c"v64@0:8Q16Q24Q32@40Q48Q56",
        );
        add_method(
            cls,
            c"updateFence:afterStages:",
            renc_update_fence as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"waitForFence:beforeStages:",
            renc_wait_fence as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(cls, c"endEncoding", renc_end_encoding as *const c_void, c"v16@0:8");
        add_method(cls, c"pushDebugGroup:", enc_noop_obj as *const c_void, c"v24@0:8@16");
        add_method(cls, c"popDebugGroup", enc_noop as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"insertDebugSignpost:",
            enc_noop_obj as *const c_void,
            c"v24@0:8@16",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &RENDER_ENC_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ======================== XcmBlitEncoder ========================

pub struct BlitEncoderState {
    pub handle: *mut Xm2vBlitEncoder,
    pub device: StrongObj,
    pub cmd_buf: StrongObj,
}

static XCM_BLIT_ENC_CLASS: OnceLock<usize> = OnceLock::new();
static BLIT_ENC_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_blit_encoder_class() -> *const AnyClass {
    *XCM_BLIT_ENC_CLASS.get_or_init(|| register_blit_encoder() as usize) as *const AnyClass
}

pub unsafe fn new_xcm_blit_encoder(
    handle: *mut Xm2vBlitEncoder,
    device: *mut AnyObject,
    cmd_buf: *mut AnyObject,
) -> StrongObj {
    alloc_init_with_state(
        xcm_blit_encoder_class(),
        &BLIT_ENC_IVAR_OFF,
        BlitEncoderState {
            handle,
            device: StrongObj::retain(device),
            cmd_buf: StrongObj::retain(cmd_buf),
        },
    )
}

unsafe extern "C" fn benc_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_blit_encoder_end(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn benc_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn benc_copy_b2b(
    this: *mut AnyObject,
    _cmd: Sel,
    src: *mut AnyObject,
    src_off: usize,
    dst: *mut AnyObject,
    dst_off: usize,
    size: usize,
) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(src, xcm_buffer_class()) || !is_kind_of_class(dst, xcm_buffer_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), src);
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), dst);
    if let (Some(sb), Some(db)) = (xcm_buffer_state(src), xcm_buffer_state(dst)) {
        xm2v_blit_encoder_copy_buffer_to_buffer(
            st.handle,
            sb.handle,
            src_off as u64,
            db.handle,
            dst_off as u64,
            size as u64,
        );
    }
}
unsafe extern "C" fn benc_copy_b2t(
    this: *mut AnyObject,
    _cmd: Sel,
    src: *mut AnyObject,
    src_off: usize,
    bpr: usize,
    bpi: usize,
    sz: MTLSize,
    dst: *mut AnyObject,
    slice: usize,
    level: usize,
    origin: MTLOrigin,
) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(src, xcm_buffer_class()) || !is_kind_of_class(dst, xcm_texture_class())
    {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), src);
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), dst);
    if let (Some(sb), Some(dt)) = (xcm_buffer_state(src), xcm_texture_state(dst)) {
        if !dt.iosurface.is_null() {
            let partial =
                origin.x != 0 || origin.y != 0 || origin.z != 0 || sz.width < dt.width || sz.height < dt.height;
            if partial {
                texture_sync_from_iosurface_if_needed(dst);
            }
            cmd_buf_mark_dirty_iosurface(st.cmd_buf.as_ptr(), dst);
        }
        xm2v_blit_encoder_copy_buffer_to_texture(
            st.handle,
            sb.handle,
            src_off as u64,
            bpr as u64,
            bpi as u64,
            sz.width as u64,
            sz.height as u64,
            sz.depth as u64,
            dt.handle,
            slice as u64,
            level as u64,
            origin.x as u64,
            origin.y as u64,
            origin.z as u64,
        );
    }
}
unsafe extern "C" fn benc_copy_b2t_opts(
    this: *mut AnyObject,
    cmd: Sel,
    src: *mut AnyObject,
    src_off: usize,
    bpr: usize,
    bpi: usize,
    sz: MTLSize,
    dst: *mut AnyObject,
    slice: usize,
    level: usize,
    origin: MTLOrigin,
    _options: usize,
) {
    benc_copy_b2t(this, cmd, src, src_off, bpr, bpi, sz, dst, slice, level, origin);
}
unsafe extern "C" fn benc_copy_t2b(
    this: *mut AnyObject,
    _cmd: Sel,
    src: *mut AnyObject,
    slice: usize,
    level: usize,
    origin: MTLOrigin,
    sz: MTLSize,
    dst: *mut AnyObject,
    dst_off: usize,
    bpr: usize,
    bpi: usize,
) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(src, xcm_texture_class()) || !is_kind_of_class(dst, xcm_buffer_class())
    {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), src);
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), dst);
    texture_sync_from_iosurface_if_needed(src);
    if let (Some(stex), Some(db)) = (xcm_texture_state(src), xcm_buffer_state(dst)) {
        xm2v_blit_encoder_copy_texture_to_buffer(
            st.handle,
            stex.handle,
            slice as u64,
            level as u64,
            origin.x as u64,
            origin.y as u64,
            origin.z as u64,
            sz.width as u64,
            sz.height as u64,
            sz.depth as u64,
            db.handle,
            dst_off as u64,
            bpr as u64,
            bpi as u64,
        );
    }
}
unsafe extern "C" fn benc_copy_t2b_opts(
    this: *mut AnyObject,
    cmd: Sel,
    src: *mut AnyObject,
    slice: usize,
    level: usize,
    origin: MTLOrigin,
    sz: MTLSize,
    dst: *mut AnyObject,
    dst_off: usize,
    bpr: usize,
    bpi: usize,
    _options: usize,
) {
    benc_copy_t2b(this, cmd, src, slice, level, origin, sz, dst, dst_off, bpr, bpi);
}
unsafe extern "C" fn benc_copy_t2t(
    this: *mut AnyObject,
    _cmd: Sel,
    src: *mut AnyObject,
    ss: usize,
    sl: usize,
    so: MTLOrigin,
    sz: MTLSize,
    dst: *mut AnyObject,
    ds: usize,
    dl: usize,
    do_: MTLOrigin,
) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(src, xcm_texture_class()) || !is_kind_of_class(dst, xcm_texture_class())
    {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), src);
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), dst);
    texture_sync_from_iosurface_if_needed(src);
    if let (Some(stex), Some(dtex)) = (xcm_texture_state(src), xcm_texture_state(dst)) {
        if !dtex.iosurface.is_null() {
            let partial = do_.x != 0 || do_.y != 0 || do_.z != 0 || sz.width < dtex.width || sz.height < dtex.height;
            if partial {
                texture_sync_from_iosurface_if_needed(dst);
            }
            cmd_buf_mark_dirty_iosurface(st.cmd_buf.as_ptr(), dst);
        }
        xm2v_blit_encoder_copy_texture_to_texture(
            st.handle,
            stex.handle,
            ss as u64,
            sl as u64,
            so.x as u64,
            so.y as u64,
            so.z as u64,
            sz.width as u64,
            sz.height as u64,
            sz.depth as u64,
            dtex.handle,
            ds as u64,
            dl as u64,
            do_.x as u64,
            do_.y as u64,
            do_.z as u64,
        );
    }
}
unsafe extern "C" fn benc_copy_t2t_opts(
    this: *mut AnyObject,
    cmd: Sel,
    src: *mut AnyObject,
    ss: usize,
    sl: usize,
    so: MTLOrigin,
    sz: MTLSize,
    dst: *mut AnyObject,
    ds: usize,
    dl: usize,
    do_: MTLOrigin,
    _options: usize,
) {
    benc_copy_t2t(this, cmd, src, ss, sl, so, sz, dst, ds, dl, do_);
}
unsafe extern "C" fn benc_fill_buffer(this: *mut AnyObject, _cmd: Sel, buf: *mut AnyObject, range: NSRange, value: u8) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(buf, xcm_buffer_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), buf);
    if let Some(bst) = xcm_buffer_state(buf) {
        xm2v_blit_encoder_fill_buffer(st.handle, bst.handle, range.location as u64, range.length as u64, value);
    }
}
unsafe extern "C" fn benc_gen_mipmaps(this: *mut AnyObject, _cmd: Sel, tex: *mut AnyObject) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(tex, xcm_texture_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), tex);
    texture_sync_from_iosurface_if_needed(tex);
    if let Some(tst) = xcm_texture_state(tex) {
        xm2v_blit_encoder_generate_mipmaps(st.handle, tst.handle);
    }
}
unsafe extern "C" fn benc_sync_resource(this: *mut AnyObject, _cmd: Sel, res: *mut AnyObject) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || res.is_null() {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), res);
    if is_kind_of_class(res, xcm_buffer_class()) {
        if let Some(bst) = xcm_buffer_state(res) {
            xm2v_blit_encoder_synchronize_buffer(st.handle, bst.handle);
        }
    } else if is_kind_of_class(res, xcm_texture_class()) {
        if let Some(tst) = xcm_texture_state(res) {
            xm2v_blit_encoder_synchronize_texture(st.handle, tst.handle);
        }
    }
}
unsafe extern "C" fn benc_update_fence(this: *mut AnyObject, _cmd: Sel, fence: *mut AnyObject) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(fence, xcm_fence_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), fence);
    if let Some(fst) = xcm_fence_state(fence) {
        xm2v_blit_encoder_update_fence(st.handle, fst.handle);
    }
}
unsafe extern "C" fn benc_wait_fence(this: *mut AnyObject, _cmd: Sel, fence: *mut AnyObject) {
    let Some(st) = get_state::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() || !is_kind_of_class(fence, xcm_fence_class()) {
        return;
    }
    cmd_buf_retain_resource(st.cmd_buf.as_ptr(), fence);
    if let Some(fst) = xcm_fence_state(fence) {
        xm2v_blit_encoder_wait_fence(st.handle, fst.handle);
    }
}
unsafe extern "C" fn benc_end_encoding(this: *mut AnyObject, _cmd: Sel) {
    if let Some(st) = get_state_mut::<BlitEncoderState>(this, &BLIT_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_blit_encoder_end(st.handle);
            st.handle = ptr::null_mut();
        }
    }
}

fn register_blit_encoder() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmBlitEncoder".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmBlitEncoder");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", benc_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", benc_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:",
            benc_copy_b2b as *const c_void,
            c"v56@0:8@16Q24@32Q40Q48",
        );
        add_method(
            cls,
            c"copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:",
            benc_copy_b2t as *const c_void,
            c"v120@0:8@16Q24Q32Q40{?=QQQ}48@72Q80Q88{?=QQQ}96",
        );
        add_method(
            cls,
            c"copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:",
            benc_copy_b2t_opts as *const c_void,
            c"v128@0:8@16Q24Q32Q40{?=QQQ}48@72Q80Q88{?=QQQ}96Q120",
        );
        add_method(
            cls,
            c"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:",
            benc_copy_t2b as *const c_void,
            c"v120@0:8@16Q24Q32{?=QQQ}40{?=QQQ}64@88Q96Q104Q112",
        );
        add_method(
            cls,
            c"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toBuffer:destinationOffset:destinationBytesPerRow:destinationBytesPerImage:options:",
            benc_copy_t2b_opts as *const c_void,
            c"v128@0:8@16Q24Q32{?=QQQ}40{?=QQQ}64@88Q96Q104Q112Q120",
        );
        add_method(
            cls,
            c"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:",
            benc_copy_t2t as *const c_void,
            c"v136@0:8@16Q24Q32{?=QQQ}40{?=QQQ}64@88Q96Q104{?=QQQ}112",
        );
        add_method(
            cls,
            c"copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:options:",
            benc_copy_t2t_opts as *const c_void,
            c"v144@0:8@16Q24Q32{?=QQQ}40{?=QQQ}64@88Q96Q104{?=QQQ}112Q136",
        );
        add_method(
            cls,
            c"fillBuffer:range:value:",
            benc_fill_buffer as *const c_void,
            c"v44@0:8@16{_NSRange=QQ}24C40",
        );
        add_method(
            cls,
            c"generateMipmapsForTexture:",
            benc_gen_mipmaps as *const c_void,
            c"v24@0:8@16",
        );
        add_method(
            cls,
            c"synchronizeResource:",
            benc_sync_resource as *const c_void,
            c"v24@0:8@16",
        );
        add_method(cls, c"updateFence:", benc_update_fence as *const c_void, c"v24@0:8@16");
        add_method(cls, c"waitForFence:", benc_wait_fence as *const c_void, c"v24@0:8@16");
        add_method(cls, c"endEncoding", benc_end_encoding as *const c_void, c"v16@0:8");
        add_method(cls, c"pushDebugGroup:", enc_noop_obj as *const c_void, c"v24@0:8@16");
        add_method(cls, c"popDebugGroup", enc_noop as *const c_void, c"v16@0:8");
        add_method(
            cls,
            c"insertDebugSignpost:",
            enc_noop_obj as *const c_void,
            c"v24@0:8@16",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &BLIT_ENC_IVAR_OFF);
        cls as *const AnyClass
    }
}
