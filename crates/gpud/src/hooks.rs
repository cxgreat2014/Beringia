// SPDX-License-Identifier: GPL-2.0-or-later
//! What xnulinux's server.c calls in beringia-gpud. crates/gpud/c/server_glue.c compiles server.c with these names in
//! place of its own (its socket reads and writes, its threads); `cargo xtask bindings` writes their C declarations to
//! crates/gpud/c/hooks.h from this file, so the two cannot drift apart.
//!
//! In TCP mode they are the calls they stand for. The serving process of a ring reads and writes the ring instead
//! (`ringio`), and threads go to a pool that stays (the C gpud's gpud_spawn).
use libc::{c_int, c_void, pthread_attr_t, pthread_t, size_t, ssize_t};

/// server.c's `recv`.
///
/// # Safety
/// As recv(2): `p` holds `n` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_recv(s: c_int, p: *mut c_void, n: size_t, flags: c_int) -> ssize_t {
    libc::recv(s, p, n, flags)
}

/// server.c's `send`.
///
/// # Safety
/// As send(2): `p` holds `n` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn gpud_send(s: c_int, p: *const c_void, n: size_t, flags: c_int) -> ssize_t {
    libc::send(s, p, n, flags)
}

/// server.c's `pthread_create`.
///
/// # Safety
/// As pthread_create(3).
#[no_mangle]
pub unsafe extern "C" fn gpud_spawn(
    t: *mut pthread_t,
    a: *const pthread_attr_t,
    f: Option<extern "C" fn(*mut c_void) -> *mut c_void>,
    arg: *mut c_void,
) -> c_int {
    match f {
        Some(f) => libc::pthread_create(t, a, f, arg),
        None => libc::EINVAL,
    }
}
