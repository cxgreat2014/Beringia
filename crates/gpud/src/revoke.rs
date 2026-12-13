// SPDX-License-Identifier: GPL-2.0-or-later
//! A ring the supervisor serves itself (display, capture) can be taken back before its CLOSE is read: bh_gpu_reset
//! (native/linux/host/gpu.c) zaps the mappings, and the supervisor's next access faults with SIGBUS. The handler puts
//! anonymous pages where the ring was mapped, so that the access completes on memory nobody shares, and marks the ring
//! revoked; the loop then neither drains nor waits on it, and unmaps it once it has read the CLOSE that came with the
//! revocation. A fault outside these rings is not the host's revocation: the default action, as before.
use crate::device::MAX_RINGS;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Slot {
    base: AtomicUsize,
    size: AtomicUsize,
    revoked: AtomicBool,
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: Slot = Slot {
    base: AtomicUsize::new(0),
    size: AtomicUsize::new(0),
    revoked: AtomicBool::new(false),
};
static RINGS: [Slot; MAX_RINGS] = [EMPTY; MAX_RINGS];

/// Ring `id`'s mapping is the supervisor's own from now on.
pub fn watch(id: u32, base: *mut u8, size: u64) {
    let s = &RINGS[id as usize];
    s.revoked.store(false, Ordering::SeqCst);
    s.size.store(size as usize, Ordering::SeqCst);
    s.base.store(base as usize, Ordering::SeqCst);
}

/// Ring `id` is about to be unmapped: true when the host had taken it back first.
pub fn forget(id: u32) -> bool {
    let s = &RINGS[id as usize];
    s.base.store(0, Ordering::SeqCst);
    s.size.store(0, Ordering::SeqCst);
    s.revoked.swap(false, Ordering::SeqCst)
}

pub fn revoked(id: u32) -> bool {
    RINGS[id as usize].revoked.load(Ordering::SeqCst)
}

extern "C" fn on_sigbus(sig: libc::c_int, si: *mut libc::siginfo_t, _ctx: *mut libc::c_void) {
    // SAFETY: the kernel's siginfo for this SIGBUS
    let a = unsafe { (*si).si_addr() } as usize;
    for s in RINGS.iter() {
        let base = s.base.load(Ordering::SeqCst);
        let size = s.size.load(Ordering::SeqCst);
        if base == 0 || a.wrapping_sub(base) >= size {
            continue;
        }
        // mmap is a plain system call here (not on POSIX's async-signal-safe list, but it takes no lock of libc's)
        // SAFETY: replacing this ring's own mapping with anonymous pages of the same size
        let p = unsafe {
            libc::mmap(
                base as *mut libc::c_void,
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            break;
        }
        s.revoked.store(true, Ordering::SeqCst);
        return;
    }
    // SAFETY: the default action: the access faults again and the process ends with SIGBUS
    unsafe { libc::signal(sig, libc::SIG_DFL) };
}

/// The supervisor's SIGBUS handler.
pub fn install() {
    // SAFETY: a sigaction with SA_SIGINFO for SIGBUS
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_sigbus as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGBUS, &sa, std::ptr::null_mut());
    }
}
