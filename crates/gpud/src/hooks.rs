// SPDX-License-Identifier: GPL-2.0-or-later
//! What xnulinux's server.c calls in beringia-gpud. crates/gpud/c/server_glue.c compiles server.c with these names in
//! place of its own (its socket reads and writes, its threads, its device_open); `cargo xtask bindings` writes their C
//! declarations to crates/gpud/c/hooks.h from this file, so the two cannot drift apart.
//!
//! In TCP mode the reads and writes are the socket calls. The serving process of a ring reads and writes the ring
//! instead ([`set_ring`]), and its waits go to threads that stay (the pool below).
use crate::ringio::RingIo;
use libc::{c_char, c_int, c_void, pthread_attr_t, pthread_t, size_t, ssize_t};
#[cfg(feature = "server")]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
#[cfg(feature = "server")]
use std::sync::{Condvar, Mutex};

/// xnu_m2v.h's device (opaque here; hooks.h takes the type from xnu_m2v.h).
#[repr(C)]
pub struct Xm2vDevice {
    _private: [u8; 0],
}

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

#[cfg(feature = "server")]
extern "C" {
    fn bgr_server_is_wait(f: extern "C" fn(*mut c_void) -> *mut c_void) -> bool;
    fn bgr_server_wait_done(arg: *mut c_void) -> bool;
    fn bgr_server_bridge_device_open(loader: *const c_char, icd: *const c_char, cache: *const c_char) -> *mut c_void;
}

/// server.c's `recv`: the ring's read in a serving process (0 with ECONNRESET once the ring is closed or dead:
/// server.c then exits), else the socket's.
///
/// # Safety
/// As recv(2): `p` holds `n` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_recv(s: c_int, p: *mut c_void, n: size_t, flags: c_int) -> ssize_t {
    let Some(io) = ring() else {
        return libc::recv(s, p, n, flags);
    };
    let k = io.read(std::slice::from_raw_parts_mut(p as *mut u8, n));
    if k == 0 {
        *libc::__errno_location() = libc::ECONNRESET;
    }
    k as ssize_t
}

/// server.c's `send`: the ring's write in a serving process, else the socket's.
///
/// # Safety
/// As send(2): `p` holds `n` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_send(s: c_int, p: *const c_void, n: size_t, flags: c_int) -> ssize_t {
    let Some(io) = ring() else {
        return libc::send(s, p, n, flags);
    };
    match io.write(std::slice::from_raw_parts(p as *const u8, n)) {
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
    let d = WARM_DEVICE.swap(std::ptr::null_mut(), Ordering::AcqRel);
    if !d.is_null() {
        return d;
    }
    #[cfg(feature = "server")]
    {
        bgr_server_bridge_device_open(loader, icd, cache) as *mut Xm2vDevice
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (loader, icd, cache);
        std::ptr::null_mut()
    }
}

#[cfg(feature = "server")]
type ThreadFn = extern "C" fn(*mut c_void) -> *mut c_void;

/// The waits that stay: queued jobs (function and argument, the argument as an address), idle and started threads.
#[cfg(feature = "server")]
struct Pool {
    q: VecDeque<(ThreadFn, usize)>,
    idle: usize,
    threads: usize,
}

#[cfg(feature = "server")]
static POOL: Mutex<Pool> = Mutex::new(Pool {
    q: VecDeque::new(),
    idle: 0,
    threads: 0,
});
#[cfg(feature = "server")]
static POOL_CV: Condvar = Condvar::new();
#[cfg(feature = "server")]
const POOL_QUEUE: usize = 256;

#[cfg(feature = "server")]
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
    #[cfg(feature = "server")]
    {
        if !bgr_server_is_wait(f) {
            return libc::pthread_create(t, a, f, arg);
        }
        if bgr_server_wait_done(arg) {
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
    #[cfg(not(feature = "server"))]
    {
        libc::pthread_create(t, a, f, arg)
    }
}
