// SPDX-License-Identifier: GPL-2.0-or-later
//! What xnulinux's server.c calls in beringia-gpud. crates/gpud/c/server_glue.c compiles server.c with these names in
//! place of its own (its socket reads and writes, its threads, its device_open); `cargo xtask bindings` writes their C
//! declarations to crates/gpud/c/hooks.h from this file, so the two cannot drift apart.
//!
//! The module exists in the server build alone (feature `server`): a client's library (crates/gpud-loopclient) uses
//! this crate's rings, and these names must not reach it (xm2v_texture_display_register is the bridge client's own
//! there). In TCP mode the reads and writes are the socket calls. The serving process of a ring reads and writes the ring
//! instead ([`set_ring`]), and its waits go to threads that stay (the pool below).
use crate::ringio::RingIo;
use libc::{c_char, c_int, c_void, pthread_attr_t, pthread_t, size_t, ssize_t};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
use std::sync::{Condvar, Mutex};

pub use crate::m2v::{Xm2vDevice, Xm2vTexture};

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// The start of the serving loop's current busy period (only the loop reads, so one).
static BUSY_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static RING: OnceLock<&'static RingIo> = OnceLock::new();
static WARM_DEVICE: AtomicPtr<Xm2vDevice> = AtomicPtr::new(std::ptr::null_mut());

/// From now on server.c's reads and writes are this ring's (a serving process, once).
pub fn set_ring(io: &'static RingIo) {
    let _ = RING.set(io);
}

/// The ring this process serves, if any.
pub fn ring() -> Option<&'static RingIo> {
    RING.get().copied()
}

/// A warm process's device, opened before its ring came: server.c's first device_open takes it.
pub fn set_warm_device(d: *mut Xm2vDevice) {
    WARM_DEVICE.store(d, Ordering::Release);
}

extern "C" {
    fn bgr_server_is_wait(f: extern "C" fn(*mut c_void) -> *mut c_void) -> bool;
    fn bgr_server_is_pooled(f: extern "C" fn(*mut c_void) -> *mut c_void) -> bool;
    fn bgr_server_wait_done(arg: *mut c_void) -> bool;
}

/// server.c's `recv`: the ring's read in a serving process (0 with ECONNRESET once the ring is closed or dead:
/// server.c then exits), else the socket's. A read that had to sleep for data ends a busy period of the serving loop:
/// the time from the wake-up before to this read, in which the loop made every call the guest had sent (the loop_busy
/// budget; a guest that waits for an answer waits for the busy period its request is in).
///
/// # Safety
/// As recv(2): `p` holds `n` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_recv(s: c_int, p: *mut c_void, n: size_t, flags: c_int) -> ssize_t {
    let Some(io) = ring() else {
        return libc::recv(s, p, n, flags);
    };
    let slept = io.data_sleeps();
    let t0 = now_ns();
    let k = io.read(std::slice::from_raw_parts_mut(p as *mut u8, n));
    if io.data_sleeps() != slept {
        let since = BUSY_SINCE.load(Ordering::Relaxed);
        if since != 0 {
            crate::metrics::LOOP_BUSY.record(t0 - since);
        }
        BUSY_SINCE.store(now_ns(), Ordering::Relaxed);
    } else if BUSY_SINCE.load(Ordering::Relaxed) == 0 {
        BUSY_SINCE.store(t0, Ordering::Relaxed);
    }
    if k == 0 {
        // the ring is closed or dead: server.c ends the process with _exit, so its trace is written out now
        crate::trace::flush();
        *libc::__errno_location() = libc::ECONNRESET;
    }
    k as ssize_t
}

/// server.c's `send`: the ring's write in a serving process (and, when the ring is full, the wait for the guest to take
/// what is there: the ring_write budget), else the socket's.
///
/// # Safety
/// As send(2): `p` holds `n` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_send(s: c_int, p: *const c_void, n: size_t, flags: c_int) -> ssize_t {
    let Some(io) = ring() else {
        return libc::send(s, p, n, flags);
    };
    let t0 = now_ns();
    let r = io.write(std::slice::from_raw_parts(p as *const u8, n));
    crate::metrics::RING_WRITE.record(now_ns() - t0);
    match r {
        Ok(k) => k as ssize_t,
        Err(e) => {
            *libc::__errno_location() = e.raw_os_error().unwrap_or(libc::EPIPE);
            -1
        }
    }
}

/// server.c's `xm2v_device_open`: a warm process's device first (the same loader, ICD and cache, opened before the
/// ring came), else the bridge's.
///
/// # Safety
/// As xm2v_device_open: C strings or null.
#[no_mangle]
pub unsafe extern "C" fn gpud_device_open(
    loader: *const c_char,
    icd: *const c_char,
    cache: *const c_char,
) -> *mut Xm2vDevice {
    // a warm process's device: the same loader, ICD and cache, opened before the ring came (crate::supervisor)
    let mut d = WARM_DEVICE.swap(std::ptr::null_mut(), Ordering::AcqRel);
    if d.is_null() {
        d = crate::m2v::xm2v_device_open(loader, icd, cache);
    }
    crate::trace::device_opened(d, icd);
    d
}

type ThreadFn = extern "C" fn(*mut c_void) -> *mut c_void;

/// The waits that stay: queued jobs (function and argument, the argument as an address), idle and started threads.
struct Pool {
    q: VecDeque<(ThreadFn, usize)>,
    idle: usize,
    threads: usize,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    q: VecDeque::new(),
    idle: 0,
    threads: 0,
});
static POOL_CV: Condvar = Condvar::new();
const POOL_QUEUE: usize = 256;

extern "C" fn pool_worker(_: *mut c_void) -> *mut c_void {
    let mut p = POOL.lock().unwrap();
    loop {
        while p.q.is_empty() {
            p.idle += 1;
            p = POOL_CV.wait(p).unwrap();
            p.idle -= 1;
        }
        let (f, arg) = p.q.pop_front().unwrap();
        drop(p);
        f(arg as *mut c_void);
        p = POOL.lock().unwrap();
    }
}

/// server.c's `pthread_create`. server.c runs each wait (a command buffer's, a shared event's) on a thread it creates
/// for it, so that what the wait needs can still arrive; creating that thread cost more than the rest of an empty
/// commit+wait together. So a wait whose command buffer is done already is answered at once, and the others go to
/// threads that stay; any other thread is made as asked.
///
/// # Safety
/// As pthread_create(3).
#[no_mangle]
pub unsafe extern "C" fn gpud_spawn(
    t: *mut pthread_t,
    a: *const pthread_attr_t,
    f: Option<extern "C" fn(*mut c_void) -> *mut c_void>, // ThreadFn, spelled out for cbindgen
    arg: *mut c_void,
) -> c_int {
    let Some(f) = f else {
        return libc::EINVAL;
    };
    if !bgr_server_is_pooled(f) {
        return libc::pthread_create(t, a, f, arg);
    }
    if bgr_server_is_wait(f) && bgr_server_wait_done(arg) {
        f(arg);
        return 0;
    }
    let mut p = POOL.lock().unwrap();
    if p.q.len() >= POOL_QUEUE {
        // that many waits at once: one more thread of its own
        drop(p);
        return libc::pthread_create(t, a, f, arg);
    }
    p.q.push_back((f, arg as usize));
    // every wait may last: one idle thread per queued wait, or a new one (with server.c's attributes)
    if p.idle >= p.q.len() {
        POOL_CV.notify_one();
    } else if libc::pthread_create(t, a, pool_worker, std::ptr::null_mut()) == 0 {
        p.threads += 1;
    } else if p.threads == 0 {
        // nobody would take it: server.c runs it in place, as when it cannot make a thread
        p.q.pop_back();
        return libc::EAGAIN;
    }
    0
}

/// xnu_m2v.h's xm2v_texture_display_register: in this process it is not a bridge call but the registration of the
/// texture's image with the supervisor (crate::display::serving::display_register).
///
/// # Safety
/// `tex` is a texture server.c holds.
#[no_mangle]
pub unsafe extern "C" fn xm2v_texture_display_register(
    tex: *mut Xm2vTexture,
    surface_id: u32,
    seed: u64,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
) -> bool {
    crate::display::serving::display_register(tex, surface_id, seed, width, height, pixel_format, bytes_per_row)
}

/// xnu_m2v.h's xm2v_texture_display2_frame (crate::display::serving::display2_frame).
///
/// # Safety
/// `tex` is a texture server.c holds.
#[no_mangle]
pub unsafe extern "C" fn xm2v_texture_display2_frame(
    tex: *const Xm2vTexture,
    surface_id: u32,
    seed: u64,
    time: u64,
) -> bool {
    let _ = tex;
    crate::display::serving::display2_frame(surface_id, seed, time)
}

/// server.c's XR_DISPLAY_ACQUIRE: the fused display readback's image (crate::display::serving::acquire).
///
/// # Safety
/// `tex` is a texture server.c holds; `out` and `owner` are writable.
#[no_mangle]
pub unsafe extern "C" fn gpud_display_acquire(
    tex: *mut Xm2vTexture,
    surface_id: u32,
    seed: u64,
    width: u32,
    height: u32,
    pixel_format: u32,
    bytes_per_row: u32,
    out: *mut *mut u8,
    owner: *mut *mut c_void,
) -> bool {
    *owner = std::ptr::null_mut();
    crate::display::serving::acquire(tex, surface_id, seed, width, height, pixel_format, bytes_per_row, out)
}

/// server.c's XR_DISPLAY_RELEASE.
///
/// # Safety
/// `pixels` and `len` are what gpud_display_acquire handed out.
#[no_mangle]
pub unsafe extern "C" fn gpud_display_release(owner: *mut c_void, pixels: *mut u8, len: u64) {
    let _ = owner;
    crate::display::serving::release(pixels, len);
}

/// server.c's XR_DISPLAY_UPLOAD: the uploaded pixels as the display image (crate::display::serving::upload).
///
/// # Safety
/// `tex` is a texture server.c holds; `packed` holds rowlen * height bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_display_upload(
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
    crate::display::serving::upload(
        tex,
        packed,
        rowlen,
        surface_id,
        seed,
        width,
        height,
        pixel_format,
        bytes_per_row,
    )
}
