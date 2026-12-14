// SPDX-License-Identifier: GPL-2.0-or-later
//! The capture ring (Route C, native/include/beringia/capture.h): an OPEN whose flags carry BERINGIA_GPU_OPEN_CAPTURE
//! is the guest capture agent's, which the supervisor maps and drains itself, never forking a Metal process for it.
//! It assembles the FRAME chunks with the registry ([`surface`]) and hands whole frames to its sink (viewer link v2,
//! [`crate::display::link2`]; or, for capture-only tests, BERINGIA_CAPTURE_SINK=1's sink that acknowledges at once).
//!
//! A capture message is capture.h's 24-byte header (its payload length at offset 8, by which the ring frames it), then
//! FRAME's 96-byte descriptor and the chunk, or a HELLO's or an UNMAP's 16 bytes. The ring's read keeps the framing and
//! skips each message's padding, so the phases below only track how much of the current header, descriptor, chunk or
//! small payload was taken when the ring ran dry. No BGR_WAIT_DATA is announced for a capture ring, so its producer
//! never rings: the supervisor's poll is bounded by [`POLL_MS`] while one is open.
pub mod surface;

use crate::ring::{Ring, Rx, Tx};
use beringia_wire::{
    bgr_capture_frame, bgr_capture_hdr, bgr_capture_unmap, BGR_CAPTURE_CHUNK_MAX, BGR_CAPTURE_OP_FRAME,
    BGR_CAPTURE_OP_HELLO, BGR_CAPTURE_OP_UNMAP, BGR_CAPTURE_VERSION,
};
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use surface::{Registry, Sink};

/// The supervisor's sleep bound while capture rings are open: its poll drains them.
pub const POLL_MS: i64 = 1;
const HDR: usize = size_of::<bgr_capture_hdr>();
const DESC: usize = size_of::<bgr_capture_frame>();
const MSG_MAX: u64 = DESC as u64 + BGR_CAPTURE_CHUNK_MAX as u64;

/// One FRAME message's header and descriptor (`msg`: at least 24 + 96 bytes; the chunk follows outside): None for a
/// bad op or version, a length that is not 96 + the chunk's, a chunk of 0 or over BGR_CAPTURE_CHUNK_MAX bytes, or
/// a chunk outside total_len.
pub fn parse(msg: &[u8]) -> Option<bgr_capture_frame> {
    if msg.len() < HDR + DESC {
        return None;
    }
    // SAFETY: the two repr(C) parts of the message, in bounds
    let (h, f): (bgr_capture_hdr, bgr_capture_frame) = unsafe {
        (
            std::ptr::read_unaligned(msg.as_ptr() as *const _),
            std::ptr::read_unaligned(msg.as_ptr().add(HDR) as *const _),
        )
    };
    let ok = h.op == BGR_CAPTURE_OP_FRAME
        && h.version == BGR_CAPTURE_VERSION
        && h.len == DESC as u64 + f.len as u64
        && f.len != 0
        && f.len <= BGR_CAPTURE_CHUNK_MAX
        && f.offset <= f.total_len
        && f.len as u64 <= f.total_len - f.offset;
    ok.then_some(f)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Hdr,
    Desc,
    Chunk,
    Small,
    Skip,
}

pub struct CaptureRing {
    pub id: u32,
    base: *mut u8,
    ring_size: u64,
    pub bell: RawFd,
    ring: Ring,
    rx: Rx,
    _tx: Tx,
    broken: AtomicBool,
    phase: Phase,
    got: usize,
    msg: [u8; HDR + DESC],
    h: bgr_capture_hdr,
    f: bgr_capture_frame,
    small: [u8; size_of::<bgr_capture_unmap>()],
    skip: u64,      // payload bytes of an ignored message still to take
    pub bad: u64,   // malformed messages
    chunk: Vec<u8>, // this ring's chunk buffer, made at its first FRAME (a chunk may span drains)
}

impl CaptureRing {
    /// Serves the ring mapped at `base` (`ring_size` bytes), whose mapping it unmaps when dropped.
    ///
    /// # Safety
    /// `base` maps `ring_size` bytes, a mapping of `mmap`'s that nothing else unmaps.
    pub unsafe fn attach(id: u32, base: *mut u8, ring_size: u64, bell: RawFd) -> Result<CaptureRing, String> {
        let Some((ring, rx, tx)) = Ring::attach(base, ring_size, false) else {
            return Err("not a version 1 ring of a size T1 allows".into());
        };
        Ok(CaptureRing {
            id,
            base,
            ring_size,
            bell,
            ring,
            rx,
            _tx: tx,
            broken: AtomicBool::new(false),
            phase: Phase::Hdr,
            got: 0,
            msg: [0; HDR + DESC],
            h: bgr_capture_hdr::default(),
            f: bgr_capture_frame::default(),
            small: [0; size_of::<bgr_capture_unmap>()],
            skip: 0,
            bad: 0,
            chunk: Vec::new(),
        })
    }

    pub fn mapping(&self) -> (*mut u8, u64) {
        (self.base, self.ring_size)
    }

    pub fn broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    fn read(&mut self, dst: Phase, n: usize) -> usize {
        let buf: &mut [u8] = match dst {
            Phase::Hdr => &mut self.msg[self.got..HDR],
            Phase::Desc => &mut self.msg[HDR + self.got..HDR + DESC],
            Phase::Chunk => &mut self.chunk[self.got..self.f.len as usize],
            Phase::Small => &mut self.small[self.got..],
            Phase::Skip => &mut self.small[..n],
        };
        self.ring.read(&mut self.rx, buf, &self.broken)
    }

    fn skip_msg(&mut self, len: u64) {
        self.bad += 1;
        self.skip = len;
        self.phase = Phase::Skip;
    }

    /// Takes every whole capture message the ring holds into `reg`: true if it took any byte (the caller checks
    /// [`CaptureRing::broken`]).
    pub fn drain(&mut self, reg: &mut Registry, sink: &mut dyn Sink) -> bool {
        let mut did = false;
        loop {
            match self.phase {
                Phase::Hdr => {
                    let k = self.read(Phase::Hdr, 0);
                    if k == 0 {
                        break;
                    }
                    self.got += k;
                    did = true;
                    if self.got < HDR {
                        continue;
                    }
                    // SAFETY: the header's bytes as the repr(C) header
                    self.h = unsafe { std::ptr::read_unaligned(self.msg.as_ptr() as *const bgr_capture_hdr) };
                    self.got = 0;
                    let h = self.h;
                    if h.version != BGR_CAPTURE_VERSION || h.len > MSG_MAX {
                        if h.len > MSG_MAX {
                            self.bad += 1;
                            eprintln!(
                                "beringia-gpud: ring {}: capture message of {} bytes: the ring is dead",
                                self.id, h.len
                            );
                            self.broken.store(true, Ordering::Relaxed);
                            break;
                        }
                        self.skip_msg(h.len);
                        continue;
                    }
                    match h.op {
                        BGR_CAPTURE_OP_FRAME if h.len >= DESC as u64 => self.phase = Phase::Desc,
                        BGR_CAPTURE_OP_HELLO | BGR_CAPTURE_OP_UNMAP
                            if h.len == size_of::<bgr_capture_unmap>() as u64 =>
                        {
                            self.phase = Phase::Small
                        }
                        _ => self.skip_msg(h.len),
                    }
                }
                Phase::Desc => {
                    let k = self.read(Phase::Desc, 0);
                    if k == 0 {
                        break;
                    }
                    self.got += k;
                    did = true;
                    if self.got < DESC {
                        continue;
                    }
                    self.got = 0;
                    match parse(&self.msg) {
                        Some(f) => {
                            self.f = f;
                            if self.chunk.is_empty() {
                                // its own buffer: another ring's drain must never write where this one will append
                                self.chunk = vec![0; BGR_CAPTURE_CHUNK_MAX as usize];
                            }
                            self.phase = Phase::Chunk;
                        }
                        None => self.skip_msg(self.h.len - DESC as u64),
                    }
                }
                Phase::Chunk => {
                    let k = self.read(Phase::Chunk, 0);
                    if k == 0 {
                        break;
                    }
                    self.got += k;
                    did = true;
                    if self.got < self.f.len as usize {
                        continue;
                    }
                    let f = self.f;
                    let _ = reg.chunk(self.id, &f, &self.chunk[..f.len as usize], sink);
                    self.got = 0;
                    self.phase = Phase::Hdr;
                }
                Phase::Small => {
                    let k = self.read(Phase::Small, 0);
                    if k == 0 {
                        break;
                    }
                    self.got += k;
                    did = true;
                    if self.got < self.small.len() {
                        continue;
                    }
                    if self.h.op == BGR_CAPTURE_OP_UNMAP {
                        // SAFETY: the UNMAP's bytes as the repr(C) payload
                        let u: bgr_capture_unmap = unsafe { std::ptr::read_unaligned(self.small.as_ptr() as *const _) };
                        reg.unmap(u.surface_id, u.epoch, sink);
                    }
                    self.got = 0;
                    self.phase = Phase::Hdr;
                }
                Phase::Skip => {
                    if self.skip == 0 {
                        self.got = 0;
                        self.phase = Phase::Hdr;
                        continue;
                    }
                    let n = self.skip.min(self.small.len() as u64) as usize;
                    let k = self.read(Phase::Skip, n);
                    if k == 0 {
                        break;
                    }
                    self.skip -= k as u64;
                    did = true;
                    if self.skip == 0 {
                        self.got = 0;
                        self.phase = Phase::Hdr;
                    }
                }
            }
        }
        self.ring.consumed(&mut self.rx);
        did
    }
}

impl Drop for CaptureRing {
    fn drop(&mut self) {
        // SAFETY: this ring's mapping (or the anonymous pages the SIGBUS handler put there)
        unsafe { libc::munmap(self.base as *mut libc::c_void, self.ring_size as usize) };
    }
}

/// BERINGIA_CAPTURE_CHECK's checksum of a published frame: FNV-1a's step from the basis 1469598103934665603, the
/// value the capture tests and producers compute with (crates/gpud-loopclient/tests/c/capture_*_test.c, tests/gpu/route-c-chain.sh;
/// FNV's own offset basis is 14695981039346656037, a digit longer).
pub fn checksum(p: &[u8]) -> u64 {
    p.iter().fold(1_469_598_103_934_665_603u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(1_099_511_628_211)
    })
}

/// The supervisor's sink: viewer link v2 (the relay ACKs each frame later), or with BERINGIA_CAPTURE_SINK=1 the
/// capture-only tests' sink, which records the frame and acknowledges it at once (it must never be the default: the
/// point of the capture path is that frames reach the relay and the presenter).
pub struct Out<'a> {
    pub link2: Option<&'a mut crate::display::link2::Link2Server>,
    pub test_sink: bool,
    pub check: bool, // BERINGIA_CAPTURE_CHECK: each published frame's checksum logged (tests)
    pub published: &'a mut u64,
    pub warned: &'a mut bool,
}

impl Sink for Out<'_> {
    fn publish(&mut self, m: &beringia_wire::capture_frame_meta, pixels: &[u8]) -> surface::Publish {
        if *self.published == 0 {
            eprintln!(
                "beringia-gpud: capture: first frame surface {} frame {} epoch {}",
                m.surface_id, m.frame, m.epoch
            );
        }
        *self.published += 1;
        if self.check {
            let len = m.stride as usize * m.height as usize;
            eprintln!(
                "beringia-gpud: capture check surface={} frame={} epoch={} sum={:016x} len={len}",
                m.surface_id,
                m.frame,
                m.epoch,
                checksum(&pixels[..len])
            );
        }
        if self.test_sink {
            return surface::Publish::Acked;
        }
        let Some(l) = self.link2.as_deref_mut() else {
            if !*self.warned {
                eprintln!(
                    "beringia-gpud: capture: no viewer link v2; captured frames are dropped (start the relay, or set \
                     BERINGIA_CAPTURE_SINK=1 for a capture-only run)"
                );
                *self.warned = true;
            }
            return surface::Publish::Refused;
        };
        if l.publish(pixels, m) == 0 {
            surface::Publish::Taken
        } else {
            surface::Publish::Refused
        }
    }

    /// UNMAP or a new epoch: the surface is withdrawn from the relay's pool as well.
    fn unmap(&mut self, surface_id: u32, epoch: u64) {
        if let Some(l) = self.link2.as_deref_mut() {
            l.unmap(surface_id, epoch);
        }
    }
}
