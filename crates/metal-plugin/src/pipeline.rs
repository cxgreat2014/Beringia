// SPDX-License-Identifier: GPL-2.0-or-later
//! `XcmComputePipeline`, `XcmRenderPipeline`, `XcmSampler`, `XcmDepthStencil`, `XcmArgumentEncoder`.
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::AtomicIsize;
use std::sync::OnceLock;

use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};

use crate::buffer::{xcm_buffer_class, xcm_buffer_state};
use crate::m2v::{
    xm2v_argument_encoder_alignment, xm2v_argument_encoder_constant_data, xm2v_argument_encoder_encoded_length,
    xm2v_argument_encoder_new_nested, xm2v_argument_encoder_release, xm2v_argument_encoder_set_argument_buffer,
    xm2v_argument_encoder_set_argument_buffer_array_element, xm2v_argument_encoder_set_buffer,
    xm2v_argument_encoder_set_compute_pipeline, xm2v_argument_encoder_set_render_pipeline,
    xm2v_argument_encoder_set_sampler, xm2v_argument_encoder_set_texture, xm2v_compute_pipeline_max_threads,
    xm2v_compute_pipeline_release, xm2v_compute_pipeline_static_tg_mem, xm2v_compute_pipeline_thread_width,
    xm2v_depth_stencil_release, xm2v_render_pipeline_release, xm2v_sampler_gpu_resource_id, xm2v_sampler_release,
    Xm2vArgumentEncoder, Xm2vComputePipeline, Xm2vDepthStencil, Xm2vRenderPipeline, Xm2vSampler,
};
use crate::mtl_types::{
    add_method, add_state_ivar, alloc_init_with_state, get_state, get_state_mut, is_kind_of_class,
    objc_allocateClassPair, objc_registerClassPair, record_ivar_offset, super_dealloc, take_state, MTLResourceID,
    NSRange, StrongObj,
};
use crate::object::xcm_object_class;
use crate::oslog::{last_m2v_error, trace_on};
use crate::texture::{texture_sync_from_iosurface_if_needed, xcm_texture_class, xcm_texture_state};

// ---- XcmComputePipeline ----

pub struct ComputePipelineState {
    pub handle: *mut Xm2vComputePipeline,
    pub device: StrongObj,
}

static XCM_COMPUTE_PSO_CLASS: OnceLock<usize> = OnceLock::new();
static COMPUTE_PSO_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_compute_pipeline_class() -> *const AnyClass {
    *XCM_COMPUTE_PSO_CLASS.get_or_init(|| register_compute_pipeline() as usize) as *const AnyClass
}

pub unsafe fn xcm_compute_pipeline_state(obj: *mut AnyObject) -> Option<&'static ComputePipelineState> {
    get_state::<ComputePipelineState>(obj, &COMPUTE_PSO_IVAR_OFF)
}

pub unsafe fn new_xcm_compute_pipeline(handle: *mut Xm2vComputePipeline, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_compute_pipeline_class(),
        &COMPUTE_PSO_IVAR_OFF,
        ComputePipelineState {
            handle,
            device: StrongObj::retain(device),
        },
    )
}

unsafe extern "C" fn cpso_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<ComputePipelineState>(this, &COMPUTE_PSO_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_compute_pipeline_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn cpso_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_compute_pipeline_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn cpso_max_threads(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_compute_pipeline_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_compute_pipeline_max_threads(st.handle) as usize)
        .unwrap_or(64)
}
unsafe extern "C" fn cpso_thread_width(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_compute_pipeline_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_compute_pipeline_thread_width(st.handle) as usize)
        .unwrap_or(4)
}
unsafe extern "C" fn cpso_static_tg_mem(this: *mut AnyObject, _cmd: Sel) -> usize {
    xcm_compute_pipeline_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_compute_pipeline_static_tg_mem(st.handle) as usize)
        .unwrap_or(0)
}
unsafe extern "C" fn pso_no(_this: *mut AnyObject, _cmd: Sel) -> Bool {
    Bool::NO
}

fn register_compute_pipeline() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmComputePipeline".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmComputePipeline");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", cpso_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", cpso_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"maxTotalThreadsPerThreadgroup",
            cpso_max_threads as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"threadExecutionWidth",
            cpso_thread_width as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"staticThreadgroupMemoryLength",
            cpso_static_tg_mem as *const c_void,
            c"Q16@0:8",
        );
        add_method(
            cls,
            c"supportIndirectCommandBuffers",
            pso_no as *const c_void,
            c"B16@0:8",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &COMPUTE_PSO_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmRenderPipeline ----

pub struct RenderPipelineState {
    pub handle: *mut Xm2vRenderPipeline,
    pub device: StrongObj,
    pub v_name: StrongObj,
    pub f_name: StrongObj,
    pub blend_enabled: bool,
    pub write_mask: u64,
}

static XCM_RENDER_PSO_CLASS: OnceLock<usize> = OnceLock::new();
static RENDER_PSO_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_render_pipeline_class() -> *const AnyClass {
    *XCM_RENDER_PSO_CLASS.get_or_init(|| register_render_pipeline() as usize) as *const AnyClass
}

pub unsafe fn xcm_render_pipeline_state(obj: *mut AnyObject) -> Option<&'static RenderPipelineState> {
    get_state::<RenderPipelineState>(obj, &RENDER_PSO_IVAR_OFF)
}

pub unsafe fn xcm_render_pipeline_state_mut(obj: *mut AnyObject) -> Option<&'static mut RenderPipelineState> {
    get_state_mut::<RenderPipelineState>(obj, &RENDER_PSO_IVAR_OFF)
}

pub unsafe fn new_xcm_render_pipeline(handle: *mut Xm2vRenderPipeline, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_render_pipeline_class(),
        &RENDER_PSO_IVAR_OFF,
        RenderPipelineState {
            handle,
            device: StrongObj::retain(device),
            v_name: StrongObj::null(),
            f_name: StrongObj::null(),
            blend_enabled: false,
            write_mask: 0,
        },
    )
}

unsafe extern "C" fn rpso_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<RenderPipelineState>(this, &RENDER_PSO_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_render_pipeline_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn rpso_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_render_pipeline_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}

fn register_render_pipeline() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmRenderPipeline".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmRenderPipeline");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", rpso_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", rpso_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"supportIndirectCommandBuffers",
            pso_no as *const c_void,
            c"B16@0:8",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &RENDER_PSO_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmSampler ----

pub struct SamplerState {
    pub handle: *mut Xm2vSampler,
    pub device: StrongObj,
}

static XCM_SAMPLER_CLASS: OnceLock<usize> = OnceLock::new();
static SAMPLER_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_sampler_class() -> *const AnyClass {
    *XCM_SAMPLER_CLASS.get_or_init(|| register_sampler() as usize) as *const AnyClass
}

pub unsafe fn xcm_sampler_state(obj: *mut AnyObject) -> Option<&'static SamplerState> {
    get_state::<SamplerState>(obj, &SAMPLER_IVAR_OFF)
}

pub unsafe fn new_xcm_sampler(handle: *mut Xm2vSampler, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_sampler_class(),
        &SAMPLER_IVAR_OFF,
        SamplerState {
            handle,
            device: StrongObj::retain(device),
        },
    )
}

unsafe extern "C" fn samp_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<SamplerState>(this, &SAMPLER_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_sampler_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn samp_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_sampler_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn samp_gpu_resource_id(this: *mut AnyObject, _cmd: Sel) -> MTLResourceID {
    let id = xcm_sampler_state(this)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_sampler_gpu_resource_id(st.handle))
        .unwrap_or(0);
    MTLResourceID { _impl: id }
}

fn register_sampler() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmSampler".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmSampler");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", samp_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", samp_device as *const c_void, c"@16@0:8");
        add_method(
            cls,
            c"gpuResourceID",
            samp_gpu_resource_id as *const c_void,
            c"{MTLResourceID=Q}16@0:8",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &SAMPLER_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmDepthStencil ----

pub struct DepthStencilState {
    pub handle: *mut Xm2vDepthStencil,
    pub device: StrongObj,
}

static XCM_DEPTH_STENCIL_CLASS: OnceLock<usize> = OnceLock::new();
static DEPTH_STENCIL_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_depth_stencil_class() -> *const AnyClass {
    *XCM_DEPTH_STENCIL_CLASS.get_or_init(|| register_depth_stencil() as usize) as *const AnyClass
}

pub unsafe fn xcm_depth_stencil_state(obj: *mut AnyObject) -> Option<&'static DepthStencilState> {
    get_state::<DepthStencilState>(obj, &DEPTH_STENCIL_IVAR_OFF)
}

pub unsafe fn new_xcm_depth_stencil(handle: *mut Xm2vDepthStencil, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_depth_stencil_class(),
        &DEPTH_STENCIL_IVAR_OFF,
        DepthStencilState {
            handle,
            device: StrongObj::retain(device),
        },
    )
}

unsafe extern "C" fn ds_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<DepthStencilState>(this, &DEPTH_STENCIL_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_depth_stencil_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn ds_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    xcm_depth_stencil_state(this)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}

fn register_depth_stencil() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmDepthStencil".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmDepthStencil");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", ds_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", ds_device as *const c_void, c"@16@0:8");
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &DEPTH_STENCIL_IVAR_OFF);
        cls as *const AnyClass
    }
}

// ---- XcmArgumentEncoder ----

pub struct ArgEncoderState {
    pub handle: *mut Xm2vArgumentEncoder,
    pub device: StrongObj,
    pub argument_buffer: StrongObj,
}

static XCM_ARG_ENC_CLASS: OnceLock<usize> = OnceLock::new();
static ARG_ENC_IVAR_OFF: AtomicIsize = AtomicIsize::new(0);

pub fn xcm_argument_encoder_class() -> *const AnyClass {
    *XCM_ARG_ENC_CLASS.get_or_init(|| register_argument_encoder() as usize) as *const AnyClass
}

pub unsafe fn new_xcm_argument_encoder(handle: *mut Xm2vArgumentEncoder, device: *mut AnyObject) -> StrongObj {
    alloc_init_with_state(
        xcm_argument_encoder_class(),
        &ARG_ENC_IVAR_OFF,
        ArgEncoderState {
            handle,
            device: StrongObj::retain(device),
            argument_buffer: StrongObj::null(),
        },
    )
}

unsafe extern "C" fn arg_dealloc(this: *mut AnyObject, _cmd: Sel) {
    if let Some(mut st) = take_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) {
        if !st.handle.is_null() {
            xm2v_argument_encoder_release(st.handle);
            st.handle = ptr::null_mut();
        }
    }
    super_dealloc(this, xcm_object_class());
}
unsafe extern "C" fn arg_device(this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF)
        .map(|st| st.device.to_autoreleased())
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn arg_encoded_length(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_argument_encoder_encoded_length(st.handle) as usize)
        .unwrap_or(0)
}
unsafe extern "C" fn arg_alignment(this: *mut AnyObject, _cmd: Sel) -> usize {
    get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_argument_encoder_alignment(st.handle) as usize)
        .unwrap_or(1)
}
unsafe extern "C" fn arg_set_argument_buffer(this: *mut AnyObject, _cmd: Sel, buf: *mut AnyObject, offset: usize) {
    let Some(st) = get_state_mut::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    st.argument_buffer = StrongObj::retain(buf);
    let bh = if is_kind_of_class(buf, xcm_buffer_class()) {
        xcm_buffer_state(buf).map_or(ptr::null_mut(), |b| b.handle)
    } else {
        ptr::null_mut()
    };
    if !xm2v_argument_encoder_set_argument_buffer(st.handle, bh, offset as u64) && trace_on() {
        eprintln!(
            "XCM argEnc setArgumentBuffer:offset:{offset} FAILED: {}",
            last_m2v_error()
        );
    }
}
unsafe extern "C" fn arg_set_argument_buffer_array(
    this: *mut AnyObject,
    _cmd: Sel,
    buf: *mut AnyObject,
    start_offset: usize,
    array_element: usize,
) {
    let Some(st) = get_state_mut::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    st.argument_buffer = StrongObj::retain(buf);
    let bh = if is_kind_of_class(buf, xcm_buffer_class()) {
        xcm_buffer_state(buf).map_or(ptr::null_mut(), |b| b.handle)
    } else {
        ptr::null_mut()
    };
    if !xm2v_argument_encoder_set_argument_buffer_array_element(
        st.handle,
        bh,
        start_offset as u64,
        array_element as u64,
    ) && trace_on()
    {
        eprintln!(
            "XCM argEnc setArgumentBuffer:startOffset:{start_offset}:arrayElement:{array_element} FAILED: {}",
            last_m2v_error()
        );
    }
}
unsafe extern "C" fn arg_set_buffer(this: *mut AnyObject, _cmd: Sel, buf: *mut AnyObject, offset: usize, index: usize) {
    let Some(st) = get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let bh = if is_kind_of_class(buf, xcm_buffer_class()) {
        xcm_buffer_state(buf).map_or(ptr::null_mut(), |b| b.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_argument_encoder_set_buffer(st.handle, bh, offset as u64, index as u32);
}
unsafe extern "C" fn arg_set_buffers(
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
        arg_set_buffer(this, cmd, *buffers.add(i), *offsets.add(i), range.location + i);
    }
}
unsafe extern "C" fn arg_set_texture(this: *mut AnyObject, _cmd: Sel, tex: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let th = if is_kind_of_class(tex, xcm_texture_class()) {
        texture_sync_from_iosurface_if_needed(tex);
        xcm_texture_state(tex).map_or(ptr::null_mut(), |t| t.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_argument_encoder_set_texture(st.handle, th, index as u32);
}
unsafe extern "C" fn arg_set_textures(this: *mut AnyObject, cmd: Sel, textures: *const *mut AnyObject, range: NSRange) {
    if textures.is_null() {
        return;
    }
    for i in 0..range.length {
        arg_set_texture(this, cmd, *textures.add(i), range.location + i);
    }
}
unsafe extern "C" fn arg_set_sampler(this: *mut AnyObject, _cmd: Sel, sampler: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let sh = if is_kind_of_class(sampler, xcm_sampler_class()) {
        xcm_sampler_state(sampler).map_or(ptr::null_mut(), |s| s.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_argument_encoder_set_sampler(st.handle, sh, index as u32);
}
unsafe extern "C" fn arg_set_samplers(this: *mut AnyObject, cmd: Sel, samplers: *const *mut AnyObject, range: NSRange) {
    if samplers.is_null() {
        return;
    }
    for i in 0..range.length {
        arg_set_sampler(this, cmd, *samplers.add(i), range.location + i);
    }
}
unsafe extern "C" fn arg_set_cpso(this: *mut AnyObject, _cmd: Sel, pso: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let ph = if is_kind_of_class(pso, xcm_compute_pipeline_class()) {
        xcm_compute_pipeline_state(pso).map_or(ptr::null_mut(), |p| p.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_argument_encoder_set_compute_pipeline(st.handle, ph, index as u32);
}
unsafe extern "C" fn arg_set_cpsos(this: *mut AnyObject, cmd: Sel, psos: *const *mut AnyObject, range: NSRange) {
    if psos.is_null() {
        return;
    }
    for i in 0..range.length {
        arg_set_cpso(this, cmd, *psos.add(i), range.location + i);
    }
}
unsafe extern "C" fn arg_set_rpso(this: *mut AnyObject, _cmd: Sel, pso: *mut AnyObject, index: usize) {
    let Some(st) = get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return;
    };
    if st.handle.is_null() {
        return;
    }
    let ph = if is_kind_of_class(pso, xcm_render_pipeline_class()) {
        xcm_render_pipeline_state(pso).map_or(ptr::null_mut(), |p| p.handle)
    } else {
        ptr::null_mut()
    };
    xm2v_argument_encoder_set_render_pipeline(st.handle, ph, index as u32);
}
unsafe extern "C" fn arg_set_rpsos(this: *mut AnyObject, cmd: Sel, psos: *const *mut AnyObject, range: NSRange) {
    if psos.is_null() {
        return;
    }
    for i in 0..range.length {
        arg_set_rpso(this, cmd, *psos.add(i), range.location + i);
    }
}
unsafe extern "C" fn arg_constant_data(this: *mut AnyObject, _cmd: Sel, index: usize) -> *mut c_void {
    get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF)
        .filter(|st| !st.handle.is_null())
        .map(|st| xm2v_argument_encoder_constant_data(st.handle, index as u32))
        .unwrap_or(ptr::null_mut())
}
unsafe extern "C" fn arg_new_nested(this: *mut AnyObject, _cmd: Sel, index: usize) -> *mut AnyObject {
    let Some(st) = get_state::<ArgEncoderState>(this, &ARG_ENC_IVAR_OFF) else {
        return ptr::null_mut();
    };
    if st.handle.is_null() {
        return ptr::null_mut();
    }
    let nested = xm2v_argument_encoder_new_nested(st.handle, index as u32);
    if nested.is_null() {
        ptr::null_mut()
    } else {
        new_xcm_argument_encoder(nested, st.device.as_ptr()).into_raw_owned()
    }
}

fn register_argument_encoder() -> *const AnyClass {
    unsafe {
        let cls = objc_allocateClassPair(xcm_object_class(), c"XcmArgumentEncoder".as_ptr(), 0);
        assert!(!cls.is_null(), "failed to allocate XcmArgumentEncoder");
        add_state_ivar(cls, c"_xcm_state");
        add_method(cls, c"dealloc", arg_dealloc as *const c_void, c"v16@0:8");
        add_method(cls, c"device", arg_device as *const c_void, c"@16@0:8");
        add_method(cls, c"encodedLength", arg_encoded_length as *const c_void, c"Q16@0:8");
        add_method(cls, c"alignment", arg_alignment as *const c_void, c"Q16@0:8");
        add_method(
            cls,
            c"setArgumentBuffer:offset:",
            arg_set_argument_buffer as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setArgumentBuffer:startOffset:arrayElement:",
            arg_set_argument_buffer_array as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"setBuffer:offset:atIndex:",
            arg_set_buffer as *const c_void,
            c"v40@0:8@16Q24Q32",
        );
        add_method(
            cls,
            c"setBuffers:offsets:withRange:",
            arg_set_buffers as *const c_void,
            c"v48@0:8r^@16r^Q24{_NSRange=QQ}32",
        );
        add_method(
            cls,
            c"setTexture:atIndex:",
            arg_set_texture as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setTextures:withRange:",
            arg_set_textures as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setSamplerState:atIndex:",
            arg_set_sampler as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setSamplerStates:withRange:",
            arg_set_samplers as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setComputePipelineState:atIndex:",
            arg_set_cpso as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setComputePipelineStates:withRange:",
            arg_set_cpsos as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"setRenderPipelineState:atIndex:",
            arg_set_rpso as *const c_void,
            c"v32@0:8@16Q24",
        );
        add_method(
            cls,
            c"setRenderPipelineStates:withRange:",
            arg_set_rpsos as *const c_void,
            c"v40@0:8r^@16{_NSRange=QQ}24",
        );
        add_method(
            cls,
            c"constantDataAtIndex:",
            arg_constant_data as *const c_void,
            c"^v24@0:8Q16",
        );
        add_method(
            cls,
            c"newArgumentEncoderForBufferAtIndex:",
            arg_new_nested as *const c_void,
            c"@24@0:8Q16",
        );
        objc_registerClassPair(cls);
        record_ivar_offset(cls, c"_xcm_state", &ARG_ENC_IVAR_OFF);
        cls as *const AnyClass
    }
}
