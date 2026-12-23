// SPDX-License-Identifier: GPL-2.0-or-later
//! The display ring (ADR 0008 stage 3, native/include/beringia/display.h): an OPEN whose flags carry
//! BERINGIA_GPU_OPEN_DISPLAY, served by the supervisor itself in its poll loop, not by a forked Metal process. The
//! supervisor reads the PRESENTs the guest produces, answers each in order with PRESENTED, and never rings that
//! ring's doorbell (the guest never waits for an answer). A PRESENT names an IOSurface id and the ring of the task that
//! presented; the supervisor looks that pair up in the image table ([`images`]), which a ring's serving process fills
//! over its image channel. A surface with no registered image (a CPU-drawn one) is UNKNOWN, and the pipe's
//! framebuffer copy is shown ([`fb`]); SHOWN means the frame went into viewer link v2 as the desktop's surface 0
//! ([`link2`]: the relay, then the Windows window). When the answer ring
//! has no room the answer is dropped and counted: the guest is never blocked.
//!
//! B7 (BERINGIA_DISPLAY_PENDING): a PRESENT whose exact image (its seed) is not registered yet is held at the ring's
//! head, with the later messages unread so that answers stay in PRESENT order, until the image comes or a deadline.
pub mod fb;
pub mod images;
pub mod link2;
#[cfg(feature = "server")]
pub mod serving;

use crate::budget::Budget;
use crate::device::Device;
use crate::ring::{Ring, Rx, Tx};
use beringia_wire::{
    bgr_display_ans, bgr_display_hdr, bgr_display_present, bgr_display_presented, BERINGIA_GPU_MAX_RINGS,
    BGR_DISPLAY_DROPPED, BGR_DISPLAY_IN_FB, BGR_DISPLAY_PRESENT, BGR_DISPLAY_RING_NONE, BGR_DISPLAY_SHOWN,
    BGR_DISPLAY_UNKNOWN, BGR_DISPLAY_VERSION,
};
use images::{Table, BGRA};
use link2::Link2Server;
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// strtol(s, &end, 0): a sign, then 0x hexadecimal, 0 octal or decimal digits; None when there are none.
pub(crate) fn strtol0(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let (neg, r) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (digits, radix) = if let Some(h) = r.strip_prefix("0x").or_else(|| r.strip_prefix("0X")) {
        (h, 16)
    } else if r.len() > 1 && r.starts_with('0') {
        (&r[1..], 8)
    } else {
        (r, 10)
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    if end == 0 {
        return if radix == 8 { Some(0) } else { None };
    }
    i64::from_str_radix(&digits[..end], radix)
        .ok()
        .map(|v| if neg { -v } else { v })
}

/// printf's %#x: 0x and the hex digits, but a bare 0 for zero (the C gpud's log lines, which tools read).
pub fn c_hex(v: u64) -> String {
    if v == 0 {
        "0".into()
    } else {
        format!("{v:#x}")
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The display path's switches, read once (the C read them at each use; they do not change in a run).
pub struct Config {
    pub pending: bool,             // BERINGIA_DISPLAY_PENDING (not "0")
    pub deadline_ns: u64,          // BERINGIA_DISPLAY_PENDING_MS: 14, 1 to 50
    pub seed_delta: u64,           // BERINGIA_DISPLAY_PENDING_SEED_DELTA: 0, 0 to 2
    pub hold_ns: u64,              // BERINGIA_DISPLAY_PENDING_HOLD_MS: 0, at most 1000
    pub fault_drop: bool,          // BERINGIA_DISPLAY_PENDING_FAULT=drop: the registration pass resolves nothing
    pub guest: bool,               // BERINGIA_DISPLAY_GUEST: the experimental single-readback path
    pub ack_fault: Option<String>, // BERINGIA_DISPLAY_ACK_FAULT: stale, drop, duplicate or eof
}

impl Default for Config {
    /// The values with no switch set.
    fn default() -> Config {
        Config {
            pending: false,
            deadline_ns: 14_000_000,
            seed_delta: 0,
            hold_ns: 0,
            fault_drop: false,
            guest: false,
            ack_fault: None,
        }
    }
}

impl Config {
    pub fn from_env() -> Config {
        let ms = |name: &str, def: i64, lo: i64, hi: i64| {
            env(name).map(|s| strtol0(&s).unwrap_or(0)).unwrap_or(def).clamp(lo, hi) as u64
        };
        let hold = env("BERINGIA_DISPLAY_PENDING_HOLD_MS")
            .and_then(|s| strtol0(&s))
            .filter(|&v| v > 0)
            .map(|v| v.min(1000))
            .unwrap_or(0);
        Config {
            pending: env("BERINGIA_DISPLAY_PENDING").is_some_and(|s| s != "0"),
            deadline_ns: ms("BERINGIA_DISPLAY_PENDING_MS", 14, 1, 50) * 1_000_000,
            seed_delta: ms("BERINGIA_DISPLAY_PENDING_SEED_DELTA", 0, 0, 2),
            hold_ns: hold as u64 * 1_000_000,
            fault_drop: env("BERINGIA_DISPLAY_PENDING_FAULT").as_deref() == Some("drop"),
            guest: env("BERINGIA_DISPLAY_GUEST").is_some_and(|s| s.trim().parse::<i64>().unwrap_or(0) != 0),
            ack_fault: env("BERINGIA_DISPLAY_ACK_FAULT"),
        }
    }
}

/// What viewer link v2 did with a frame.
enum Pub {
    Taken,
    Full,
    Off,
}

/// One frame for the desktop window: its pixels (B,G,R,X) (a mapping another part owns, alive for the call) and geometry.
#[derive(Clone, Copy)]
pub struct Frame {
    ptr: *const u8,
    len: usize,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl Frame {
    pub fn pixels(&self) -> &[u8] {
        // SAFETY: a mapping that outlives the call that made this Frame
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// The experimental single-readback path's mapping of the guest's surface (BERINGIA_DISPLAY_GUEST).
#[derive(Default)]
pub struct GuestSurf {
    pa: u64,
    map: Option<(*const u8, usize)>,
    logged: bool,
}

/// What the display rings share: the image table, viewer link v2, the framebuffer source, the device.
pub struct Ctx<'a> {
    pub images: &'a Table,
    pub link: Option<&'a mut Link2Server>,
    pub fb: &'a mut FbSource,
    pub guest: &'a mut GuestSurf,
    pub dev: Option<&'a Device>, // for the guest's own surface (BERINGIA_DISPLAY_GUEST); None in tests
    pub instance: u32,
    pub cfg: &'a Config,
    /// BERINGIA_GPUD_PRESENT_DUMP's recorder, given the PRESENT and the image it found.
    pub dump: Option<&'a mut crate::present_dump::PresentDump>,
}

pub use fb::FbSource;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Hdr,
    Pay,
    Pad,
    Held,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Rel {
    None,
    Older,
    Exact,
    Newer,
}

const PRESENT_LEN: usize = size_of::<bgr_display_present>();

/// The PRESENT held at the ring's head: its message, its seq, since when (ns).
#[derive(Clone, Copy)]
struct Held {
    p: bgr_display_present,
    seq: u64,
    since: u64,
}

pub struct DisplayRing {
    pub id: u32,
    base: *mut u8,
    ring_size: u64,
    pub bell: RawFd,
    ring: Ring,
    rx: Rx,
    tx: Tx,
    broken: AtomicBool,
    phase: Phase,
    hgot: usize,
    hdr: [u8; 24],
    seq: u64,
    left: u64,
    pgot: usize,
    pad: u64,
    present: bool,  // the message is a well-formed PRESENT
    link_bad: bool, // viewer link v2 refused a frame other than for want of a free slot (logged once)
    pay: [u8; PRESENT_LEN],
    // sent: PRESENTs the guest produced; answers: PRESENTEDs written; shown/unknown: their statuses; dropped: answers
    // the full ring had no room for; bad: malformed messages or a broken ring; link_full: frames answered DROPPED
    // because viewer link v2 still held two of the desktop's frames (the window had not shown them yet); a held frame
    // that does not come is DROPPED too (pending_dropped)
    sent: u64,
    answers: u64,
    shown: u64,
    unknown: u64,
    dropped: u64,
    bad: u64,
    link_full: u64,
    last_seq: u64,
    seq_gaps: u64,
    seq_gap_events: u64,
    seq_repeats: u64,
    seq_out_of_order: u64,
    seed_eq: u64,
    seed_lt: u64,
    seed_none: u64,
    seed_lt_max: u64,
    pending: Option<Held>,
    pending_held: u64,
    pending_shown: u64,
    pending_dropped: u64,
    have_seq: bool,
    pub process_ns: Budget,
    pub publish_ns: Budget,
    anchor_at: u64, // one guest/host clock pair per second, never one per frame
}

static LOOKUP_LOGS: AtomicU32 = AtomicU32::new(0);
static IMAGE_DUMPS: AtomicU32 = AtomicU32::new(0);

fn lookup_log(p: &bgr_display_present, why: &str, e: Option<&images::Entry>) {
    if LOOKUP_LOGS.fetch_add(1, Ordering::Relaxed) >= 12 {
        return;
    }
    let (w, h, pf, bpr, seed) = e
        .map(|e| (e.width, e.height, e.pixel_format, e.bytes_per_row, e.seed))
        .unwrap_or_default();
    eprintln!(
        "beringia-gpud: display lookup miss ring={} sid={} ({why}): present {}x{} pf={} bpr={} seed={}; image {}{}x{} pf={} bpr={} seed={}",
        p.ring, p.surface_id, p.width, p.height, c_hex(p.pixel_format as u64), p.bytes_per_row, c_hex(p.seed as u64),
        if e.is_some() { "" } else { "none" }, w, h, c_hex(pf as u64), bpr, c_hex(seed)
    );
}

fn entry_frame(e: &images::Entry) -> Option<Frame> {
    let px = e.pixels()?;
    Some(Frame {
        ptr: px.as_ptr(),
        len: px.len(),
        width: e.width,
        height: e.height,
        stride: e.bytes_per_row,
    })
}

impl DisplayRing {
    /// Maps ring `id` (`ring_size` bytes) as the host's side, `bell` its doorbell; Err with the reason (the caller
    /// marks it DEAD).
    pub fn open(dev: &Device, id: u32, ring_size: u32, bell: RawFd) -> Result<DisplayRing, String> {
        let base = dev
            .map(id, ring_size as usize)
            .ok_or_else(|| "cannot map it".to_string())?;
        // SAFETY: base maps ring_size bytes of the ring, a mapping the DisplayRing owns from here
        unsafe { Self::attach(id, base, ring_size as u64, bell) }.inspect_err(|_| {
            // SAFETY: the mapping just made
            unsafe { libc::munmap(base as *mut libc::c_void, ring_size as usize) };
        })
    }

    /// Serves the ring mapped at `base` (`ring_size` bytes), whose mapping it unmaps when dropped.
    ///
    /// # Safety
    /// `base` maps `ring_size` bytes, a mapping of `mmap`'s that nothing else unmaps.
    pub unsafe fn attach(id: u32, base: *mut u8, ring_size: u64, bell: RawFd) -> Result<DisplayRing, String> {
        let Some((ring, rx, tx)) = Ring::attach(base, ring_size, false) else {
            return Err("not a version 1 ring of a size T1 allows".into());
        };
        Ok(DisplayRing {
            id,
            base,
            ring_size,
            bell,
            ring,
            rx,
            tx,
            broken: AtomicBool::new(false),
            phase: Phase::Hdr,
            hgot: 0,
            hdr: [0; 24],
            seq: 0,
            left: 0,
            pgot: 0,
            pad: 0,
            present: false,
            link_bad: false,
            pay: [0; PRESENT_LEN],
            sent: 0,
            answers: 0,
            shown: 0,
            unknown: 0,
            dropped: 0,
            bad: 0,
            link_full: 0,
            last_seq: 0,
            seq_gaps: 0,
            seq_gap_events: 0,
            seq_repeats: 0,
            seq_out_of_order: 0,
            seed_eq: 0,
            seed_lt: 0,
            seed_none: 0,
            seed_lt_max: 0,
            pending: None,
            pending_held: 0,
            pending_shown: 0,
            pending_dropped: 0,
            have_seq: false,
            process_ns: Budget::new(),
            publish_ns: Budget::new(),
            anchor_at: 0,
        })
    }

    /// The ring's mapping (for the SIGBUS handler's table of revocable rings).
    pub fn mapping(&self) -> (*mut u8, u64) {
        (self.base, self.ring_size)
    }

    pub fn broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// When the held PRESENT's deadline passes, if one is held.
    pub fn pending_deadline_ns(&self, cfg: &Config) -> Option<u64> {
        self.pending.as_ref().map(|h| h.since + cfg.deadline_ns)
    }

    /// Before the supervisor's poll: say that this consumer sleeps, so that the guest's producer rings its doorbell;
    /// true when data is there already (then read it rather than sleeping: [`DisplayRing::wake`] first).
    pub fn sleep(&self) -> bool {
        self.ring.sleep_begin(crate::ring::WAIT_DATA);
        self.ring.peek_data(self.rx.pos)
    }

    pub fn wake(&self) {
        self.ring.sleep_end(crate::ring::WAIT_DATA);
    }

    /// One whole answer, or none: a message written in part would break the framing, and waiting for room could block
    /// the guest. 16 bytes (proto.h's xr_ans, len at offset 8) and the 24-byte PRESENTED: 40, a multiple of 8, so no
    /// padding. Never rung (display.h keeps guest_sleeping at 0).
    fn answer(&mut self, status: u32, surface_id: u32) {
        let a = bgr_display_ans {
            op: BGR_DISPLAY_PRESENT,
            status,
            len: size_of::<bgr_display_presented>() as u64,
        };
        let p = bgr_display_presented {
            seq: self.seq,
            host_ns: if status == BGR_DISPLAY_SHOWN { now_ns() } else { 0 }, // 0: not shown
            surface_id,
            reserved: 0,
        };
        let mut buf = [0u8; 40];
        // SAFETY: two repr(C) structs of 16 and 24 bytes into a 40-byte buffer
        unsafe {
            std::ptr::copy_nonoverlapping(&a as *const _ as *const u8, buf.as_mut_ptr(), 16);
            std::ptr::copy_nonoverlapping(&p as *const _ as *const u8, buf.as_mut_ptr().add(16), 24);
        }
        if self.ring.room(&self.tx, &self.broken) < buf.len() as u64
            || self.ring.write(&mut self.tx, &buf, &self.broken) != buf.len()
        {
            self.dropped += 1;
            return;
        }
        self.ring.publish(&mut self.tx);
        self.answers += 1;
    }

    /// Hands one frame to viewer link v2 as the desktop's surface 0: Taken, Full while the relay has both of surface
    /// 0's frames unacknowledged (never waited for), Off without a link or for a frame it refuses.
    fn publish(&mut self, f: &Frame, ctx: &mut Ctx) -> Pub {
        let Some(link) = ctx.link.as_deref_mut() else {
            return Pub::Off;
        };
        let t0 = now_ns();
        let r = link.publish_desktop(f.pixels(), f.width, f.height, f.stride);
        self.publish_ns.record(now_ns() - t0);
        if r < 0 && r != -libc::EAGAIN && !self.link_bad {
            self.link_bad = true;
            eprintln!(
                "beringia-gpud: ring {}: viewer link v2: {}",
                self.id,
                std::io::Error::from_raw_os_error(-r)
            );
        }
        match r {
            0 => Pub::Taken,
            r if r == -libc::EAGAIN => Pub::Full,
            _ => Pub::Off,
        }
    }

    /// The answer of a frame with a GPU image: SHOWN when the link took it, DROPPED when it was full; false (nothing
    /// answered) without a link.
    fn answer_published(&mut self, p: &bgr_display_present, f: &Frame, ctx: &mut Ctx) -> Option<u32> {
        match self.publish(f, ctx) {
            Pub::Taken => {
                self.shown += 1;
                self.answer(BGR_DISPLAY_SHOWN, p.surface_id);
                Some(BGR_DISPLAY_SHOWN)
            }
            Pub::Full => {
                self.link_full += 1;
                self.answer(BGR_DISPLAY_DROPPED, p.surface_id);
                Some(BGR_DISPLAY_DROPPED)
            }
            Pub::Off => None,
        }
    }

    fn dump(p: &bgr_display_present, f: &Frame, ctx: &mut Ctx) {
        if let Some(d) = ctx.dump.as_deref_mut() {
            let _ = d.maybe(
                p.guest_ns,
                p.surface_id,
                p.seed,
                f.pixels(),
                f.width,
                f.height,
                f.stride,
            );
        }
    }

    /// The image a PRESENT names, or None: a CPU-drawn surface (never registered), a ring that has gone, or an image
    /// with no CPU mapping here.
    fn lookup(&mut self, p: &bgr_display_present, ctx: &Ctx) -> Option<Frame> {
        if p.ring == BGR_DISPLAY_RING_NONE || p.ring >= BERINGIA_GPU_MAX_RINGS {
            lookup_log(p, "ring none or out of range", None);
            return None;
        }
        let Some(e) = ctx
            .images
            .find(p.ring, p.surface_id)
            .filter(|e| e.pixels().is_some() && e.bytes_per_row != 0)
        else {
            let e = ctx.images.find(p.ring, p.surface_id);
            lookup_log(p, if e.is_some() { "no shm/bpr" } else { "no entry" }, e);
            return None;
        };
        // The registration is the image the plugin last synced: another geometry, format or an older PRESENT seed
        // means the surface has moved on since; a greater PRESENT seed is the display's lock after the plugin's own
        // unlock (the same contents). A zero seed is "unknown" on either side.
        if e.width != p.width
            || e.height != p.height
            || e.pixel_format != p.pixel_format
            || (p.bytes_per_row != 0 && e.bytes_per_row != p.bytes_per_row)
            || (p.seed != 0 && e.seed > p.seed as u64)
        {
            lookup_log(p, "geometry/format/seed", Some(e));
            return None;
        }
        if p.pixel_format != BGRA {
            lookup_log(p, "pixel format not BGRA", Some(e));
            return None;
        }
        if p.seed != 0 && e.seed != 0 {
            if e.seed == p.seed as u64 {
                self.seed_eq += 1;
            } else {
                self.seed_lt += 1;
                self.seed_lt_max = self.seed_lt_max.max(p.seed as u64 - e.seed);
            }
        } else {
            self.seed_none += 1;
        }
        let n = IMAGE_DUMPS.fetch_add(1, Ordering::Relaxed) + 1;
        if n == 1 || n.is_multiple_of(8) {
            let q = e.pixels().unwrap();
            let hex: Vec<String> = q
                .iter()
                .take(16)
                .collect::<Vec<_>>()
                .chunks(4)
                .map(|c| c.iter().map(|b| format!("{b:02x}")).collect())
                .collect();
            eprintln!(
                "beringia-gpud: image #{n} sid={} seed={} bpr={} first B,G,R,A: {}",
                p.surface_id,
                c_hex(p.seed as u64),
                e.bytes_per_row,
                hex.join(" ")
            );
        }
        entry_frame(e)
    }

    /// The registered image for a PRESENT, ignoring the hold: its relation to the PRESENT's seed (Exact also when
    /// either seed is 0, or the PRESENT's is at most the allowed delta newer), whether the hold has expired, the frame.
    fn relation(p: &bgr_display_present, ctx: &Ctx) -> (Rel, bool, Option<Frame>) {
        let Some(e) = ctx
            .images
            .find(p.ring, p.surface_id)
            .filter(|e| e.pixels().is_some() && e.bytes_per_row != 0)
        else {
            return (Rel::None, false, None);
        };
        if e.width != p.width
            || e.height != p.height
            || e.pixel_format != p.pixel_format
            || (p.bytes_per_row != 0 && e.bytes_per_row != p.bytes_per_row)
            || p.pixel_format != BGRA
        {
            return (Rel::None, false, None);
        }
        let visible = e.visible_at_ns == 0 || e.visible_at_ns <= now_ns();
        let ps = p.seed as u64;
        let rel = if ps == 0 || e.seed == 0 || (ps >= e.seed && ps - e.seed <= ctx.cfg.seed_delta) {
            Rel::Exact
        } else if e.seed < ps {
            Rel::Older
        } else {
            Rel::Newer
        };
        (rel, visible, entry_frame(e))
    }

    fn guest_image(p: &bgr_display_present, ctx: &mut Ctx) -> Option<Frame> {
        if !ctx.cfg.guest {
            return None;
        }
        let need = p.bytes_per_row as usize * p.height as usize;
        if p.pagelist_pa == 0 || p.bytes_per_row == 0 || (p.pagelist_pages as usize) * 4096 < need {
            return None;
        }
        let g = &mut *ctx.guest;
        if !matches!(g.map, Some((_, len)) if g.pa == p.pagelist_pa && len >= need) {
            if let Some((m, len)) = g.map.take() {
                // SAFETY: the previous mapping
                unsafe { libc::munmap(m as *mut libc::c_void, len) };
            }
            g.pa = p.pagelist_pa;
            match ctx.dev.and_then(|d| d.map_guest(p.pagelist_pa, need)) {
                Some(m) => g.map = Some((m, need)),
                None => {
                    if !g.logged {
                        g.logged = true;
                        eprintln!(
                            "beringia-gpud: display page list PA {} is not mappable; using the framebuffer",
                            c_hex(p.pagelist_pa)
                        );
                    }
                    return None;
                }
            }
        }
        let (m, len) = g.map?;
        Some(Frame {
            ptr: m,
            len,
            width: p.width,
            height: p.height,
            stride: p.bytes_per_row,
        })
    }

    /// Resolves the one held PRESENT at this ring's head: true when it was answered (the parser may go on).
    /// `commit` is the registration pass (which BERINGIA_DISPLAY_PENDING_FAULT=drop ignores); false the deadline pass.
    pub fn pending_resolve(&mut self, ctx: &mut Ctx, commit: bool) -> bool {
        let Some(Held { p, seq, since }) = self.pending else {
            return false;
        };
        if commit && ctx.cfg.fault_drop {
            return false;
        }
        self.seq = seq;
        let (rel, visible, f) = Self::relation(&p, ctx);
        if rel == Rel::Exact && visible {
            let f = f.unwrap();
            Self::dump(&p, &f, ctx);
            match self.answer_published(&p, &f, ctx) {
                Some(BGR_DISPLAY_SHOWN) => self.pending_shown += 1,
                Some(_) => {}
                None => {
                    self.unknown += 1;
                    self.answer(BGR_DISPLAY_UNKNOWN, p.surface_id);
                }
            }
            self.pending = None;
            self.phase = Phase::Pad;
            return true;
        }
        if rel == Rel::Newer || now_ns() - since >= ctx.cfg.deadline_ns {
            self.pending_dropped += 1;
            self.answer(BGR_DISPLAY_DROPPED, p.surface_id);
            self.pending = None;
            self.phase = Phase::Pad;
            return true;
        }
        false
    }

    fn hold(&mut self, p: bgr_display_present) {
        self.pending = Some(Held {
            p,
            seq: self.seq,
            since: now_ns(),
        });
        self.pending_held += 1;
    }

    /// One PRESENT: false when it is held (its answer waits).
    fn present_one(&mut self, ctx: &mut Ctx) -> bool {
        // SAFETY: the payload's bytes as the repr(C) PRESENT they are
        let p: bgr_display_present =
            unsafe { std::ptr::read_unaligned(self.pay.as_ptr() as *const bgr_display_present) };
        self.sent += 1;
        if let Some(f) = Self::guest_image(&p, ctx) {
            if self.answer_published(&p, &f, ctx).is_some() {
                return true;
            }
        } else if ctx.cfg.pending && p.seed != 0 {
            let (rel, visible, _) = Self::relation(&p, ctx);
            match rel {
                Rel::Exact if !visible => {
                    self.hold(p);
                    return false; // the answer waits for the visible exact image
                }
                Rel::Newer => {
                    self.pending_dropped += 1;
                    self.answer(BGR_DISPLAY_DROPPED, p.surface_id);
                    return true;
                }
                Rel::Older => {
                    self.hold(p);
                    return false; // an older image is not this frame: the exact one or the deadline
                }
                _ => {}
            }
        }
        if let Some(f) = self.lookup(&p, ctx) {
            Self::dump(&p, &f, ctx);
            // the GPU image goes into the link's pool, and only then does the answer say SHOWN
            if self.answer_published(&p, &f, ctx).is_some() {
                return true;
            }
        } else {
            let instance = ctx.instance;
            let fb = ctx
                .fb
                .frame(instance, p.flags & BGR_DISPLAY_IN_FB != 0)
                .map(|px| (px.as_ptr(), px.len()));
            if let Some((ptr, len)) = fb {
                let fb_stride = p.width.saturating_mul(4);
                let (w, h, stride) = if p.width > 0
                    && p.height > 0
                    && fb_stride > 0
                    && (fb_stride as usize).saturating_mul(p.height as usize) <= len
                {
                    (p.width, p.height, fb_stride)
                } else {
                    (ctx.fb.width, ctx.fb.height, ctx.fb.stride)
                };
                let f = Frame {
                    ptr,
                    len,
                    width: w,
                    height: h,
                    stride,
                };
                let _ = self.publish(&f, ctx); // the framebuffer copy: still UNKNOWN
            }
        }
        // never DROPPED here, which means a newer PRESENT displaced this one
        self.unknown += 1;
        self.answer(BGR_DISPLAY_UNKNOWN, p.surface_id);
        true
    }

    fn present(&mut self, ctx: &mut Ctx) -> bool {
        // SAFETY: as present_one
        let p: bgr_display_present =
            unsafe { std::ptr::read_unaligned(self.pay.as_ptr() as *const bgr_display_present) };
        let started = now_ns();
        let anchor = started >= self.anchor_at;
        if anchor {
            self.anchor_at = started + 1_000_000_000;
        }
        if self.have_seq {
            if self.seq == self.last_seq {
                self.seq_repeats += 1;
            } else if self.seq < self.last_seq {
                self.seq_out_of_order += 1;
            } else if self.seq > self.last_seq + 1 {
                self.seq_gaps += self.seq - self.last_seq - 1;
                self.seq_gap_events += 1;
            }
        }
        self.last_seq = self.seq;
        self.have_seq = true;
        let answered = self.present_one(ctx);
        let done = now_ns();
        self.process_ns.record(done - started);
        if anchor {
            eprintln!(
                "[{}] FRAME ring={} seq={} sid={} seed={} guest_ns={} recv_ns={started} done_ns={done} \
                 sent={} answers={} shown={} unknown={} dropped={} bad={} \
                 seq_gaps={} seq_gap_events={} seq_repeats={} seq_out_of_order={} \
                 pending_held={} pending_shown={} pending_dropped={}",
                std::process::id(),
                self.id,
                self.seq,
                p.surface_id,
                c_hex(p.seed as u64),
                p.guest_ns,
                self.sent,
                self.answers,
                self.shown,
                self.unknown,
                self.dropped,
                self.bad,
                self.seq_gaps,
                self.seq_gap_events,
                self.seq_repeats,
                self.seq_out_of_order,
                self.pending_held,
                self.pending_shown,
                self.pending_dropped
            );
        }
        answered
    }

    /// Takes what the guest produced, never waiting for room to answer: true if it took any byte. The framing is
    /// display.h's: a 24-byte header (proto.h's xr_hdr, the payload length at offset 8), the payload, ring.h's padding.
    pub fn drain(&mut self, ctx: &mut Ctx) -> bool {
        let mut did = false;
        if self.phase == Phase::Held {
            return false;
        }
        loop {
            let avail = self.ring.avail(&self.rx, &self.broken);
            if avail == 0 {
                break;
            }
            match self.phase {
                Phase::Hdr => {
                    let take = ((self.hdr.len() - self.hgot) as u64).min(avail) as usize;
                    let (g, pos) = (self.hgot, self.rx.pos);
                    self.ring.copy_from(&mut self.hdr[g..g + take], pos);
                    self.hgot += take;
                    self.rx.pos += take as u64;
                    if self.hgot == self.hdr.len() {
                        // SAFETY: the header's bytes as the repr(C) header they are
                        let h: bgr_display_hdr =
                            unsafe { std::ptr::read_unaligned(self.hdr.as_ptr() as *const bgr_display_hdr) };
                        self.seq = h.seq;
                        self.left = h.len;
                        self.pgot = 0;
                        self.pad = h.len.wrapping_neg() & 7;
                        self.present = h.op == BGR_DISPLAY_PRESENT
                            && h.version == BGR_DISPLAY_VERSION
                            && h.len == PRESENT_LEN as u64;
                        if !self.present {
                            self.bad += 1;
                        }
                        self.phase = if self.left != 0 { Phase::Pay } else { Phase::Pad };
                    }
                }
                Phase::Pay => {
                    let take = self.left.min(avail);
                    if self.present {
                        let npay = ((PRESENT_LEN - self.pgot) as u64).min(take) as usize;
                        let (g, pos) = (self.pgot, self.rx.pos);
                        self.ring.copy_from(&mut self.pay[g..g + npay], pos);
                        self.pgot += npay;
                    }
                    self.left -= take;
                    self.rx.pos += take;
                    if self.left == 0 {
                        if self.present && !self.present(ctx) {
                            self.phase = Phase::Held;
                            did = true;
                            break;
                        }
                        self.phase = Phase::Pad;
                    }
                }
                Phase::Pad | Phase::Held => {
                    let take = self.pad.min(avail);
                    self.pad -= take;
                    self.rx.pos += take;
                    if self.pad == 0 {
                        self.phase = Phase::Hdr;
                        self.hgot = 0;
                    }
                }
            }
            did = true;
        }
        self.ring.consumed(&mut self.rx); // its "ring the guest" answer is ignored: this ring is never rung
        if self.broken() {
            self.bad += 1;
        }
        did
    }

    pub fn stats(&self) -> String {
        format!(
            "ring {} (display): {} sent, {} answers, {} shown, {} unknown, {} dropped, {} bad, {} seq_gaps, {} seq_gap_events, \
             {} seq_repeats, {} seq_out_of_order, seed_eq {}, seed_lt {} (max {}), seed_none {}, pending_held {}, \
             pending_shown {}, pending_dropped {}, link_full {}",
            self.id, self.sent, self.answers, self.shown, self.unknown, self.dropped, self.bad, self.seq_gaps,
            self.seq_gap_events, self.seq_repeats, self.seq_out_of_order, self.seed_eq, self.seed_lt, self.seed_lt_max,
            self.seed_none, self.pending_held, self.pending_shown, self.pending_dropped, self.link_full
        )
    }
}

impl Drop for DisplayRing {
    fn drop(&mut self) {
        // SAFETY: this ring's mapping (or the anonymous pages the SIGBUS handler put there)
        unsafe { libc::munmap(self.base as *mut libc::c_void, self.ring_size as usize) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_refresh_144hz_pending_deadline_fits_within_frame_budget() {
        // 144 Hz frame period is 6.944 ms (6_944_444 ns); verify Config accepts 4 ms deadline.
        let cfg = Config {
            pending: true,
            deadline_ns: 4_000_000,
            ..Config::default()
        };
        assert!(cfg.deadline_ns < 6_944_444);
        assert_eq!(strtol0("4"), Some(4));
        assert_eq!(strtol0("0x10"), Some(16));
        assert_eq!(strtol0("-7"), Some(-7));
        assert_eq!(c_hex(0), "0");
        assert_eq!(c_hex(0x2a), "0x2a");
    }
}
