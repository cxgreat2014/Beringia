// SPDX-License-Identifier: MIT
//! The Route C capture ring's producer and parser (native/include/beringia/capture.h and ring.h).
//! Replaces tools/macos/capture_ring.{c,h}; exports the same C ABI (`bgr_capture_chunk_count`, `bgr_capture_parse`,
//! `bgr_capture_send`) so the C gpud chain tests link the Rust producer directly.
#![allow(non_upper_case_globals)]

use beringia_abi::{
    beringia_gpu_ring_hdr, BERINGIA_GPU_OPEN_STATE, BERINGIA_GPU_RING_MAGIC, BERINGIA_GPU_RING_VERSION,
};
use beringia_wire::{
    bgr, bgr_capture_frame, bgr_capture_hdr, bgr_capture_hello, bgr_capture_unmap, bgr_frame, capture_frame_meta,
    BGR_CAPTURE_CHUNK_MAX, BGR_CAPTURE_OP_FRAME, BGR_CAPTURE_OP_HELLO, BGR_CAPTURE_OP_UNMAP, BGR_CAPTURE_VERSION,
    BGR_DATA_MAX, BGR_DATA_MIN, BGR_HDR_PAGE, BGR_WAIT_DATA, BGR_WAIT_SPACE,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};

pub const HDR_PAGE: u64 = BGR_HDR_PAGE as u64;
pub const FNV_BASIS: u64 = 1_469_598_103_934_665_603;

pub fn mono_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t);
    }
    (t.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(t.tv_nsec as u64)
}

pub fn fnv1a(mut h: u64, data: &[u8]) -> u64 {
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(1_099_511_628_211);
    }
    h
}

pub fn data_size(ring_size: u64) -> u64 {
    let d = if ring_size > HDR_PAGE {
        (ring_size - HDR_PAGE) / 2
    } else {
        0
    };
    if d < BGR_DATA_MIN as u64 || d > BGR_DATA_MAX as u64 || !d.is_power_of_two() || HDR_PAGE + 2 * d != ring_size {
        return 0;
    }
    d
}

/// Initialize a fresh T1 ring header page.
///
/// # Safety
/// `base` must point to at least `BGR_HDR_PAGE` writable bytes.
pub unsafe fn init_header(base: *mut u8, data_size: u64) {
    ptr::write_bytes(base, 0, BGR_HDR_PAGE as usize);
    let h = base as *mut beringia_gpu_ring_hdr;
    (*h).magic = BERINGIA_GPU_RING_MAGIC;
    (*h).version = BERINGIA_GPU_RING_VERSION;
    (*h).data_size = data_size as u32;
    (*(ptr::addr_of_mut!((*h).state) as *const AtomicU32)).store(BERINGIA_GPU_OPEN_STATE, Ordering::Release);
}

/// Attach a `struct bgr` to a mapped ring (`guest = true` for guest side, `false` for host side).
///
/// # Safety
/// `base` must be mapped for `ring_size` bytes for the lifetime of the returned `bgr`.
pub unsafe fn attach(base: *mut u8, ring_size: u64, guest: bool) -> Option<bgr> {
    let h = base as *mut beringia_gpu_ring_hdr;
    let d = data_size(ring_size);
    if d == 0 {
        return None;
    }
    let magic = (*(ptr::addr_of!((*h).magic) as *const AtomicU32)).load(Ordering::Relaxed);
    let ver = (*(ptr::addr_of!((*h).version) as *const AtomicU32)).load(Ordering::Relaxed);
    let hdr_d = (*(ptr::addr_of!((*h).data_size) as *const AtomicU32)).load(Ordering::Relaxed) as u64;
    if magic != BERINGIA_GPU_RING_MAGIC || ver != BERINGIA_GPU_RING_VERSION || hdr_d != d {
        return None;
    }
    let tx = base.add(BGR_HDR_PAGE as usize);
    let rx = tx.add(d as usize);
    let mut r: bgr = std::mem::zeroed();
    r.h = h;
    r.size = d;
    if guest {
        r.in_ = rx;
        r.out = tx;
        r.in_head = ptr::addr_of_mut!((*h).rx_head);
        r.in_tail = ptr::addr_of_mut!((*h).rx_tail);
        r.out_head = ptr::addr_of_mut!((*h).tx_head);
        r.out_tail = ptr::addr_of_mut!((*h).tx_tail);
        r.mine = ptr::addr_of_mut!((*h).guest_sleeping);
        r.theirs = ptr::addr_of_mut!((*h).host_sleeping);
        r.rd.hdr_len = 16;
        r.wr.hdr_len = 24;
    } else {
        r.in_ = tx;
        r.out = rx;
        r.in_head = ptr::addr_of_mut!((*h).tx_head);
        r.in_tail = ptr::addr_of_mut!((*h).tx_tail);
        r.out_head = ptr::addr_of_mut!((*h).rx_head);
        r.out_tail = ptr::addr_of_mut!((*h).rx_tail);
        r.mine = ptr::addr_of_mut!((*h).host_sleeping);
        r.theirs = ptr::addr_of_mut!((*h).guest_sleeping);
        r.rd.hdr_len = 24;
        r.wr.hdr_len = 16;
    }
    Some(r)
}

#[inline]
unsafe fn load_u64_acq(p: *mut u64) -> u64 {
    (*(p as *const AtomicU64)).load(Ordering::Acquire)
}

#[inline]
unsafe fn store_u64_rel(p: *mut u64, v: u64) {
    (*(p as *const AtomicU64)).store(v, Ordering::Release);
}

#[inline]
unsafe fn load_u32_acq(p: *mut u32) -> u32 {
    (*(p as *const AtomicU32)).load(Ordering::Acquire)
}

#[inline]
fn frame_next(f: &mut bgr_frame) -> (i32, u64) {
    if f.got == f.hdr_len && f.left == 0 && f.pad == 0 {
        f.got = 0;
    }
    if f.got < f.hdr_len {
        (0, (f.hdr_len - f.got) as u64)
    } else if f.left != 0 {
        (1, f.left)
    } else {
        (2, f.pad as u64)
    }
}

#[inline]
fn frame_took(f: &mut bgr_frame, kind: i32, src: &[u8], n: u64) {
    if kind == 0 {
        let g = f.got as usize;
        f.hdr[g..g + n as usize].copy_from_slice(&src[..n as usize]);
        f.got += n as u32;
        if f.got == f.hdr_len {
            let len = u64::from_le_bytes(f.hdr[8..16].try_into().unwrap());
            f.left = len;
            f.pad = (len.wrapping_neg() & 7) as u32;
        }
    } else if kind == 1 {
        f.left -= n;
    } else {
        f.pad -= n as u32;
    }
}

/// True if trailing zero padding for the last written message still needs to be written.
pub fn pad_pending(r: &bgr) -> bool {
    r.wr.got == r.wr.hdr_len && r.wr.left == 0 && r.wr.pad != 0
}

/// Write as many bytes of `src` as fit in the ring (plus any trailing 8-byte alignment padding).
/// Mirrors `bgr_write` in `native/include/beringia/ring.h`.
///
/// # Safety
/// `r` must be an attached ring with valid mapped pointers.
pub unsafe fn ring_write(r: &mut bgr, src: &[u8]) -> usize {
    if r.broken != 0 {
        return 0;
    }
    let tail = load_u64_acq(r.out_tail);
    let used = r.out_pos.wrapping_sub(tail);
    if used > r.size {
        r.broken = 1;
        return 0;
    }
    let mut space = r.size - used;
    let mask = r.size - 1;
    let mut done = 0usize;
    let mut left = src.len();
    while space != 0 {
        let (kind, want) = frame_next(&mut r.wr);
        if kind != 2 && left == 0 {
            break;
        }
        let mut n = want.min(space);
        if kind != 2 {
            n = n.min(left as u64);
        }
        let off = r.out_pos & mask;
        let first = n.min(r.size - off) as usize;
        let second = n as usize - first;
        if kind == 2 {
            ptr::write_bytes(r.out.add(off as usize), 0, first);
            if second != 0 {
                ptr::write_bytes(r.out, 0, second);
            }
        } else {
            let chunk = &src[done..done + n as usize];
            ptr::copy_nonoverlapping(chunk.as_ptr(), r.out.add(off as usize), first);
            if second != 0 {
                ptr::copy_nonoverlapping(chunk.as_ptr().add(first), r.out, second);
            }
            frame_took(&mut r.wr, kind, chunk, n);
            done += n as usize;
            left -= n as usize;
        }
        if kind == 2 {
            frame_took(&mut r.wr, kind, &[], n);
        }
        r.out_pos = r.out_pos.wrapping_add(n);
        space -= n;
    }
    done
}

/// Publish written bytes and return true if the consumer was waiting for data (`BGR_WAIT_DATA`).
///
/// # Safety
/// `r` must be an attached ring.
pub unsafe fn ring_publish(r: &mut bgr) -> bool {
    if r.out_pos == r.out_pub {
        return false;
    }
    r.out_pub = r.out_pos;
    store_u64_rel(r.out_head, r.out_pub);
    fence(Ordering::SeqCst);
    (load_u32_acq(r.theirs) & BGR_WAIT_DATA) != 0
}

/// Read as many bytes as available into `dst`, skipping inter-message padding.
/// Mirrors `bgr_read` in `native/include/beringia/ring.h`.
///
/// # Safety
/// `r` must be an attached ring.
pub unsafe fn ring_read(r: &mut bgr, dst: &mut [u8]) -> usize {
    if r.broken != 0 {
        return 0;
    }
    let head = load_u64_acq(r.in_head);
    let avail_init = head.wrapping_sub(r.in_pos);
    if avail_init > r.size {
        r.broken = 1;
        return 0;
    }
    let mut avail = avail_init;
    let mask = r.size - 1;
    let mut done = 0usize;
    let mut left = dst.len();
    while avail != 0 {
        let (kind, want) = frame_next(&mut r.rd);
        if kind != 2 && left == 0 {
            break;
        }
        let mut n = want.min(avail);
        if kind != 2 {
            n = n.min(left as u64);
        }
        let off = r.in_pos & mask;
        let first = n.min(r.size - off) as usize;
        let second = n as usize - first;
        if kind != 2 {
            let chunk = &mut dst[done..done + n as usize];
            ptr::copy_nonoverlapping(r.in_.add(off as usize), chunk.as_mut_ptr(), first);
            if second != 0 {
                ptr::copy_nonoverlapping(r.in_, chunk.as_mut_ptr().add(first), second);
            }
            frame_took(&mut r.rd, kind, chunk, n);
            done += n as usize;
            left -= n as usize;
        } else {
            frame_took(&mut r.rd, kind, &[], n);
        }
        r.in_pos = r.in_pos.wrapping_add(n);
        avail -= n;
    }
    done
}

/// Publish consumed bytes and return true if the producer was waiting for space (`BGR_WAIT_SPACE`).
///
/// # Safety
/// `r` must be an attached ring.
pub unsafe fn ring_consume(r: &mut bgr) -> bool {
    if r.in_pos == r.in_pub {
        return false;
    }
    r.in_pub = r.in_pos;
    store_u64_rel(r.in_tail, r.in_pub);
    fence(Ordering::SeqCst);
    (load_u32_acq(r.theirs) & BGR_WAIT_SPACE) != 0
}

pub fn chunk_count(total: u64, max_chunk: u32) -> Result<i32, i32> {
    if max_chunk == 0 || max_chunk > BGR_CAPTURE_CHUNK_MAX {
        return Err(-libc::EINVAL);
    }
    let mc = max_chunk as u64;
    let n = total / mc + u64::from(!total.is_multiple_of(mc));
    if n > i32::MAX as u64 {
        return Err(-libc::EINVAL);
    }
    Ok(n as i32)
}

pub fn parse_frame(msg: &[u8]) -> Result<bgr_capture_frame, i32> {
    let hdr_sz = size_of::<bgr_capture_hdr>();
    let frm_sz = size_of::<bgr_capture_frame>();
    if msg.len() < hdr_sz + frm_sz {
        return Err(-libc::EINVAL);
    }
    let h: bgr_capture_hdr = unsafe { ptr::read_unaligned(msg.as_ptr() as *const bgr_capture_hdr) };
    let f: bgr_capture_frame = unsafe { ptr::read_unaligned(msg.as_ptr().add(hdr_sz) as *const bgr_capture_frame) };
    if h.op != BGR_CAPTURE_OP_FRAME || h.version != BGR_CAPTURE_VERSION {
        return Err(-libc::EINVAL);
    }
    if h.len != frm_sz as u64 + f.len as u64 {
        return Err(-libc::EINVAL);
    }
    if f.len == 0 || f.len > BGR_CAPTURE_CHUNK_MAX {
        return Err(-libc::EINVAL);
    }
    if f.offset > f.total_len || (f.len as u64) > f.total_len - f.offset {
        return Err(-libc::EINVAL);
    }
    Ok(f)
}

/// Write `src` and any trailing alignment padding, publishing after every write that made progress.
///
/// # Safety
/// `ring` must be an attached ring.
pub unsafe fn write_all<W, K>(ring: &mut bgr, mut src: &[u8], deadline_ns: u64, mut wait: W, mut kick: K) -> i32
where
    W: FnMut(),
    K: FnMut(),
{
    loop {
        let before = ring.out_pos;
        let k = ring_write(ring, src);
        if ring.out_pos != before {
            src = &src[k..];
            if ring_publish(ring) {
                kick();
            }
        }
        if src.is_empty() && !pad_pending(ring) {
            return 0;
        }
        if ring.broken != 0 {
            return -libc::EPIPE;
        }
        if deadline_ns != 0 && mono_ns() >= deadline_ns {
            return -libc::ETIMEDOUT;
        }
        wait();
    }
}

#[repr(C)]
struct FrameMsg {
    h: bgr_capture_hdr,
    f: bgr_capture_frame,
}

#[repr(C)]
struct HelloMsg {
    h: bgr_capture_hdr,
    hello: bgr_capture_hello,
}

#[repr(C)]
struct UnmapMsg {
    h: bgr_capture_hdr,
    unmap: bgr_capture_unmap,
}

/// Send one complete frame split into chunks of at most `max_chunk` bytes.
///
/// # Safety
/// `ring` must be an attached guest ring.
pub unsafe fn send_frame<W, K>(
    ring: &mut bgr,
    meta: &capture_frame_meta,
    pixels: &[u8],
    max_chunk: u32,
    deadline_ns: u64,
    mut wait: W,
    mut kick: K,
) -> i32
where
    W: FnMut(),
    K: FnMut(),
{
    if pixels.is_empty() {
        return -libc::EINVAL;
    }
    if chunk_count(pixels.len() as u64, max_chunk).is_err() {
        return -libc::EINVAL;
    }
    let mut msg: FrameMsg = std::mem::zeroed();
    msg.h.op = BGR_CAPTURE_OP_FRAME;
    msg.h.version = BGR_CAPTURE_VERSION;
    msg.f.meta = *meta;
    msg.f.total_len = pixels.len() as u64;
    msg.f.flags = 0;

    let mut seq = 0u64;
    let mut off = 0usize;
    while off < pixels.len() {
        let chunk = (pixels.len() - off).min(max_chunk as usize);
        msg.h.len = size_of::<bgr_capture_frame>() as u64 + chunk as u64;
        msg.h.seq = seq;
        msg.f.offset = off as u64;
        msg.f.len = chunk as u32;
        let msg_bytes = std::slice::from_raw_parts(&msg as *const FrameMsg as *const u8, size_of::<FrameMsg>());
        let rc = write_all(ring, msg_bytes, deadline_ns, &mut wait, &mut kick);
        if rc != 0 {
            return rc;
        }
        let rc = write_all(ring, &pixels[off..off + chunk], deadline_ns, &mut wait, &mut kick);
        if rc != 0 {
            return rc;
        }
        seq += 1;
        off += chunk;
    }
    0
}

/// Send a capture ring HELLO message.
///
/// # Safety
/// `ring` must be an attached guest ring.
pub unsafe fn write_hello<W, K>(ring: &mut bgr, deadline_ns: u64, wait: W, kick: K) -> i32
where
    W: FnMut(),
    K: FnMut(),
{
    let mut msg: HelloMsg = std::mem::zeroed();
    msg.h.op = BGR_CAPTURE_OP_HELLO;
    msg.h.version = BGR_CAPTURE_VERSION;
    msg.h.len = size_of::<bgr_capture_hello>() as u64;
    msg.hello.version = BGR_CAPTURE_VERSION;
    msg.hello.max_chunk = BGR_CAPTURE_CHUNK_MAX;
    let bytes = std::slice::from_raw_parts(&msg as *const HelloMsg as *const u8, size_of::<HelloMsg>());
    write_all(ring, bytes, deadline_ns, wait, kick)
}

/// Send a capture ring UNMAP message.
///
/// # Safety
/// `ring` must be an attached guest ring.
pub unsafe fn write_unmap<W, K>(ring: &mut bgr, surface_id: u32, epoch: u64, deadline_ns: u64, wait: W, kick: K) -> i32
where
    W: FnMut(),
    K: FnMut(),
{
    let mut msg: UnmapMsg = std::mem::zeroed();
    msg.h.op = BGR_CAPTURE_OP_UNMAP;
    msg.h.version = BGR_CAPTURE_VERSION;
    msg.h.len = size_of::<bgr_capture_unmap>() as u64;
    msg.unmap.surface_id = surface_id;
    msg.unmap.epoch = epoch;
    let bytes = std::slice::from_raw_parts(&msg as *const UnmapMsg as *const u8, size_of::<UnmapMsg>());
    write_all(ring, bytes, deadline_ns, wait, kick)
}

// ---- C ABI exports for gpud's C integration tests (capture_chain_test.c) ----

#[repr(C)]
pub struct bgr_capture_callbacks {
    pub wait: Option<unsafe extern "C" fn(*mut c_void)>,
    pub kick: Option<unsafe extern "C" fn(*mut c_void)>,
    pub ctx: *mut c_void,
}

#[no_mangle]
pub extern "C" fn bgr_capture_chunk_count(total: u64, max_chunk: u32) -> i32 {
    match chunk_count(total, max_chunk) {
        Ok(n) => n,
        Err(e) => e,
    }
}

/// # Safety
/// `msg` must point to `len` readable bytes and `out` must be writable when non-null.
#[no_mangle]
pub unsafe extern "C" fn bgr_capture_parse(msg: *const c_void, len: usize, out: *mut bgr_capture_frame) -> i32 {
    if msg.is_null() || out.is_null() {
        return -libc::EINVAL;
    }
    let slice = std::slice::from_raw_parts(msg as *const u8, len);
    match parse_frame(slice) {
        Ok(f) => {
            *out = f;
            0
        }
        Err(e) => e,
    }
}

/// # Safety
/// `ring`, `m`, and `pixels` (for `len` bytes) must be valid pointers; `cb` may be null.
#[no_mangle]
pub unsafe extern "C" fn bgr_capture_send(
    ring: *mut bgr,
    m: *const capture_frame_meta,
    pixels: *const c_void,
    len: usize,
    max_chunk: u32,
    deadline_ns: u64,
    cb: *const bgr_capture_callbacks,
) -> i32 {
    if ring.is_null() || m.is_null() || len == 0 || pixels.is_null() {
        return -libc::EINVAL;
    }
    let px = std::slice::from_raw_parts(pixels as *const u8, len);
    let wait_fn = if !cb.is_null() { (*cb).wait } else { None };
    let kick_fn = if !cb.is_null() { (*cb).kick } else { None };
    let ctx = if !cb.is_null() { (*cb).ctx } else { ptr::null_mut() };
    send_frame(
        &mut *ring,
        &*m,
        px,
        max_chunk,
        deadline_ns,
        || {
            if let Some(w) = wait_fn {
                w(ctx);
            }
        },
        || {
            if let Some(k) = kick_fn {
                k(ctx);
            }
        },
    )
}

/// Run the full capture ring self-test suite (ported from tools/macos/test/capture_ring_test.c).
pub fn run_self_tests() -> Result<(), String> {
    use std::mem::offset_of;

    // 1. format
    assert_eq!(size_of::<bgr_capture_hdr>(), 24);
    assert_eq!(size_of::<bgr_capture_hello>(), 16);
    assert_eq!(size_of::<capture_frame_meta>(), 72);
    assert_eq!(size_of::<bgr_capture_frame>(), 96);
    assert_eq!(size_of::<bgr_capture_unmap>(), 16);
    assert_eq!(offset_of!(bgr_capture_frame, meta), 0);
    assert_eq!(offset_of!(bgr_capture_frame, len), 88);
    assert_eq!(offset_of!(capture_frame_meta, window_x), 8);
    assert_eq!(offset_of!(capture_frame_meta, window_y), 12);
    assert_eq!(BGR_CAPTURE_VERSION, 2);
    assert_eq!(BGR_CAPTURE_CHUNK_MAX, 1 << 20);
    assert_eq!(chunk_count(8_294_400, 1 << 20), Ok(8));
    assert_eq!(chunk_count(0, 1 << 20), Ok(0));
    assert_eq!(chunk_count(100, 0), Err(-libc::EINVAL));
    assert_eq!(chunk_count(100, (1 << 20) + 1), Err(-libc::EINVAL));

    // 2. parse
    let mut good: FrameMsg = unsafe { std::mem::zeroed() };
    good.h.op = BGR_CAPTURE_OP_FRAME;
    good.h.version = BGR_CAPTURE_VERSION;
    good.h.len = size_of::<bgr_capture_frame>() as u64 + 4096;
    good.f.total_len = 8192;
    good.f.offset = 4096;
    good.f.len = 4096;
    let raw = unsafe { std::slice::from_raw_parts(&good as *const FrameMsg as *const u8, size_of::<FrameMsg>()) };
    let parsed = parse_frame(raw).map_err(|e| format!("parse valid: {e}"))?;
    assert_eq!(parsed.offset, 4096);
    assert_eq!(parsed.len, 4096);

    let mut bad = raw.to_vec();
    bad[4] = 99; // version
    assert_eq!(parse_frame(&bad).err(), Some(-libc::EINVAL));
    let mut bad_len = raw.to_vec();
    bad_len[8] = 0; // hdr.len mismatch
    assert_eq!(parse_frame(&bad_len).err(), Some(-libc::EINVAL));
    assert_eq!(parse_frame(&raw[..raw.len() - 1]).err(), Some(-libc::EINVAL));

    #[repr(align(4096))]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct Page([u8; 4096]);

    struct TestRing {
        _mem: Vec<Page>,
        guest: bgr,
        host: bgr,
    }
    impl TestRing {
        fn new() -> Self {
            let data = 64u64 << 10;
            let size = HDR_PAGE + 2 * data;
            let mut mem = vec![Page([0u8; 4096]); (size / 4096) as usize];
            let base = mem.as_mut_ptr() as *mut u8;
            unsafe {
                init_header(base, data);
                let guest = attach(base, size, true).unwrap();
                let host = attach(base, size, false).unwrap();
                Self { _mem: mem, guest, host }
            }
        }
    }

    // 3. broken (-EPIPE)
    {
        let mut tr = TestRing::new();
        let meta: capture_frame_meta = unsafe { std::mem::zeroed() };
        let px = vec![0x5au8; 1024];
        unsafe {
            (*(tr.guest.out_tail as *const AtomicU64)).store(tr.guest.size + 8, Ordering::Release);
            let rc = send_frame(&mut tr.guest, &meta, &px, 1 << 20, 0, || {}, || {});
            assert_eq!(rc, -libc::EPIPE);
        }
        let _ = &tr._mem;
    }

    // 4. timeout (-ETIMEDOUT)
    {
        let mut tr = TestRing::new();
        let meta: capture_frame_meta = unsafe { std::mem::zeroed() };
        let px = vec![0xa5u8; 128 << 10];
        let dl = mono_ns() + 100_000_000;
        let rc = unsafe { send_frame(&mut tr.guest, &meta, &px, 1 << 20, dl, std::thread::yield_now, || {}) };
        assert_eq!(rc, -libc::ETIMEDOUT);
        let _ = &tr._mem;
    }

    // 5. kick
    {
        let mut tr = TestRing::new();
        let meta: capture_frame_meta = unsafe { std::mem::zeroed() };
        let px = vec![0x33u8; 4096];
        let mut kicks = 0u32;
        unsafe {
            // Host awake: no kick.
            let rc = send_frame(&mut tr.guest, &meta, &px, 1 << 20, 0, || {}, || kicks += 1);
            assert_eq!(rc, 0);
            assert_eq!(kicks, 0);
            // Host announces BGR_WAIT_DATA: kick fires.
            (*(tr.guest.theirs as *const AtomicU32)).store(BGR_WAIT_DATA, Ordering::Release);
            let rc = send_frame(&mut tr.guest, &meta, &px, 1 << 20, 0, || {}, || kicks += 1);
            assert_eq!(rc, 0);
            assert!(kicks >= 1);
        }
        let _ = &tr._mem;
    }

    // 6. stream: 1920x1080x4 bytes in 1 MiB chunks through a 64 KiB ring
    {
        const W: usize = 1920;
        const H: usize = 1080;
        const FRAME_BYTES: usize = W * H * 4;
        const MAX_CHUNK: u32 = 1 << 20;

        let mut tr = TestRing::new();
        let mut src = vec![0u8; FRAME_BYTES];
        for (i, b) in src.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(31)).wrapping_add(i >> 8)) as u8;
        }
        let want_hash = fnv1a(FNV_BASIS, &src);

        let mut meta: capture_frame_meta = unsafe { std::mem::zeroed() };
        meta.surface_id = 7;
        meta.window_id = 42;
        meta.window_x = 100;
        meta.window_y = 200;
        meta.frame = 1;
        meta.epoch = 1;
        meta.width = W as u32;
        meta.height = H as u32;
        meta.stride = (W * 4) as u32;
        meta.format = u32::from_be_bytes(*b"BGRA");
        meta.dirty_w = W as u32;
        meta.dirty_h = H as u32;

        // Send pointers across the thread boundary (tr lives until join).
        let host_ptr = &mut tr.host as *mut bgr as usize;
        let reader = std::thread::spawn(move || {
            let host = unsafe { &mut *(host_ptr as *mut bgr) };
            let mut got = vec![0u8; FRAME_BYTES];
            let mut seen = 0usize;
            let mut chunks = 0u32;
            let mut hdr_buf = [0u8; size_of::<FrameMsg>()];
            while seen < FRAME_BYTES {
                let mut pos = 0;
                while pos < hdr_buf.len() {
                    let n = unsafe { ring_read(host, &mut hdr_buf[pos..]) };
                    if n > 0 {
                        pos += n;
                        unsafe {
                            ring_consume(host);
                        }
                    } else {
                        std::thread::yield_now();
                    }
                }
                let f = parse_frame(&hdr_buf).expect("parse chunk");
                let start = f.offset as usize;
                let end = start + f.len as usize;
                let mut p = start;
                while p < end {
                    let n = unsafe { ring_read(host, &mut got[p..end]) };
                    if n > 0 {
                        p += n;
                        unsafe {
                            ring_consume(host);
                        }
                    } else {
                        std::thread::yield_now();
                    }
                }
                seen += f.len as usize;
                chunks += 1;
            }
            (chunks, got)
        });

        let rc = unsafe {
            send_frame(
                &mut tr.guest,
                &meta,
                &src,
                MAX_CHUNK,
                mono_ns() + 10_000_000_000,
                std::thread::yield_now,
                || {},
            )
        };
        assert_eq!(rc, 0);
        let (chunks, got) = reader.join().unwrap();
        assert_eq!(chunks, 8);
        assert_eq!(fnv1a(FNV_BASIS, &got), want_hash);
        assert_eq!(got, src);
        let _ = &tr._mem;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_ring_self_tests_pass() {
        run_self_tests().unwrap();
    }
}
