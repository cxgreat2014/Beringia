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
//!
//! The display ring ([`crate::display`]) is the supervisor's own: it maps it, drains it in this loop and answers each
//! PRESENT from the images the serving processes register over their rings' image channels (a SOCK_SEQPACKET
//! socketpair made before each Metal ring's fork: the supervisor keeps one end, the serving process the other; the warm
//! process gets its end with the ring's descriptors). The presented frames go to viewer link v2 as the desktop's
//! surface 0 (one socket per instance; BERINGIA_VIEWER_LINK2=0 turns it off): beringia-relay copies them on to the
//! Windows window, whose keyboard and pointer records come back the same way and are written to the instance's input
//! device. A ring the host takes back before its CLOSE is read faults with SIGBUS ([`crate::revoke`]). Every 10 s
//! while a display ring is open, its counts and budgets are logged.
//!
//! The capture ring ([`crate::capture`]) is the supervisor's own too: its frames are assembled here and handed to
//! viewer link v2 as window surfaces, whose ACKs free the registry's slots.
use crate::capture::surface::Registry;
use crate::capture::{self, CaptureRing, Out};
use crate::device::{Device, Rec, MAX_RINGS, RING_FDS};
use crate::display::images::{Ack, Reg, Table};
use crate::display::link2::{self, Link2Server};
use crate::display::{self, Ctx, DisplayRing, FbSource, GuestSurf};
use crate::hooks;
use crate::loopdev::{recv_fds, send_fds};
use crate::revoke;
use crate::ring::HDR_PAGE;
use crate::ringio::spin_ns_from_env;
use crate::serving::{self, Config};
use crate::vdec::VdecRing;
use beringia_abi::{
    beringia_gpu_ring_hdr, BERINGIA_GPU_DEAD, BERINGIA_GPU_OPEN_CAPTURE, BERINGIA_GPU_OPEN_DISPLAY,
    BERINGIA_GPU_OPEN_STATE, BERINGIA_GPU_OPEN_VDEC,
};
use beringia_wire::{
    beringia_gpu_rec_type_BERINGIA_GPU_REC_CLOSE as REC_CLOSE, beringia_gpu_rec_type_BERINGIA_GPU_REC_OPEN as REC_OPEN,
};
use std::io;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

#[derive(Clone, Copy)]
struct Kid {
    pid: libc::pid_t,
    closing: bool, // the guest closed it: the process is being ended
    kill_at: u64,  // then SIGKILL at this time (ms)
    img_fd: RawFd, // the supervisor's end of the ring's image channel, or -1
}

const NO_KID: Kid = Kid {
    pid: 0,
    closing: false,
    kill_at: 0,
    img_fd: -1,
};

const STATS_MS: u64 = 10_000;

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
    image_pub: RawFd, // the next serving process's end of its image channel, between the socketpair and the fork
    display: [bool; MAX_RINGS], // an OPEN named this id a display ring: its CLOSE is the supervisor's to confirm
    disp: Vec<Option<DisplayRing>>, // the display rings mapped and served here
    images: Table,
    fb: FbSource,
    guest: GuestSurf,
    dcfg: display::Config,
    instance: u32,
    stats_at: u64,
    cap: Vec<Option<CaptureRing>>, // the capture rings mapped and served here
    vdec: Vec<Option<VdecRing>>,   // paravirtualized VideoToolbox decode rings served on worker threads
    registry: Option<Registry>,    // made at the first capture ring
    link2: Option<Link2Server>,
    test_sink: bool,      // BERINGIA_CAPTURE_SINK
    capture_check: bool,  // BERINGIA_CAPTURE_CHECK
    captured: u64,        // frames published
    renderer_deaths: u64, // unexpected serving process exits (for reconnect diagnostics)
    link2_warned: bool,
    pdump: Option<crate::present_dump::PresentDump>, // BERINGIA_GPUD_PRESENT_DUMP
}

fn errstr(e: i32) -> String {
    io::Error::from_raw_os_error(e).to_string()
}

fn last() -> String {
    io::Error::last_os_error().to_string()
}

/// Display 2 marks whose image was not there (or no viewer link).
static DISPLAY2_MISSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Display 2's marks: all, and those from another serving process than the image channel's (dropped).
static DISPLAY2_MARKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DISPLAY2_OTHER_RING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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

    /// What a forked serving process drops of the supervisor's: its signalfd, display rings, image channels and viewer
    /// link v2.
    fn serving_child_cleanup(&mut self) {
        // SAFETY: the supervisor's signalfd, not the child's to keep
        unsafe { libc::close(self.sfd) };
        for d in self.disp.iter_mut() {
            drop(d.take()); // unmapped
        }
        for c in self.cap.iter_mut() {
            drop(c.take()); // unmapped, the registry and the relay untouched: they are the supervisor's
        }
        for k in self.kids.iter() {
            if k.img_fd >= 0 {
                // SAFETY: the supervisor's end of another ring's image channel
                unsafe { libc::close(k.img_fd) };
            }
        }
        if let Some(l) = self.link2.as_mut() {
            l.child();
        }
    }

    /// `f` with the capture registry and its sink.
    fn with_capture<R>(
        &mut self,
        f: impl FnOnce(&mut Registry, &mut Out, &mut Vec<Option<CaptureRing>>) -> R,
    ) -> Option<R> {
        let Supervisor {
            registry,
            link2,
            test_sink,
            capture_check,
            captured,
            link2_warned,
            cap,
            ..
        } = self;
        let reg = registry.as_mut()?;
        let mut out = Out {
            link2: link2.as_mut(),
            test_sink: *test_sink,
            check: *capture_check,
            published: captured,
            warned: link2_warned,
        };
        Some(f(reg, &mut out, cap))
    }

    fn capture_open(&mut self, id: u32, ring_size: u32) -> bool {
        self.capture_close(id);
        if self.registry.is_none() {
            self.registry = Some(Registry::default());
        }
        let Some(bell) = self.dev.bell(id) else {
            eprintln!("beringia-gpud: ring {id}: capture ring: no doorbell: {}", last());
            return false;
        };
        let Some(base) = self.dev.map(id, ring_size as usize) else {
            eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): capture ring: cannot map it");
            return false;
        };
        // SAFETY: base maps ring_size bytes of the ring, the CaptureRing's from here
        match unsafe { CaptureRing::attach(id, base, ring_size as u64, bell) } {
            Ok(c) => {
                revoke::watch(id, base, ring_size as u64);
                self.cap[id as usize] = Some(c);
                eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): capture ring open (served by this process, no Metal process)");
                true
            }
            Err(why) => {
                // SAFETY: the mapping just made
                unsafe { libc::munmap(base as *mut libc::c_void, ring_size as usize) };
                eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): capture ring: {why}");
                false
            }
        }
    }

    fn capture_close(&mut self, id: u32) {
        if self.cap[id as usize].is_none() {
            return;
        }
        self.with_capture(|reg, out, _| reg.ring_closed(id, out)); // its surfaces are not published again
        if revoke::forget(id) {
            eprintln!("beringia-gpud: ring {id}: capture ring revoked before its close was read");
        }
        let c = self.cap[id as usize].take().unwrap();
        if c.bad != 0 {
            eprintln!(
                "beringia-gpud: ring {id}: capture ring closed ({} malformed messages)",
                c.bad
            );
        } else {
            eprintln!("beringia-gpud: ring {id}: capture ring closed");
        }
    }

    fn vdec_open(&mut self, id: u32, ring_size: u32) -> bool {
        self.vdec_close(id);
        let Some(bell) = self.dev.bell(id) else {
            eprintln!("beringia-gpud: ring {id}: vdec ring: no doorbell: {}", last());
            return false;
        };
        let Some(base) = self.dev.map(id, ring_size as usize) else {
            eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): vdec ring: cannot map it");
            return false;
        };
        // SAFETY: base maps ring_size bytes of the ring; VdecRing owns the mapping from here
        match unsafe { VdecRing::open(id, base, ring_size as usize, bell, self.dev.fd()) } {
            Ok(v) => {
                self.vdec[id as usize] = Some(v);
                eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): vdec ring open (hardware video decode)");
                true
            }
            Err(why) => {
                // SAFETY: unmap the mapping just made
                unsafe { libc::munmap(base as *mut libc::c_void, ring_size as usize) };
                eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): vdec ring: {why}");
                false
            }
        }
    }

    fn vdec_close(&mut self, id: u32) {
        if let Some(v) = self.vdec[id as usize].take() {
            v.close();
            eprintln!("beringia-gpud: ring {id}: vdec ring closed");
        }
    }

    fn live_capture(&self, id: usize) -> bool {
        self.cap[id].is_some() && !revoke::revoked(id as u32)
    }

    fn capture_service(&mut self, id: usize) {
        if !self.live_capture(id) {
            return;
        }
        self.with_capture(|reg, out, cap| cap[id].as_mut().unwrap().drain(reg, out));
        if self.cap[id].as_ref().is_some_and(|c| c.broken()) {
            eprintln!("beringia-gpud: ring {id}: capture ring: the ring is dead");
            self.capture_close(id as u32);
            self.mark_dead(id as u32, false);
        }
    }

    /// The relay's HELLOs, ACKs (a window's freeing its registry slot, the desktop's its own), INPUTs and hangups,
    /// without waiting.
    fn link2_poll(&mut self) {
        let Supervisor { link2, registry, .. } = self;
        if let Some(l) = link2.as_mut() {
            l.poll(0, &mut |sid, frame, epoch| {
                if let Some(r) = registry.as_mut() {
                    r.ack(sid, frame, epoch);
                }
            });
        }
    }

    fn close_image_channel(&mut self, id: usize) {
        if self.kids[id].img_fd >= 0 {
            // SAFETY: the supervisor's end of the ring's image channel
            unsafe { libc::close(self.kids[id].img_fd) };
            self.kids[id].img_fd = -1;
        }
    }

    /// A display ring is no longer served here (its CLOSE, the host's revocation, a broken ring, shutdown).
    fn display_unmap(&mut self, id: u32) {
        if self.disp[id as usize].is_none() {
            return;
        }
        if revoke::forget(id) {
            // the SIGBUS handler put anonymous pages there; whichever comes first, its CLOSE or the loop
            eprintln!("beringia-gpud: ring {id}: display ring revoked before its close was read");
        }
        self.disp[id as usize] = None;
    }

    fn display_open(&mut self, id: u32, ring_size: u32) {
        self.display_unmap(id); // the host does not reuse an id while it is mapped; do not leak it if it does
        self.display[id as usize] = true;
        let Some(bell) = self.dev.bell(id) else {
            eprintln!("beringia-gpud: ring {id}: display ring: no doorbell: {}", last());
            self.mark_dead(id, false);
            return;
        };
        match DisplayRing::open(&self.dev, id, ring_size, bell) {
            Ok(d) => {
                let (base, size) = d.mapping();
                revoke::watch(id, base, size);
                self.disp[id as usize] = Some(d);
                eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): display ring served here");
            }
            Err(why) => {
                eprintln!("beringia-gpud: ring {id} ({ring_size} bytes): display ring: {why}");
                self.mark_dead(id, false);
            }
        }
    }

    /// `f` with display ring `id` and what the display rings share.
    fn with_display<R>(&mut self, id: usize, f: impl FnOnce(&mut DisplayRing, &mut Ctx) -> R) -> Option<R> {
        let Supervisor {
            disp,
            images,
            link2,
            fb,
            guest,
            dev,
            dcfg,
            instance,
            pdump,
            ..
        } = self;
        let d = disp[id].as_mut()?;
        let mut ctx = Ctx {
            images,
            link: link2.as_mut(),
            fb,
            guest,
            dev: Some(dev),
            instance: *instance,
            cfg: dcfg,
            dump: pdump.as_mut(),
        };
        Some(f(d, &mut ctx))
    }

    fn live_display(&self, id: usize) -> bool {
        self.disp[id].is_some() && !revoke::revoked(id as u32)
    }

    /// Takes what the guest produced on display ring `id` (never waiting for room to answer), resolves a held PRESENT
    /// (`got_reg`: a registration may have come), and kills a broken ring.
    fn display_service(&mut self, id: usize, got_reg: bool) {
        if !self.live_display(id) {
            return;
        }
        self.with_display(id, |d, ctx| {
            d.drain(ctx);
            // A registration this loop may complete the held PRESENT; the second pass applies the deadline even when
            // one came (the drop fault ignores only the registration pass).
            if d.has_pending() {
                if d.pending_resolve(ctx, got_reg) {
                    d.drain(ctx);
                }
                if d.has_pending() && d.pending_resolve(ctx, false) {
                    d.drain(ctx);
                }
            }
        });
        if self.disp[id].as_ref().is_some_and(|d| d.broken()) {
            eprintln!(
                "beringia-gpud: ring {id}: display ring: the other side's counter is out of range: the ring is dead"
            );
            self.display_unmap(id as u32);
            self.mark_dead(id as u32, false);
        }
    }

    fn ack_send(id: usize, fd: RawFd, ring: u32, sequence: u64, status: i32) {
        let ack = Ack { ring, status, sequence };
        // SAFETY: Ack's bytes
        let buf = unsafe { std::slice::from_raw_parts(&ack as *const Ack as *const u8, std::mem::size_of::<Ack>()) };
        if !matches!(send_fds(fd, buf, &[], libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT), Ok(n) if n == buf.len()) {
            eprintln!(
                "beringia-gpud: ring {id}: registration ACK seq={sequence} failed: {}",
                last()
            );
        }
    }

    /// The supervisor's end of ring `id`'s image channel: registrations until the process closes it. One with a
    /// sequence (a fused registration) is answered: 0 when its image is installed and mapped, -EIO else.
    /// BERINGIA_DISPLAY_ACK_FAULT injects a stale ACK first, drops it, repeats it, or closes the channel (eof).
    fn image_recv(&mut self, id: usize) {
        let fd = self.kids[id].img_fd;
        loop {
            let mut reg = Reg::default();
            // SAFETY: Reg's bytes
            let buf =
                unsafe { std::slice::from_raw_parts_mut(&mut reg as *mut Reg as *mut u8, std::mem::size_of::<Reg>()) };
            let (n, fds) = match recv_fds(fd, buf, 1, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) {
                Err(e) if matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EINTR)) => return,
                Ok((n, fds)) if n > 0 => (n, fds),
                _ => {
                    self.images.drop_ring(id as u32); // its images cannot be shown any more
                    self.close_image_channel(id);
                    return;
                }
            };
            let img = fds.first().copied().unwrap_or(-1);
            if n != std::mem::size_of::<Reg>() {
                if img >= 0 {
                    // SAFETY: a descriptor that came with a malformed message
                    unsafe { libc::close(img) };
                }
                continue;
            }
            if reg.flags & crate::display::images::REG_DISPLAY2 != 0 {
                if img >= 0 {
                    // SAFETY: a mark carries no image
                    unsafe { libc::close(img) };
                }
                DISPLAY2_MARKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if reg.ring == id as u32 {
                    self.display2_frame(&reg);
                } else {
                    DISPLAY2_OTHER_RING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                continue;
            }
            let installed = if reg.ring == id as u32 {
                self.images.put(&reg, img, display_now_ns())
            } else {
                if img >= 0 {
                    // SAFETY: another ring's image: not this channel's to register
                    unsafe { libc::close(img) };
                }
                false
            };
            if reg.reserved == 0 {
                continue;
            }
            let status = if reg.ring == id as u32 && installed {
                0
            } else {
                -libc::EIO
            };
            let fault = self.dcfg.ack_fault.as_deref();
            if fault == Some("stale") {
                Self::ack_send(id, fd, reg.ring, reg.reserved + 1, status);
            }
            if !matches!(fault, Some("drop") | Some("eof")) {
                Self::ack_send(id, fd, reg.ring, reg.reserved, status);
                if fault == Some("duplicate") {
                    Self::ack_send(id, fd, reg.ring, reg.reserved, status);
                }
            }
            if fault == Some("eof") {
                // the serving process's blocking read sees its peer close
                self.close_image_channel(id);
                return;
            }
        }
    }

    /// Display 2's frame (a mark on the image channel): the image it names to viewer link v2 as surface
    /// BGR_LINK2_DISPLAY2. A frame whose image is gone, or that the relay has no free slot for, is counted and dropped.
    fn display2_frame(&mut self, mark: &Reg) {
        // the machine's time-stamp counter as the plugin read it when the frame's canvas was first drawn into: the same
        // counter beringia-displays-agent reads in macOS before each window list, so the presenter can tell which
        // list the frame shows
        let time = crate::display::images::display2_time(mark);
        let Supervisor { images, link2, .. } = self;
        let (Some(e), Some(l)) = (images.display2_frame(mark), link2.as_mut()) else {
            DISPLAY2_MISSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        if let Some(px) = e.pixels() {
            l.publish_display2(px, e.width, e.height, e.bytes_per_row, time);
        }
    }

    fn stats(&self) {
        let me = self.me;
        for d in self.disp.iter().flatten() {
            eprintln!("[{me}] {}", d.stats());
            eprintln!("[{me}] {}", d.process_ns.report("display_process"));
            eprintln!("[{me}] {}", d.publish_ns.report("viewer_publish"));
        }
        if let Some(r) = self.registry.as_ref() {
            let c = r.stats();
            eprintln!(
                "[{me}] CAPTURE surfaces={} dropped={} partial={} stalled={} acks={}",
                c.surfaces, c.dropped, c.partial, c.stalled, c.acks
            );
        }
        if let Some(l) = self.link2.as_ref() {
            let s = l.stats();
            eprintln!(
                "[{me}] VIEWER_LINK2 clients={} surfaces={} publishes={} dropped={} acks={} ignored_acks={} denied={} \
                 pool_bytes={} desktop_dropped={} inputs={} input_invalid={} input_errors={}",
                s.clients,
                s.surfaces,
                s.publishes,
                s.dropped,
                s.acks,
                s.ignored_acks,
                s.denied,
                s.pool_bytes,
                s.desktop_dropped,
                s.inputs,
                s.input_invalid,
                s.input_errors
            );
        }
        let n = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed);
        if n(&DISPLAY2_MARKS) > 0 {
            eprintln!(
                "[{me}] DISPLAY2 marks={} other_ring={} missed={}",
                n(&DISPLAY2_MARKS),
                n(&DISPLAY2_OTHER_RING),
                n(&DISPLAY2_MISSED)
            );
        }
        if self.renderer_deaths > 0 {
            eprintln!("[{me}] RENDERER deaths={}", self.renderer_deaths);
        }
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
            let d = unsafe { crate::m2v::xm2v_device_open(self.cfg.loader.as_ptr(), self.cfg.icd.as_ptr(), cache) };
            hooks::set_warm_device(d);
            let mut m = WarmMsg::default();
            // SAFETY: WarmMsg's bytes (three integers)
            let buf = unsafe {
                std::slice::from_raw_parts_mut(&mut m as *mut WarmMsg as *mut u8, std::mem::size_of::<WarmMsg>())
            };
            let r = loop {
                match recv_fds(sv[1], buf, RING_FDS + 1, libc::MSG_CMSG_CLOEXEC) {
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
            if m.nfds < 2 || m.nfds as usize > RING_FDS + 1 || fds.len() != m.nfds as usize {
                // SAFETY: a message this process cannot use
                unsafe { libc::_exit(1) }
            }
            // SAFETY: its end of the socket, no longer needed
            unsafe { libc::close(sv[1]) };
            let (ring, image) = fds.split_at(fds.len() - 1);
            self.dev.ring_adopt(m.id, ring);
            serving::serve_ring(&mut self.dev, self.me, m.id, m.ring_size, image[0], &self.cfg);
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

    /// Ring `id` to the warm process, with the serving process's end of its image channel: true when it has it (it is
    /// then the ring's serving process).
    fn warm_hand(&mut self, id: u32, ring_size: u32) -> bool {
        if self.warm.pid == 0 || self.image_pub < 0 {
            return false;
        }
        let Some(mut fds) = self.dev.ring_fds(id) else {
            return false;
        };
        fds.push(self.image_pub);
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
            self.close_image_channel(id); // its images cannot be shown any more
            self.images.drop_ring(id as u32);
            if self.kids[id].closing {
                self.kids[id].closing = false;
                self.confirm_close(id as u32);
                continue;
            }
            self.renderer_deaths += 1;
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
            if rec.flags & BERINGIA_GPU_OPEN_VDEC != 0 {
                self.capture_close(id);
                if self.display[i] {
                    self.display_unmap(id);
                    self.display[i] = false;
                }
                if self.kids[i].pid != 0 {
                    Self::kill_and_wait(self.kids[i].pid);
                    self.kids[i].pid = 0;
                    self.close_image_channel(i);
                    self.images.drop_ring(id);
                }
                if !self.vdec_open(id, rec.ring_size) {
                    self.mark_dead(id, true);
                }
                return;
            }
            self.vdec_close(id);
            if rec.flags & BERINGIA_GPU_OPEN_CAPTURE != 0 {
                // the capture agent's ring: served here, not forked
                if self.display[i] {
                    // the host does not reuse an id while it is mapped
                    self.display_unmap(id);
                    self.display[i] = false;
                }
                if self.kids[i].pid != 0 {
                    eprintln!(
                        "beringia-gpud: ring {id} opened as capture while process {} serves it",
                        self.kids[i].pid
                    );
                    Self::kill_and_wait(self.kids[i].pid);
                    self.kids[i].pid = 0;
                    self.close_image_channel(i);
                    self.images.drop_ring(id);
                }
                if !self.capture_open(id, rec.ring_size) {
                    self.mark_dead(id, true);
                }
                return;
            }
            // a Metal or display ring with a capture ring's id
            self.capture_close(id);
            if rec.flags & BERINGIA_GPU_OPEN_DISPLAY != 0 {
                // the display pipe's ring: served here, not forked
                if self.kids[i].pid != 0 {
                    eprintln!(
                        "beringia-gpud: ring {id} opened as display while process {} serves it",
                        self.kids[i].pid
                    );
                    Self::kill_and_wait(self.kids[i].pid);
                    self.kids[i].pid = 0;
                }
                self.close_image_channel(i); // a display ring names images; it registers none
                self.images.drop_ring(id);
                self.display_open(id, rec.ring_size);
                return;
            }
            if self.display[i] {
                // a Metal ring with the id a closed display ring had
                self.display_unmap(id);
                self.display[i] = false;
            }
            if self.kids[i].pid != 0 {
                // the host does not reuse an id while it is mapped: an older process is still going
                eprintln!(
                    "beringia-gpud: ring {id} opened again while process {} serves it",
                    self.kids[i].pid
                );
                Self::kill_and_wait(self.kids[i].pid);
                self.kids[i].pid = 0;
                self.close_image_channel(i); // that process's registrations are not this ring's any more
                self.images.drop_ring(id);
            }
            if self.dev.bell(id).is_none() {
                // made before the fork, so that the process inherits it
                eprintln!("beringia-gpud: ring {id}: no doorbell: {}", last());
                self.mark_dead(id, true);
                return;
            }
            let mut sv = [0; 2];
            // SAFETY: socketpair into sv
            if unsafe {
                libc::socketpair(
                    libc::AF_UNIX,
                    libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                    0,
                    sv.as_mut_ptr(),
                )
            } == 0
            {
                self.close_image_channel(i);
                self.kids[i].img_fd = sv[0]; // the supervisor's end
                self.image_pub = sv[1]; // the serving process's
            } else {
                self.image_pub = -1;
                eprintln!("beringia-gpud: ring {id}: image channel: {}", last());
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
                    // the supervisor's display rings and image channels are its own: a Metal process inherits them
                    let image = self.image_pub;
                    self.serving_child_cleanup();
                    serving::serve_ring(&mut self.dev, self.me, id, rec.ring_size, image, &self.cfg);
                }
                p
            };
            if self.image_pub >= 0 {
                // only the serving process keeps its end
                // SAFETY: the supervisor's copy of that end
                unsafe { libc::close(self.image_pub) };
                self.image_pub = -1;
            }
            if p < 0 {
                eprintln!("beringia-gpud: ring {id}: fork: {}", last());
                self.close_image_channel(i);
                self.mark_dead(id, true);
                return;
            }
            self.kids[i].pid = p;
            self.kids[i].closing = false;
            eprintln!(
                "beringia-gpud: ring {id} ({} bytes): process {p}{}",
                rec.ring_size,
                if warmed { " (warm)" } else { "" }
            );
            self.warm_start(); // the next ring's
        } else if rec.type_ == REC_CLOSE {
            if self.vdec[i].is_some() {
                self.vdec_close(id);
                self.confirm_close(id);
            } else if self.cap[i].is_some() {
                // the supervisor's own: unmap first, then let the host close it
                self.capture_close(id);
                self.confirm_close(id);
            } else if self.display[i] {
                // the supervisor's own: unmap first, then let the host close it
                self.display_unmap(id);
                self.display[i] = false;
                self.confirm_close(id);
            } else if self.kids[i].pid == 0 {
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
        for id in 0..MAX_RINGS {
            self.close_image_channel(id);
            self.images.drop_ring(id as u32);
        }
        let mut d = 0;
        for id in 0..MAX_RINGS {
            if self.disp[id].is_some() {
                self.display_unmap(id as u32); // the device's release marks the ring DEAD; this ring is never rung
                d += 1;
            }
        }
        for id in 0..MAX_RINGS {
            if self.vdec[id].is_some() {
                self.vdec_close(id as u32);
                d += 1;
            }
        }
        for id in 0..MAX_RINGS {
            if self.cap[id].is_some() {
                self.capture_close(id as u32);
                d += 1;
            }
        }
        self.registry = None;
        self.link2 = None; // BYE to the relay, socket unlinked, pool closed
        eprintln!("beringia-gpud: stopped ({n} serving processes, {d} supervisor-served rings ended)");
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
                        self.link2 = None; // the socket goes with the daemon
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
                               // rings the host took back before their CLOSE came: no longer served; the CLOSE confirms
            for id in 0..MAX_RINGS {
                if self.disp[id].is_some() && revoke::revoked(id as u32) {
                    self.display_unmap(id as u32);
                }
                if self.cap[id].is_some() && revoke::revoked(id as u32) {
                    self.capture_close(id as u32);
                }
            }
            // registrations that came since the last poll: a PRESENT that names one is not a miss
            let mut got_reg = false;
            for id in 0..MAX_RINGS {
                if self.kids[id].img_fd >= 0 {
                    self.image_recv(id);
                    got_reg = true;
                }
            }
            // the relay's ACKs before the display and capture rings, so that an ACK frees a slot (the desktop's, or a
            // window's in the registry) before a new frame is refused for want of one
            self.link2_poll();
            for id in 0..MAX_RINGS {
                self.display_service(id, got_reg);
            }
            // the capture rings, drained by this loop's POLL_MS bound alone (their producer never rings); the
            // registry's tick then stalls a presenter that stopped acknowledging
            for id in 0..MAX_RINGS {
                self.capture_service(id);
            }
            if let Some(r) = self.registry.as_mut() {
                r.tick(display_now_ns());
            }

            let now = self.now_ms();
            let any_display = self.disp.iter().any(Option::is_some);
            let any_capture = self.cap.iter().any(Option::is_some);
            if now >= self.stats_at {
                self.stats();
                self.stats_at = now + STATS_MS;
            }
            let mut timeout: i64 = -1;
            let mut bound = |t: i64| {
                if timeout < 0 || t < timeout {
                    timeout = t;
                }
            };
            for k in self.kids.iter_mut() {
                if k.pid == 0 || !k.closing {
                    continue;
                }
                if now >= k.kill_at {
                    // SAFETY: a child of this process
                    unsafe { libc::kill(k.pid, libc::SIGKILL) };
                    k.kill_at = now + 1000;
                }
                bound((k.kill_at - now) as i64);
            }
            if (any_display || any_capture) && self.stats_at > now {
                bound((self.stats_at - now) as i64);
            }
            let pnow = display_now_ns();
            for d in self.disp.iter().flatten() {
                if let Some(deadline) = d.pending_deadline_ns(&self.dcfg) {
                    bound((deadline.saturating_sub(pnow)).div_ceil(1_000_000) as i64);
                }
            }
            if any_capture {
                bound(capture::POLL_MS); // never longer while a capture ring is open: nothing else reads it
            }

            // Say that a display ring's consumer sleeps before checking again, so that the guest's producer rings its
            // doorbell (ring.h); waking clears it. Data that is there already means not sleeping yet.
            let mut ready = false;
            for id in 0..MAX_RINGS {
                if self.live_display(id) && self.disp[id].as_ref().unwrap().sleep() {
                    ready = true;
                }
            }
            if ready {
                for id in 0..MAX_RINGS {
                    if self.live_display(id) {
                        self.disp[id].as_ref().unwrap().wake();
                    }
                }
                continue; // read it before sleeping
            }

            // what woke the loop: 0 a display ring's bell, 1 an image channel, 2 a capture ring's bell
            let mut pf = vec![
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
            let mut who: Vec<(u8, usize)> = Vec::new();
            for (id, d) in self.disp.iter().enumerate() {
                if let Some(d) = d {
                    pf.push(libc::pollfd {
                        fd: d.bell,
                        events: libc::POLLIN,
                        revents: 0,
                    });
                    who.push((0, id));
                }
            }
            for (id, c) in self.cap.iter().enumerate() {
                if let Some(c) = c {
                    pf.push(libc::pollfd {
                        fd: c.bell,
                        events: libc::POLLIN,
                        revents: 0,
                    });
                    who.push((2, id));
                }
            }
            for (id, k) in self.kids.iter().enumerate() {
                if k.img_fd >= 0 {
                    pf.push(libc::pollfd {
                        fd: k.img_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    });
                    who.push((1, id));
                }
            }
            // the relay: its ACKs and INPUTs wake the loop
            let link_base = pf.len();
            if let Some(l) = self.link2.as_ref() {
                pf.extend(l.pollfds());
            }
            // SAFETY: poll over pf
            unsafe { libc::poll(pf.as_mut_ptr(), pf.len() as libc::nfds_t, timeout as i32) };
            for id in 0..MAX_RINGS {
                if self.live_display(id) {
                    self.disp[id].as_ref().unwrap().wake();
                }
            }
            // registrations first: a PRESENT of the same loop can name one
            for (i, &(kind, id)) in who.iter().enumerate() {
                if kind == 1 && pf[2 + i].revents != 0 && self.kids[id].img_fd == pf[2 + i].fd {
                    self.image_recv(id);
                }
            }
            for (i, &(kind, id)) in who.iter().enumerate() {
                if kind == 1 || pf[2 + i].revents == 0 {
                    continue;
                }
                let mut v = 0u64;
                // SAFETY: draining the eventfd
                while unsafe { libc::read(pf[2 + i].fd, &mut v as *mut u64 as *mut libc::c_void, 8) } == 8 {}
                if kind == 2 {
                    self.capture_service(id);
                } else {
                    self.display_service(id, false);
                }
            }
            if pf[link_base..].iter().any(|p| p.revents != 0) {
                self.link2_poll();
            }
        }
    }
}

fn display_now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// The supervisor of the rings of device `spec` of instance `instance`: returns the exit status.
pub fn supervise(spec: &str, instance: u32, cfg: Config) -> i32 {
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
    revoke::install();
    eprintln!(
        "beringia-gpud: rings of {spec}, {}, spin {} us",
        cfg.icd.to_string_lossy(),
        spin_ns_from_env() / 1000
    );
    // the desktop's and the captured windows' handoff to beringia-relay, and the input's way back; the capture-only
    // tests' sink has no relay to hand anything to
    let test_sink = std::env::var("BERINGIA_CAPTURE_SINK")
        .map(|v| v.trim().parse::<i64>().unwrap_or(0) != 0)
        .unwrap_or(false);
    let mut relay = None;
    if test_sink {
        eprintln!("beringia-gpud: viewer link v2 off: BERINGIA_CAPTURE_SINK=1");
    } else if std::env::var("BERINGIA_VIEWER_LINK2")
        .map(|v| v.trim().parse::<i64>().unwrap_or(0) != 0)
        .unwrap_or(true)
    {
        // SAFETY: geteuid
        let uid = unsafe { libc::geteuid() };
        match link2::socket_path(instance, uid) {
            Some(path) => match Link2Server::create(&path, uid) {
                Ok(mut l) => {
                    let input = link2::input_device(instance);
                    eprintln!("beringia-gpud: viewer link v2 READY path={path} input={input}");
                    l.set_input_device(&input);
                    relay = Some(l);
                }
                Err(e) => eprintln!("beringia-gpud: viewer link v2 off: {e}"),
            },
            None => eprintln!("beringia-gpud: viewer link v2 off: no socket path for uid {uid}"),
        }
    }
    let dcfg = display::Config::from_env();
    let mut images = Table::default();
    images.hold_ns = dcfg.hold_ns;
    let warm_off = std::env::var("BERINGIA_GPUD_WARM")
        .map(|v| v.trim().parse::<i64>().unwrap_or(0) == 0)
        .unwrap_or(false);
    let mut s = Supervisor {
        dev,
        cfg,
        kids: [NO_KID; MAX_RINGS],
        warm: Warm {
            ctl: -1,
            off: warm_off,
            ..Default::default()
        },
        sfd,
        // SAFETY: getpid
        me: unsafe { libc::getpid() },
        t0: Instant::now(),
        image_pub: -1,
        display: [false; MAX_RINGS],
        disp: (0..MAX_RINGS).map(|_| None).collect(),
        images,
        fb: FbSource::default(),
        guest: GuestSurf::default(),
        dcfg,
        instance,
        stats_at: STATS_MS,
        cap: (0..MAX_RINGS).map(|_| None).collect(),
        vdec: (0..MAX_RINGS).map(|_| None).collect(),
        registry: None,
        link2: relay,
        test_sink,
        capture_check: std::env::var_os("BERINGIA_CAPTURE_CHECK").is_some(),
        captured: 0,
        renderer_deaths: 0,
        link2_warned: false,
        pdump: crate::present_dump::PresentDump::from_env(), // None unless BERINGIA_GPUD_PRESENT_DUMP is set
    };
    s.warm_start();
    s.run()
}
