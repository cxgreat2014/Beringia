// SPDX-License-Identifier: GPL-2.0-or-later
//! The GPU images a PRESENT can name. ADR 0008 stage 3's xm2v_texture_display_register (xnu_m2v.h, called by the
//! plugin after a sync) makes a ring's serving process register one per IOSurface-backed display texture by (ring,
//! surface id); it hands it to the supervisor over the ring's image channel ([`Reg`], with a memfd holding the
//! texture's pixels: a regular file the supervisor maps). `resource_id` is dzn's id for the same image, for a later
//! same-device import. The table holds [`CAPACITY`] images; the oldest is replaced when it is full (a daemon-local
//! capacity, not an ABI value: image-lookup.md section 3/8).
use std::collections::HashMap;
use std::os::fd::RawFd;

pub const CAPACITY: usize = 128;

/// One registration on a ring's image channel (with the image's fd, SCM_RIGHTS, or none). `reserved` nonzero: a fused
/// registration's sequence, which the supervisor ACKs.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg {
    pub ring: u32,
    pub surface_id: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub bytes_per_row: u32,
    pub seed: u64,
    pub resource_id: u64,
    pub reserved: u64,
    /// [`REG_DISPLAY2`]: not an image but the mark that the image of (ring, surface_id) at seed is display 2's frame
    pub flags: u64,
}

/// Reg.flags: xnu_m2v.h's xm2v_texture_display2_frame.
pub const REG_DISPLAY2: u64 = 1;
/// Reg.flags: pooled display memfd slot (1-based slot id in the upper 32 bits of `flags`).
/// First registration of a slot carries its memfd via SCM_RIGHTS; subsequent uses pass fd = -1
/// and reuse the supervisor's cached mapping.
pub const REG_POOL_SLOT: u64 = 1 << 1;

/// Marks `reg` as using persistent pooled memfd `slot_id` (1-based).
pub fn reg_with_pool_slot(reg: &mut Reg, slot_id: u32) {
    debug_assert!(slot_id != 0);
    reg.flags = (reg.flags & 0xffff_ffff) | REG_POOL_SLOT | ((slot_id as u64) << 32);
}

/// The 1-based pool slot id carried by `reg`, if any.
pub fn reg_pool_slot(reg: &Reg) -> Option<u32> {
    if reg.flags & REG_POOL_SLOT != 0 {
        let slot = (reg.flags >> 32) as u32;
        (slot != 0).then_some(slot)
    } else {
        None
    }
}

/// The mark that `ring`'s image of `surface_id` at `seed` is a frame of display 2, composed at `time` (the machine's
/// time-stamp counter as the plugin read it; it travels in `resource_id`, which a mark has no other use for).
pub fn display2_mark(ring: u32, surface_id: u32, seed: u64, time: u64) -> Reg {
    Reg {
        ring,
        surface_id,
        seed,
        resource_id: time,
        flags: REG_DISPLAY2,
        ..Default::default()
    }
}

/// The time a display 2 mark carries (0: none, or not a mark).
pub fn display2_time(mark: &Reg) -> u64 {
    if mark.flags & REG_DISPLAY2 != 0 {
        mark.resource_id
    } else {
        0
    }
}

/// The supervisor's answer to a fused registration.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ack {
    pub ring: u32,
    pub status: i32,
    pub sequence: u64,
}

/// 'BGRA': B,G,R,X in memory, the same bytes as the viewer pool's XRGB8888.
pub const BGRA: u32 = 0x4247_5241;

#[derive(Default)]
pub struct Entry {
    pub ring: u32,
    pub surface_id: u32,
    pub seed: u64, // the IOSurface seed the image was made from: a newer seed is newer content
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub bytes_per_row: u32,
    pub resource_id: u64,
    fd: RawFd,
    shm: Option<(*const u8, usize)>, // the image mapped here, read-only
    pooled: bool,                    // true: shm is owned by Table::pool, not this Entry
    order: u64,                      // registration order: the oldest is replaced when the table is full
    pub visible_at_ns: u64,          // B7 fault injection: hidden from lookup until this time (0: now)
}

struct PooledMem {
    fd: RawFd,
    shm: (*const u8, usize),
}

impl PooledMem {
    fn close(&mut self) {
        if self.fd >= 0 {
            // SAFETY: this pool slot's fd
            unsafe { libc::close(self.fd) };
            self.fd = -1;
        }
        let (p, len) = self.shm;
        if !p.is_null() && len != 0 {
            // SAFETY: this pool slot's mapping
            unsafe { libc::munmap(p as *mut libc::c_void, len) };
            self.shm = (std::ptr::null(), 0);
        }
    }
}

impl Entry {
    /// The image's pixels as this process maps them.
    pub fn pixels(&self) -> Option<&[u8]> {
        // SAFETY: shm is a read-only mapping of len bytes, unmapped only by close() or Table::drop_ring/drop
        self.shm.map(|(p, len)| unsafe { std::slice::from_raw_parts(p, len) })
    }

    fn close(&mut self) {
        if !self.pooled {
            if self.fd >= 0 {
                // SAFETY: the image's fd, this entry's
                unsafe { libc::close(self.fd) };
            }
            if let Some((p, len)) = self.shm.take() {
                // SAFETY: this entry's mapping
                unsafe { libc::munmap(p as *mut libc::c_void, len) };
            }
        } else {
            self.shm = None;
        }
        self.fd = -1;
        self.pooled = false;
    }
}

pub struct Table {
    slots: Vec<Option<Entry>>,
    pool: HashMap<(u32, u32), PooledMem>,
    order: u64,
    /// BERINGIA_DISPLAY_PENDING_HOLD_MS (B7 fault injection), in ns; 0 leaves images visible at once.
    pub hold_ns: u64,
}

impl Default for Table {
    fn default() -> Self {
        Table {
            slots: (0..CAPACITY).map(|_| None).collect(),
            pool: HashMap::new(),
            order: 0,
            hold_ns: 0,
        }
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        for s in self.slots.iter_mut().flatten() {
            s.close();
        }
        for (_, mut pm) in self.pool.drain() {
            pm.close();
        }
    }
}

/// The CPU view of a regular file (a memfd): read-only, its whole size; None for anything else (dzn's OPAQUE_FD is
/// not expected to be mappable, image-lookup.md section 8: such a registration answers UNKNOWN, never SHOWN).
fn map_regular(fd: RawFd) -> Option<(*const u8, usize)> {
    // SAFETY: fstat into a zeroed stat, then a read-only shared mapping of the file
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(fd, &mut st) != 0 || st.st_mode & libc::S_IFMT != libc::S_IFREG || st.st_size <= 0 {
            return None;
        }
        let p = libc::mmap(
            std::ptr::null_mut(),
            st.st_size as usize,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        );
        (p != libc::MAP_FAILED).then_some((p as *const u8, st.st_size as usize))
    }
}

impl Table {
    /// The image a display 2 mark names: (ring, surface id) with the mark's seed or a newer one.
    pub fn display2_frame(&self, mark: &Reg) -> Option<&Entry> {
        if mark.flags & REG_DISPLAY2 == 0 {
            return None;
        }
        self.find(mark.ring, mark.surface_id)
            .filter(|e| e.seed >= mark.seed && e.shm.is_some())
    }

    pub fn find(&self, ring: u32, surface_id: u32) -> Option<&Entry> {
        self.slots
            .iter()
            .flatten()
            .find(|e| e.ring == ring && e.surface_id == surface_id)
    }

    fn find_index(&self, ring: u32, surface_id: u32) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| matches!(s, Some(e) if e.ring == ring && e.surface_id == surface_id))
    }

    fn visible_at(&self, now_ns: u64) -> u64 {
        if self.hold_ns != 0 {
            now_ns + self.hold_ns
        } else {
            0
        }
    }

    /// Takes a registration from a ring's serving process (and `fd`, which it keeps or closes). A newer seed replaces
    /// the old image of the same surface; a repeated seed with a valid fd is the same image and `fd` is closed; a
    /// registration without an image is a seed and geometry update (the plugin synced the same texture again); one
    /// that names no surface or size retires the surface's image. True when an image with a CPU view is installed.
    pub fn put(&mut self, reg: &Reg, fd: RawFd, now_ns: u64) -> bool {
        let close_fd = |fd: RawFd| {
            if fd >= 0 {
                // SAFETY: a descriptor handed to this table, not kept
                unsafe { libc::close(fd) };
            }
        };
        let at = self.find_index(reg.ring, reg.surface_id);
        if reg.surface_id == 0 || reg.width == 0 || reg.height == 0 {
            // retirement: a released texture names no image
            if let Some(i) = at {
                if let Some(mut e) = self.slots[i].take() {
                    e.close();
                }
            }
            close_fd(fd);
            return true;
        }
        let visible_at = self.visible_at(now_ns);
        if let Some(slot_id) = reg_pool_slot(reg) {
            if fd >= 0 {
                let Some(shm) = map_regular(fd) else {
                    close_fd(fd);
                    return false;
                };
                if let Some(mut prev) = self.pool.insert((reg.ring, slot_id), PooledMem { fd, shm }) {
                    prev.close();
                }
            }
            let Some(pm) = self.pool.get(&(reg.ring, slot_id)) else {
                return false;
            };
            let shm = pm.shm;
            let i = at
                .or_else(|| self.slots.iter().position(Option::is_none))
                .unwrap_or_else(|| {
                    (0..CAPACITY)
                        .min_by_key(|&i| self.slots[i].as_ref().map(|e| e.order).unwrap_or(0))
                        .unwrap()
                });
            if let Some(mut old) = self.slots[i].take() {
                old.close();
            }
            self.order += 1;
            self.slots[i] = Some(Entry {
                ring: reg.ring,
                surface_id: reg.surface_id,
                seed: reg.seed,
                width: reg.width,
                height: reg.height,
                pixel_format: reg.pixel_format,
                bytes_per_row: reg.bytes_per_row,
                resource_id: reg.resource_id,
                fd: -1,
                shm: Some(shm),
                pooled: true,
                order: self.order,
                visible_at_ns: visible_at,
            });
            return true;
        }
        if let Some(i) = at {
            let e = self.slots[i].as_mut().unwrap();
            if fd < 0 {
                e.seed = reg.seed;
                e.width = reg.width;
                e.height = reg.height;
                e.pixel_format = reg.pixel_format;
                e.bytes_per_row = reg.bytes_per_row;
                e.resource_id = reg.resource_id;
                e.visible_at_ns = visible_at;
                return e.shm.is_some();
            }
            if e.seed == reg.seed && e.fd >= 0 {
                close_fd(fd);
                return e.shm.is_some();
            }
        }
        let i = at
            .or_else(|| self.slots.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                // full: the oldest goes
                (0..CAPACITY)
                    .min_by_key(|&i| self.slots[i].as_ref().map(|e| e.order).unwrap_or(0))
                    .unwrap()
            });
        if let Some(mut old) = self.slots[i].take() {
            old.close();
        }
        self.order += 1;
        let shm = if fd >= 0 { map_regular(fd) } else { None };
        let installed = shm.is_some();
        self.slots[i] = Some(Entry {
            ring: reg.ring,
            surface_id: reg.surface_id,
            seed: reg.seed,
            width: reg.width,
            height: reg.height,
            pixel_format: reg.pixel_format,
            bytes_per_row: reg.bytes_per_row,
            resource_id: reg.resource_id,
            fd,
            shm,
            pooled: false,
            order: self.order,
            visible_at_ns: visible_at,
        });
        installed
    }

    /// A ring's images cannot be shown any more (its process ended, or its channel closed).
    pub fn drop_ring(&mut self, ring: u32) {
        for s in self.slots.iter_mut() {
            if matches!(s, Some(e) if e.ring == ring) {
                s.take().unwrap().close();
            }
        }
        let keys: Vec<(u32, u32)> = self.pool.keys().copied().filter(|&(r, _)| r == ring).collect();
        for k in keys {
            if let Some(mut pm) = self.pool.remove(&k) {
                pm.close();
            }
        }
    }

    pub fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memfd(bytes: &[u8]) -> RawFd {
        // SAFETY: a memfd written with bytes
        unsafe {
            let fd = libc::memfd_create(c"img".as_ptr(), libc::MFD_CLOEXEC);
            assert!(libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) == bytes.len() as isize);
            fd
        }
    }

    fn reg(ring: u32, sid: u32, seed: u64) -> Reg {
        Reg {
            ring,
            surface_id: sid,
            width: 2,
            height: 1,
            pixel_format: BGRA,
            bytes_per_row: 8,
            seed,
            ..Default::default()
        }
    }

    #[test]
    fn the_wire_sizes() {
        assert_eq!(std::mem::size_of::<Reg>(), 56);
        assert_eq!(std::mem::size_of::<Ack>(), 16);
    }

    #[test]
    fn display_2s_frame_is_the_registered_image_at_its_seed_or_newer() {
        let mut t = Table::default();
        t.put(&reg(2, 9, 10), memfd(&[7; 8]), 0);
        let mark = |seed| Reg {
            ring: 2,
            surface_id: 9,
            seed,
            flags: REG_DISPLAY2,
            ..Default::default()
        };
        assert_eq!(t.display2_frame(&mark(10)).map(|e| e.seed), Some(10));
        assert_eq!(
            t.display2_frame(&mark(9)).map(|e| e.seed),
            Some(10),
            "a newer image of the surface is newer content"
        );
        assert!(
            t.display2_frame(&mark(11)).is_none(),
            "the frame's own image has not come"
        );
        assert!(
            t.display2_frame(&Reg { ring: 3, ..mark(10) }).is_none(),
            "another ring's surface"
        );
        assert!(t.display2_frame(&Reg { flags: 0, ..mark(10) }).is_none(), "not marked");
    }

    #[test]
    fn display_2s_mark_carries_the_time_its_frame_was_composed_at() {
        let m = display2_mark(2, 9, 10, 777);
        assert_eq!((m.ring, m.surface_id, m.seed, m.flags), (2, 9, 10, REG_DISPLAY2));
        assert_eq!(display2_time(&m), 777);
        assert_eq!(m.reserved, 0, "not a fused registration: nothing is ACKed");
        assert_eq!(
            display2_time(&reg(2, 9, 10)),
            0,
            "an image's registration is not a mark"
        );
    }

    #[test]
    fn an_image_is_found_by_ring_and_surface() {
        let mut t = Table::default();
        assert!(t.put(&reg(3, 7, 10), memfd(&[1, 2, 3, 4, 5, 6, 7, 8]), 0));
        let e = t.find(3, 7).unwrap();
        assert_eq!(e.pixels().unwrap(), &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(t.find(3, 8).is_none() && t.find(4, 7).is_none());
    }

    #[test]
    fn a_newer_seed_replaces_and_an_update_keeps_the_pixels() {
        let mut t = Table::default();
        t.put(&reg(1, 1, 10), memfd(&[1; 8]), 0);
        t.put(&reg(1, 1, 11), memfd(&[2; 8]), 0);
        assert_eq!(t.len(), 1);
        assert_eq!(t.find(1, 1).unwrap().pixels().unwrap(), &[2; 8]);
        assert!(
            t.put(&reg(1, 1, 12), -1, 0),
            "a seed update without an image keeps the mapping"
        );
        let e = t.find(1, 1).unwrap();
        assert_eq!((e.seed, e.pixels().unwrap()), (12, &[2u8; 8][..]));
    }

    #[test]
    fn a_registration_without_a_surface_retires_it() {
        let mut t = Table::default();
        t.put(&reg(1, 1, 10), memfd(&[1; 8]), 0);
        assert!(t.put(
            &Reg {
                ring: 1,
                surface_id: 1,
                ..Default::default()
            },
            -1,
            0
        ));
        assert!(t.is_empty());
    }

    #[test]
    fn a_full_table_replaces_the_oldest() {
        let mut t = Table::default();
        for sid in 1..=CAPACITY as u32 {
            t.put(&reg(1, sid, 1), memfd(&[0; 8]), 0);
        }
        t.put(&reg(1, 1000, 1), memfd(&[0; 8]), 0);
        assert_eq!(t.len(), CAPACITY);
        assert!(t.find(1, 1).is_none(), "the oldest went");
        assert!(t.find(1, 2).is_some() && t.find(1, 1000).is_some());
    }

    #[test]
    fn a_ring_that_ended_takes_its_images() {
        let mut t = Table::default();
        t.put(&reg(1, 1, 1), memfd(&[0; 8]), 0);
        t.put(&reg(2, 1, 1), memfd(&[0; 8]), 0);
        t.drop_ring(1);
        assert!(t.find(1, 1).is_none() && t.find(2, 1).is_some());
    }

    #[test]
    fn a_hold_hides_an_image_for_a_while() {
        let mut t = Table::default();
        t.hold_ns = 5_000_000;
        t.put(&reg(1, 1, 1), memfd(&[0; 8]), 100);
        assert_eq!(t.find(1, 1).unwrap().visible_at_ns, 5_000_100);
    }

    #[test]
    fn pooled_slot_reuses_mapping_without_fd_and_frees_on_drop_ring() {
        let mut t = Table::default();
        let fd1 = memfd(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let fd1_dup = unsafe { libc::dup(fd1) };
        assert!(fd1_dup >= 0);

        let mut r1 = reg(2, 10, 1);
        reg_with_pool_slot(&mut r1, 1);
        assert_eq!(reg_pool_slot(&r1), Some(1));
        assert!(t.put(&r1, fd1, 0));
        assert_eq!(t.find(2, 10).unwrap().pixels().unwrap(), &[1, 2, 3, 4, 5, 6, 7, 8]);

        // Rewrite slot 1 in place via fd1_dup, then register slot 1 again with fd = -1.
        unsafe {
            assert_eq!(libc::pwrite(fd1_dup, [9u8; 8].as_ptr() as *const libc::c_void, 8, 0), 8);
        }
        let mut r2 = reg(2, 10, 2);
        reg_with_pool_slot(&mut r2, 1);
        assert!(t.put(&r2, -1, 0));
        assert_eq!(t.find(2, 10).unwrap().seed, 2);
        assert_eq!(t.find(2, 10).unwrap().pixels().unwrap(), &[9; 8]);

        // Unregistered slot with fd = -1 fails cleanly.
        let mut r_bad = reg(2, 11, 1);
        reg_with_pool_slot(&mut r_bad, 99);
        assert!(!t.put(&r_bad, -1, 0));

        // Another surface can reuse slot 1 after retirement; drop_ring clears pool entries for ring 2 only.
        let mut r_other_ring = reg(3, 10, 1);
        reg_with_pool_slot(&mut r_other_ring, 1);
        assert!(t.put(&r_other_ring, memfd(&[4; 8]), 0));

        t.drop_ring(2);
        assert!(t.find(2, 10).is_none());
        assert!(!t.pool.contains_key(&(2, 1)));
        assert_eq!(t.find(3, 10).unwrap().pixels().unwrap(), &[4; 8]);
        assert!(t.pool.contains_key(&(3, 1)));
        unsafe { libc::close(fd1_dup) };
    }
}
