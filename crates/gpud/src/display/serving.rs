// SPDX-License-Identifier: GPL-2.0-or-later
//! A ring's serving process's side of the display: its end of the ring's image channel (a SOCK_SEQPACKET socketpair
//! the supervisor makes before the fork), and what server.c calls to register images (crate::hooks exports them).
//!
//! Cut 1 of ADR 0008 stage 3: the daemon cannot map dzn's OPAQUE_FD, and the plugin cannot pass an fd over the ring. So
//! the serving process reads the texture it has (the one the plugin just synced to the IOSurface) into a memfd, a
//! regular file, and sends that fd to the supervisor ([`register`]); the supervisor maps it and a PRESENT naming the
//! (ring, surface id) answers SHOWN. The metadata is the PRESENT's: the id and seed from IOSurfaceGetID/IOSurfaceGetSeed
//! (IOSurface.bin 0x7ff80ec6b088/0x7ff80ec6b4ed; the seed is the kernel's IOSurface::getLockSeed, IOSurfaceKext
//! 0x108b6), the plane-0 geometry and fourcc. Only 'BGRA' is registered: the viewer pool is XRGB8888, the same bytes.
//! A fused readback or an upload registers synchronously ([`register_sync`]): complete only once the supervisor has
//! installed and mapped the image (its ACK).
use super::images::{reg_with_pool_slot, Ack, Reg, BGRA};
use crate::m2v::{xm2v_last_error, xm2v_texture_get_bytes, xm2v_texture_gpu_resource_id, Xm2vTexture};
use crate::metrics;
use std::ffi::{c_void, CStr};
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// A CU-wide sanity bound, not an ABI value.
const IMAGE_MAX: u64 = 256 << 20;

static IMAGE_PUB_FD: AtomicI32 = AtomicI32::new(-1);
static RING_ID: AtomicU32 = AtomicU32::new(0);
static FAIL_LOGS: AtomicU32 = AtomicU32::new(0);

/// This serving process's ring and its end of the image channel.
pub fn set_channel(ring: u32, fd: RawFd) {
    RING_ID.store(ring, Ordering::Relaxed);
    IMAGE_PUB_FD.store(fd, Ordering::Relaxed);
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

fn last_error() -> String {
    // SAFETY: the bridge's last error, a C string or null
    unsafe {
        let p = xm2v_last_error();
        if p.is_null() {
            "?".into()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

fn log_fail(msg: impl FnOnce() -> String) {
    if FAIL_LOGS.fetch_add(1, Ordering::Relaxed) < 5 {
        eprintln!("[{}] display register: {}", std::process::id(), msg());
    }
}

/// Registers an image with the supervisor; takes `fd` (sent, the supervisor gets its own copy, and closed here).
pub fn register(reg: &Reg, fd: RawFd) -> bool {
    let pubfd = IMAGE_PUB_FD.load(Ordering::Relaxed);
    let close = |fd: RawFd| {
        if fd >= 0 {
            // SAFETY: the fd handed to this function
            unsafe { libc::close(fd) };
        }
    };
    if pubfd < 0 {
        close(fd);
        return false;
    }
    // SAFETY: Reg's bytes
    let buf = unsafe { std::slice::from_raw_parts(reg as *const Reg as *const u8, size_of::<Reg>()) };
    let fds: Vec<RawFd> = (fd >= 0).then_some(fd).into_iter().collect();
    let r = crate::loopdev::send_fds(pubfd, buf, &fds, libc::MSG_NOSIGNAL);
    close(fd);
    matches!(r, Ok(n) if n == buf.len())
}

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static TURN: Mutex<()> = Mutex::new(());

/// Persistent pre-faulted memfd pool for display readback and upload.
/// Eliminates per-frame memfd_create, ftruncate, page-fault zeroing, SCM_RIGHTS, mmap/munmap, and TLB shootdowns.
const POOL_MAX_PER_LEN: usize = 16;
const POOL_MAX_SLOTS: usize = 64;
const POOL_MAX_BYTES: usize = 256 << 20;

struct PoolSlot {
    id: u32,
    fd: RawFd,
    map: *mut u8,
    len: usize,
    registered: bool,
    in_server: bool,
    in_supervisor: bool,
    active_sid: u32,
    last_used: u64,
}

// SAFETY: PoolSlot holds a shared memfd mapping valid for the lifetime of this serving process;
// exclusive write access to `map` is coordinated by `in_server` and `in_supervisor` under `POOL`.
unsafe impl Send for PoolSlot {}

#[derive(Default)]
struct SurfacePool {
    slots: Vec<PoolSlot>,
    total_bytes: usize,
    next_id: u32,
    tick: u64,
}

enum Borrowed {
    Pooled { id: u32, map: *mut u8 },
    NeedRetire { id: u32, old_sid: u32, map: *mut u8 },
    AllocNew,
    Fallback,
}

static POOL: OnceLock<Mutex<SurfacePool>> = OnceLock::new();

fn pool() -> &'static Mutex<SurfacePool> {
    POOL.get_or_init(|| Mutex::new(SurfacePool::default()))
}

enum AcquiredBuf {
    Pooled { id: u32, map: *mut u8 },
    AdHoc { fd: RawFd, map: *mut u8, len: usize },
}

impl AcquiredBuf {
    fn map(&self) -> *mut u8 {
        match *self {
            AcquiredBuf::Pooled { map, .. } => map,
            AcquiredBuf::AdHoc { map, .. } => map,
        }
    }
}

fn pool_acquire_buf(len: usize, adhoc_name: &CStr) -> Option<AcquiredBuf> {
    let decision = {
        let mut p = pool().lock().unwrap();
        p.tick += 1;
        let tick = p.tick;
        // 1. Prefer an idle slot of matching size that neither server.c nor the supervisor holds.
        let free_idx = p
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.len == len && !s.in_server && !s.in_supervisor)
            .max_by_key(|(_, s)| (s.registered, s.last_used))
            .map(|(i, _)| i);
        if let Some(i) = free_idx {
            let s = &mut p.slots[i];
            s.in_server = true;
            s.last_used = tick;
            Borrowed::Pooled { id: s.id, map: s.map }
        } else {
            let count_len = p.slots.iter().filter(|s| s.len == len).count();
            if count_len < POOL_MAX_PER_LEN
                && p.slots.len() < POOL_MAX_SLOTS
                && p.total_bytes.saturating_add(len) <= POOL_MAX_BYTES
            {
                Borrowed::AllocNew
            } else {
                // 2. Evict the least-recently-used slot of matching size that server.c is done with;
                //    retire its old surface in the supervisor before writing new pixels into it.
                let victim = p
                    .slots
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.len == len && !s.in_server && s.in_supervisor && s.active_sid != 0)
                    .min_by_key(|(_, s)| s.last_used)
                    .map(|(i, _)| i);
                if let Some(i) = victim {
                    let s = &mut p.slots[i];
                    s.in_server = true;
                    s.last_used = tick;
                    Borrowed::NeedRetire {
                        id: s.id,
                        old_sid: s.active_sid,
                        map: s.map,
                    }
                } else {
                    Borrowed::Fallback
                }
            }
        }
    };

    match decision {
        Borrowed::Pooled { id, map } => Some(AcquiredBuf::Pooled { id, map }),
        Borrowed::NeedRetire { id, old_sid, map } => {
            let mut retire = Reg {
                ring: RING_ID.load(Ordering::Relaxed),
                surface_id: old_sid,
                ..Default::default()
            };
            if register_sync(&mut retire, -1) == 0 {
                let mut p = pool().lock().unwrap();
                if let Some(s) = p.slots.iter_mut().find(|s| s.id == id) {
                    s.in_supervisor = false;
                    s.active_sid = 0;
                }
                return Some(AcquiredBuf::Pooled { id, map });
            }
            pool_release_slot(id);
            image_memfd(adhoc_name, len as u64).map(|(fd, map)| AcquiredBuf::AdHoc { fd, map, len })
        }
        Borrowed::AllocNew => {
            let (fd, map) = image_memfd(c"beringia-display-pool", len as u64)?;
            let mut p = pool().lock().unwrap();
            let count_len = p.slots.iter().filter(|s| s.len == len).count();
            if count_len < POOL_MAX_PER_LEN
                && p.slots.len() < POOL_MAX_SLOTS
                && p.total_bytes.saturating_add(len) <= POOL_MAX_BYTES
            {
                p.next_id = p.next_id.wrapping_add(1).max(1);
                let id = p.next_id;
                p.tick += 1;
                let tick = p.tick;
                p.total_bytes += len;
                p.slots.push(PoolSlot {
                    id,
                    fd,
                    map,
                    len,
                    registered: false,
                    in_server: true,
                    in_supervisor: false,
                    active_sid: 0,
                    last_used: tick,
                });
                Some(AcquiredBuf::Pooled { id, map })
            } else {
                Some(AcquiredBuf::AdHoc { fd, map, len })
            }
        }
        Borrowed::Fallback => image_memfd(adhoc_name, len as u64).map(|(fd, map)| AcquiredBuf::AdHoc { fd, map, len }),
    }
}

fn pool_release_slot(id: u32) {
    let mut p = pool().lock().unwrap();
    if let Some(s) = p.slots.iter_mut().find(|s| s.id == id) {
        s.in_server = false;
    }
}

fn pool_release_ptr(pixels: *mut u8) -> bool {
    let mut p = pool().lock().unwrap();
    if let Some(s) = p.slots.iter_mut().find(|s| s.map == pixels) {
        s.in_server = false;
        true
    } else {
        false
    }
}

fn register_sync_locked(reg: &mut Reg, fd: RawFd) -> i32 {
    let timeout = std::env::var("BERINGIA_DISPLAY_ACK_TIMEOUT_MS")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| super::strtol0(&s).unwrap_or(0).max(0) as u64)
        .unwrap_or(1000)
        .clamp(1, 10_000);
    let mut seq = SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
    if seq == 0 {
        seq = SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
    }
    reg.reserved = seq;
    if !register(reg, fd) {
        return -libc::EIO;
    }
    let pubfd = IMAGE_PUB_FD.load(Ordering::Relaxed);
    let deadline = now_ns() / 1_000_000 + timeout;
    loop {
        let now = now_ns() / 1_000_000;
        let left = deadline.saturating_sub(now);
        let mut p = libc::pollfd {
            fd: pubfd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll of one fd
        let r = unsafe { libc::poll(&mut p, 1, left as i32) };
        let errno = || std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
        if r < 0 {
            let e = errno();
            if e == libc::EINTR {
                continue;
            }
            return -e;
        }
        if r == 0 {
            return -libc::ETIMEDOUT;
        }
        let mut ack = Ack::default();
        // SAFETY: a recv into the Ack's bytes
        let n = unsafe {
            libc::recv(
                pubfd,
                &mut ack as *mut Ack as *mut c_void,
                size_of::<Ack>(),
                libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            let e = errno();
            if e == libc::EINTR || e == libc::EAGAIN {
                continue;
            }
            return -e;
        }
        if n == 0 {
            return -libc::ECONNRESET;
        }
        if n as usize != size_of::<Ack>() || ack.ring != reg.ring || ack.sequence != seq {
            continue;
        }
        return ack.status;
    }
}

/// A fused registration, complete only once the supervisor has installed and mapped its image: 0, or -errno (an ACK's
/// own status, ETIMEDOUT after BERINGIA_DISPLAY_ACK_TIMEOUT_MS, ECONNRESET when the supervisor closed the channel). A
/// sequence rejects late ACKs. The channel carries one registration at a time: the display readbacks run on threads
/// of their own and the upload in the serving loop, so they take turns.
pub fn register_sync(reg: &mut Reg, fd: RawFd) -> i32 {
    let _turn = TURN.lock().unwrap();
    register_sync_locked(reg, fd)
}

/// Registers a pooled slot synchronously. Lock order is strictly `TURN` -> `POOL` so that supervisor
/// replacement order and `in_supervisor` state always agree without deadlock.
fn register_sync_pooled(reg: &mut Reg, slot_id: u32) -> i32 {
    let _turn = TURN.lock().unwrap();
    let fd_to_send = {
        let p = pool().lock().unwrap();
        let Some(s) = p.slots.iter().find(|s| s.id == slot_id) else {
            return -libc::EIO;
        };
        if s.registered {
            -1
        } else {
            // SAFETY: dup the pool slot's memfd so register_sync_locked can close its copy after sending
            let d = unsafe { libc::dup(s.fd) };
            if d < 0 {
                return -std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO);
            }
            d
        }
    };
    reg_with_pool_slot(reg, slot_id);
    let ack = register_sync_locked(reg, fd_to_send);
    if ack == 0 {
        let sid = reg.surface_id;
        let mut p = pool().lock().unwrap();
        for s in p.slots.iter_mut() {
            if s.id == slot_id {
                s.registered = true;
                s.in_supervisor = true;
                s.active_sid = sid;
            } else if s.active_sid == sid {
                s.in_supervisor = false;
                s.active_sid = 0;
            }
        }
    }
    ack
}

fn reg_of(
    tex: *const Xm2vTexture,
    surface_id: u32,
    seed: u64,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
) -> Reg {
    Reg {
        ring: RING_ID.load(Ordering::Relaxed),
        surface_id,
        width,
        height,
        pixel_format,
        bytes_per_row,
        seed,
        // SAFETY: the bridge's id of a texture server.c holds
        resource_id: unsafe { xm2v_texture_gpu_resource_id(tex) },
        reserved: 0,
        flags: 0,
    }
}

/// A memfd of `len` bytes mapped shared: (fd, map).
fn image_memfd(name: &CStr, len: u64) -> Option<(RawFd, *mut u8)> {
    // SAFETY: a memfd of len bytes and its shared mapping
    unsafe {
        let fd = libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 {
            return None;
        }
        if libc::ftruncate(fd, len as i64) != 0 {
            log_fail(|| format!("ftruncate({len}): {}", std::io::Error::last_os_error()));
            libc::close(fd);
            return None;
        }
        let m = libc::mmap(
            std::ptr::null_mut(),
            len as usize,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        );
        if m == libc::MAP_FAILED {
            log_fail(|| format!("mmap({len}): {}", std::io::Error::last_os_error()));
            libc::close(fd);
            return None;
        }
        Some((fd, m as *mut u8))
    }
}

/// # Safety
/// `tex` is a texture server.c holds; `map` holds bytes_per_row * height writable bytes.
unsafe fn readback(tex: *const Xm2vTexture, map: *mut u8, width: u32, height: u32, bytes_per_row: u32) -> bool {
    xm2v_texture_get_bytes(
        tex,
        map as *mut c_void,
        bytes_per_row as u64,
        0,
        0,
        0,
        0,
        width as u64,
        height as u64,
        1,
        0,
        0,
    )
}

fn displayable(
    tex: *const Xm2vTexture,
    surface_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
) -> bool {
    !tex.is_null()
        && surface_id != 0
        && width != 0
        && height != 0
        && bytes_per_row != 0
        && pixel_format == BGRA
        && bytes_per_row as u64 >= width as u64 * 4
        && bytes_per_row as u64 * height as u64 <= IMAGE_MAX
}

/// The registration the plugin makes after syncing an IOSurface-backed texture (xnu_m2v.h's
/// xm2v_texture_display_register, generated into server.c's op switch): a readback of the texture into a memfd,
/// registered. With BERINGIA_DISPLAY_REG=0 the metadata alone (the PRESENT carries the scanout surface's own RAM, and
/// a second readback of every frame would cost 8.3 MB): a PRESENT whose phys is unusable then falls back to the
/// framebuffer copy, never to a stale image.
///
/// # Safety
/// `tex` is a texture server.c holds (or null).
/// xnu_m2v.h's xm2v_texture_display2_frame: tells the supervisor that this ring's image of `surface_id` at `seed` (just
/// registered) is a frame of display 2, first drawn into at `time` (the machine's time-stamp counter; 0: not known).
pub fn display2_frame(surface_id: u32, seed: u64, time: u64) -> bool {
    register(
        &super::images::display2_mark(RING_ID.load(Ordering::Relaxed), surface_id, seed, time),
        -1,
    )
}

pub unsafe fn display_register(
    tex: *mut Xm2vTexture,
    surface_id: u32,
    seed: u64,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
) -> bool {
    let started = now_ns();
    let ok = (|| {
        if !displayable(tex, surface_id, width, height, pixel_format, bytes_per_row) {
            return false;
        }
        let reg = reg_of(tex, surface_id, seed, width, height, pixel_format, bytes_per_row);
        if std::env::var("BERINGIA_DISPLAY_REG").is_ok_and(|v| v.trim().parse::<i64>().unwrap_or(0) == 0) {
            return register(&reg, -1);
        }
        let len = bytes_per_row as u64 * height as u64;
        let Some((fd, map)) = image_memfd(c"beringia-display", len) else {
            return false;
        };
        let t0 = now_ns();
        // SAFETY: map holds len bytes
        let ok = unsafe { readback(tex, map, width, height, bytes_per_row) };
        metrics::REGISTER_READBACK.record(now_ns() - t0);
        // SAFETY: this function's mapping (the supervisor maps its own copy of the memfd)
        unsafe { libc::munmap(map as *mut c_void, len as usize) };
        if !ok {
            log_fail(|| {
                format!(
                    "get_bytes(sid={surface_id} {width}x{height} bpr={bytes_per_row}): {}",
                    last_error()
                )
            });
            // SAFETY: the memfd, not sent
            unsafe { libc::close(fd) };
            return false;
        }
        if !register(&reg, fd) {
            log_fail(|| format!("no image channel for ring {}", RING_ID.load(Ordering::Relaxed)));
            return false;
        }
        true
    })();
    metrics::REGISTER_TOTAL.record(now_ns() - started);
    ok
}

/// server.c's fused hook: one memfd, the texture read into it, that exact image installed synchronously, then server.c
/// builds the guest's answer from the same mapping (handed back in `out`, released by [`release`]). Called on the
/// display readback's own thread, several at a time for different textures.
///
/// # Safety
/// `tex` is a texture server.c holds (or null); `out` is writable.
#[allow(clippy::too_many_arguments)]
pub unsafe fn acquire(
    tex: *mut Xm2vTexture,
    surface_id: u32,
    seed: u64,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
    out: *mut *mut u8,
) -> bool {
    let started = now_ns();
    let fail = || {
        metrics::FUSED_ACK_FAIL.fetch_add(1, Ordering::Relaxed);
        false
    };
    if !displayable(tex, surface_id, width, height, pixel_format, bytes_per_row) {
        return fail();
    }
    let len = bytes_per_row as u64 * height as u64;
    let Some(buf) = pool_acquire_buf(len as usize, c"beringia-display-fused") else {
        return fail();
    };
    let map = buf.map();
    let t0 = now_ns();
    // SAFETY: map holds len bytes
    let ok = unsafe { readback(tex, map, width, height, bytes_per_row) };
    metrics::FUSED_READBACK.record(now_ns() - t0);
    if !ok {
        match buf {
            AcquiredBuf::Pooled { id, .. } => pool_release_slot(id),
            AcquiredBuf::AdHoc { fd, map, len } => {
                // SAFETY: this function's mapping and memfd
                unsafe {
                    libc::munmap(map as *mut c_void, len);
                    libc::close(fd);
                }
            }
        }
        metrics::FUSED_TOTAL.record(now_ns() - started);
        return fail();
    }
    let mut reg = reg_of(tex, surface_id, seed, width, height, pixel_format, bytes_per_row);
    let ack = match buf {
        AcquiredBuf::Pooled { id, .. } => register_sync_pooled(&mut reg, id),
        AcquiredBuf::AdHoc { fd, .. } => register_sync(&mut reg, fd), // takes and closes fd on every path
    };
    if ack != 0 {
        static LOGS: AtomicU32 = AtomicU32::new(0);
        if LOGS.fetch_add(1, Ordering::Relaxed) < 8 {
            eprintln!(
                "[{}] fused display registration sid={surface_id} seq={} failed: {}",
                std::process::id(),
                reg.reserved,
                std::io::Error::from_raw_os_error(-ack)
            );
        }
        match buf {
            AcquiredBuf::Pooled { id, .. } => pool_release_slot(id),
            AcquiredBuf::AdHoc { map, len, .. } => {
                // SAFETY: this function's mapping
                unsafe { libc::munmap(map as *mut c_void, len) };
            }
        }
        metrics::FUSED_TOTAL.record(now_ns() - started);
        return fail();
    }
    metrics::FUSED_ACK_OK.fetch_add(1, Ordering::Relaxed);
    metrics::FUSED_TOTAL.record(now_ns() - started);
    // SAFETY: server.c's out pointer
    unsafe { *out = map };
    true
}

/// server.c is done with an acquired image's pixels.
///
/// # Safety
/// `pixels` and `len` are what [`acquire`] handed out, released once.
pub unsafe fn release(pixels: *mut u8, len: u64) {
    if pool_release_ptr(pixels) {
        return;
    }
    // SAFETY: non-pooled fallback mapping acquire handed out
    unsafe { libc::munmap(pixels as *mut c_void, len as usize) };
}

/// server.c's upload hook: the guest wrote these pixels into the remote texture with replace_region already; the same
/// CPU bytes go into a host image, installed synchronously, instead of a readback of the texture.
///
/// # Safety
/// `tex` is a texture server.c holds (or null); `packed` holds `rowlen * height` bytes (or is null).
#[allow(clippy::too_many_arguments)]
pub unsafe fn upload(
    tex: *mut Xm2vTexture,
    packed: *const u8,
    rowlen: u64,
    surface_id: u32,
    seed: u64,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
) -> bool {
    let started = now_ns();
    let fail = || {
        metrics::UPLOAD_ACK_FAIL.fetch_add(1, Ordering::Relaxed);
        false
    };
    let len = bytes_per_row as u64 * height as u64;
    if packed.is_null()
        || !displayable(tex, surface_id, width, height, pixel_format, bytes_per_row)
        || rowlen != width as u64 * 4
        || rowlen * height as u64 > len
    {
        return fail();
    }
    let Some(buf) = pool_acquire_buf(len as usize, c"beringia-display-upload") else {
        return fail();
    };
    let map = buf.map();
    let t0 = now_ns();
    // SAFETY: packed holds rowlen * height bytes (server.c's message), map holds len bytes
    unsafe {
        if rowlen == bytes_per_row as u64 {
            std::ptr::copy_nonoverlapping(packed, map, (rowlen * height as u64) as usize);
        } else {
            for y in 0..height as usize {
                std::ptr::copy_nonoverlapping(
                    packed.add(y * rowlen as usize),
                    map.add(y * bytes_per_row as usize),
                    rowlen as usize,
                );
            }
        }
    }
    metrics::UPLOAD_COPY.record(now_ns() - t0);
    let mut reg = reg_of(tex, surface_id, seed, width, height, pixel_format, bytes_per_row);
    let ack = match buf {
        AcquiredBuf::Pooled { id, .. } => {
            let a = register_sync_pooled(&mut reg, id);
            pool_release_slot(id);
            a
        }
        AcquiredBuf::AdHoc { fd, map, len } => {
            let a = register_sync(&mut reg, fd);
            // SAFETY: this function's mapping
            unsafe { libc::munmap(map as *mut c_void, len) };
            a
        }
    };
    metrics::UPLOAD_TOTAL.record(now_ns() - started);
    if ack != 0 {
        static LOGS: AtomicU32 = AtomicU32::new(0);
        if LOGS.fetch_add(1, Ordering::Relaxed) < 8 {
            eprintln!(
                "[{}] upload display registration sid={surface_id} seq={} failed: {}",
                std::process::id(),
                reg.reserved,
                std::io::Error::from_raw_os_error(-ack)
            );
        }
        return fail();
    }
    metrics::UPLOAD_ACK_OK.fetch_add(1, Ordering::Relaxed);
    true
}
