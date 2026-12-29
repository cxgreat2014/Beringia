// SPDX-License-Identifier: GPL-2.0-or-later
//! Runtime `dlopen` NVIDIA NVDEC (`libnvcuvid.so.1` + `libcuda.so.1`) capability probe & hardware video decoder.
//!
//! Zero compile-time CUDA/NVDEC SDK dependency: dynamically loads `/usr/lib/wsl/lib/libcuda.so.1` and
//! `/usr/lib/wsl/lib/libnvcuvid.so.1` when present on WSL2 NVIDIA hosts.

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_long, c_longlong, c_short, c_uint, c_ulong, c_ulonglong, c_ushort, c_void};
use std::fmt;

pub const CUDA_VIDEO_CODEC_H264: c_int = 4;
pub const CUDA_VIDEO_CODEC_HEVC: c_int = 8;
pub const CUDA_VIDEO_CODEC_VP9: c_int = 10;
pub const CUDA_VIDEO_CODEC_AV1: c_int = 11;

pub const CUDA_VIDEO_CHROMA_420: c_int = 1;
pub const CUDA_VIDEO_SURFACE_NV12: c_int = 0;
pub const CUDA_VIDEO_SURFACE_P016: c_int = 1;
pub const CUDA_VIDEO_DEINTERLACE_WEAVE: c_int = 0;
pub const CUDA_VIDEO_CREATE_PREFER_CUVID: c_ulong = 2;

pub const CUVID_PKT_ENDOFSTREAM: c_ulong = 0x01;
pub const CUVID_PKT_TIMESTAMP: c_ulong = 0x02;
pub const CUVID_PKT_DISCONTINUITY: c_ulong = 0x04;
pub const CUVID_PKT_ENDOFPICTURE: c_ulong = 0x08;

#[repr(C)]
#[derive(Default)]
struct CuvidDecodeCaps {
    e_codec_type: c_int,
    e_chroma_format: c_int,
    n_bit_depth_minus8: c_uint,
    reserved1: [c_uint; 3],
    b_is_supported: u8,
    n_num_nvdecs: u8,
    n_output_format_mask: u16,
    n_max_width: c_uint,
    n_max_height: c_uint,
    n_max_mb_count: c_uint,
    n_min_width: u16,
    n_min_height: u16,
    b_is_histogram_supported: u8,
    n_counter_bit_depth: u8,
    n_max_histogram_bins: u16,
    reserved3: [c_uint; 10],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CuVideoFormat {
    codec: c_int,
    frame_rate_num: c_uint,
    frame_rate_den: c_uint,
    progressive_sequence: u8,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    min_num_decode_surfaces: u8,
    coded_width: c_uint,
    coded_height: c_uint,
    display_left: c_int,
    display_top: c_int,
    display_right: c_int,
    display_bottom: c_int,
    chroma_format: c_int,
    bitrate: c_uint,
    dar_x: c_int,
    dar_y: c_int,
    video_signal_desc: [u8; 4],
    reserved0: c_uint,
    seqhdr_data_length: c_uint,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CuVidParserDispInfo {
    picture_index: c_int,
    progressive_frame: c_int,
    top_field_first: c_int,
    repeat_first_field: c_int,
    timestamp: c_longlong,
}

#[repr(C)]
struct CuVidSourceDataPacket {
    flags: c_ulong,
    payload_size: c_ulong,
    payload: *const u8,
    timestamp: c_longlong,
}

#[repr(C)]
struct CuVidParserParams {
    codec_type: c_int,
    ul_max_num_decode_surfaces: c_uint,
    ul_clock_rate: c_uint,
    ul_error_threshold: c_uint,
    ul_max_display_delay: c_uint,
    bits: c_uint, // bAnnexb:1, uReserved:31
    u_reserved1: [c_uint; 4],
    p_user_data: *mut c_void,
    pfn_sequence_callback: Option<unsafe extern "C" fn(*mut c_void, *mut CuVideoFormat) -> c_int>,
    pfn_decode_picture: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
    pfn_display_picture: Option<unsafe extern "C" fn(*mut c_void, *mut CuVidParserDispInfo) -> c_int>,
    pfn_get_operating_point: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
    pfn_get_sei_msg: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
    pv_reserved2: [*mut c_void; 5],
    p_ext_video_info: *mut c_void,
}

#[repr(C)]
struct CuVidDecodeCreateInfo {
    ul_width: c_ulong,
    ul_height: c_ulong,
    ul_num_decode_surfaces: c_ulong,
    codec_type: c_int,
    chroma_format: c_int,
    ul_creation_flags: c_ulong,
    bit_depth_minus8: c_ulong,
    ul_intra_decode_only: c_ulong,
    ul_max_width: c_ulong,
    ul_max_height: c_ulong,
    reserved1: c_ulong,
    display_left: c_short,
    display_top: c_short,
    display_right: c_short,
    display_bottom: c_short,
    output_format: c_int,
    deinterlace_mode: c_int,
    ul_target_width: c_ulong,
    ul_target_height: c_ulong,
    ul_num_output_surfaces: c_ulong,
    vid_lock: *mut c_void,
    target_left: c_short,
    target_top: c_short,
    target_right: c_short,
    target_bottom: c_short,
    enable_histogram: c_ulong,
    reserved2: [c_ulong; 4],
}

#[repr(C)]
struct CuVidProcParams {
    progressive_frame: c_int,
    second_field: c_int,
    top_field_first: c_int,
    unpaired_field: c_int,
    reserved_flags: c_uint,
    reserved_zero: c_uint,
    raw_input_dptr: c_ulonglong,
    raw_input_pitch: c_uint,
    raw_input_format: c_uint,
    raw_output_dptr: c_ulonglong,
    raw_output_pitch: c_uint,
    reserved1: c_uint,
    output_stream: *mut c_void,
    reserved: [c_uint; 46],
    histogram_dptr: *mut c_ulonglong,
    reserved2: [*mut c_void; 1],
}

#[derive(Clone, Debug, Default)]
pub struct NvdecCaps {
    pub available: bool,
    pub h264_8b: bool,
    pub hevc_8b: bool,
    pub hevc_10b: bool,
    pub vp9_8b: bool,
    pub av1_8b: bool,
    pub av1_10b: bool,
    pub max_w_h264: u32,
    pub max_w_hevc: u32,
}

impl fmt::Display for NvdecCaps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.available {
            return write!(f, "NVDEC unavailable");
        }
        write!(
            f,
            "NVDEC ready: H264={}({}px) HEVC8={} HEVC10={}({}px) VP9={} AV1_8={} AV1_10={}",
            self.h264_8b,
            self.max_w_h264,
            self.hevc_8b,
            self.hevc_10b,
            self.max_w_hevc,
            self.vp9_8b,
            self.av1_8b,
            self.av1_10b
        )
    }
}

/// Decoded NV12 / P016 frame produced by NVDEC (CPU host copy ready to write into guest IOSurface).
pub struct DecodedFrame {
    pub timestamp: i64,
    pub picture_index: i32,
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub is_10bit: bool,
    pub y_plane: Vec<u8>,
    pub uv_plane: Vec<u8>,
}

type CuInitFn = unsafe extern "C" fn(c_uint) -> c_int;
type CuDeviceGetFn = unsafe extern "C" fn(*mut c_int, c_int) -> c_int;
type CuCtxCreateFn = unsafe extern "C" fn(*mut *mut c_void, c_uint, c_int) -> c_int;
type CuCtxDestroyFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type CuCtxSetCurrentFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type CuMemcpyDtoHFn = unsafe extern "C" fn(*mut c_void, c_ulonglong, usize) -> c_int;

type CuvidGetDecoderCapsFn = unsafe extern "C" fn(*mut CuvidDecodeCaps) -> c_int;
type CuvidCreateParserFn = unsafe extern "C" fn(*mut *mut c_void, *mut CuVidParserParams) -> c_int;
type CuvidDestroyParserFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type CuvidParseVideoDataFn = unsafe extern "C" fn(*mut c_void, *mut CuVidSourceDataPacket) -> c_int;
type CuvidCreateDecoderFn = unsafe extern "C" fn(*mut *mut c_void, *mut CuVidDecodeCreateInfo) -> c_int;
type CuvidDestroyDecoderFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type CuvidDecodePictureFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type CuvidMapVideoFrame64Fn =
    unsafe extern "C" fn(*mut c_void, c_int, *mut c_ulonglong, *mut c_uint, *mut CuVidProcParams) -> c_int;
type CuvidUnmapVideoFrame64Fn = unsafe extern "C" fn(*mut c_void, c_ulonglong) -> c_int;

struct NvdecApi {
    h_cuda: *mut c_void,
    h_cuvid: *mut c_void,
    cu_init: CuInitFn,
    cu_dev_get: CuDeviceGetFn,
    cu_ctx_create: CuCtxCreateFn,
    cu_ctx_destroy: CuCtxDestroyFn,
    cu_ctx_set_current: CuCtxSetCurrentFn,
    cu_memcpy_dtoh: CuMemcpyDtoHFn,
    cuvid_create_parser: CuvidCreateParserFn,
    cuvid_destroy_parser: CuvidDestroyParserFn,
    cuvid_parse_data: CuvidParseVideoDataFn,
    cuvid_create_decoder: CuvidCreateDecoderFn,
    cuvid_destroy_decoder: CuvidDestroyDecoderFn,
    cuvid_decode_picture: CuvidDecodePictureFn,
    cuvid_map_frame64: CuvidMapVideoFrame64Fn,
    cuvid_unmap_frame64: CuvidUnmapVideoFrame64Fn,
}

unsafe fn open_lib(paths: &[&[u8]]) -> *mut c_void {
    for p in paths {
        let h = libc::dlopen(p.as_ptr() as *const c_char, libc::RTLD_NOW | libc::RTLD_LOCAL);
        if !h.is_null() {
            return h;
        }
    }
    std::ptr::null_mut()
}

unsafe fn sym<T: Copy>(h: *mut c_void, name: &[u8]) -> Result<T, String> {
    let p = libc::dlsym(h, name.as_ptr() as *const c_char);
    if p.is_null() {
        return Err(format!("missing symbol {}", String::from_utf8_lossy(name)));
    }
    Ok(std::mem::transmute_copy(&p))
}

impl NvdecApi {
    fn load() -> Result<Self, String> {
        unsafe {
            let h_cuda = open_lib(&[b"/usr/lib/wsl/lib/libcuda.so.1\0", b"libcuda.so.1\0"]);
            if h_cuda.is_null() {
                return Err("libcuda.so.1 not found".into());
            }
            let h_cuvid = open_lib(&[b"/usr/lib/wsl/lib/libnvcuvid.so.1\0", b"libnvcuvid.so.1\0"]);
            if h_cuvid.is_null() {
                libc::dlclose(h_cuda);
                return Err("libnvcuvid.so.1 not found".into());
            }
            Ok(Self {
                h_cuda,
                h_cuvid,
                cu_init: sym(h_cuda, b"cuInit\0")?,
                cu_dev_get: sym(h_cuda, b"cuDeviceGet\0")?,
                cu_ctx_create: sym(h_cuda, b"cuCtxCreate_v2\0")?,
                cu_ctx_destroy: sym(h_cuda, b"cuCtxDestroy_v2\0")?,
                cu_ctx_set_current: sym(h_cuda, b"cuCtxSetCurrent\0")?,
                cu_memcpy_dtoh: sym(h_cuda, b"cuMemcpyDtoH_v2\0")?,
                cuvid_create_parser: sym(h_cuvid, b"cuvidCreateVideoParser\0")?,
                cuvid_destroy_parser: sym(h_cuvid, b"cuvidDestroyVideoParser\0")?,
                cuvid_parse_data: sym(h_cuvid, b"cuvidParseVideoData\0")?,
                cuvid_create_decoder: sym(h_cuvid, b"cuvidCreateDecoder\0")?,
                cuvid_destroy_decoder: sym(h_cuvid, b"cuvidDestroyDecoder\0")?,
                cuvid_decode_picture: sym(h_cuvid, b"cuvidDecodePicture\0")?,
                cuvid_map_frame64: sym(h_cuvid, b"cuvidMapVideoFrame64\0")?,
                cuvid_unmap_frame64: sym(h_cuvid, b"cuvidUnmapVideoFrame64\0")?,
            })
        }
    }
}

impl Drop for NvdecApi {
    fn drop(&mut self) {
        unsafe {
            libc::dlclose(self.h_cuvid);
            libc::dlclose(self.h_cuda);
        }
    }
}

struct SessionState {
    api: NvdecApi,
    ctx: *mut c_void,
    decoder: *mut c_void,
    _codec: c_int,
    width: u32,
    height: u32,
    is_10bit: bool,
    sync_eop: bool,
    current_frm_id: i64,
    submitted_frm_ids: VecDeque<i64>,
    pic_to_frm: [i64; 64],
    out_frames: Vec<DecodedFrame>,
    last_err: Option<String>,
}

unsafe extern "C" fn on_sequence(user: *mut c_void, fmt: *mut CuVideoFormat) -> c_int {
    let st = &mut *(user as *mut SessionState);
    let f = &*fmt;
    let disp_w = (f.display_right - f.display_left).max(0) as u32;
    let disp_h = (f.display_bottom - f.display_top).max(0) as u32;
    let w = if disp_w > 0 { disp_w } else { f.coded_width };
    let h = if disp_h > 0 { disp_h } else { f.coded_height };
    let num_surfs = (f.min_num_decode_surfaces as c_ulong).max(8) + 4;
    let is_10bit = f.bit_depth_luma_minus8 > 0;

    if !st.decoder.is_null() {
        let _ = (st.api.cuvid_destroy_decoder)(st.decoder);
        st.decoder = std::ptr::null_mut();
    }

    let mut ci: CuVidDecodeCreateInfo = std::mem::zeroed();
    ci.ul_width = f.coded_width as c_ulong;
    ci.ul_height = f.coded_height as c_ulong;
    ci.ul_num_decode_surfaces = num_surfs;
    ci.codec_type = f.codec;
    ci.chroma_format = f.chroma_format;
    ci.ul_creation_flags = CUDA_VIDEO_CREATE_PREFER_CUVID;
    ci.bit_depth_minus8 = f.bit_depth_luma_minus8 as c_ulong;
    ci.ul_max_width = f.coded_width as c_ulong;
    ci.ul_max_height = f.coded_height as c_ulong;
    ci.display_left = f.display_left as c_short;
    ci.display_top = f.display_top as c_short;
    ci.display_right = f.display_right as c_short;
    ci.display_bottom = f.display_bottom as c_short;
    ci.output_format = if is_10bit {
        CUDA_VIDEO_SURFACE_P016
    } else {
        CUDA_VIDEO_SURFACE_NV12
    };
    ci.deinterlace_mode = CUDA_VIDEO_DEINTERLACE_WEAVE;
    ci.ul_target_width = w as c_ulong;
    ci.ul_target_height = h as c_ulong;
    ci.ul_num_output_surfaces = 4;
    ci.target_right = w as c_short;
    ci.target_bottom = h as c_short;

    let rc = (st.api.cuvid_create_decoder)(&mut st.decoder, &mut ci);
    if rc != 0 {
        st.last_err = Some(format!("cuvidCreateDecoder failed rc={rc} ({w}x{h} codec={})", f.codec));
        return 0;
    }
    st.width = w;
    st.height = h;
    st.is_10bit = is_10bit;
    num_surfs as c_int
}

unsafe extern "C" fn on_decode(user: *mut c_void, pic_params: *mut c_void) -> c_int {
    let st = &mut *(user as *mut SessionState);
    if st.decoder.is_null() {
        return 0;
    }
    // CUVIDPICPARAMS layout: int PicWidthInMbs (0), int FrameHeightInMbs (4), int CurrPicIdx (8).
    // For Annex-B H.264/HEVC (sync_eop=false), on_decode fires 1-to-1 in decode order (possibly 1 packet
    // later), so popping from submitted_frm_ids is exact. For frame-delimited VP9/AV1 (sync_eop=true),
    // a single temporal unit can trigger multiple on_decode calls (invisible alt-ref + visible frame), so
    // we bind CurrPicIdx to the current temporal unit's frm_id.
    let curr_pic_idx = *(pic_params as *const c_int).add(2);
    let frm_id = if st.sync_eop {
        st.current_frm_id
    } else {
        st.submitted_frm_ids.pop_front().unwrap_or(st.current_frm_id)
    };
    if (0..64).contains(&curr_pic_idx) {
        st.pic_to_frm[curr_pic_idx as usize] = frm_id;
    }
    let rc = (st.api.cuvid_decode_picture)(st.decoder, pic_params);
    if rc != 0 {
        st.last_err = Some(format!("cuvidDecodePicture failed rc={rc}"));
        return 0;
    }
    1
}

unsafe extern "C" fn on_display(user: *mut c_void, disp: *mut CuVidParserDispInfo) -> c_int {
    if disp.is_null() {
        return 1;
    }
    let st = &mut *(user as *mut SessionState);
    if st.decoder.is_null() {
        return 0;
    }
    let d = &*disp;
    let mut vpp: CuVidProcParams = std::mem::zeroed();
    vpp.progressive_frame = d.progressive_frame;
    vpp.top_field_first = d.top_field_first;
    vpp.unpaired_field = 0;
    let mut dev_ptr: c_ulonglong = 0;
    let mut pitch: c_uint = 0;
    let rc = (st.api.cuvid_map_frame64)(st.decoder, d.picture_index, &mut dev_ptr, &mut pitch, &mut vpp);
    if rc != 0 {
        st.last_err = Some(format!("cuvidMapVideoFrame64 failed rc={rc}"));
        return 0;
    }
    let pitch_usize = pitch as usize;
    let y_bytes = pitch_usize * st.height as usize;
    let uv_h = (st.height as usize).div_ceil(2);
    let uv_bytes = pitch_usize * uv_h;
    let mut y_plane = vec![0u8; y_bytes];
    let mut uv_plane = vec![0u8; uv_bytes];

    let rc1 = (st.api.cu_memcpy_dtoh)(y_plane.as_mut_ptr() as *mut c_void, dev_ptr, y_bytes);
    let rc2 = (st.api.cu_memcpy_dtoh)(
        uv_plane.as_mut_ptr() as *mut c_void,
        dev_ptr + y_bytes as c_ulonglong,
        uv_bytes,
    );
    let _ = (st.api.cuvid_unmap_frame64)(st.decoder, dev_ptr);

    if rc1 == 0 && rc2 == 0 {
        let mapped_frm = if (0..64).contains(&d.picture_index) && st.pic_to_frm[d.picture_index as usize] != 0 {
            st.pic_to_frm[d.picture_index as usize]
        } else {
            d.timestamp
        };
        st.out_frames.push(DecodedFrame {
            timestamp: mapped_frm,
            picture_index: d.picture_index,
            width: st.width,
            height: st.height,
            pitch: pitch_usize,
            is_10bit: st.is_10bit,
            y_plane,
            uv_plane,
        });
    } else {
        st.last_err = Some(format!("cuMemcpyDtoH failed rc1={rc1} rc2={rc2}"));
    }
    1
}

/// Active per-session NVIDIA NVDEC hardware video decoder.
pub struct NvdecSession {
    state: Box<SessionState>,
    parser: *mut c_void,
}

impl NvdecSession {
    pub fn new(codec_4cc: u32) -> Result<Self, String> {
        let codec = match &codec_4cc.to_be_bytes() {
            b"avc1" => CUDA_VIDEO_CODEC_H264,
            b"hvc1" | b"hev1" => CUDA_VIDEO_CODEC_HEVC,
            b"vp09" => CUDA_VIDEO_CODEC_VP9,
            b"av01" => CUDA_VIDEO_CODEC_AV1,
            other => return Err(format!("unsupported NVDEC codec {:?}", std::str::from_utf8(other))),
        };
        let api = NvdecApi::load()?;
        unsafe {
            let rc = (api.cu_init)(0);
            if rc != 0 {
                return Err(format!("cuInit failed rc={rc}"));
            }
            let mut dev: c_int = 0;
            let rc = (api.cu_dev_get)(&mut dev, 0);
            if rc != 0 {
                return Err(format!("cuDeviceGet failed rc={rc}"));
            }
            let mut ctx: *mut c_void = std::ptr::null_mut();
            let rc = (api.cu_ctx_create)(&mut ctx, 0, dev);
            if rc != 0 {
                return Err(format!("cuCtxCreate_v2 failed rc={rc}"));
            }

            let mut state = Box::new(SessionState {
                api,
                ctx,
                decoder: std::ptr::null_mut(),
                _codec: codec,
                width: 0,
                height: 0,
                is_10bit: false,
                sync_eop: false,
                current_frm_id: 0,
                submitted_frm_ids: VecDeque::with_capacity(32),
                pic_to_frm: [0; 64],
                out_frames: Vec::new(),
                last_err: None,
            });

            let mut pp: CuVidParserParams = std::mem::zeroed();
            pp.codec_type = codec;
            pp.ul_max_num_decode_surfaces = 16;
            pp.ul_clock_rate = 1_000_000;
            pp.ul_error_threshold = 100; // tolerate non-standard streams like Bilibili gaps_in_frame_num!
            pp.ul_max_display_delay = 4;
            pp.bits = 0;
            pp.p_user_data = (&mut *state as *mut SessionState) as *mut c_void;
            pp.pfn_sequence_callback = Some(on_sequence);
            pp.pfn_decode_picture = Some(on_decode);
            pp.pfn_display_picture = Some(on_display);

            let mut parser: *mut c_void = std::ptr::null_mut();
            let rc = (state.api.cuvid_create_parser)(&mut parser, &mut pp);
            if rc != 0 {
                let _ = (state.api.cu_ctx_destroy)(ctx);
                return Err(format!("cuvidCreateVideoParser failed rc={rc}"));
            }
            Ok(Self { state, parser })
        }
    }

    pub fn decode(
        &mut self,
        bitstream: &[u8],
        timestamp: i64,
        end_of_picture: bool,
    ) -> Result<Vec<DecodedFrame>, String> {
        unsafe {
            let _ = (self.state.api.cu_ctx_set_current)(self.state.ctx);
            self.state.out_frames.clear();
            self.state.last_err = None;
            self.state.sync_eop = end_of_picture;
            self.state.current_frm_id = timestamp;
            if !end_of_picture {
                self.state.submitted_frm_ids.push_back(timestamp);
            }
            let mut pkt = CuVidSourceDataPacket {
                flags: CUVID_PKT_TIMESTAMP | if end_of_picture { CUVID_PKT_ENDOFPICTURE } else { 0 },
                payload_size: bitstream.len() as c_ulong,
                payload: bitstream.as_ptr(),
                timestamp,
            };
            let rc = (self.state.api.cuvid_parse_data)(self.parser, &mut pkt);
            if rc != 0 {
                return Err(format!("cuvidParseVideoData failed rc={rc}"));
            }
            if let Some(err) = self.state.last_err.take() {
                return Err(err);
            }
            Ok(std::mem::take(&mut self.state.out_frames))
        }
    }

    pub fn flush(&mut self) -> Result<Vec<DecodedFrame>, String> {
        unsafe {
            let _ = (self.state.api.cu_ctx_set_current)(self.state.ctx);
            self.state.out_frames.clear();
            self.state.last_err = None;
            let mut pkt = CuVidSourceDataPacket {
                flags: CUVID_PKT_ENDOFSTREAM,
                payload_size: 0,
                payload: std::ptr::null(),
                timestamp: 0,
            };
            let _ = (self.state.api.cuvid_parse_data)(self.parser, &mut pkt);
            self.state.submitted_frm_ids.clear();
            Ok(std::mem::take(&mut self.state.out_frames))
        }
    }
}

impl Drop for NvdecSession {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.state.api.cu_ctx_set_current)(self.state.ctx);
            if !self.parser.is_null() {
                let _ = (self.state.api.cuvid_destroy_parser)(self.parser);
            }
            if !self.state.decoder.is_null() {
                let _ = (self.state.api.cuvid_destroy_decoder)(self.state.decoder);
            }
            let _ = (self.state.api.cu_ctx_destroy)(self.state.ctx);
        }
    }
}

/// Probe host NVIDIA NVDEC hardware decode capabilities via `dlopen`.
pub fn probe_caps() -> NvdecCaps {
    let mut out = NvdecCaps::default();
    unsafe {
        let h_cuda = open_lib(&[b"/usr/lib/wsl/lib/libcuda.so.1\0", b"libcuda.so.1\0"]);
        let h_cuvid = open_lib(&[b"/usr/lib/wsl/lib/libnvcuvid.so.1\0", b"libnvcuvid.so.1\0"]);
        if h_cuda.is_null() || h_cuvid.is_null() {
            if !h_cuvid.is_null() {
                libc::dlclose(h_cuvid);
            }
            if !h_cuda.is_null() {
                libc::dlclose(h_cuda);
            }
            return out;
        }
        let cu_init: Option<CuInitFn> = std::mem::transmute(libc::dlsym(h_cuda, c"cuInit".as_ptr()));
        let cu_dev_get: Option<CuDeviceGetFn> = std::mem::transmute(libc::dlsym(h_cuda, c"cuDeviceGet".as_ptr()));
        let cu_ctx_create: Option<CuCtxCreateFn> = std::mem::transmute(libc::dlsym(h_cuda, c"cuCtxCreate_v2".as_ptr()));
        let cu_ctx_destroy: Option<CuCtxDestroyFn> =
            std::mem::transmute(libc::dlsym(h_cuda, c"cuCtxDestroy_v2".as_ptr()));
        let get_caps: Option<CuvidGetDecoderCapsFn> =
            std::mem::transmute(libc::dlsym(h_cuvid, c"cuvidGetDecoderCaps".as_ptr()));

        if let (Some(init), Some(dev_get), Some(ctx_create), Some(ctx_destroy), Some(caps_fn)) =
            (cu_init, cu_dev_get, cu_ctx_create, cu_ctx_destroy, get_caps)
        {
            if init(0) == 0 {
                let mut dev: c_int = 0;
                let mut ctx: *mut c_void = std::ptr::null_mut();
                if dev_get(&mut dev, 0) == 0 && ctx_create(&mut ctx, 0, dev) == 0 {
                    out.available = true;
                    let query = |codec: c_int, bd_minus8: c_uint| -> (bool, u32) {
                        let mut c = CuvidDecodeCaps {
                            e_codec_type: codec,
                            e_chroma_format: CUDA_VIDEO_CHROMA_420,
                            n_bit_depth_minus8: bd_minus8,
                            ..Default::default()
                        };
                        if caps_fn(&mut c) == 0 && c.b_is_supported != 0 {
                            (true, c.n_max_width)
                        } else {
                            (false, 0)
                        }
                    };
                    let (ok, w) = query(CUDA_VIDEO_CODEC_H264, 0);
                    out.h264_8b = ok;
                    out.max_w_h264 = w;
                    let (ok, w) = query(CUDA_VIDEO_CODEC_HEVC, 0);
                    out.hevc_8b = ok;
                    out.max_w_hevc = w;
                    let (ok, _) = query(CUDA_VIDEO_CODEC_HEVC, 2);
                    out.hevc_10b = ok;
                    let (ok, _) = query(CUDA_VIDEO_CODEC_VP9, 0);
                    out.vp9_8b = ok;
                    let (ok, _) = query(CUDA_VIDEO_CODEC_AV1, 0);
                    out.av1_8b = ok;
                    let (ok, _) = query(CUDA_VIDEO_CODEC_AV1, 2);
                    out.av1_10b = ok;
                    let _ = ctx_destroy(ctx);
                }
            }
        }
        libc::dlclose(h_cuvid);
        libc::dlclose(h_cuda);
    }
    out
}

#[allow(dead_code)]
const _ASSERT_UNUSED_TYPES: (c_long, c_ushort) = (0, 0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvdec_decodes_distinct_frames_if_available() {
        let caps = probe_caps();
        if !caps.available || !caps.h264_8b {
            return;
        }
        let path =
            "/mnt/c/Users/solar/.gemini/antigravity/brain/dc316535-c84c-4dcd-9c33-2ed8764ffd8e/scratch/ram_avc.mp4";
        if !std::path::Path::new(path).exists() {
            return;
        }
        // Extract raw Annex-B H.264 stream with ffmpeg if available
        let out = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                path,
                "-c:v",
                "copy",
                "-bsf:v",
                "h264_mp4toannexb",
                "-f",
                "h264",
                "-",
            ])
            .output();
        let Ok(out) = out else { return };
        if !out.status.success() || out.stdout.is_empty() {
            return;
        }
        let data = &out.stdout;
        let mut starts = Vec::new();
        for i in 0..data.len().saturating_sub(4) {
            if &data[i..i + 4] == &[0, 0, 0, 1] {
                let nal = data[i + 4] & 0x1f;
                if nal == 9 || (starts.is_empty() && nal == 7) {
                    starts.push(i);
                }
            }
        }
        if starts.len() < 10 {
            starts.clear();
            for i in 0..data.len().saturating_sub(4) {
                if &data[i..i + 4] == &[0, 0, 0, 1] {
                    let nal = data[i + 4] & 0x1f;
                    if nal == 1 || nal == 5 {
                        starts.push(i);
                    }
                }
            }
            if !starts.is_empty() {
                starts[0] = 0;
            }
        }
        // Test AUD-terminated per-frame Annex-B packets (without CUVID_PKT_ENDOFPICTURE)
        let mut sess = NvdecSession::new(u32::from_be_bytes(*b"avc1")).expect("NvdecSession::new");
        let mut frames = Vec::new();
        let mut pkt_buf = Vec::new();
        for (idx, w) in starts.windows(2).take(20).enumerate() {
            pkt_buf.clear();
            pkt_buf.extend_from_slice(&data[w[0]..w[1]]);
            pkt_buf.extend_from_slice(&[0, 0, 0, 1, 0x09, 0xF0]); // H.264 AUD
            let fs = sess.decode(&pkt_buf, (idx + 1) as i64, false).expect("decode");
            frames.extend(fs);
        }
        frames.extend(sess.flush().expect("flush"));
        eprintln!("=== AUD eop=false total_frames={} ===", frames.len());
        let mut means = Vec::new();
        let mut seen_ts = std::collections::HashSet::new();
        for (i, f) in frames.iter().take(12).enumerate() {
            let mut sum = 0u64;
            let mut cnt = 0u64;
            let mut nz = 0u64;
            for r in 0..f.height as usize {
                let row = &f.y_plane[r * f.pitch..r * f.pitch + f.width as usize];
                for &b in row {
                    sum += b as u64;
                    if b != 0 {
                        nz += 1;
                    }
                    cnt += 1;
                }
            }
            let mean = sum as f64 / cnt as f64;
            eprintln!(
                "  AUD frame {i:2}: pic={} frm_id={} nz={nz} meanY={mean:.2}",
                f.picture_index, f.timestamp
            );
            assert!((1..=20).contains(&f.timestamp), "invalid frm_id {}", f.timestamp);
            assert!(seen_ts.insert(f.timestamp), "duplicate frm_id {}", f.timestamp);
            means.push(mean);
        }
        assert!(
            (means[0] - means[5]).abs() > 0.5,
            "frames 0 and 5 are identical! means={means:?}"
        );
    }
}
