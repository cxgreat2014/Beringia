// SPDX-License-Identifier: GPL-2.0-only
//! Reading the VAIL v2 section (native/include/beringia/vail2.h) that beringia-relay writes: the header's checks when
//! it is mapped, and a surface's latest frame under its seqlock. Nothing here depends on Windows: the memory is any
//! mapping of the section, and the tests make one in a buffer.
use beringia_wire::{
    vail2_global, vail2_surface, VAIL2_DATA_OFF, VAIL2_FMT_BGRA, VAIL2_GLOBAL_BYTES, VAIL2_MAGIC, VAIL2_MAX_BYTES,
    VAIL2_MAX_SURFACES, VAIL2_SLOTS, VAIL2_SURFACE_LIVE, VAIL2_SURFACE_OFF, VAIL2_VERSION,
};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const SURFACES: usize = VAIL2_MAX_SURFACES as usize;
/// The desktop's surface id.
pub const DESKTOP: u32 = beringia_wire::VAIL2_DESKTOP;
const SLOTS: usize = VAIL2_SLOTS as usize;

/// A surface's latest frame as one stable read of its record saw it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub id: u32,
    pub window_id: u32,
    pub window_x: i32,
    pub window_y: i32,
    pub epoch: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub frame: u64,
    /// the frame's time (vail2.h: for display 2 the machine's time-stamp counter when its canvas was first drawn into; 0: none)
    pub time: u64,
    pub slot: u32,
    pub slot_size: u64,
    pub slot_off: [u64; SLOTS],
}

impl Snapshot {
    /// The slot's offset in the section.
    pub fn offset(&self) -> u64 {
        self.slot_off[self.slot as usize]
    }

    /// The geometry and slots fit a section of `bytes`: BGRA, 1..=16384 pixels a side, the two slots page-aligned,
    /// side by side, each holding stride * height, inside the section after its header page.
    pub fn valid(&self, bytes: u64) -> bool {
        let payload = self.stride as u64 * self.height as u64;
        self.width != 0
            && self.height != 0
            && self.width <= 16384
            && self.height <= 16384
            && self.format == VAIL2_FMT_BGRA
            && self.stride as u64 >= self.width as u64 * 4
            && self.slot_size >= payload
            && self.slot_size.is_multiple_of(4096)
            && self.slot_off[1] == self.slot_off[0] + self.slot_size
            && self.slot_off.iter().all(|&o| {
                o >= VAIL2_DATA_OFF as u64 && o.is_multiple_of(4096) && o <= bytes && self.slot_size <= bytes - o
            })
    }
}

fn load32(p: *const u32) -> u32 {
    // SAFETY: an aligned word of the mapped section, written by another process with release
    unsafe { (*(p as *const AtomicU32)).load(Ordering::Acquire) }
}

fn load64(p: *const u64) -> u64 {
    // SAFETY: as load32
    unsafe { (*(p as *const AtomicU64)).load(Ordering::Acquire) }
}

/// A mapped section: its base and the bytes the mapping has.
#[derive(Clone, Copy, Debug)]
pub struct View {
    base: *const u8,
    region: usize,
    bytes: u64,
}

impl View {
    /// Checks the header of the section mapped at `base` (`region` bytes mapped): the magic and version, a size
    /// between the header page and 256 MiB that the mapping holds, at most VAIL2_MAX_SURFACES live surfaces, and every
    /// live surface's slots inside it.
    ///
    /// # Safety
    /// `base` maps `region` bytes, readable while the View is used.
    pub unsafe fn new(base: *const u8, region: usize) -> Result<View, String> {
        if region < VAIL2_DATA_OFF as usize || region < VAIL2_GLOBAL_BYTES as usize {
            return Err(format!("the mapping ({region} bytes) is smaller than the header page"));
        }
        let g = base as *const vail2_global;
        let (magic, version) = (
            load32(std::ptr::addr_of!((*g).magic)),
            load32(std::ptr::addr_of!((*g).version)),
        );
        if magic != VAIL2_MAGIC || version != VAIL2_VERSION {
            return Err(format!(
                "not a VAIL v2 section of version {VAIL2_VERSION}: magic {magic:#x}, version {version}"
            ));
        }
        let bytes = load64(std::ptr::addr_of!((*g).bytes));
        if bytes < VAIL2_DATA_OFF as u64 || bytes > VAIL2_MAX_BYTES as u64 || bytes > region as u64 {
            return Err(format!(
                "section size {bytes} is outside {VAIL2_DATA_OFF}..{} (the mapping has {region})",
                VAIL2_MAX_BYTES
            ));
        }
        let surfaces = load32(std::ptr::addr_of!((*g).surfaces));
        if surfaces > VAIL2_MAX_SURFACES {
            return Err(format!("{surfaces} surfaces, more than {VAIL2_MAX_SURFACES}"));
        }
        let v = View { base, region, bytes };
        for i in 0..SURFACES {
            let r = v.record(i);
            if load32(std::ptr::addr_of!((*r).flags)) & VAIL2_SURFACE_LIVE == 0 {
                continue;
            }
            let s = plain(r);
            if !s.valid(bytes) {
                return Err(format!(
                    "surface {} (entry {i}) has a slot outside the section: {s:?}",
                    s.id
                ));
            }
        }
        Ok(v)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn region(&self) -> usize {
        self.region
    }

    fn record(&self, i: usize) -> *const vail2_surface {
        // SAFETY: entry i of the table in the header page (checked mapped in new)
        unsafe { (self.base.add(VAIL2_SURFACE_OFF as usize) as *const vail2_surface).add(i) }
    }

    /// The writer marked the section stopped (STOP, or the relay ended and removed it).
    pub fn stopped(&self) -> bool {
        // SAFETY: the global header
        load32(unsafe { std::ptr::addr_of!((*(self.base as *const vail2_global)).stop) }) != 0
    }

    /// The live entries: (entry, surface id).
    pub fn live(&self) -> Vec<(usize, u32)> {
        (0..SURFACES)
            .filter_map(|i| {
                let r = self.record(i);
                // SAFETY: the record's words
                unsafe {
                    (load32(std::ptr::addr_of!((*r).flags)) & VAIL2_SURFACE_LIVE != 0)
                        .then(|| (i, load32(std::ptr::addr_of!((*r).id))))
                }
            })
            .collect()
    }

    /// Entry `i`'s latest frame, read under its seqlock: publish_seq even before and unchanged after the fields are
    /// read. None while it moves (64 tries), when it is not live, has no frame yet, or its geometry does not fit.
    /// The writer does not reuse that slot until it is ACKed (or the reader stalled for the relay's --stall-ms).
    pub fn latest(&self, i: usize) -> Option<Snapshot> {
        let r = self.record(i);
        for _ in 0..64 {
            // SAFETY: the record's words
            unsafe {
                let before = load64(std::ptr::addr_of!((*r).publish_seq));
                if before & 1 != 0 {
                    std::hint::spin_loop();
                    continue;
                }
                if load32(std::ptr::addr_of!((*r).flags)) & VAIL2_SURFACE_LIVE == 0 {
                    return None;
                }
                let s = plain(r);
                let after = load64(std::ptr::addr_of!((*r).publish_seq));
                if before != after {
                    continue;
                }
                if s.slot as usize >= SLOTS || s.frame == 0 {
                    return None;
                }
                return s.valid(self.bytes).then_some(s);
            }
        }
        None
    }

    /// A snapshot's pixels (stride * height bytes at its slot).
    pub fn pixels(&self, s: &Snapshot) -> &[u8] {
        let len = s.stride as usize * s.height as usize;
        // SAFETY: Snapshot::valid: the slot lies inside the section, which the mapping holds
        unsafe { std::slice::from_raw_parts(self.base.add(s.offset() as usize), len) }
    }
}

/// The record's fields, each loaded with acquire.
///
/// # Safety
/// `r` points into the mapped table.
unsafe fn plain(r: *const vail2_surface) -> Snapshot {
    Snapshot {
        id: load32(std::ptr::addr_of!((*r).id)),
        window_id: load32(std::ptr::addr_of!((*r).window_id)),
        window_x: load32(std::ptr::addr_of!((*r).window_x) as *const u32) as i32,
        window_y: load32(std::ptr::addr_of!((*r).window_y) as *const u32) as i32,
        epoch: load64(std::ptr::addr_of!((*r).epoch)),
        width: load32(std::ptr::addr_of!((*r).width)),
        height: load32(std::ptr::addr_of!((*r).height)),
        stride: load32(std::ptr::addr_of!((*r).stride)),
        format: load32(std::ptr::addr_of!((*r).format)),
        frame: load64(std::ptr::addr_of!((*r).latest_frame)),
        time: load64(std::ptr::addr_of!((*r).time)),
        slot: load32(std::ptr::addr_of!((*r).latest_slot)),
        slot_size: load64(std::ptr::addr_of!((*r).slot_size)),
        slot_off: [
            load64(std::ptr::addr_of!((*r).slot_off[0])),
            load64(std::ptr::addr_of!((*r).slot_off[1])),
        ],
    }
}

/// Writing a section the way beringia-relay does: for the tests (here and on Windows) that stand in for it.
pub mod fake {
    use super::*;

    pub struct Surface {
        pub id: u32,
        pub window_id: u32,
        pub window_x: i32,
        pub window_y: i32,
        pub epoch: u64,
        pub width: u32,
        pub height: u32,
        pub time: u64,
    }

    /// The header of a `bytes` section at `base`, with no surface.
    ///
    /// # Safety
    /// `base` maps at least the header page, writable.
    pub unsafe fn init(base: *mut u8, bytes: u64) {
        std::ptr::write_bytes(base, 0, VAIL2_DATA_OFF as usize);
        let g = base as *mut vail2_global;
        (*g).magic = VAIL2_MAGIC;
        (*g).version = VAIL2_VERSION;
        (*g).bytes = bytes;
    }

    /// Mark the section stopped (as `beringia-relay` does on shutdown / exit).
    ///
    /// # Safety
    /// `base` maps at least the header page, writable.
    pub unsafe fn stop(base: *mut u8) {
        let g = base as *mut vail2_global;
        AtomicU32::from_ptr(std::ptr::addr_of_mut!((*g).stop)).store(1, Ordering::Release);
    }

    /// Entry `i` of the table.
    ///
    /// # Safety
    /// `base` maps the header page, writable.
    pub unsafe fn record(base: *mut u8, i: usize) -> *mut vail2_surface {
        (base.add(VAIL2_SURFACE_OFF as usize) as *mut vail2_surface).add(i)
    }

    /// Frame `frame` of `s` into `slot` of entry `i`, whose slots start at `off` (two of align4k(w * 4 * h)), under
    /// the seqlock; `fill` makes the pixels. The surface becomes live.
    ///
    /// # Safety
    /// `base` maps the section, writable, and the slots lie inside it.
    pub unsafe fn publish(
        base: *mut u8,
        i: usize,
        off: u64,
        s: &Surface,
        frame: u64,
        slot: u32,
        fill: &dyn Fn(&mut [u8]),
    ) {
        let r = record(base, i);
        let stride = s.width * 4;
        let slot_size = (stride as u64 * s.height as u64).div_ceil(4096) * 4096;
        let seq = (*r).publish_seq;
        (*(std::ptr::addr_of_mut!((*r).publish_seq) as *const AtomicU64)).store(seq + 1, Ordering::Release);
        (*r).id = s.id;
        (*r).window_id = s.window_id;
        (*r).time = s.time;
        (*r).window_x = s.window_x;
        (*r).window_y = s.window_y;
        (*r).epoch = s.epoch;
        (*r).width = s.width;
        (*r).height = s.height;
        (*r).stride = stride;
        (*r).format = VAIL2_FMT_BGRA;
        (*r).slot_off = [off, off + slot_size];
        (*r).slot_size = slot_size;
        let px = std::slice::from_raw_parts_mut(
            base.add((off + slot as u64 * slot_size) as usize),
            (stride * s.height) as usize,
        );
        fill(px);
        (*r).latest_frame = frame;
        (*r).latest_slot = slot;
        (*(std::ptr::addr_of_mut!((*r).flags) as *const AtomicU32)).store(VAIL2_SURFACE_LIVE, Ordering::Release);
        (*(std::ptr::addr_of_mut!((*r).publish_seq) as *const AtomicU64)).store(seq + 2, Ordering::Release);
        let g = base as *mut vail2_global;
        let live = (0..SURFACES)
            .filter(|&k| (*record(base, k)).flags & VAIL2_SURFACE_LIVE != 0)
            .count();
        (*g).surfaces = live as u32;
    }

    /// Entry `i` withdrawn.
    ///
    /// # Safety
    /// As [`publish`].
    pub unsafe fn withdraw(base: *mut u8, i: usize) {
        std::ptr::write_bytes(record(base, i), 0, 1);
        let g = base as *mut vail2_global;
        (*g).surfaces = (*g).surfaces.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;

    fn section(bytes: usize) -> Vec<u64> {
        vec![0u64; bytes / 8]
    }

    fn a() -> Surface {
        Surface {
            id: 101,
            window_id: 7001,
            window_x: 11,
            window_y: -7,
            epoch: 11,
            width: 64,
            height: 32,
            time: 0,
        }
    }

    #[test]
    fn a_snapshot_has_the_frames_time() {
        let mut mem = section(0x9000);
        let base = mem.as_mut_ptr() as *mut u8;
        unsafe {
            init(base, 0x9000);
            publish(base, 3, 0x1000, &Surface { time: 777, ..a() }, 41, 1, &|p| p.fill(1));
            assert_eq!(View::new(base, 0x9000).unwrap().latest(3).unwrap().time, 777);
        }
    }

    #[test]
    fn a_published_frame_is_read_whole() {
        let mut mem = section(0x9000);
        let base = mem.as_mut_ptr() as *mut u8;
        unsafe {
            init(base, 0x9000);
            publish(base, 3, 0x1000, &a(), 41, 1, &|p| p.fill(0x5a));
            let v = View::new(base, 0x9000).unwrap();
            assert_eq!(v.live(), vec![(3, 101)]);
            let s = v.latest(3).unwrap();
            assert_eq!(
                (
                    s.id,
                    s.window_id,
                    s.window_x,
                    s.window_y,
                    s.epoch,
                    s.width,
                    s.height,
                    s.frame,
                    s.slot
                ),
                (101, 7001, 11, -7, 11, 64, 32, 41, 1)
            );
            assert_eq!(s.offset(), 0x3000);
            assert!(v.pixels(&s).iter().all(|&b| b == 0x5a));
            assert!(!v.stopped());
        }
    }

    #[test]
    fn a_publish_in_flight_is_not_read() {
        let mut mem = section(0x9000);
        let base = mem.as_mut_ptr() as *mut u8;
        unsafe {
            init(base, 0x9000);
            publish(base, 0, 0x1000, &a(), 1, 0, &|_| {});
            (*record(base, 0)).publish_seq += 1; // odd: the writer is copying
            let v = View::new(base, 0x9000).unwrap();
            assert_eq!(v.latest(0), None);
        }
    }

    #[test]
    fn the_header_is_checked() {
        let mut mem = section(0x9000);
        let base = mem.as_mut_ptr() as *mut u8;
        unsafe {
            init(base, 0x9000);
            (*(base as *mut vail2_global)).version = 3;
            assert!(View::new(base, 0x9000).unwrap_err().contains("version 3"));
            init(base, 0xa000);
            assert!(View::new(base, 0x9000).unwrap_err().contains("outside"));
            init(base, 0x9000);
            publish(base, 0, 0x7000, &a(), 1, 0, &|_| {}); // slot 1 past the end
            assert!(View::new(base, 0x9000).unwrap_err().contains("slot outside"));
        }
    }
}
