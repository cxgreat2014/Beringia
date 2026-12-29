// SPDX-License-Identifier: GPL-2.0-or-later
//! Host GPU hardware video decode service (`BERINGIA_GPU_OPEN_VDEC`, Plan A).
//!
//! Serves macOS 26.x's native `VideoToolboxParavirtualization` protocol (`'vtpv'`)
//! forwarded by `BeringiaVideoDecoder.kext` (`AppleVideoToolboxParavirtualizationDriver`)
//! over a dedicated GPU ring, decoding compressed H.264 / HEVC / VP9 / AV1 streams on
//! the host GPU (NVIDIA NVDEC `libnvcuvid.so.1`) and writing decoded NV12 / P010 planes
//! directly into guest `IOSurface` physical pages via `BERINGIA_GPU_GUEST_MAP_BASE`.

pub mod nvdec;
pub mod proto;

use crate::device::IOC_KICK;
use crate::ring::{data_size, HDR_PAGE};
use beringia_abi::{beringia_gpu_ring_hdr, BERINGIA_GPU_GUEST_MAP_BASE, BERINGIA_GPU_OPEN_STATE};
use nvdec::{DecodedFrame, NvdecCaps, NvdecSession};
use plist::{Dictionary as PlistDict, Value as PlistValue};
use proto::{
    avcc_to_annexb, extract_sample_data, hvcc_to_annexb, length_prefixed_to_annexb, parse_format_desc,
    summarize_sbuf_atoms, VtpvBuilder, VtpvMsg, FLAG_HOST_REQ,
};
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const VDEC_TX_CLIENT_OPEN: u32 = 1;
pub const VDEC_TX_CLIENT_CLOSE: u32 = 2;
pub const VDEC_TX_REG_UUID: u32 = 3;
pub const VDEC_TX_UNREG_UUID: u32 = 4;
pub const VDEC_TX_RAW_MSG: u32 = 5;

pub const VDEC_RX_RAW_MSG: u32 = 101;
pub const VDEC_RX_RELEASE_SURF: u32 = 102;

const CODEC_H264: u32 = u32::from_be_bytes(*b"avc1");
const CODEC_HEVC: u32 = u32::from_be_bytes(*b"hvc1");
#[allow(dead_code)]
const CODEC_VP9: u32 = u32::from_be_bytes(*b"vp09");
#[allow(dead_code)]
const CODEC_AV1: u32 = u32::from_be_bytes(*b"av01");

const PIXFMT_420V: i64 = u32::from_be_bytes(*b"420v") as i64;
const PIXFMT_420F: i64 = u32::from_be_bytes(*b"420f") as i64;
const PIXFMT_X420: i64 = u32::from_be_bytes(*b"x420") as i64;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VdecHdr {
    pub msg_type: u32,
    pub client_id: u32,
    pub payload_len: u32,
    pub num_surfaces: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VdecSurfaceDesc {
    pub surface_id: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub plane_count: u32,
    pub alloc_size: u32,
    pub base_offset: u32,
    pub num_pages: u32,
    pub pagelist_pa: u64,
    pub plane_offset: [u32; 2],
    pub plane_bpr: [u32; 2],
    pub plane_width: [u32; 2],
    pub plane_height: [u32; 2],
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

fn fourcc_str(v: [u8; 4]) -> String {
    v.iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                '.'
            }
        })
        .collect()
}

/// Handle owned by `Supervisor` for one open `BERINGIA_GPU_OPEN_VDEC` ring.
pub struct VdecRing {
    pub id: u32,
    base: usize,
    ring_size: usize,
    bell: RawFd,
    gpu_fd_dup: RawFd,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl VdecRing {
    /// Attach to a mapped `BERINGIA_GPU_OPEN_VDEC` ring and spawn its dedicated worker thread.
    ///
    /// # Safety
    /// `base` must point to a valid `ring_size`-byte `mmap` of `/dev/beringia-gpu` for ring `id`.
    pub unsafe fn open(id: u32, base: *mut u8, ring_size: usize, bell: RawFd, gpu_fd: RawFd) -> Result<Self, String> {
        let d = data_size(ring_size as u64);
        if d == 0 {
            return Err(format!("invalid vdec ring_size {ring_size}"));
        }
        let gpu_fd_dup = libc::dup(gpu_fd);
        if gpu_fd_dup < 0 {
            return Err("dup(gpu_fd) failed".into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = Arc::clone(&stop);
        let base_addr = base as usize;
        let data_len = d as usize;
        let worker = thread::Builder::new()
            .name(format!("beringia-vdec-{id}"))
            .spawn(move || {
                serve_vdec_ring(id, base_addr, data_len, bell, gpu_fd_dup, stop_t);
            })
            .map_err(|e| format!("spawn vdec worker: {e}"))?;

        Ok(Self {
            id,
            base: base_addr,
            ring_size,
            bell,
            gpu_fd_dup,
            stop,
            worker: Some(worker),
        })
    }

    pub fn close(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let wake = 1u64;
        // SAFETY: wake eventfd so worker exits poll immediately
        unsafe {
            let _ = libc::write(self.bell, &wake as *const u64 as *const libc::c_void, 8);
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        // SAFETY: we own gpu_fd_dup and the mmap at self.base
        unsafe {
            libc::close(self.gpu_fd_dup);
            libc::munmap(self.base as *mut libc::c_void, self.ring_size);
        }
    }
}

type PendingRpcEntry = ([u8; 16], mpsc::Sender<(VtpvMsg, Vec<VdecSurfaceDesc>)>);

/// Shared TX-to-guest sender & host-to-guest synchronous RPC registry (used by per-session decoder threads).
struct HostBridge {
    id: u32,
    hdr_addr: usize,
    rx_data_addr: usize,
    data_len: usize,
    gpu_fd: RawFd,
    rx_lock: Mutex<()>,
    next_reply_id: AtomicU64,
    pending_rpcs: Mutex<HashMap<u64, PendingRpcEntry>>,
}

impl HostBridge {
    fn new(id: u32, base_addr: usize, data_len: usize, gpu_fd: RawFd) -> Self {
        Self {
            id,
            hdr_addr: base_addr,
            rx_data_addr: base_addr + HDR_PAGE as usize + data_len,
            data_len,
            gpu_fd,
            rx_lock: Mutex::new(()),
            next_reply_id: AtomicU64::new(0x10000),
            pending_rpcs: Mutex::new(HashMap::new()),
        }
    }

    fn send_rx(&self, msg_type: u32, client_id: u32, payload: &[u8]) -> bool {
        let _guard = self.rx_lock.lock().unwrap();
        let hdr_ptr = self.hdr_addr as *mut beringia_gpu_ring_hdr;
        let rx_data = self.rx_data_addr as *mut u8;

        let hdr = VdecHdr {
            msg_type,
            client_id,
            payload_len: payload.len() as u32,
            num_surfaces: 0,
        };
        let padded = align8(payload.len());
        let total = std::mem::size_of::<VdecHdr>() + padded;
        if total >= self.data_len {
            return false;
        }

        unsafe {
            let state_p = std::ptr::addr_of!((*hdr_ptr).state) as *const AtomicU32;
            let head_p = std::ptr::addr_of_mut!((*hdr_ptr).rx_head) as *const AtomicU64;
            let tail_p = std::ptr::addr_of!((*hdr_ptr).rx_tail) as *const AtomicU64;

            let mut head = (*head_p).load(Ordering::Relaxed);
            for _ in 0..2000 {
                if (*state_p).load(Ordering::Acquire) != BERINGIA_GPU_OPEN_STATE {
                    return false;
                }
                let tail = (*tail_p).load(Ordering::Acquire);
                if self.data_len as u64 - head.wrapping_sub(tail) >= total as u64 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }

            let write_bytes = |h: &mut u64, src: &[u8]| {
                if src.is_empty() {
                    return;
                }
                let pos = (*h as usize) & (self.data_len - 1);
                let first = (self.data_len - pos).min(src.len());
                std::ptr::copy_nonoverlapping(src.as_ptr(), rx_data.add(pos), first);
                if src.len() > first {
                    std::ptr::copy_nonoverlapping(src.as_ptr().add(first), rx_data, src.len() - first);
                }
                *h += src.len() as u64;
            };

            let hdr_bytes =
                std::slice::from_raw_parts(&hdr as *const VdecHdr as *const u8, std::mem::size_of::<VdecHdr>());
            write_bytes(&mut head, hdr_bytes);
            write_bytes(&mut head, payload);
            let pad = padded - payload.len();
            if pad > 0 {
                let zeros = [0u8; 8];
                write_bytes(&mut head, &zeros[..pad]);
            }
            (*head_p).store(head, Ordering::Release);
            let _ = libc::ioctl(self.gpu_fd, IOC_KICK, self.id as libc::c_ulong);
        }
        true
    }

    fn send_reply(&self, client_id: u32, raw_reply: &[u8]) {
        let _ = self.send_rx(VDEC_RX_RAW_MSG, client_id, raw_reply);
    }

    fn release_surface(&self, client_id: u32, surface_id: u32) {
        let _ = self.send_rx(VDEC_RX_RELEASE_SURF, client_id, &surface_id.to_le_bytes());
    }

    /// Send a one-way Host->Guest notification (`flags = 0`, e.g. `Dpba` SetPixelBufferAttributes).
    fn notify_guest(
        &self,
        client_id: u32,
        msg_type: [u8; 4],
        uuid: [u8; 16],
        build: impl FnOnce(VtpvBuilder) -> VtpvBuilder,
    ) -> bool {
        let raw = build(VtpvBuilder::new(msg_type, 0, uuid, 0)).finish();
        self.send_rx(VDEC_RX_RAW_MSG, client_id, &raw)
    }

    /// Send a Host->Guest synchronous RPC (e.g. `Dbuf`, `Demt`) and wait for the guest's reply.
    fn call_guest(
        &self,
        client_id: u32,
        msg_type: [u8; 4],
        uuid: [u8; 16],
        build: impl FnOnce(VtpvBuilder) -> VtpvBuilder,
    ) -> Result<(VtpvMsg, Vec<VdecSurfaceDesc>), String> {
        let reply_id = self.next_reply_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending_rpcs.lock().unwrap().insert(reply_id, (uuid, tx));

        let raw = build(VtpvBuilder::new(msg_type, FLAG_HOST_REQ, uuid, reply_id)).finish();
        if !self.send_rx(VDEC_RX_RAW_MSG, client_id, &raw) {
            self.pending_rpcs.lock().unwrap().remove(&reply_id);
            return Err(format!("send_rx failed for '{}'", fourcc_str(msg_type)));
        }

        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(res) => Ok(res),
            Err(e) => {
                self.pending_rpcs.lock().unwrap().remove(&reply_id);
                Err(format!("guest RPC '{}' reply timeout: {e}", fourcc_str(msg_type)))
            }
        }
    }

    fn cancel_session_rpcs(&self, uuid: [u8; 16]) {
        self.pending_rpcs.lock().unwrap().retain(|_, (u, _)| *u != uuid);
    }

    fn deliver_guest_reply(&self, msg: VtpvMsg, surfs: Vec<VdecSurfaceDesc>) -> bool {
        if let Some((_, tx)) = self.pending_rpcs.lock().unwrap().remove(&msg.reply_id) {
            let _ = tx.send((msg, surfs));
            true
        } else {
            false
        }
    }
}

/// Write NV12 / P010 decoded plane data directly into a guest `IOSurface` via `BERINGIA_GPU_GUEST_MAP_BASE`.
pub fn write_guest_surface_nv12(
    gpu_fd: RawFd,
    surf: &VdecSurfaceDesc,
    src_y: &[u8],
    src_y_pitch: usize,
    src_uv: &[u8],
    src_uv_pitch: usize,
) -> Result<(), String> {
    let map_len = (surf.num_pages as usize).saturating_mul(4096);
    if map_len == 0 || surf.pagelist_pa == 0 {
        return Err("empty surface pagelist".into());
    }
    let off = (BERINGIA_GPU_GUEST_MAP_BASE + surf.pagelist_pa) as libc::off_t;
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            map_len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            gpu_fd,
            off,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(format!("mmap guest surface 0x{:x} failed", surf.surface_id));
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(ptr as *mut u8, map_len) };

    let y_off = surf.plane_offset[0] as usize;
    let y_bpr = surf.plane_bpr[0] as usize;
    let y_h = surf.plane_height[0] as usize;
    let y_row_bytes = y_bpr.min(src_y_pitch);
    for row in 0..y_h {
        let d0 = y_off + row * y_bpr;
        let s0 = row * src_y_pitch;
        if d0 + y_row_bytes <= dst.len() && s0 + y_row_bytes <= src_y.len() {
            dst[d0..d0 + y_row_bytes].copy_from_slice(&src_y[s0..s0 + y_row_bytes]);
        }
    }

    if surf.plane_count >= 2 {
        let uv_off = surf.plane_offset[1] as usize;
        let uv_bpr = surf.plane_bpr[1] as usize;
        let uv_h = surf.plane_height[1] as usize;
        let uv_row_bytes = uv_bpr.min(src_uv_pitch);
        for row in 0..uv_h {
            let d0 = uv_off + row * uv_bpr;
            let s0 = row * src_uv_pitch;
            if d0 + uv_row_bytes <= dst.len() && s0 + uv_row_bytes <= src_uv.len() {
                dst[d0..d0 + uv_row_bytes].copy_from_slice(&src_uv[s0..s0 + uv_row_bytes]);
            }
        }
    }

    unsafe {
        libc::munmap(ptr, map_len);
    }
    Ok(())
}

/// Build the `CFArray` decoder list returned to macOS `VideoToolbox` for `'decs'`.
///
/// Exact dictionary keys verified against macOS 26.7.5 `VideoToolbox.framework` (`0x600afe..0x600ccc`):
/// `VTCodecType`, `VTRating`, `CMClassImplementationID`, `CMClassImplementationName`,
/// `VTDecoderCapabilities`, `IsPreferredInternalPlugin`, `VTIsHardwareAccelerated`.
fn build_decoder_list(caps: &NvdecCaps) -> PlistValue {
    let mut arr = Vec::new();
    let add = |arr: &mut Vec<PlistValue>, codec_4cc: &str, id: &str, name: &str| {
        let mut d = PlistDict::new();
        d.insert("VTCodecType".into(), PlistValue::String(codec_4cc.into()));
        d.insert("CMClassImplementationID".into(), PlistValue::String(id.into()));
        d.insert("CMClassImplementationName".into(), PlistValue::String(name.into()));
        d.insert("VTRating".into(), PlistValue::Integer(500.into()));
        d.insert("VTIsHardwareAccelerated".into(), PlistValue::Boolean(true));
        d.insert("IsPreferredInternalPlugin".into(), PlistValue::Boolean(true));
        d.insert("VTDecoderCapabilities".into(), PlistValue::Dictionary(PlistDict::new()));
        arr.push(PlistValue::Dictionary(d));
    };
    if caps.available {
        if caps.h264_8b {
            add(&mut arr, "avc1", "org.beringia.hw.avc", "Beringia NVDEC H.264 Decoder");
        }
        if caps.hevc_8b || caps.hevc_10b {
            add(&mut arr, "hvc1", "org.beringia.hw.hevc", "Beringia NVDEC HEVC Decoder");
        }
        if caps.vp9_8b {
            add(&mut arr, "vp09", "org.beringia.hw.vp9", "Beringia NVDEC VP9 Decoder");
        }
        if caps.av1_8b || caps.av1_10b {
            add(&mut arr, "av01", "org.beringia.hw.av1", "Beringia NVDEC AV1 Decoder");
        }
    }
    PlistValue::Array(arr)
}

enum SessionCmd {
    Msg(VtpvMsg),
    Shutdown,
}

struct DecoderWorker {
    client_id: u32,
    uuid: [u8; 16],
    cancelled: Arc<AtomicBool>,
    tx: mpsc::Sender<SessionCmd>,
    handle: Option<JoinHandle<()>>,
}

impl DecoderWorker {
    fn spawn(client_id: u32, uuid: [u8; 16], codec: u32, bridge: Arc<HostBridge>) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_t = Arc::clone(&cancelled);
        let handle = thread::Builder::new()
            .name(format!("vdec-sess-{client_id}"))
            .spawn(move || run_decoder_session(client_id, uuid, codec, bridge, cancelled_t, rx))
            .ok();
        Self {
            client_id,
            uuid,
            cancelled,
            tx,
            handle,
        }
    }

    /// Non-blocking cancel: NEVER blocks the TX ring reader thread (`serve_vdec_ring`)!
    /// Immediately wakes any in-flight `Dbuf`/`Demt` RPC so the worker exits cleanly in the background.
    fn cancel_async(mut self, bridge: &HostBridge) {
        self.cancelled.store(true, Ordering::SeqCst);
        let _ = self.tx.send(SessionCmd::Shutdown);
        bridge.cancel_session_rpcs(self.uuid);
        // Detach handle so serve_vdec_ring never deadlocks waiting on a worker thread that needs TX replies.
        let _ = self.handle.take();
    }

    /// Blocking join only used when the entire VDEC ring is shutting down.
    fn shutdown_blocking(mut self, bridge: &HostBridge) {
        self.cancelled.store(true, Ordering::SeqCst);
        let _ = self.tx.send(SessionCmd::Shutdown);
        bridge.cancel_session_rpcs(self.uuid);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_decoder_session(
    client_id: u32,
    uuid: [u8; 16],
    initial_codec: u32,
    bridge: Arc<HostBridge>,
    cancelled: Arc<AtomicBool>,
    rx: mpsc::Receiver<SessionCmd>,
) {
    let mut codec = initial_codec;
    let mut nal_len_size: usize = 4;
    let mut extradata_annexb: Vec<u8> = Vec::new();
    let mut sent_extradata = false;
    let mut nvdec: Option<NvdecSession> = None;
    let mut full_range = false;
    let mut pba_sent = false;
    let mut frames_decoded: u64 = 0;
    let mut sample_buf = Vec::<u8>::with_capacity(131072);

    let emit_frame = |frame: DecodedFrame, frame_idx: u64, is_full_range: bool, pba_sent: &mut bool| {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        if !*pba_sent && frame.width > 0 && frame.height > 0 {
            let mut pba = PlistDict::new();
            let pixfmt = if frame.is_10bit {
                PIXFMT_X420
            } else if is_full_range {
                PIXFMT_420F
            } else {
                PIXFMT_420V
            };
            pba.insert(
                "PixelFormatType".into(),
                PlistValue::Array(vec![PlistValue::Integer(pixfmt.into())]),
            );
            pba.insert("Width".into(), PlistValue::Integer((frame.width as i64).into()));
            pba.insert("Height".into(), PlistValue::Integer((frame.height as i64).into()));
            pba.insert("IOSurfaceProperties".into(), PlistValue::Dictionary(PlistDict::new()));
            bridge.notify_guest(client_id, *b"Dpba", uuid, |b| {
                b.plist(*b",pba", &PlistValue::Dictionary(pba))
            });
            *pba_sent = true;
        }

        let pop = PlistValue::Dictionary(PlistDict::new());
        match bridge.call_guest(client_id, *b"Dbuf", uuid, |b| {
            b.s64(*b",frm", frame.timestamp).plist(*b",pop", &pop)
        }) {
            Ok((reply, surfs)) => {
                let err = reply.get_s32(b",err").unwrap_or(-1);
                let pb_uuid = reply.get_uuid(b",uui");
                if frame_idx == 1 {
                    eprintln!(
                        "beringia-gpud: vdec: first frame emitted client={client_id} frm={} sid={} {}x{} planes={} bpr={:?}",
                        frame.timestamp,
                        surfs.first().map_or(0, |s| s.surface_id),
                        frame.width,
                        frame.height,
                        surfs.first().map_or(0, |s| s.plane_count),
                        surfs.first().map_or([0, 0], |s| s.plane_bpr),
                    );
                }
                if err == 0 {
                    if let (Some(pb_u), Some(sd)) = (pb_uuid, surfs.first()) {
                        let wres = write_guest_surface_nv12(
                            bridge.gpu_fd,
                            sd,
                            &frame.y_plane,
                            frame.pitch,
                            &frame.uv_plane,
                            frame.pitch,
                        );
                        bridge.release_surface(client_id, sd.surface_id);
                        let emit_err = if let Err(e) = wres {
                            eprintln!("beringia-gpud: vdec: write_guest_surface failed: {e}");
                            -12909
                        } else {
                            0
                        };
                        if let Err(e) = bridge.call_guest(client_id, *b"Demt", uuid, |b| {
                            b.s64(*b",frm", frame.timestamp)
                                .s32(*b",err", emit_err)
                                .u32(*b",inf", 0)
                                .uuid(*b",uui", pb_u)
                        }) {
                            eprintln!("beringia-gpud: vdec: Demt RPC failed: {e}");
                        }
                    } else {
                        eprintln!(
                            "beringia-gpud: vdec: Dbuf reply missing uuid/surface (surfs={})",
                            surfs.len()
                        );
                    }
                } else {
                    eprintln!("beringia-gpud: vdec: guest Dbuf returned err={err}");
                }
            }
            Err(e) => {
                if !cancelled.load(Ordering::Relaxed) {
                    eprintln!(
                        "beringia-gpud: vdec: Dbuf RPC failed (client={client_id} frm={}): {e}",
                        frame.timestamp
                    );
                }
            }
        }
    };

    while let Ok(cmd) = rx.recv() {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let SessionCmd::Msg(msg) = cmd else {
            break;
        };
        match &msg.msg_type {
            b"dsta" => {
                let fds_raw = msg.param(b",fds").map(|p| p.data.as_slice()).unwrap_or(&[]);
                let parsed = parse_format_desc(fds_raw, codec);
                let mut status: i32 = 0;
                if let Ok(fd) = parsed {
                    codec = fd.codec;
                    let width = fd.width;
                    let height = fd.height;
                    full_range = fd.full_range;
                    let is_10bit = fd.is_10bit;
                    eprintln!(
                        "beringia-gpud: vdec: dsta client={client_id} codec='{}' {}x{} 10bit={is_10bit} full_range={full_range}",
                        fourcc_str(codec.to_be_bytes()),
                        width,
                        height
                    );
                    if let Some(ref avcc) = fd.avcc {
                        let (eb, nls) = avcc_to_annexb(avcc);
                        extradata_annexb = eb;
                        nal_len_size = nls;
                    } else if let Some(ref hvcc) = fd.hvcc {
                        let (eb, nls) = hvcc_to_annexb(hvcc);
                        extradata_annexb = eb;
                        nal_len_size = nls;
                    }
                    sent_extradata = false;
                    match NvdecSession::new(codec) {
                        Ok(sess) => {
                            nvdec = Some(sess);
                            // Send initial SetPixelBufferAttributes ('Dpba', one-way notification, flags=0)
                            if width > 0 && height > 0 {
                                let mut pba = PlistDict::new();
                                let pixfmt = if is_10bit {
                                    PIXFMT_X420
                                } else if full_range {
                                    PIXFMT_420F
                                } else {
                                    PIXFMT_420V
                                };
                                pba.insert(
                                    "PixelFormatType".into(),
                                    PlistValue::Array(vec![PlistValue::Integer(pixfmt.into())]),
                                );
                                pba.insert("Width".into(), PlistValue::Integer((width as i64).into()));
                                pba.insert("Height".into(), PlistValue::Integer((height as i64).into()));
                                pba.insert("IOSurfaceProperties".into(), PlistValue::Dictionary(PlistDict::new()));
                                bridge.notify_guest(client_id, *b"Dpba", uuid, |b| {
                                    b.plist(*b",pba", &PlistValue::Dictionary(pba))
                                });
                                pba_sent = true;
                            }
                        }
                        Err(e) => {
                            eprintln!("beringia-gpud: vdec: NvdecSession::new failed: {e}");
                            status = -12906;
                        }
                    }
                } else {
                    eprintln!("beringia-gpud: vdec: dsta parse failed: {parsed:?}");
                    status = -12902;
                }
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", status).finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dfrm" => {
                let frm_id = msg.get_s64(b",frm").unwrap_or(0);
                let sbf_raw = msg.param(b",sbf").map(|p| p.data.as_slice()).unwrap_or(&[]);
                let sample = extract_sample_data(sbf_raw);
                let mut err: i32 = 0;
                if let (Some(dec), Some(raw_sample)) = (nvdec.as_mut(), sample) {
                    sample_buf.clear();
                    let is_h264 = codec == CODEC_H264;
                    let is_hevc = codec == CODEC_HEVC || codec == u32::from_be_bytes(*b"hev1");
                    let eop = if is_h264 || is_hevc {
                        if !sent_extradata && !extradata_annexb.is_empty() {
                            sample_buf.extend_from_slice(&extradata_annexb);
                            sent_extradata = true;
                        }
                        length_prefixed_to_annexb(raw_sample, nal_len_size, &mut sample_buf);
                        // Terminate access unit with a standard AUD NAL instead of CUVID_PKT_ENDOFPICTURE:
                        // CUVID_PKT_ENDOFPICTURE disrupts B-frame DPB references in H.264/HEVC, whereas an AUD
                        // triggers immediate on_decode() for exact CurrPicIdx -> frm_id tracking with intact B-frames.
                        if is_h264 {
                            sample_buf.extend_from_slice(&[0, 0, 0, 1, 0x09, 0xF0]);
                        } else {
                            sample_buf.extend_from_slice(&[0, 0, 0, 1, 0x46, 0x01, 0x50]);
                        }
                        false
                    } else {
                        sample_buf.extend_from_slice(raw_sample);
                        true
                    };
                    match dec.decode(&sample_buf, frm_id, eop) {
                        Ok(frames) => {
                            for f in frames {
                                frames_decoded += 1;
                                emit_frame(f, frames_decoded, full_range, &mut pba_sent);
                            }
                        }
                        Err(e) => {
                            eprintln!("beringia-gpud: vdec: decode failed: {e}");
                            err = -12909;
                        }
                    }
                } else {
                    if frames_decoded == 0 {
                        let atoms = summarize_sbuf_atoms(sbf_raw);
                        eprintln!(
                            "beringia-gpud: vdec: dfrm missing sample/decoder client={client_id} frm={frm_id} sbf_len={} atoms={atoms:?}",
                            sbf_raw.len()
                        );
                    }
                    err = -12902;
                }
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", err).u32(*b",inf", 0).finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dfin" => {
                if let Some(dec) = nvdec.as_mut() {
                    if let Ok(frames) = dec.flush() {
                        for f in frames {
                            frames_decoded += 1;
                            emit_frame(f, frames_decoded, full_range, &mut pba_sent);
                        }
                    }
                }
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", 0).finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dcan" => {
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",can", 1).finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dcop" => {
                let key = msg
                    .get_plist(b",key")
                    .and_then(|v| v.as_string().map(str::to_string))
                    .unwrap_or_default();
                let reply = if key == "UsingHardwareAcceleratedVideoDecoder" {
                    VtpvBuilder::reply_to(&msg)
                        .s32(*b",err", 0)
                        .plist(*b",val", &PlistValue::Boolean(true))
                        .finish()
                } else {
                    // kVTPropertyNotSupportedErr = -12900
                    VtpvBuilder::reply_to(&msg).s32(*b",err", -12900).finish()
                };
                bridge.send_reply(client_id, &reply);
            }
            b"dset" | b"dmul" => {
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", 0).finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dsup" => {
                let mut sup = PlistDict::new();
                sup.insert(
                    "UsingHardwareAcceleratedVideoDecoder".into(),
                    PlistValue::Dictionary(PlistDict::new()),
                );
                let reply = VtpvBuilder::reply_to(&msg)
                    .s32(*b",err", 0)
                    .plist(*b",sup", &PlistValue::Dictionary(sup))
                    .finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dsav" => {
                let reply = VtpvBuilder::reply_to(&msg)
                    .s32(*b",err", 0)
                    .plist(*b",pro", &PlistValue::Dictionary(PlistDict::new()))
                    .finish();
                bridge.send_reply(client_id, &reply);
            }
            b"dinv" => {
                nvdec = None;
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", 0).finish();
                bridge.send_reply(client_id, &reply);
            }
            other => {
                eprintln!("beringia-gpud: vdec: unhandled session msg '{}'", fourcc_str(*other));
                let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", -12900).finish();
                bridge.send_reply(client_id, &reply);
            }
        }
    }
    eprintln!("beringia-gpud: vdec: session ended client={client_id} frames_decoded={frames_decoded}");
}

fn serve_vdec_ring(id: u32, base_addr: usize, data_len: usize, bell: RawFd, gpu_fd: RawFd, stop: Arc<AtomicBool>) {
    let disabled = std::env::var("BERINGIA_VDEC")
        .map(|v| v == "0" || v.eq_ignore_ascii_case("false"))
        .unwrap_or(false);
    let caps = if disabled {
        eprintln!("beringia-gpud: vdec ring {id}: disabled via BERINGIA_VDEC=0");
        NvdecCaps::default()
    } else {
        let c = nvdec::probe_caps();
        eprintln!("beringia-gpud: vdec ring {id}: worker started ({c})");
        c
    };

    let bridge = Arc::new(HostBridge::new(id, base_addr, data_len, gpu_fd));
    let hdr_ptr = base_addr as *mut beringia_gpu_ring_hdr;
    let tx_data = (base_addr + HDR_PAGE as usize) as *const u8;

    let mut sessions: HashMap<[u8; 16], DecoderWorker> = HashMap::new();
    let mut scratch = Vec::<u8>::with_capacity(131072);

    while !stop.load(Ordering::Relaxed) {
        let state = unsafe {
            let p = std::ptr::addr_of!((*hdr_ptr).state) as *const AtomicU32;
            (*p).load(Ordering::Acquire)
        };
        if state != BERINGIA_GPU_OPEN_STATE {
            break;
        }

        let head = unsafe {
            let p = std::ptr::addr_of!((*hdr_ptr).tx_head) as *const AtomicU64;
            (*p).load(Ordering::Acquire)
        };
        let mut tail = unsafe {
            let p = std::ptr::addr_of!((*hdr_ptr).tx_tail) as *const AtomicU64;
            (*p).load(Ordering::Relaxed)
        };
        let avail = head.wrapping_sub(tail) as usize;
        if avail < std::mem::size_of::<VdecHdr>() {
            unsafe {
                let hs = std::ptr::addr_of_mut!((*hdr_ptr).host_sleeping) as *const AtomicU32;
                (*hs).store(1, Ordering::SeqCst);
            }
            let head2 = unsafe {
                let p = std::ptr::addr_of!((*hdr_ptr).tx_head) as *const AtomicU64;
                (*p).load(Ordering::Acquire)
            };
            if head2 == tail {
                let mut pfd = libc::pollfd {
                    fd: bell,
                    events: libc::POLLIN,
                    revents: 0,
                };
                unsafe { libc::poll(&mut pfd, 1, 20) };
                if pfd.revents != 0 {
                    let mut v = 0u64;
                    unsafe {
                        let _ = libc::read(bell, &mut v as *mut u64 as *mut libc::c_void, 8);
                    }
                }
            }
            unsafe {
                let hs = std::ptr::addr_of_mut!((*hdr_ptr).host_sleeping) as *const AtomicU32;
                (*hs).store(0, Ordering::SeqCst);
            }
            continue;
        }

        let read_tx = |t: &mut u64, dst: &mut [u8]| {
            if dst.is_empty() {
                return;
            }
            let pos = (*t as usize) & (data_len - 1);
            let first = (data_len - pos).min(dst.len());
            unsafe {
                std::ptr::copy_nonoverlapping(tx_data.add(pos), dst.as_mut_ptr(), first);
                if dst.len() > first {
                    std::ptr::copy_nonoverlapping(tx_data, dst.as_mut_ptr().add(first), dst.len() - first);
                }
            }
            *t += dst.len() as u64;
        };

        let mut hdr = VdecHdr::default();
        let hdr_slice = unsafe {
            std::slice::from_raw_parts_mut(&mut hdr as *mut VdecHdr as *mut u8, std::mem::size_of::<VdecHdr>())
        };
        read_tx(&mut tail, hdr_slice);
        let padded = align8(hdr.payload_len as usize);
        if avail < std::mem::size_of::<VdecHdr>() + padded {
            std::thread::yield_now();
            continue;
        }

        scratch.resize(padded, 0);
        read_tx(&mut tail, &mut scratch);
        unsafe {
            let p = std::ptr::addr_of_mut!((*hdr_ptr).tx_tail) as *const AtomicU64;
            (*p).store(tail, Ordering::Release);
        }
        let payload = &scratch[..hdr.payload_len as usize];

        match hdr.msg_type {
            VDEC_TX_CLIENT_OPEN => {
                eprintln!("beringia-gpud: vdec: client {} opened", hdr.client_id);
            }
            VDEC_TX_CLIENT_CLOSE => {
                let to_drop: Vec<[u8; 16]> = sessions
                    .iter()
                    .filter(|(_, w)| w.client_id == hdr.client_id)
                    .map(|(u, _)| *u)
                    .collect();
                for u in to_drop {
                    if let Some(w) = sessions.remove(&u) {
                        w.cancel_async(&bridge);
                    }
                }
                eprintln!("beringia-gpud: vdec: client {} closed", hdr.client_id);
            }
            VDEC_TX_REG_UUID | VDEC_TX_UNREG_UUID => {}
            VDEC_TX_RAW_MSG => {
                let n_surfs = (hdr.num_surfaces as usize).min(5);
                let surf_bytes = n_surfs * std::mem::size_of::<VdecSurfaceDesc>();
                if payload.len() < surf_bytes {
                    continue;
                }
                let mut surfs = Vec::with_capacity(n_surfs);
                for k in 0..n_surfs {
                    let off = k * std::mem::size_of::<VdecSurfaceDesc>();
                    let mut sd = VdecSurfaceDesc::default();
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            payload.as_ptr().add(off),
                            &mut sd as *mut VdecSurfaceDesc as *mut u8,
                            std::mem::size_of::<VdecSurfaceDesc>(),
                        );
                    }
                    surfs.push(sd);
                }
                let raw = &payload[surf_bytes..];
                let msg = match VtpvMsg::parse(raw) {
                    Ok(m) => m,
                    Err(e) => {
                        eprintln!("beringia-gpud: vdec: malformed vtpv msg: {e}");
                        continue;
                    }
                };

                // 1. If this is a guest reply to one of our Host->Guest RPCs (Dpba/Dbuf/Demt), wake it immediately!
                if msg.is_guest_reply() && bridge.deliver_guest_reply(msg.clone(), surfs.clone()) {
                    continue;
                }

                // 2. Dispatch top-level or per-session guest requests
                match &msg.msg_type {
                    b"decs" => {
                        let dec_list = build_decoder_list(&caps);
                        eprintln!(
                            "beringia-gpud: vdec: 'decs' client={} -> returning {} HW decoders",
                            hdr.client_id,
                            dec_list.as_array().map_or(0, |a| a.len())
                        );
                        let reply = VtpvBuilder::reply_to(&msg)
                            .u32(*b",ver", 6)
                            .plist(*b",dec", &dec_list)
                            .finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                    b"encs" => {
                        let reply = VtpvBuilder::reply_to(&msg)
                            .u32(*b",ver", 6)
                            .plist(*b",enc", &PlistValue::Array(Vec::new()))
                            .finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                    b"dcap" => {
                        let reply = VtpvBuilder::reply_to(&msg)
                            .s32(*b",err", 0)
                            .plist(*b",cap", &PlistValue::Dictionary(PlistDict::new()))
                            .finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                    b"+dec" => {
                        let codec = msg.get_s32(b",cod").unwrap_or(CODEC_H264 as i32) as u32;
                        let cid = msg
                            .get_plist(b",cid")
                            .and_then(|v| v.as_string().map(str::to_string))
                            .unwrap_or_default();
                        eprintln!(
                            "beringia-gpud: vdec: '+dec' client={} codec='{}' cid='{}'",
                            hdr.client_id,
                            fourcc_str(codec.to_be_bytes()),
                            cid
                        );
                        if let Some(old) = sessions.remove(&msg.uuid) {
                            old.cancel_async(&bridge);
                        }
                        let worker = DecoderWorker::spawn(hdr.client_id, msg.uuid, codec, Arc::clone(&bridge));
                        sessions.insert(msg.uuid, worker);
                        let reply = VtpvBuilder::reply_to(&msg)
                            .s32(*b",err", 0)
                            .u32(*b",ver", 6)
                            .plist(*b",hin", &PlistValue::Dictionary(PlistDict::new()))
                            .finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                    b"-dec" | b"dinv" => {
                        if let Some(w) = sessions.remove(&msg.uuid) {
                            w.cancel_async(&bridge);
                        }
                        let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", 0).finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                    b"-all" => {
                        for (_, w) in sessions.drain() {
                            w.cancel_async(&bridge);
                        }
                        let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", 0).finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                    b"dsta" | b"dfrm" | b"dfin" | b"dcan" | b"dcop" | b"dset" | b"dsup" | b"dmul" | b"dsav" => {
                        if let Some(w) = sessions.get(&msg.uuid) {
                            let _ = w.tx.send(SessionCmd::Msg(msg));
                        } else {
                            let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", -12902).finish();
                            bridge.send_reply(hdr.client_id, &reply);
                        }
                    }
                    other => {
                        eprintln!(
                            "beringia-gpud: vdec: unhandled top-level '{}' flags=0x{:x} client={}",
                            fourcc_str(*other),
                            msg.flags,
                            hdr.client_id
                        );
                        let reply = VtpvBuilder::reply_to(&msg).s32(*b",err", -12900).finish();
                        bridge.send_reply(hdr.client_id, &reply);
                    }
                }
            }
            _ => {}
        }
    }

    for (_, w) in sessions.drain() {
        w.shutdown_blocking(&bridge);
    }
    eprintln!("beringia-gpud: vdec ring {id}: worker stopped");
}
