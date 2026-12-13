// SPDX-License-Identifier: GPL-2.0-or-later
//! The capture surface registry: what turns the capture ring's FRAME chunks (native/include/beringia/capture.h) back
//! into whole frames, and holds at most two unacknowledged frames per surface until the presenter acknowledges them.
//!
//! A surface is one captured window's stream: surface_id from the IOSurface, epoch from the stream (it changes on a
//! resize or a new stream). Frames of an old epoch are discarded, and an UNMAP forgets one epoch's frames. Each surface
//! has two slots, FREE, WRITING, READY or IN_FLIGHT:
//!
//! - the first chunk of a frame (offset 0) takes a FREE slot and makes it WRITING; its chunks are copied into that
//!   slot's buffer by offset, and an unfinished WRITING slot is discarded (partial) when a new frame of the same
//!   surface starts;
//! - a complete frame is handed to the [`Sink`]; taken, it is IN_FLIGHT until its ACK, and its buffer is not reused
//!   before then. If both slots are READY or IN_FLIGHT a new frame is dropped, never written over an unacknowledged
//!   one;
//! - [`Registry::ack`] finds the slot by {surface_id, frame, epoch}: the slot number is local to this pool and never on
//!   the wire, because the viewer link and VAIL keep pools of their own;
//! - a slot that has waited [`STALL_NS`] without an ACK stalls its surface ([`Registry::tick`]): publishing stops until
//!   a late ACK (or an UNMAP, or a new epoch) clears it. A stalled presenter never causes a stale slot to be reused.
//!
//! A frame is validated at offset 0 before any slot is taken: width and height 1 to 16384, stride at least width * 4
//! and at most 16384 * 4, format BGRA, total_len exactly stride * height; one that fails is dropped whole and none of
//! its chunks assembled, so every consumer may read stride * height bytes. Single-threaded, like the supervisor that
//! drains the capture rings.
use beringia_wire::{bgr_capture_frame, capture_frame_meta, BGR_CAPTURE_CHUNK_MAX, BGR_CAPTURE_FMT_BGRA};

/// A READY or IN_FLIGHT slot waits this long for an ACK before its surface is stalled. At 60 fps an acknowledged
/// presenter answers every frame, so only a stalled one reaches it.
pub const STALL_NS: u64 = 500_000_000;
const MAX_SURFACES: usize = 64; // one entry per surface_id; the plan's V1 default is 16 windows
const SLOT_RANGES: usize = 64; // out-of-order chunks a frame may still be missing; in order stays at 1
const FRAME_MAX: u64 = 256 << 20; // VAIL v2's section cap: a larger total_len is refused
const DIM_MAX: u32 = 16384;

/// What a sink did with a whole frame.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Publish {
    /// Taken: its slot waits for the ACK.
    Taken,
    /// Taken and acknowledged at once (the capture-only test sink): the slot is free again.
    Acked,
    /// Refused: the frame is dropped and its slot freed.
    Refused,
}

/// Where whole frames go, and who hears of a surface's epoch withdrawn (UNMAP, its ring closed, a new epoch).
pub trait Sink {
    /// `pixels` is the assembled frame (stride * height bytes), valid only for the call.
    fn publish(&mut self, m: &capture_frame_meta, pixels: &[u8]) -> Publish;
    fn unmap(&mut self, surface_id: u32, epoch: u64);
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum State {
    #[default]
    Free,
    Writing,  // chunks are being assembled
    InFlight, // published, waiting for its ACK
}

#[derive(Default)]
struct Slot {
    state: State,
    meta: capture_frame_meta,
    total_len: u64,
    pixels: Vec<u8>,
    ranges: Vec<(u64, u64)>, // disjoint, merged byte ranges present in pixels: (off, len)
    published_ns: u64,       // when it became whole: the stall's deadline starts here
}

impl Slot {
    fn release(&mut self) {
        *self = Slot::default();
    }

    /// Adds [off, off+len) and merges every range it overlaps or touches; false when the ranges are full.
    fn add_range(&mut self, off: u64, len: u64) -> bool {
        let (mut lo, mut hi) = (off, off + len);
        while let Some(i) = self.ranges.iter().position(|&(a, l)| lo <= a + l && a <= hi) {
            let (a, l) = self.ranges.swap_remove(i);
            lo = lo.min(a);
            hi = hi.max(a + l);
        }
        if self.ranges.len() == SLOT_RANGES {
            return false;
        }
        self.ranges.push((lo, hi - lo));
        true
    }

    fn complete(&self) -> bool {
        self.ranges.len() == 1 && self.ranges[0] == (0, self.total_len)
    }

    fn holds(&self, frame: u64, epoch: u64) -> bool {
        self.state != State::Free && self.meta.frame == frame && self.meta.epoch == epoch
    }
}

#[derive(Default)]
struct Surface {
    used: bool,
    gone: bool, // unmapped (or its ring closed): frames of this epoch are ignored
    have_epoch: bool,
    stalled: bool,
    surface_id: u32,
    ring: u32,
    epoch: u64,
    dropped: Option<(u64, u64)>, // a rejected frame (frame, epoch): its remaining chunks are ignored, not counted
    slot: [Slot; 2],
}

/// The counters the supervisor prints; `surfaces` is how many are live (not unmapped), the rest are cumulative.
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub struct Stats {
    pub surfaces: u64,
    pub dropped: u64,
    pub partial: u64,
    pub stalled: u64,
    pub acks: u64,
}

pub struct Registry {
    surfaces: Vec<Surface>,
    dropped: u64,
    partial: u64,
    stalled: u64,
    acks: u64,
}

impl Default for Registry {
    fn default() -> Self {
        Registry {
            surfaces: (0..MAX_SURFACES).map(|_| Surface::default()).collect(),
            dropped: 0,
            partial: 0,
            stalled: 0,
            acks: 0,
        }
    }
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// The frame's geometry describes exactly its bytes.
fn sane(m: &capture_frame_meta, total_len: u64) -> bool {
    m.width != 0
        && m.height != 0
        && m.width <= DIM_MAX
        && m.height <= DIM_MAX
        && m.format == BGR_CAPTURE_FMT_BGRA
        && m.stride as u64 >= m.width as u64 * 4
        && m.stride <= DIM_MAX * 4
        && m.stride as u64 * m.height as u64 == total_len
}

impl Registry {
    fn find(&self, id: u32) -> Option<usize> {
        self.surfaces.iter().position(|s| s.used && s.surface_id == id)
    }

    fn alloc(&mut self, id: u32) -> Option<usize> {
        // a tombstone's slots were released when it was unmapped
        let i = self
            .surfaces
            .iter()
            .position(|s| !s.used)
            .or_else(|| self.surfaces.iter().position(|s| s.gone))?;
        self.surfaces[i] = Surface {
            used: true,
            surface_id: id,
            ..Default::default()
        };
        Some(i)
    }

    /// Lets go of every frame surface `i` holds, counting an unfinished one as partial and a whole one as dropped.
    fn discard(&mut self, i: usize) {
        for k in 0..2 {
            match self.surfaces[i].slot[k].state {
                State::Writing => self.partial += 1,
                State::InFlight => self.dropped += 1,
                State::Free => {}
            }
            self.surfaces[i].slot[k].release();
        }
    }

    fn reject(&mut self, i: usize, frame: u64, epoch: u64) {
        self.dropped += 1;
        self.surfaces[i].dropped = Some((frame, epoch));
    }

    /// One FRAME chunk of ring `ring` (`chunk` is its m.len bytes). Every chunk repeats the frame's meta; offset 0
    /// starts a new frame of its surface. Err(EINVAL) for a malformed descriptor; Ok whether or not it led to a
    /// publish.
    pub fn chunk(&mut self, ring: u32, m: &bgr_capture_frame, chunk: &[u8], sink: &mut dyn Sink) -> Result<(), i32> {
        if m.len == 0 || m.len > BGR_CAPTURE_CHUNK_MAX || chunk.len() < m.len as usize {
            return Err(libc::EINVAL);
        }
        if m.offset > m.total_len || m.len as u64 > m.total_len - m.offset {
            return Err(libc::EINVAL);
        }
        if m.total_len == 0 || m.total_len > FRAME_MAX {
            self.dropped += 1;
            return Ok(());
        }
        let meta = m.meta;
        let Some(i) = self.find(meta.surface_id).or_else(|| self.alloc(meta.surface_id)) else {
            self.dropped += 1;
            return Ok(());
        };
        let s = &self.surfaces[i];
        if !s.have_epoch {
            let s = &mut self.surfaces[i];
            s.have_epoch = true;
            s.epoch = meta.epoch;
            s.ring = ring;
        } else if meta.epoch != s.epoch {
            // a resize or a new stream: nothing of the old epoch is published
            let old = s.epoch;
            self.discard(i);
            let s = &mut self.surfaces[i];
            (s.epoch, s.ring, s.gone, s.stalled, s.dropped) = (meta.epoch, ring, false, false, None);
            sink.unmap(meta.surface_id, old);
        } else if s.ring != ring {
            self.discard(i);
            let s = &mut self.surfaces[i];
            (s.ring, s.gone, s.stalled, s.dropped) = (ring, false, false, None);
        } else if s.gone {
            return Ok(()); // UNMAP forgot this epoch; its frames are not published again
        }
        if self.surfaces[i].stalled {
            if m.offset == 0 {
                self.dropped += 1; // one count per frame, not per chunk
            }
            return Ok(());
        }
        // a frame whose geometry does not describe exactly total_len is dropped whole at offset 0, before a slot (and
        // its total_len-byte buffer) exists; its remaining chunks match `dropped` below
        if m.offset == 0 && !sane(&meta, m.total_len) {
            self.reject(i, meta.frame, meta.epoch);
            return Ok(());
        }
        if let Some((f, e)) = self.surfaces[i].dropped {
            if (meta.frame == f && meta.epoch == e) || m.offset != 0 {
                return Ok(());
            }
            self.surfaces[i].dropped = None;
        }
        let k = if m.offset == 0 {
            // a new frame: an unfinished assembly of this surface is abandoned
            for k in 0..2 {
                if self.surfaces[i].slot[k].state == State::Writing {
                    self.partial += 1;
                    self.surfaces[i].slot[k].release();
                }
            }
            let Some(k) = self.surfaces[i].slot.iter().position(|x| x.state == State::Free) else {
                self.reject(i, meta.frame, meta.epoch); // both slots await an ACK: never write over one
                return Ok(());
            };
            let mut pixels = Vec::new();
            if pixels.try_reserve_exact(m.total_len as usize).is_err() {
                self.reject(i, meta.frame, meta.epoch);
                return Ok(());
            }
            pixels.resize(m.total_len as usize, 0);
            self.surfaces[i].slot[k] = Slot {
                state: State::Writing,
                meta,
                total_len: m.total_len,
                pixels,
                ranges: Vec::new(),
                published_ns: 0,
            };
            k
        } else {
            let Some(k) = self.surfaces[i]
                .slot
                .iter()
                .position(|x| x.state == State::Writing && x.holds(meta.frame, meta.epoch))
            else {
                return Ok(()); // not the frame being assembled: published, dropped or another frame
            };
            if self.surfaces[i].slot[k].total_len != m.total_len {
                self.reject(i, meta.frame, meta.epoch);
                self.surfaces[i].slot[k].release();
                return Ok(());
            }
            k
        };
        let slot = &mut self.surfaces[i].slot[k];
        let (off, len) = (m.offset as usize, m.len as usize);
        slot.pixels[off..off + len].copy_from_slice(&chunk[..len]);
        if !slot.add_range(m.offset, m.len as u64) {
            let (f, e) = (slot.meta.frame, slot.meta.epoch);
            slot.release();
            self.reject(i, f, e);
            return Ok(());
        }
        if !slot.complete() {
            return Ok(());
        }
        slot.published_ns = now_ns();
        slot.state = State::InFlight;
        match sink.publish(&slot.meta, &slot.pixels) {
            Publish::Taken => {}
            Publish::Acked => {
                // the sink acknowledged it at once: the slot is free again
                slot.release();
                self.acks += 1;
                self.surfaces[i].stalled = false;
            }
            Publish::Refused => {
                slot.release();
                self.dropped += 1;
            }
        }
        Ok(())
    }

    /// UNMAP: forget `surface_id`'s frames of this epoch; frames of it still to come are ignored. A later epoch (a new
    /// stream) makes the surface live again.
    pub fn unmap(&mut self, surface_id: u32, epoch: u64, sink: &mut dyn Sink) {
        let Some(i) = self.find(surface_id) else { return };
        let s = &self.surfaces[i];
        if !s.have_epoch || s.epoch != epoch || s.gone {
            return;
        }
        self.withdraw(i, sink);
    }

    fn withdraw(&mut self, i: usize, sink: &mut dyn Sink) {
        self.discard(i);
        let s = &mut self.surfaces[i];
        (s.gone, s.stalled, s.dropped) = (true, false, None);
        sink.unmap(s.surface_id, s.epoch);
    }

    /// Ring `ring` closed: every surface that came from it is forgotten (its frames are not published again).
    pub fn ring_closed(&mut self, ring: u32, sink: &mut dyn Sink) {
        for i in 0..self.surfaces.len() {
            let s = &self.surfaces[i];
            if s.used && !s.gone && s.ring == ring {
                self.withdraw(i, sink);
            }
        }
    }

    /// The presenter took {surface_id, frame, epoch}: the slot this pool gave that frame is free. An ACK also clears a
    /// stalled surface; one for a frame this pool no longer holds is ignored.
    pub fn ack(&mut self, surface_id: u32, frame: u64, epoch: u64) {
        let Some(i) = self.find(surface_id).filter(|&i| !self.surfaces[i].gone) else {
            return;
        };
        let s = &mut self.surfaces[i];
        if let Some(slot) = s
            .slot
            .iter_mut()
            .find(|x| x.state == State::InFlight && x.holds(frame, epoch))
        {
            slot.release();
            self.acks += 1;
            s.stalled = false; // a late ACK says the presenter is alive again
        }
    }

    /// Stalled presenters: a slot whole for [`STALL_NS`] (CLOCK_MONOTONIC `now`) stalls its surface.
    pub fn tick(&mut self, now: u64) {
        for s in self.surfaces.iter_mut() {
            if !s.used || s.gone || s.stalled {
                continue;
            }
            let late = s.slot.iter().any(|x| {
                x.state == State::InFlight
                    && x.published_ns != 0
                    && now >= x.published_ns
                    && now - x.published_ns >= STALL_NS
            });
            if late {
                s.stalled = true;
                self.stalled += 1;
            }
        }
    }

    pub fn stats(&self) -> Stats {
        Stats {
            surfaces: self.surfaces.iter().filter(|s| s.used && !s.gone).count() as u64,
            dropped: self.dropped,
            partial: self.partial,
            stalled: self.stalled,
            acks: self.acks,
        }
    }
}
