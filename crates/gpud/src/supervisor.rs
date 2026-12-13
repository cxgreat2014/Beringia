// SPDX-License-Identifier: GPL-2.0-or-later
//! The supervisor: it takes the device's records. For each OPEN of a Metal ring it hands the ring to the warm process
//! or forks a serving process ([`crate::serving`]); a CLOSE ends that process (SIGTERM, SIGKILL after 500 ms: its
//! objects go with it), and once it is gone the supervisor confirms (BERINGIA_GPU_IOC_CLOSED). A process that dies by
//! itself (a driver crash, a broken ring) leaves its ring marked DEAD and the guest rung; the confirmation then waits
//! for the guest's CLOSE. The serving processes die with the supervisor (PR_SET_PDEATHSIG), and the device's release
//! marks every ring DEAD. SIGTERM or SIGINT end the serving processes first, so that nothing of the daemon holds the
//! device once it is gone and a new daemon can start at once.
//!
//! The warm process: forked before a ring comes, it opens its Vulkan device (the costly part of a ring's start) and
//! waits; the next Metal OPEN is handed to it with the ring's descriptors. The first daemon's first warm process also
//! makes again the D3D12 pipeline states a journal holds from the boots before (DZN_PSO_JOURNAL, DZN_PSO_PREWARM,
//! patches/mesa-dzn/0002): that ring is WindowServer's, and those compiles were 1.75-2.0 s of its first frames.
//! BERINGIA_GPUD_WARM=0 turns warm processes off, BERINGIA_GPUD_PIPELINES=0 the journal.
use crate::device::{Device, Rec, MAX_RINGS, RING_FDS};
use crate::hooks;
use crate::loopdev::{recv_fds, send_fds};
use crate::ring::HDR_PAGE;
use crate::ringio::spin_ns_from_env;
use crate::serving::{self, Config};
use beringia_abi::{
    beringia_gpu_ring_hdr, BERINGIA_GPU_DEAD, BERINGIA_GPU_OPEN_CAPTURE, BERINGIA_GPU_OPEN_DISPLAY,
    BERINGIA_GPU_OPEN_STATE,
};
use beringia_wire::{
    beringia_gpu_rec_type_BERINGIA_GPU_REC_CLOSE as REC_CLOSE, beringia_gpu_rec_type_BERINGIA_GPU_REC_OPEN as REC_OPEN,
};
use std::ffi::c_char;
use std::io;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

extern "C" {
    fn bgr_server_bridge_device_open(
        loader: *const c_char,
        icd: *const c_char,
        cache: *const c_char,
    ) -> *mut std::ffi::c_void;
}

#[derive(Clone, Copy, Default)]
struct Kid {
    pid: libc::pid_t,
    closing: bool, // the guest closed it: the process is being ended
    kill_at: u64,  // then SIGKILL at this time (ms)
}

#[derive(Default)]
struct Warm {
    pid: libc::pid_t, // the warm process, or 0
    ctl: RawFd,       // the supervisor's end of its socket, or -1
    failures: u32,    // warm processes that died before a ring
    off: bool,
    started: u32,
}

/// The warm process's message: the ring, its size and how many descriptors came with it.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct WarmMsg {
    id: u32,
    ring_size: u32,
    nfds: u32,
}

pub struct Supervisor {
    dev: Device,
    cfg: Config,
    kids: [Kid; MAX_RINGS],
    warm: Warm,
    sfd: RawFd,
    me: libc::pid_t,
    t0: Instant,
}

fn errstr(e: i32) -> String {
    io::Error::from_raw_os_error(e).to_string()
}

fn last() -> String {
    io::Error::last_os_error().to_string()
}

impl Supervisor {
    fn now_ms(&self) -> u64 {
        self.t0.elapsed().as_millis() as u64
    }

    /// The process of a ring died by itself: the ring is DEAD (unless the guest is closing it already) and the guest
    /// is told. A display ring is never rung: `ring_guest` false, and the guest learns of the state from the header.
    fn mark_dead(&mut self, id: u32, ring_guest: bool) {
        if let Some(p) = self.dev.map(id, HDR_PAGE as usize) {
            // SAFETY: the header page just mapped; unmapped after the exchange
            unsafe {
                let h = p as *mut beringia_gpu_ring_hdr;
                let state = &*(std::ptr::addr_of_mut!((*h).state) as *const AtomicU32);
                let _ = state.compare_exchange(
                    BERINGIA_GPU_OPEN_STATE,
                    BERINGIA_GPU_DEAD,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
                libc::munmap(p as *mut libc::c_void, HDR_PAGE as usize);
            }
        }
        if ring_guest {
            self.dev.kick(id);
        }
    }

    fn confirm_close(&mut self, id: u32) {
        if self.dev.closed(id) != 0 {
            eprintln!("beringia-gpud: ring {id}: confirming the close: {}", last());
        } else {
            eprintln!("beringia-gpud: ring {id} closed");
        }
    }

    fn kill_and_wait(pid: libc::pid_t) {
        // SAFETY: a child of this process
        unsafe {
            libc::kill(pid, libc::SIGKILL);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
    }

    /// What a forked serving process drops of the supervisor's (its signalfd; the display and capture rings join this
    /// with tasks 2.5 and 2.6).
    fn serving_child_cleanup(&self) {
        // SAFETY: the supervisor's signalfd, not the child's to keep
        unsafe { libc::close(self.sfd) };
    }

    fn warm_pipelines(&self) {
        std::env::remove_var("DZN_PSO_PREWARM");
        std::env::remove_var("DZN_PSO_JOURNAL");
        let off = std::env::var("BERINGIA_GPUD_PIPELINES")
            .ok()
            .map(|v| v.trim().parse::<i64>().unwrap_or(0) == 0);
        let Some(cache) = self.cfg.cache.as_ref() else { return };
        if off == Some(true) {
            return;
        }
        std::env::set_var(
            "DZN_PSO_JOURNAL",
            format!("{}.d3d12-pipelines", cache.to_string_lossy()),
        );
        std::env::set_var("DZN_PSO_PREWARM", "1");
    }

    fn warm_start(&mut self) {
        if self.warm.off || self.warm.pid != 0 {
            return;
        }
        let first = self.warm.started == 0;
        self.warm.started += 1;
        let mut sv = [0; 2];
        // SAFETY: socketpair into sv
        if unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                0,
                sv.as_mut_ptr(),
            )
        } != 0
        {
            eprintln!("beringia-gpud: no warm process: {}", last());
            self.warm.off = true;
            return;
        }
        // SAFETY: the supervisor is single-threaded when it forks
        let p = unsafe { libc::fork() };
        if p == 0 {
            // SAFETY: plain system calls in the child
            unsafe {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                if libc::getppid() != self.me {
                    libc::_exit(0);
                }
                libc::close(sv[0]);
            }
            self.serving_child_cleanup();
            self.dev.spare();
            if first {
                self.warm_pipelines();
            } else {
                std::env::remove_var("DZN_PSO_PREWARM");
                std::env::remove_var("DZN_PSO_JOURNAL");
            }
            let cache = self.cfg.cache.as_ref().map(|c| c.as_ptr()).unwrap_or(std::ptr::null());
            // SAFETY: the bridge's device_open with this daemon's loader, ICD and cache
            let d = unsafe { bgr_server_bridge_device_open(self.cfg.loader.as_ptr(), self.cfg.icd.as_ptr(), cache) };
            hooks::set_warm_device(d as *mut hooks::Xm2vDevice);
            let mut m = WarmMsg::default();
            // SAFETY: WarmMsg's bytes (three integers)
            let buf = unsafe {
                std::slice::from_raw_parts_mut(&mut m as *mut WarmMsg as *mut u8, std::mem::size_of::<WarmMsg>())
            };
            let r = loop {
                match recv_fds(sv[1], buf, RING_FDS, 0) {
                    Err(e) if e.raw_os_error() == Some(libc::EINTR) => continue,
                    r => break r,
                }
            };
            let Ok((n, fds)) = r else {
                // SAFETY: the supervisor ended, or let this process go
                unsafe { libc::_exit(0) }
            };
            if n != std::mem::size_of::<WarmMsg>() {
                // SAFETY: as above
                unsafe { libc::_exit(0) }
            }
            if m.nfds == 0 || m.nfds as usize > RING_FDS || fds.len() != m.nfds as usize {
                // SAFETY: a message this process cannot use
                unsafe { libc::_exit(1) }
            }
            // SAFETY: its end of the socket, no longer needed
            unsafe { libc::close(sv[1]) };
            self.dev.ring_adopt(m.id, &fds);
            serving::serve_ring(&mut self.dev, self.me, m.id, m.ring_size, &self.cfg);
        }
        // SAFETY: the child's end, not the supervisor's to keep
        unsafe { libc::close(sv[1]) };
        if p < 0 {
            eprintln!("beringia-gpud: no warm process: fork: {}", last());
            // SAFETY: closing the unused end
            unsafe { libc::close(sv[0]) };
            self.warm.off = true;
            return;
        }
        self.warm.pid = p;
        self.warm.ctl = sv[0];
    }

    /// Ring `id` to the warm process: true when it has it (it is then the ring's serving process).
    fn warm_hand(&mut self, id: u32, ring_size: u32) -> bool {
        if self.warm.pid == 0 {
            return false;
        }
        let Some(fds) = self.dev.ring_fds(id) else { return false };
        let m = WarmMsg {
            id,
            ring_size,
            nfds: fds.len() as u32,
        };
        // SAFETY: WarmMsg's bytes
        let buf =
            unsafe { std::slice::from_raw_parts(&m as *const WarmMsg as *const u8, std::mem::size_of::<WarmMsg>()) };
        matches!(send_fds(self.warm.ctl, buf, &fds, libc::MSG_NOSIGNAL), Ok(n) if n == buf.len())
    }

    fn reap(&mut self) {
        loop {
            let mut st = 0;
            // SAFETY: reaping children
            let p = unsafe { libc::waitpid(-1, &mut st, libc::WNOHANG) };
            if p <= 0 {
                return;
            }
            let (signaled, code) = if libc::WIFSIGNALED(st) {
                (true, libc::WTERMSIG(st))
            } else {
                (false, libc::WEXITSTATUS(st))
            };
            if self.warm.pid != 0 && p == self.warm.pid {
                // died before a ring: forked again by the loop, three times
                self.warm.pid = 0;
                // SAFETY: the supervisor's end of the dead process's socket
                unsafe { libc::close(self.warm.ctl) };
                self.warm.ctl = -1;
                self.warm.failures += 1;
                if self.warm.failures >= 3 {
                    self.warm.off = true;
                }
                eprintln!(
                    "beringia-gpud: the warm process {p} ended before a ring ({} {code}){}",
                    if signaled { "signal" } else { "status" },
                    if self.warm.off {
                        "; serving processes are forked per ring from now on"
                    } else {
                        ""
                    }
                );
                continue;
            }
            let Some(id) = self.kids.iter().position(|k| k.pid == p) else {
                continue;
            };
            self.kids[id].pid = 0;
            if self.kids[id].closing {
                self.kids[id].closing = false;
                self.confirm_close(id as u32);
                continue;
            }
            if signaled {
                eprintln!("beringia-gpud: ring {id}: process {p} died of signal {code}; the ring is dead");
            } else {
                eprintln!("beringia-gpud: ring {id}: process {p} exited ({code}); the ring is dead");
            }
            self.mark_dead(id as u32, true);
        }
    }

    fn on_record(&mut self, rec: &Rec) {
        let id = rec.id;
        let i = id as usize;
        if i >= MAX_RINGS {
            return;
        }
        if rec.type_ == REC_OPEN {
            if rec.flags & (BERINGIA_GPU_OPEN_DISPLAY | BERINGIA_GPU_OPEN_CAPTURE) != 0 {
                let what = if rec.flags & BERINGIA_GPU_OPEN_CAPTURE != 0 {
                    "capture"
                } else {
                    "display"
                };
                eprintln!("beringia-gpud: ring {id}: a {what} ring, not served by this build yet (migration step 2)");
                self.mark_dead(id, rec.flags & BERINGIA_GPU_OPEN_CAPTURE != 0);
                return;
            }
            if self.kids[i].pid != 0 {
                // the host does not reuse an id while it is mapped: an older process is still going
                eprintln!(
                    "beringia-gpud: ring {id} opened again while process {} serves it",
                    self.kids[i].pid
                );
                Self::kill_and_wait(self.kids[i].pid);
                self.kids[i].pid = 0;
            }
            if self.dev.bell(id).is_none() {
                // made before the fork, so that the process inherits it
                eprintln!("beringia-gpud: ring {id}: no doorbell: {}", last());
                self.mark_dead(id, true);
                return;
            }
            let mut warmed = false;
            let p = if self.warm_hand(id, rec.ring_size) {
                // the warm process serves it: its device is open already
                warmed = true;
                let p = self.warm.pid;
                self.warm.pid = 0;
                // SAFETY: the supervisor's end of the warm process's socket, no longer needed
                unsafe { libc::close(self.warm.ctl) };
                self.warm.ctl = -1;
                p
            } else {
                // SAFETY: the supervisor is single-threaded when it forks
                let p = unsafe { libc::fork() };
                if p == 0 {
                    self.serving_child_cleanup();
                    serving::serve_ring(&mut self.dev, self.me, id, rec.ring_size, &self.cfg);
                }
                p
            };
            if p < 0 {
                eprintln!("beringia-gpud: ring {id}: fork: {}", last());
                self.mark_dead(id, true);
                return;
            }
            self.kids[i] = Kid {
                pid: p,
                closing: false,
                kill_at: 0,
            };
            eprintln!(
                "beringia-gpud: ring {id} ({} bytes): process {p}{}",
                rec.ring_size,
                if warmed { " (warm)" } else { "" }
            );
            self.warm_start(); // the next ring's
        } else if rec.type_ == REC_CLOSE {
            if self.kids[i].pid == 0 {
                // its process is gone already
                self.confirm_close(id);
            } else if !self.kids[i].closing {
                self.kids[i].closing = true;
                self.kids[i].kill_at = self.now_ms() + 500;
                // SAFETY: a child of this process
                unsafe { libc::kill(self.kids[i].pid, libc::SIGTERM) };
            }
        }
        // KICK: only for a ring without an eventfd, which this daemon never leaves
    }

    /// SIGTERM or SIGINT: the serving processes end first and are reaped.
    fn shutdown(&mut self) -> i32 {
        if self.warm.pid != 0 {
            Self::kill_and_wait(self.warm.pid);
            self.warm.pid = 0;
        }
        let mut n = 0;
        for k in self.kids.iter_mut() {
            if k.pid != 0 {
                Self::kill_and_wait(k.pid);
                k.pid = 0;
                n += 1;
            }
        }
        eprintln!("beringia-gpud: stopped ({n} serving processes, 0 supervisor-served rings ended)");
        0
    }

    fn run(&mut self) -> i32 {
        loop {
            loop {
                match self.dev.next_record() {
                    Ok(Some(rec)) => self.on_record(&rec),
                    Ok(None) => break,
                    Err(e) => {
                        eprintln!("beringia-gpud: the device failed: {}", errstr(e));
                        return 1; // the serving processes die with this one
                    }
                }
            }
            loop {
                let mut si: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
                // SAFETY: one siginfo from the signalfd
                let n = unsafe {
                    libc::read(
                        self.sfd,
                        &mut si as *mut _ as *mut libc::c_void,
                        std::mem::size_of::<libc::signalfd_siginfo>(),
                    )
                };
                if n != std::mem::size_of::<libc::signalfd_siginfo>() as isize {
                    break;
                }
                if si.ssi_signo != libc::SIGCHLD as u32 {
                    return self.shutdown();
                }
            }
            self.reap();
            self.warm_start(); // one that ended before a ring
            let now = self.now_ms();
            let mut timeout: i64 = -1;
            for k in self.kids.iter_mut() {
                if k.pid == 0 || !k.closing {
                    continue;
                }
                if now >= k.kill_at {
                    // SAFETY: a child of this process
                    unsafe { libc::kill(k.pid, libc::SIGKILL) };
                    k.kill_at = now + 1000;
                }
                let left = (k.kill_at - now) as i64;
                if timeout < 0 || left < timeout {
                    timeout = left;
                }
            }
            let mut pf = [
                libc::pollfd {
                    fd: self.dev.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.sfd,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: poll over pf
            unsafe { libc::poll(pf.as_mut_ptr(), 2, timeout as i32) };
        }
    }
}

/// The supervisor of the rings of device `spec`: returns the exit status.
pub fn supervise(spec: &str, cfg: Config) -> i32 {
    // SAFETY: plain system calls
    unsafe {
        if libc::getuid() == 0 || libc::geteuid() == 0 {
            eprintln!("beringia-gpud: warning: running as root; it needs no privilege");
        }
    }
    let dev = match Device::open(spec) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("beringia-gpud: {e}");
            return 1;
        }
    };
    // SAFETY: the supervisor's signals: SIGCHLD, SIGTERM and SIGINT through a signalfd, SIGPIPE ignored
    let sfd = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGCHLD);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK)
    };
    eprintln!(
        "beringia-gpud: rings of {spec}, {}, spin {} us",
        cfg.icd.to_string_lossy(),
        spin_ns_from_env() / 1000
    );
    let warm_off = std::env::var("BERINGIA_GPUD_WARM")
        .map(|v| v.trim().parse::<i64>().unwrap_or(0) == 0)
        .unwrap_or(false);
    let mut s = Supervisor {
        dev,
        cfg,
        kids: [Kid::default(); MAX_RINGS],
        warm: Warm {
            ctl: -1,
            off: warm_off,
            ..Default::default()
        },
        sfd,
        // SAFETY: getpid
        me: unsafe { libc::getpid() },
        t0: Instant::now(),
    };
    s.warm_start();
    s.run()
}
