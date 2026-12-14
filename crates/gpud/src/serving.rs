// SPDX-License-Identifier: GPL-2.0-or-later
//! A process serving one ring: forked by the supervisor for each OPEN (or the warm process, handed its ring), it maps
//! the ring, opens one Vulkan device and runs xnulinux's serving loop (server.c's serve()) on it, with the eventfd the
//! guest's doorbell rings. It ends when the ring is closed or dead (server.c exits), on SIGTERM from the supervisor (a
//! CLOSE; its counters first), or with the supervisor (PR_SET_PDEATHSIG).
use crate::device::Device;
use crate::hooks;
use crate::ringio::{RingIo, Side};
use std::ffi::{c_char, c_int, CString};
use std::os::fd::RawFd;

extern "C" {
    fn bgr_server_config(loader: *const c_char, icd: *const c_char, cache: *const c_char, stats: bool);
    fn bgr_server_serve(fd: c_int);
}

/// What server.c's main would have set from its command line and XM2V_STATS.
pub struct Config {
    pub loader: CString,
    pub icd: CString,
    pub cache: Option<CString>,
    pub stats: bool,
}

fn pid() -> u32 {
    std::process::id()
}

/// SIGTERM is taken by a thread of its own, not by a handler: the counters are formatted and written there, then the
/// process ends. The signal is blocked before any other thread exists, so every thread inherits that.
fn take_sigterm_on_a_thread(io: &'static RingIo) {
    // SAFETY: signal masks of this (still single-threaded, after fork) process
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::sigdelset(&mut all, libc::SIGTERM);
        libc::sigprocmask(libc::SIG_UNBLOCK, &all, std::ptr::null_mut());
        let mut term: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut term);
        libc::sigaddset(&mut term, libc::SIGTERM);
        libc::sigprocmask(libc::SIG_BLOCK, &term, std::ptr::null_mut());
        libc::signal(libc::SIGBUS, libc::SIG_DFL); // the supervisor's handler is for its own rings
    }
    std::thread::spawn(move || {
        // SAFETY: waiting for the blocked SIGTERM
        unsafe {
            let mut term: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut term);
            libc::sigaddset(&mut term, libc::SIGTERM);
            let mut sig = 0;
            while libc::sigwait(&term, &mut sig) != 0 {}
        }
        eprintln!("[{}] closed: {}", pid(), io.stats());
        crate::trace::flush();
        // SAFETY: ending the process now, as the C gpud's handler did
        unsafe { libc::_exit(0) }
    });
}

/// In the process forked to serve ring `id` (`ring_size` bytes), with its end of the ring's image channel (or -1):
/// never returns.
pub fn serve_ring(
    dev: &mut Device,
    supervisor: libc::pid_t,
    id: u32,
    ring_size: u32,
    image_fd: RawFd,
    cfg: &Config,
) -> ! {
    // SAFETY: plain system calls
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        if libc::getppid() != supervisor {
            libc::_exit(0); // it died before the line above
        }
    }
    dev.child(id);
    crate::display::serving::set_channel(id, image_fd);
    let base = dev.map(id, ring_size as usize);
    let bell = dev.bell(id);
    let io = match (base, bell) {
        // SAFETY: base maps ring_size bytes of the ring for the life of this process; bell stays open
        (Some(base), Some(bell)) => unsafe {
            RingIo::new(base, ring_size as u64, Side::Host, bell, None, dev.kicker(id))
        },
        _ => None,
    };
    let Some(io) = io else {
        let why = if base.is_none() {
            "cannot map it"
        } else if bell.is_none() {
            "no doorbell"
        } else {
            "not a version 1 ring of a size T1 allows"
        };
        eprintln!("[{}] ring {id}: {why}", pid());
        // SAFETY: the supervisor marks it DEAD
        unsafe { libc::_exit(1) }
    };
    let io: &'static RingIo = Box::leak(Box::new(io));
    hooks::set_ring(io);
    crate::trace::begin(id as i32);
    take_sigterm_on_a_thread(io);
    if cfg.stats {
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            eprintln!("[{}] {}", pid(), io.stats());
            for line in crate::metrics::report() {
                eprintln!("[{}] {line}", pid());
            }
        });
    }
    let cache = cfg.cache.as_ref().map(|c| c.as_ptr()).unwrap_or(std::ptr::null());
    // SAFETY: the strings live as long as cfg, which outlives serve (it never returns before _exit)
    unsafe {
        bgr_server_config(cfg.loader.as_ptr(), cfg.icd.as_ptr(), cache, cfg.stats);
        bgr_server_serve(-1); // server.c; it ends the process when the ring is closed or dead
        crate::trace::flush();
        libc::_exit(0)
    }
}
