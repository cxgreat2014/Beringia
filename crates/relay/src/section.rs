// SPDX-License-Identifier: GPL-2.0-only
//! The VAIL v2 section (native/include/beringia/vail2.h): a file in the DAX mount that Windows maps as a named
//! section. Each surface gets two page-aligned slots from the section's own allocator; a frame goes into a slot the
//! reader has ACKed (or that the stall policy released), under the surface record's seqlock. A surface that does not
//! fit is refused whole, never written in part; a region freed by UNMAP lets it try again.
//!
//! One relay per section: [`Lock`] is an abstract unix socket named after the section's file, held for the process's
//! life (it goes with the process, whatever ends it, and needs nothing of the file system the section is on). The
//! section file of a relay that died is then the new relay's to take over: the same file, its header written anew.
//! Not replaced: on WSLg's DAX mount a file cannot be unlinked (EINVAL) and lives while a Windows reader (the window,
//! the control panel's preview) has its section open, so a new file cannot be made beside it, and those readers keep
//! the mapping they have and see the new relay in it.
use beringia_wire::{
    bgr_link2_surface, vail2_global, vail2_surface, VAIL2_DATA_OFF, VAIL2_FMT_BGRA, VAIL2_MAGIC, VAIL2_MAX_BYTES,
    VAIL2_MAX_SURFACES, VAIL2_SLOTS, VAIL2_SURFACE_LIVE, VAIL2_SURFACE_OFF, VAIL2_VERSION,
};
use std::ffi::CString;
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const SURFACES: usize = VAIL2_MAX_SURFACES as usize;
const SLOTS: usize = VAIL2_SLOTS as usize;
const MAX_FREE: usize = 64;

pub fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

fn align4k(n: u64) -> u64 {
    (n + 4095) & !4095
}

/// The section's lock: see the module's text.
pub struct Lock(RawFd);

impl Lock {
    /// Takes the lock of `file`, or says which process has it.
    pub fn take(file: &str) -> Result<Lock, String> {
        // FNV-1a 64 of the path: a name that fits sun_path whatever the path's length
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in file.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
        let name = format!("beringia-relay-{h:016x}");
        // SAFETY: an AF_UNIX socket bound to an abstract name (sun_path[0] == 0), connect and getsockopt
        unsafe {
            let mut sa: libc::sockaddr_un = std::mem::zeroed();
            sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
            for (i, b) in name.bytes().enumerate() {
                sa.sun_path[1 + i] = b as libc::c_char;
            }
            let len = (size_of::<libc::sa_family_t>() + 1 + name.len()) as libc::socklen_t;
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
            if fd < 0 {
                return Err(format!("lock: socket: {}", std::io::Error::last_os_error()));
            }
            if libc::bind(fd, &sa as *const _ as *const libc::sockaddr, len) == 0 && libc::listen(fd, 1) == 0 {
                return Ok(Lock(fd));
            }
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            if e.raw_os_error() != Some(libc::EADDRINUSE) {
                return Err(format!("lock {name}: {e}"));
            }
            let c = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
            let mut uc: libc::ucred = std::mem::zeroed();
            let mut ulen = size_of::<libc::ucred>() as libc::socklen_t;
            let who = if c >= 0
                && libc::connect(c, &sa as *const _ as *const libc::sockaddr, len) == 0
                && libc::getsockopt(
                    c,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    &mut uc as *mut _ as *mut libc::c_void,
                    &mut ulen,
                ) == 0
            {
                format!("pid {}", uc.pid)
            } else {
                "another process".to_string()
            };
            if c >= 0 {
                libc::close(c);
            }
            Err(format!("{file} is relayed by {who} already"))
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: the lock's socket
        unsafe { libc::close(self.0) };
    }
}

#[derive(Clone, Copy)]
struct Region {
    off: u64,
    size: u64,
}

/// The relay's own view of one surface record; the section's record of the same index mirrors it.
#[derive(Clone, Copy, Default)]
struct Surface {
    used: bool,
    refused: bool, // it does not fit: its frames are released whole
    live: bool,    // the section has a record for it (counted in surfaces)
    id: u32,
    epoch: u64,
    slot_cap: u64,
    region_off: u64,
    region_size: u64,
    slot_off: [u64; SLOTS],
    busy: [u64; SLOTS], // the frame in flight in the slot, 0 when free
    busy_epoch: [u64; SLOTS],
    busy_ns: [u64; SLOTS], // when it was filled: the stall policy
}

/// The counters of the STATS and DONE lines.
#[derive(Default, Debug)]
pub struct Stats {
    pub published: u64,
    pub acks: u64,
    pub ignored: u64,
    pub dropped: u64,
    pub refused: u64,
    pub refused_surfaces: u64,
    pub stalled: u64, // slots released because the reader did not ACK in time
    pub stopped_frames: u64,
    pub unmaps: u64,
    pub control_seq: u64,
    /// Each frame's copy into the section, microseconds (the first million).
    pub copy_us: Vec<u32>,
}

impl Stats {
    /// The copies' 50th and 95th percentile and maximum, microseconds.
    pub fn copy_percentiles(&self) -> (u32, u32, u32) {
        if self.copy_us.is_empty() {
            return (0, 0, 0);
        }
        let mut v = self.copy_us.clone();
        v.sort_unstable();
        let at = |p: usize| v[((v.len() - 1) * p) / 100];
        (at(50), at(95), v[v.len() - 1])
    }
}

pub struct Section {
    path: String,
    fd: RawFd,
    base: *mut u8,
    bytes: usize,
    surf: [Surface; SURFACES],
    nsurfaces: u32,
    next_off: u64,
    free: Vec<Region>,
    stopped: bool,
    stall_ns: u64,
    pub stats: Stats,
}

/// A frame from the link: its surface record (geometry, window), number, epoch and pixels.
pub struct Frame<'a> {
    pub surface: &'a bgr_link2_surface,
    pub frame: u64,
    pub epoch: u64,
    pub pixels: &'a [u8],
}

impl Section {
    /// The section file `path` of `bytes` (rounded down to pages, VAIL2_DATA_OFF..=VAIL2_MAX_BYTES), made, or taken
    /// over from a dead relay (a file that is there is one's: the caller holds the [`Lock`]; see the module's text).
    pub fn create(path: &str, bytes: u64, stall_ms: u64) -> Result<Section, String> {
        if !(VAIL2_DATA_OFF as u64..=VAIL2_MAX_BYTES as u64).contains(&bytes) {
            return Err(format!(
                "section size {bytes} is outside {VAIL2_DATA_OFF}..{VAIL2_MAX_BYTES}"
            ));
        }
        let bytes = (bytes & !4095) as usize;
        let c = CString::new(path).map_err(|_| format!("{path}: a NUL in the path"))?;
        // SAFETY: open, size and map the file; its header page cleared and written anew (a dead relay's readers see
        // the new header in the mapping they have)
        unsafe {
            let fd = libc::open(c.as_ptr(), libc::O_CREAT | libc::O_RDWR | libc::O_CLOEXEC, 0o600);
            if fd < 0 {
                return Err(format!("open {path}: {}", std::io::Error::last_os_error()));
            }
            let fail = |what: &str| {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                Err(format!("{what} {path}: {e}"))
            };
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut st) < 0 {
                return fail("stat");
            }
            let had = st.st_size as usize;
            if had != bytes
                && !(had < bytes && libc::fallocate(fd, 0, 0, bytes as libc::off_t) == 0)
                && libc::ftruncate(fd, bytes as libc::off_t) < 0
            {
                return fail(&format!(
                    "size ({had} bytes there, {bytes} wanted; a dead relay's section that a Windows reader still has open cannot change size)"
                ));
            }
            let base = libc::mmap(
                std::ptr::null_mut(),
                bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if base == libc::MAP_FAILED {
                return fail("mmap");
            }
            // only the header page: a slot is written before latest_frame names it
            std::ptr::write_bytes(base as *mut u8, 0, VAIL2_DATA_OFF as usize);
            let g = base as *mut vail2_global;
            (*g).magic = VAIL2_MAGIC;
            (*g).version = VAIL2_VERSION;
            (*g).bytes = bytes as u64;
            Ok(Section {
                path: path.to_string(),
                fd,
                base: base as *mut u8,
                bytes,
                surf: [Surface::default(); SURFACES],
                nsurfaces: 0,
                next_off: VAIL2_DATA_OFF as u64,
                free: Vec::new(),
                stopped: false,
                stall_ns: stall_ms * 1_000_000,
                stats: Stats::default(),
            })
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn surfaces(&self) -> u32 {
        self.nsurfaces
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    fn global(&self) -> *mut vail2_global {
        self.base as *mut vail2_global
    }

    fn record(&self, i: usize) -> *mut vail2_surface {
        // SAFETY: entry i of the table in the header page
        unsafe { (self.base.add(VAIL2_SURFACE_OFF as usize) as *mut vail2_surface).add(i) }
    }

    fn store_u32(p: *mut u32, v: u32) {
        // SAFETY: an aligned word of the section, read by another process with acquire
        unsafe { (*(p as *const AtomicU32)).store(v, Ordering::Release) }
    }

    fn store_u64(p: *mut u64, v: u64) {
        // SAFETY: as store_u32
        unsafe { (*(p as *const AtomicU64)).store(v, Ordering::Release) }
    }

    fn publish_counts(&self) {
        // SAFETY: the global header's words
        unsafe {
            Self::store_u64(std::ptr::addr_of_mut!((*self.global()).publishes), self.stats.published);
            Self::store_u32(std::ptr::addr_of_mut!((*self.global()).surfaces), self.nsurfaces);
        }
    }

    /// Counts a control record taken (ACK, STOP, INPUT, other).
    pub fn control_taken(&mut self) {
        self.stats.control_seq += 1;
        // SAFETY: the global header's word
        unsafe {
            Self::store_u64(
                std::ptr::addr_of_mut!((*self.global()).control_seq),
                self.stats.control_seq,
            )
        };
    }

    fn find(&self, id: u32) -> Option<usize> {
        self.surf.iter().position(|s| s.used && s.id == id)
    }

    fn coalesce(&mut self) {
        'merge: loop {
            for i in 0..self.free.len() {
                for j in i + 1..self.free.len() {
                    let (a, b) = (self.free[i], self.free[j]);
                    if a.off + a.size == b.off {
                        self.free[i].size += b.size;
                    } else if b.off + b.size == a.off {
                        self.free[i] = Region {
                            off: b.off,
                            size: a.size + b.size,
                        };
                    } else {
                        continue;
                    }
                    self.free.swap_remove(j);
                    continue 'merge;
                }
            }
            break;
        }
        while let Some(t) = self.free.iter().position(|r| r.off + r.size == self.next_off) {
            self.next_off = self.free[t].off;
            self.free.swap_remove(t);
        }
    }

    /// A region back to the free list; a refused surface may fit now, so its next frame tries again.
    fn region_free(&mut self, off: u64, size: u64) {
        if size == 0 {
            return;
        }
        if self.free.len() == MAX_FREE {
            let Some(r) = self
                .free
                .iter_mut()
                .find(|r| r.off + r.size == off || off + size == r.off)
            else {
                return; // full: the bytes stay reserved
            };
            if r.off + r.size == off {
                r.size += size;
            } else {
                r.off = off;
                r.size += size;
            }
        } else {
            self.free.push(Region { off, size });
        }
        self.coalesce();
        for s in self.surf.iter_mut().filter(|s| s.used) {
            s.refused = false;
        }
    }

    fn region_alloc(&mut self, need: u64) -> Option<(u64, u64)> {
        if let Some(i) = self.free.iter().position(|r| r.size >= need) {
            let r = self.free[i];
            if r.size >= need + VAIL2_DATA_OFF as u64 {
                self.free[i] = Region {
                    off: r.off + need,
                    size: r.size - need,
                };
                return Some((r.off, need));
            }
            self.free.swap_remove(i);
            return Some((r.off, r.size));
        }
        let bytes = self.bytes as u64;
        if need > bytes || self.next_off > bytes - need {
            return None;
        }
        let off = self.next_off;
        self.next_off += need;
        Some((off, need))
    }

    fn space(&mut self, i: usize, slot_size: u64) -> bool {
        let s = self.surf[i];
        if s.slot_cap >= slot_size && s.region_size != 0 {
            return true;
        }
        if s.region_size != 0 {
            self.region_free(s.region_off, s.region_size);
            let s = &mut self.surf[i];
            (s.region_off, s.region_size, s.slot_cap) = (0, 0, 0);
        }
        let Some((off, size)) = self.region_alloc(SLOTS as u64 * slot_size) else {
            return false;
        };
        let s = &mut self.surf[i];
        s.region_off = off;
        s.region_size = size;
        s.slot_cap = slot_size;
        s.slot_off = [off, off + slot_size];
        true
    }

    /// The section's record of surface `i` cleared, the surface no longer counted.
    fn withdraw(&mut self, i: usize) {
        // SAFETY: entry i of the table
        unsafe { std::ptr::write_bytes(self.record(i), 0, 1) };
        if self.surf[i].live {
            self.surf[i].live = false;
            self.nsurfaces = self.nsurfaces.saturating_sub(1);
        }
        self.publish_counts();
    }

    /// Slots the reader has not ACKed for the stall time are free again; their frames go back upstream (`release`).
    pub fn expire(&mut self, now: u64, release: &mut Vec<(u32, u64, u64)>) {
        let stall = self.stall_ns;
        let mut n = 0;
        for s in self.surf.iter_mut().filter(|s| s.used) {
            for k in 0..SLOTS {
                if s.busy[k] == 0 || s.busy_ns[k] == 0 || now.saturating_sub(s.busy_ns[k]) < stall {
                    continue;
                }
                release.push((s.id, s.busy[k], s.busy_epoch[k]));
                (s.busy[k], s.busy_epoch[k], s.busy_ns[k]) = (0, 0, 0);
                n += 1;
            }
        }
        self.stats.stalled += n;
    }

    /// When the next slot would stall, if one is in flight.
    pub fn next_stall(&self) -> Option<u64> {
        self.surf
            .iter()
            .filter(|s| s.used)
            .flat_map(|s| {
                s.busy_ns
                    .iter()
                    .zip(s.busy)
                    .filter(|(_, b)| *b != 0)
                    .map(|(t, _)| t + self.stall_ns)
            })
            .min()
    }

    /// One frame from the link. It goes into a free slot of its surface; a frame that is not written (refused,
    /// no free slot, stopped section) is handed back upstream at once (`release`), so that the daemon's slot is free.
    pub fn frame(&mut self, f: &Frame, release: &mut Vec<(u32, u64, u64)>) {
        self.expire(now_ns(), release);
        let m = f.surface;
        let back = (m.id, f.frame, f.epoch);
        if self.stopped {
            self.stats.stopped_frames += 1;
            return;
        }
        if m.width == 0
            || m.height == 0
            || (m.stride as u64) < m.width as u64 * 4
            || m.format != VAIL2_FMT_BGRA
            || m.height as u64 > VAIL2_MAX_BYTES as u64 / m.stride as u64
        {
            self.stats.refused += 1;
            release.push(back);
            return;
        }
        let slot_size = align4k(m.stride as u64 * m.height as u64);
        let i = match self.find(m.id) {
            Some(i) => i,
            None => {
                let Some(i) = self.surf.iter().position(|s| !s.used) else {
                    self.stats.refused += 1;
                    release.push(back);
                    return;
                };
                self.surf[i] = Surface {
                    used: true,
                    id: m.id,
                    epoch: f.epoch,
                    ..Default::default()
                };
                i
            }
        };
        if self.surf[i].epoch != f.epoch {
            // a new epoch: nothing of the old one is presented, and a new geometry may fit again
            let s = &mut self.surf[i];
            (s.busy, s.busy_epoch, s.busy_ns) = ([0; SLOTS], [0; SLOTS], [0; SLOTS]);
            s.refused = false;
            s.epoch = f.epoch;
        }
        if self.surf[i].refused {
            self.stats.refused += 1;
            release.push(back);
            return;
        }
        if slot_size > self.surf[i].slot_cap && self.surf[i].busy.iter().any(|&b| b != 0) {
            // moving the region would take a slot the reader may still be reading
            self.stats.dropped += 1;
            release.push(back);
            return;
        }
        if !self.space(i, slot_size) {
            if self.surf[i].live {
                self.withdraw(i); // a resize that no longer fits withdraws the old record whole
            }
            if !self.surf[i].refused {
                self.surf[i].refused = true;
                self.stats.refused_surfaces += 1;
            }
            self.stats.refused += 1;
            release.push(back);
            return;
        }
        let Some(slot) = self.surf[i].busy.iter().position(|&b| b == 0) else {
            self.stats.dropped += 1; // the reader has ACKed neither slot
            release.push(back);
            return;
        };
        let s = self.surf[i];
        let len = m.stride as usize * m.height as usize;
        let r = self.record(i);
        // SAFETY: the record of entry i under its seqlock (odd while writing), and the slot's bytes inside the
        // section (space() placed the region below `bytes`)
        unsafe {
            let seq_p = std::ptr::addr_of_mut!((*r).publish_seq);
            let seq = (*(seq_p as *const AtomicU64)).load(Ordering::Relaxed);
            Self::store_u64(seq_p, seq + 1);
            (*r).id = m.id;
            (*r).window_id = m.window_id;
            (*r).time = m.time;
            (*r).window_x = m.window_x;
            (*r).window_y = m.window_y;
            (*r).epoch = f.epoch;
            (*r).width = m.width;
            (*r).height = m.height;
            (*r).stride = m.stride;
            (*r).format = m.format;
            (*r).flags = VAIL2_SURFACE_LIVE;
            (*r).slot_off = s.slot_off;
            (*r).slot_size = s.slot_cap;
            let t0 = now_ns();
            std::ptr::copy_nonoverlapping(
                f.pixels.as_ptr(),
                self.base.add(s.slot_off[slot] as usize),
                len.min(f.pixels.len()),
            );
            if self.stats.copy_us.len() < 1_000_000 {
                self.stats.copy_us.push(((now_ns() - t0) / 1000) as u32);
            }
            Self::store_u64(std::ptr::addr_of_mut!((*r).latest_frame), f.frame);
            Self::store_u32(std::ptr::addr_of_mut!((*r).latest_slot), slot as u32);
            Self::store_u64(seq_p, seq + 2);
        }
        let s = &mut self.surf[i];
        s.busy[slot] = f.frame;
        s.busy_epoch[slot] = f.epoch;
        s.busy_ns[slot] = now_ns();
        if !s.live {
            s.live = true;
            self.nsurfaces += 1;
        }
        self.stats.published += 1;
        self.publish_counts();
    }

    /// The link withdrew a surface's epoch (a stale UNMAP never withdraws a newer one).
    pub fn unmap(&mut self, id: u32, epoch: u64) {
        let Some(i) = self.find(id).filter(|&i| self.surf[i].epoch == epoch) else {
            return;
        };
        self.withdraw(i);
        let s = self.surf[i];
        self.surf[i] = Surface::default();
        self.region_free(s.region_off, s.region_size);
        self.stats.unmaps += 1;
    }

    /// The reader's ACK: true when it freed a slot (and goes upstream), false for a duplicate, late, other-epoch or
    /// unknown one.
    pub fn ack(&mut self, id: u32, frame: u64, epoch: u64) -> bool {
        let Some(i) = self
            .find(id)
            .filter(|&i| !self.surf[i].refused && self.surf[i].epoch == epoch)
        else {
            self.stats.ignored += 1;
            return false;
        };
        let s = &mut self.surf[i];
        let Some(k) = (0..SLOTS).find(|&k| s.busy[k] == frame && s.busy_epoch[k] == epoch && frame != 0) else {
            self.stats.ignored += 1;
            return false;
        };
        (s.busy[k], s.busy_epoch[k], s.busy_ns[k]) = (0, 0, 0);
        self.stats.acks += 1;
        true
    }

    /// STOP: the section is frozen, later frames are not written.
    pub fn stop(&mut self) {
        self.stopped = true;
        // SAFETY: the global header's word
        unsafe { Self::store_u32(std::ptr::addr_of_mut!((*self.global()).stop), 1) };
    }
}

impl Drop for Section {
    /// The section belongs to this run: marked stopped, then removed where the file system lets it go (on WSLg's DAX
    /// mount it stays while a Windows reader has it open, and the next relay takes it over).
    fn drop(&mut self) {
        self.stop();
        // SAFETY: the mapping, the descriptor and the file of this section
        unsafe {
            libc::munmap(self.base as *mut libc::c_void, self.bytes);
            libc::close(self.fd);
            if let Ok(c) = CString::new(self.path.as_str()) {
                libc::unlink(c.as_ptr());
            }
        }
    }
}
