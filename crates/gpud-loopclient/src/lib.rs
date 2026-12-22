// SPDX-License-Identifier: GPL-2.0-or-later
//! libxnu_m2v_ring.a: xnulinux's client.c (the stand-in libxnu_m2v that sends every call of xnu_m2v.h to the renderer)
//! on the guest's side of a stage 1 ring, for the loopback tests on Linux. c/client_glue.c compiles client.c with these
//! functions in place of its connect, send and recv (c/hooks.h, made from this file by `cargo xtask bindings`):
//!
//! - XM2V_RING=PATH: the ring on beringia-gpud's loopback device at PATH (beringia_gpud::loopdev::open_loop). client.c
//!   still wants XM2V_REMOTE=host:port to get as far as its connect(), which is this file's; the address is not used.
//! - XM2V_RING=dev:PATH: the ring on the test module's stand-in for the guest's end (beringia_gpud::loopdev::open_dev).
//! - XM2V_RING_DATA: data_size in bytes (default 1 MiB; T1: a power of two, 64 KiB to 4 MiB), as strtoull(e, 0, 0).
//! - Without XM2V_RING it is client.c over TCP (XM2V_REMOTE), as xnulinux's libxnu_m2v_remote.
use beringia_gpud::loopdev::{open_dev, open_loop, ClientRing};
use libc::{c_char, c_int, c_void, size_t, sockaddr, socklen_t, ssize_t};
use std::sync::{Arc, RwLock};

static RING: RwLock<Option<Arc<ClientRing>>> = RwLock::new(None);

fn current_ring() -> Option<Arc<ClientRing>> {
    RING.read().ok().and_then(|g| g.clone())
}

fn set_errno(e: i32) {
    // SAFETY: this thread's errno
    unsafe { *libc::__errno_location() = e };
}

/// strtoull(e, 0, 0): decimal, 0x hexadecimal or 0 octal; 0 for what is not a number.
fn strtoull0(e: &str) -> u64 {
    let e = e.trim_start();
    let (digits, radix) = if let Some(h) = e.strip_prefix("0x").or_else(|| e.strip_prefix("0X")) {
        (h, 16)
    } else if e.len() > 1 && e.starts_with('0') {
        (&e[1..], 8)
    } else {
        (e, 10)
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    u64::from_str_radix(&digits[..end], radix).unwrap_or(0)
}

fn data_size() -> u64 {
    match std::env::var("XM2V_RING_DATA") {
        Ok(e) if !e.is_empty() => strtoull0(&e),
        _ => 1 << 20,
    }
}

/// client.c's `connect`: with XM2V_RING, the ring instead of the socket.
///
/// # Safety
/// As connect(2).
#[no_mangle]
pub unsafe extern "C" fn lc_connect(fd: c_int, a: *const sockaddr, l: socklen_t) -> c_int {
    let Ok(path) = std::env::var("XM2V_RING") else {
        return libc::connect(fd, a, l);
    };
    let r = match path.strip_prefix("dev:") {
        Some(dev) => open_dev(dev, data_size(), 0),
        None => open_loop(&path, data_size(), 0),
    };
    match r {
        Ok(ring) => {
            if let Ok(mut g) = RING.write() {
                *g = Some(Arc::new(ring));
            }
            0
        }
        Err(e) => {
            set_errno(e.raw_os_error().unwrap_or(libc::EPROTO));
            -1
        }
    }
}

/// client.c's `send`: the ring's write once there is one.
///
/// # Safety
/// As send(2): `p` holds `n` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn lc_send(fd: c_int, p: *const c_void, n: size_t, flags: c_int) -> ssize_t {
    let Some(ring) = current_ring() else {
        return libc::send(fd, p, n, flags);
    };
    match ring.io.write(std::slice::from_raw_parts(p as *const u8, n)) {
        Ok(k) => k as ssize_t,
        Err(e) => {
            set_errno(e.raw_os_error().unwrap_or(libc::EPIPE));
            -1
        }
    }
}

/// client.c's `recv`: the ring's read once there is one; 0 with ECONNRESET (what client.c prints) once the ring is
/// closed or dead.
///
/// # Safety
/// As recv(2): `p` holds `n` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn lc_recv(fd: c_int, p: *mut c_void, n: size_t, flags: c_int) -> ssize_t {
    let Some(ring) = current_ring() else {
        return libc::recv(fd, p, n, flags);
    };
    let k = ring.io.read(std::slice::from_raw_parts_mut(p as *mut u8, n));
    if k == 0 {
        set_errno(libc::ECONNRESET);
    }
    k as ssize_t
}

/// The guest side's ring counters, for tests (test/bench.c prints them): the length written (at most `size` - 1
/// bytes and a NUL), 0 when no ring is in use.
///
/// # Safety
/// `buf` holds `size` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn xm2v_ring_stats(buf: *mut c_char, size: size_t) -> c_int {
    let Some(ring) = current_ring() else {
        return 0;
    };
    if size == 0 {
        return 0;
    }
    let s = ring.io.stats();
    let k = s.len().min(size - 1);
    std::ptr::copy_nonoverlapping(s.as_ptr(), buf as *mut u8, k);
    *buf.add(k) = 0;
    s.len() as c_int
}

#[cfg(test)]
mod tests {
    use super::strtoull0;

    #[test]
    fn ring_data_as_strtoull_reads_it() {
        assert_eq!(strtoull0("65536"), 65536);
        assert_eq!(strtoull0("0x10000"), 65536);
        assert_eq!(strtoull0("0200000"), 65536);
        assert_eq!(strtoull0("4194304x"), 4194304);
        assert_eq!(strtoull0("x"), 0);
    }
}
