// SPDX-License-Identifier: GPL-2.0-or-later
//! Viewer link v2's daemon end (native/include/beringia/link2.h: the protocol, the pool, the lifecycle): the frame bus
//! to beringia-relay for the desktop (surface 0, the display ring's frames: [`Link2Server::publish_desktop`]) and the
//! captured windows (Route C: [`Link2Server::publish`]), and the way back for the keyboard and pointer (INPUT records,
//! written to the instance's input device).
//!
//! One memfd: a 4 KiB header with a table of BGR_LINK2_MAX_SURFACES surfaces of two slots each, the slots' regions
//! after it, the memfd growing as surfaces appear (each growth a fresh SETUP to the viewer). Publishing writes only a
//! FREE slot; an ACK {surface_id, frame, epoch} finds the slot holding that frame and frees it. The slot number never
//! crosses the socket, and an ACK that matches no in-flight slot (duplicate, late, wrong epoch) is counted and ignored.
//! One viewer is served: a second HELLO is denied while the first is alive. A viewer that reconnects gets a FRAME for
//! every frame still waiting for its ACK, so no frame stays pinned.
use crate::seqpacket::{self, bytes, close, read, send};
use beringia_abi::{
    beringia_input_event, BERINGIA_INPUT_KEEP, BERINGIA_INPUT_KEY, BERINGIA_INPUT_POINTER, BERINGIA_INPUT_SCROLL,
};
use beringia_wire::{
    bgr_link2_ack, bgr_link2_bye, bgr_link2_frame, bgr_link2_hello, bgr_link2_input, bgr_link2_setup, bgr_link2_shm,
    bgr_link2_surface, bgr_link2_unmap, capture_frame_meta, BGR_LINK2_ACK, BGR_LINK2_BYE, BGR_LINK2_BYE_DENIED,
    BGR_LINK2_BYE_SERVER_EXIT, BGR_LINK2_BYE_VERSION, BGR_LINK2_DESKTOP, BGR_LINK2_DISPLAY2, BGR_LINK2_FMT_BGRA,
    BGR_LINK2_FRAME, BGR_LINK2_HDR, BGR_LINK2_HELLO, BGR_LINK2_INPUT, BGR_LINK2_MAGIC, BGR_LINK2_MAX_CLIENTS,
    BGR_LINK2_MAX_SURFACES, BGR_LINK2_POOL_MAX, BGR_LINK2_SETUP, BGR_LINK2_SLOTS, BGR_LINK2_SLOT_MAX,
    BGR_LINK2_STATE_READY, BGR_LINK2_UNMAP, BGR_LINK2_VERSION,
};
use std::ffi::CString;
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const SLOTS: usize = BGR_LINK2_SLOTS as usize;
const SURFACES: usize = BGR_LINK2_MAX_SURFACES as usize;
/// A freed surface region waits here for the next surface (or resize) to reuse it.
const MAX_FREE: usize = 64;

fn align4k(n: u64) -> u64 {
    (n + 4095) & !4095
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Slot {
    in_flight: bool, // published, waiting for its ACK
    frame: u64,
    epoch: u64,
}

#[derive(Clone, Copy)]
struct Region {
    off: u64,
    size: u64,
}

/// The server's own view of one table entry; the header's surf[i] mirrors it.
#[derive(Clone, Copy, Default)]
struct Surface {
    used: bool,
    id: u32,
    epoch: u64,
    slot_size: u64,   // capacity of each slot, page aligned
    region_size: u64, // bytes reserved for the two slots (>= 2 * slot_size)
    slot_off: [u64; SLOTS],
    slot: [Slot; SLOTS],
}

#[derive(Clone, Copy)]
struct Client {
    fd: RawFd,
    ready: bool, // HELLO accepted: SETUP and doorbells go here
}

/// The counters the supervisor prints.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Stats {
    pub clients: u64,           // connected and HELLOed (0 or 1: one viewer is served)
    pub surfaces: u64,          // live entries
    pub publishes: u64,         // frames placed in a slot
    pub dropped: u64,           // publishes refused: no FREE slot, a duplicate frame or no room
    pub acks: u64,              // ACKs that freed a slot
    pub ignored_acks: u64,      // duplicate, late or mismatched ACKs
    pub denied: u64,            // second (or later) HELLOs refused while a viewer is active
    pub doorbells: u64,         // FRAME messages delivered (publishes and reconnect replays)
    pub dropped_doorbells: u64, // FRAME messages a full viewer socket refused
    pub pool_bytes: u64,        // the memfd's current size (<= BGR_LINK2_POOL_MAX)
    pub desktop_dropped: u64,   // desktop frames dropped: both of surface 0's slots were in flight
    pub inputs: u64,            // INPUT records written to the input device
    pub input_invalid: u64,     // INPUT records refused by the check (never written)
    pub input_errors: u64,      // INPUT records the device did not take (no device, full, short write)
}

pub struct Link2Server {
    listen: RawFd,
    path: String,
    owner: u32,
    clients: Vec<Client>,
    pool_fd: RawFd,
    base: *mut u8,
    map_size: usize,
    next_off: u64, // first never-allocated byte: the pool's high-water mark
    free: Vec<Region>,
    surf: [Surface; SURFACES],
    publishes: u64,
    dropped: u64,
    acks: u64,
    ignored_acks: u64,
    denied: u64,
    doorbells: u64,
    dropped_doorbells: u64,
    desktop_frame: u64,            // the desktop's last published frame number
    desktop_epoch: u64,            // bumped when the display's geometry changes
    desktop_geom: (u32, u32, u32), // width, height, stride of that epoch
    desktop_dropped: u64,
    display2: (u64, u64, (u32, u32, u32), u64), // display 2's frame, epoch, geometry and dropped frames, as the desktop's
    input_path: String,                         // the instance's input device ([`input_device`])
    input_fd: RawFd,                            // opened at the first INPUT
    input_open_error: bool,                     // the open's failure was logged (once until it works again)
    inputs: u64,
    input_invalid: u64,
    input_errors: u64,
}

/// mkdir 0700 and check that it is a real directory of `owner`'s, private.
fn private_dir(dir: &str, owner: u32) -> bool {
    let c = CString::new(dir).unwrap_or_default();
    // SAFETY: mkdir and lstat of a C string
    unsafe {
        if libc::mkdir(c.as_ptr(), 0o700) < 0 && errno() != libc::EEXIST {
            return false;
        }
        let mut st: libc::stat = std::mem::zeroed();
        libc::lstat(c.as_ptr(), &mut st) == 0
            && st.st_mode & libc::S_IFMT == libc::S_IFDIR
            && st.st_uid == owner
            && st.st_mode & 0o077 == 0
    }
}

/// The instance's input device: /dev/beringia-input (instance N >= 1: /dev/beringia-inputN; host.h).
pub fn input_device(instance: u32) -> String {
    if instance > 0 {
        format!("/dev/beringia-input{instance}")
    } else {
        "/dev/beringia-input".to_string()
    }
}

/// The check an INPUT's event passes before it is written (the host's own rules for /dev/beringia-input, abi.h): a
/// key is a keyboard usage up to the modifiers (0xe7) pressed or released and nothing else; a pointer is on the HID
/// axes 0..32767 or -1 (keep), with at most three buttons or KEEP; a scroll carries only its deltas. A malformed
/// record must not reach the guest's HID ring.
pub fn input_valid(ev: &beringia_input_event) -> bool {
    match ev.type_ {
        BERINGIA_INPUT_KEY => {
            ev.code != 0 && ev.code <= 0xe7 && ev.down <= 1 && ev.x == 0 && ev.y == 0 && ev.buttons == 0
        }
        BERINGIA_INPUT_POINTER => {
            (-1..=32767).contains(&ev.x)
                && (-1..=32767).contains(&ev.y)
                && ev.down == 0
                && (ev.buttons == BERINGIA_INPUT_KEEP || ev.buttons & !7 == 0)
        }
        BERINGIA_INPUT_SCROLL => ev.code == 0 && ev.buttons == 0 && ev.down == 0,
        _ => false,
    }
}

/// Viewer link v2's socket for `instance` ($BERINGIA_VIEWER_LINK2_SOCK overrides): WSLg's system distribution runs
/// the relay and shares /mnt/wslg, so /mnt/wslg/beringia-vail2.sock (beringia-vail2-N.sock) when it is writable;
/// else viewer2.sock (viewer2N.sock) in the first private directory of `owner`'s of /run/user/UID/beringia,
/// /run/beringia[N]/gpud-UID and /tmp/beringia-UID.
pub fn socket_path(instance: u32, owner: u32) -> Option<String> {
    if let Ok(e) = std::env::var("BERINGIA_VIEWER_LINK2_SOCK") {
        if !e.is_empty() {
            return Some(e);
        }
    }
    let name = if instance > 0 {
        format!("beringia-vail2-{instance}.sock")
    } else {
        "beringia-vail2.sock".to_string()
    };
    // SAFETY: access(2) of a constant path
    if unsafe { libc::access(c"/mnt/wslg".as_ptr(), libc::W_OK) } == 0 {
        return Some(format!("/mnt/wslg/{name}"));
    }
    let run = if instance > 0 {
        format!("/run/beringia{instance}/gpud-{owner}")
    } else {
        format!("/run/beringia/gpud-{owner}")
    };
    let dir = [
        format!("/run/user/{owner}/beringia"),
        run,
        format!("/tmp/beringia-{owner}"),
    ]
    .into_iter()
    .find(|d| private_dir(d, owner))?;
    Some(if instance > 0 {
        format!("{dir}/viewer2{instance}.sock")
    } else {
        format!("{dir}/viewer2.sock")
    })
}

impl Link2Server {
    /// Binds the socket at `path` (0600) and makes the pool, a header page alone; `owner` is the uid allowed to
    /// connect besides root.
    pub fn create(path: &str, owner: u32) -> Result<Link2Server, String> {
        // SAFETY: a memfd of one header page, mapped shared, the header written before anyone has the fd
        let (pool_fd, base) = unsafe {
            let fd = libc::memfd_create(c"beringia-link2-pool".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(format!("memfd: {}", std::io::Error::last_os_error()));
            }
            if libc::ftruncate(fd, BGR_LINK2_HDR as i64) < 0 {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(format!("ftruncate: {e}"));
            }
            let base = libc::mmap(
                std::ptr::null_mut(),
                BGR_LINK2_HDR as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if base == libc::MAP_FAILED {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(format!("mmap: {e}"));
            }
            std::ptr::write_bytes(base as *mut u8, 0, BGR_LINK2_HDR as usize);
            let h = base as *mut bgr_link2_shm;
            (*h).magic = BGR_LINK2_MAGIC;
            (*h).version = BGR_LINK2_VERSION;
            (*h).state = BGR_LINK2_STATE_READY;
            (*h).nslots = BGR_LINK2_SLOTS;
            (*h).map_size = BGR_LINK2_HDR as u64;
            (fd, base as *mut u8)
        };
        let listen = match seqpacket::listen(path, BGR_LINK2_MAX_CLIENTS) {
            Ok(fd) => fd,
            Err(e) => {
                // SAFETY: the pool just made
                unsafe {
                    libc::munmap(base as *mut libc::c_void, BGR_LINK2_HDR as usize);
                    libc::close(pool_fd);
                }
                return Err(e);
            }
        };
        Ok(Link2Server {
            listen,
            path: path.to_string(),
            owner,
            clients: Vec::new(),
            pool_fd,
            base,
            map_size: BGR_LINK2_HDR as usize,
            next_off: BGR_LINK2_HDR as u64,
            free: Vec::new(),
            surf: [Surface::default(); SURFACES],
            publishes: 0,
            dropped: 0,
            acks: 0,
            ignored_acks: 0,
            denied: 0,
            doorbells: 0,
            dropped_doorbells: 0,
            desktop_frame: 0,
            desktop_epoch: 0,
            desktop_geom: (0, 0, 0),
            desktop_dropped: 0,
            display2: (0, 0, (0, 0, 0), 0),
            input_path: String::new(),
            input_fd: -1,
            input_open_error: false,
            inputs: 0,
            input_invalid: 0,
            input_errors: 0,
        })
    }

    /// Where INPUT records go ([`input_device`] in the daemon, a file in tests).
    pub fn set_input_device(&mut self, path: &str) {
        close(self.input_fd);
        self.input_fd = -1;
        self.input_open_error = false;
        self.input_path = path.to_string();
    }

    fn hdr(&self) -> *mut bgr_link2_shm {
        self.base as *mut bgr_link2_shm
    }

    fn hsurf(&self, i: usize) -> *mut bgr_link2_surface {
        // SAFETY: the header's table entry i (i < SURFACES)
        unsafe { std::ptr::addr_of_mut!((*self.hdr()).surf[i]) }
    }

    fn drop_client(&mut self, i: usize) {
        close(self.clients[i].fd);
        self.clients[i].fd = -1;
        self.clients[i].ready = false;
    }

    fn compact(&mut self) {
        self.clients.retain(|c| c.fd >= 0);
    }

    fn send_setup(&mut self, i: usize) {
        // SAFETY: the header
        let (nsurfaces, seq) = unsafe { ((*self.hdr()).nsurfaces, (*self.hdr()).seq) };
        let m = bgr_link2_setup {
            type_: BGR_LINK2_SETUP,
            version: BGR_LINK2_VERSION,
            nsurfaces,
            nslots: BGR_LINK2_SLOTS,
            hdr_size: BGR_LINK2_HDR,
            reserved: 0,
            map_size: self.map_size as u64,
            frame: self.publishes,
            seq,
        };
        if send(self.clients[i].fd, bytes(&m), Some(self.pool_fd)) < 0 {
            self.drop_client(i); // it will reconnect and get a fresh SETUP
        }
    }

    /// The memfd made at least `end` bytes and mapped again. Growing invalidates every viewer's mapping, so each gets
    /// a fresh SETUP (the same memfd) once the new size is in the header. 0 or -errno.
    fn reserve(&mut self, end: u64) -> i32 {
        if end <= self.map_size as u64 {
            return 0;
        }
        let size = align4k(end);
        if size > BGR_LINK2_POOL_MAX as u64 {
            return -libc::ENOSPC;
        }
        // SAFETY: growing the pool's memfd and its mapping
        unsafe {
            if libc::ftruncate(self.pool_fd, size as i64) < 0 {
                return -errno();
            }
            let base = libc::mremap(
                self.base as *mut libc::c_void,
                self.map_size,
                size as usize,
                libc::MREMAP_MAYMOVE,
            );
            if base == libc::MAP_FAILED {
                return -errno();
            }
            self.base = base as *mut u8;
            self.map_size = size as usize;
            (*(std::ptr::addr_of_mut!((*self.hdr()).map_size) as *const AtomicU64)).store(size, Ordering::Release);
        }
        for i in 0..self.clients.len() {
            if self.clients[i].fd >= 0 && self.clients[i].ready {
                self.send_setup(i);
            }
        }
        0
    }

    fn find(&self, id: u32) -> Option<usize> {
        self.surf.iter().position(|s| s.used && s.id == id)
    }

    fn alloc(&mut self, id: u32) -> Option<usize> {
        // one entry stays the desktop's: the windows have the others
        let windows = self.surf.iter().filter(|s| s.used && s.id != BGR_LINK2_DESKTOP).count();
        if id != BGR_LINK2_DESKTOP && windows >= SURFACES - 1 {
            return None;
        }
        let i = self.surf.iter().position(|s| !s.used)?;
        self.surf[i] = Surface {
            used: true,
            id,
            ..Default::default()
        };
        // SAFETY: the header's entry i and count
        unsafe {
            std::ptr::write_bytes(self.hsurf(i), 0, 1);
            (*self.hdr()).nsurfaces += 1;
        }
        Some(i)
    }

    /// Merges adjacent free regions, then pulls a tail region back into the high-water mark.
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

    /// A surface's two-slot region back to the free list (UNMAP, or a resize that moves it).
    fn pool_free(&mut self, off: u64, size: u64) {
        if size == 0 {
            return;
        }
        if self.free.len() == MAX_FREE {
            // full: fold into a neighbour if there is one, else leave the bytes reserved
            for r in self.free.iter_mut() {
                if r.off + r.size == off {
                    r.size += size;
                } else if off + size == r.off {
                    r.off = off;
                    r.size += size;
                } else {
                    continue;
                }
                self.coalesce();
                return;
            }
            return;
        }
        self.free.push(Region { off, size });
        self.coalesce();
    }

    /// A contiguous region of at least `need` bytes: (off, size reserved), or -ENOSPC.
    fn pool_alloc(&mut self, need: u64) -> Result<(u64, u64), i32> {
        if let Some(i) = self.free.iter().position(|r| r.size >= need) {
            let r = self.free[i];
            if r.size >= need + BGR_LINK2_HDR as u64 {
                // split, so the remainder can serve another surface later
                self.free[i] = Region {
                    off: r.off + need,
                    size: r.size - need,
                };
                return Ok((r.off, need));
            }
            self.free.swap_remove(i);
            return Ok((r.off, r.size));
        }
        let max = BGR_LINK2_POOL_MAX as u64;
        if need > max || self.next_off > max - need {
            return Err(-libc::ENOSPC);
        }
        let off = self.next_off;
        self.next_off += need;
        Ok((off, need))
    }

    fn free_region(&mut self, i: usize) {
        let s = self.surf[i];
        if s.slot_off[0] == 0 {
            return;
        }
        self.pool_free(s.slot_off[0], s.region_size);
        let s = &mut self.surf[i];
        s.slot_off = [0; SLOTS];
        s.region_size = 0;
        s.slot_size = 0;
    }

    /// Two slots of at least `slot_size` bytes for surface `i`: 0, -EAGAIN (moving the region would strand a frame
    /// still on the wire) or -ENOSPC.
    fn space(&mut self, i: usize, slot_size: u64) -> i32 {
        let s = self.surf[i];
        if s.slot_size >= slot_size && s.slot_off[0] != 0 {
            return 0;
        }
        if s.slot_off[0] != 0 {
            if s.slot.iter().any(|k| k.in_flight) {
                return -libc::EAGAIN;
            }
            self.free_region(i);
        }
        let (off, size) = match self.pool_alloc(SLOTS as u64 * slot_size) {
            Ok(r) => r,
            Err(e) => return e,
        };
        let r = self.reserve(off + size);
        if r < 0 {
            self.pool_free(off, size);
            return r;
        }
        let s = &mut self.surf[i];
        s.slot_off = [off, off + slot_size];
        s.slot_size = slot_size;
        s.region_size = size;
        0
    }

    /// One whole frame of surface `m.surface_id` at epoch `m.epoch` (`m.stride` bytes a row, `m.height` rows of
    /// BGRA) into a FREE slot of that surface, its header entry updated, a FRAME to the viewer. Never over an
    /// unacknowledged frame: -EAGAIN when both slots are in flight, -EALREADY when this frame is (its ACK could not
    /// tell the two apart); -EINVAL for a slot over BGR_LINK2_SLOT_MAX, -ENOSPC for a pool over BGR_LINK2_POOL_MAX.
    /// Never blocks. 0 when taken. A window's surface id is never 0 (an IOSurface id; 0 is the desktop's): -EINVAL.
    pub fn publish(&mut self, pixels: &[u8], m: &capture_frame_meta) -> i32 {
        if m.surface_id == BGR_LINK2_DESKTOP {
            return -libc::EINVAL;
        }
        self.publish_surface(pixels, m)
    }

    /// One frame of the display (`stride` bytes a row, `height` rows of B,G,R,X) as surface 0, the next frame number,
    /// a new epoch when the geometry changed. Never waits: when the relay has not ACKed either of surface 0's slots
    /// (the window is minimized or hung), the frame is dropped and counted (-EAGAIN), and a later one goes once an
    /// ACK frees a slot. 0 when taken.
    pub fn publish_desktop(&mut self, pixels: &[u8], width: u32, height: u32, stride: u32) -> i32 {
        if self.desktop_geom != (width, height, stride) || self.desktop_epoch == 0 {
            self.desktop_geom = (width, height, stride);
            self.desktop_epoch += 1;
        }
        let m = capture_frame_meta {
            surface_id: BGR_LINK2_DESKTOP,
            frame: self.desktop_frame + 1,
            epoch: self.desktop_epoch,
            width,
            height,
            stride,
            format: BGR_LINK2_FMT_BGRA,
            ..Default::default()
        };
        let r = self.publish_surface(pixels, &m);
        if r == 0 {
            self.desktop_frame += 1;
        } else if r == -libc::EAGAIN {
            self.desktop_dropped += 1;
        }
        r
    }

    /// One frame of display 2 (the borderless windows' virtual display) as surface BGR_LINK2_DISPLAY2, as
    /// [`Link2Server::publish_desktop`] does for surface 0: the next frame number, a new epoch with a new geometry,
    /// dropped and counted when both slots are in flight.
    pub fn publish_display2(&mut self, pixels: &[u8], width: u32, height: u32, stride: u32, time: u64) -> i32 {
        let (frame, mut epoch, geom, dropped) = self.display2;
        if geom != (width, height, stride) || epoch == 0 {
            epoch += 1;
        }
        let m = capture_frame_meta {
            surface_id: BGR_LINK2_DISPLAY2,
            frame: frame + 1,
            epoch,
            display_time: time,
            width,
            height,
            stride,
            format: BGR_LINK2_FMT_BGRA,
            ..Default::default()
        };
        let r = self.publish_surface(pixels, &m);
        let frame = if r == 0 { frame + 1 } else { frame };
        let dropped = if r == -libc::EAGAIN { dropped + 1 } else { dropped };
        self.display2 = (frame, epoch, (width, height, stride), dropped);
        r
    }

    fn publish_surface(&mut self, pixels: &[u8], m: &capture_frame_meta) -> i32 {
        if m.width == 0 || m.height == 0 || (m.stride as u64) < m.width as u64 * 4 || m.format != BGR_LINK2_FMT_BGRA {
            return -libc::EINVAL;
        }
        let len = m.stride as u64 * m.height as u64;
        let slot_size = align4k(len);
        if slot_size == 0 || slot_size > BGR_LINK2_SLOT_MAX as u64 || (pixels.len() as u64) < len {
            return -libc::EINVAL;
        }
        let i = match self.find(m.surface_id) {
            Some(i) => {
                if self.surf[i].epoch != m.epoch {
                    // a new epoch (resize or new stream): nothing of the old one may still be presented
                    self.surf[i].slot = [Slot::default(); SLOTS];
                    self.surf[i].epoch = m.epoch;
                }
                i
            }
            None => {
                let Some(i) = self.alloc(m.surface_id) else {
                    return -libc::ENOSPC;
                };
                self.surf[i].epoch = m.epoch;
                i
            }
        };
        // an ACK names only {surface_id, frame, epoch}: two slots must never hold the same one
        if self.surf[i]
            .slot
            .iter()
            .any(|k| k.in_flight && k.frame == m.frame && k.epoch == m.epoch)
        {
            self.dropped += 1;
            return -libc::EALREADY;
        }
        let Some(slot) = self.surf[i].slot.iter().position(|k| !k.in_flight) else {
            self.dropped += 1; // never write over a frame that was not ACKed
            return -libc::EAGAIN;
        };
        let r = self.space(i, slot_size);
        if r < 0 {
            self.dropped += 1; // no room in the pool, or a resize under an in-flight frame
            return r;
        }
        let s = &mut self.surf[i];
        // SAFETY: the slot's region of the pool holds slot_size >= len bytes
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), self.base.add(s.slot_off[slot] as usize), len as usize)
        };
        s.slot[slot] = Slot {
            in_flight: true,
            frame: m.frame,
            epoch: m.epoch,
        };
        let s = *s;
        let sh = self.hsurf(i);
        // SAFETY: the header's entry i: the metadata, then the slot, then the seqlock word (release)
        unsafe {
            (*sh).id = m.surface_id;
            (*sh).width = m.width;
            (*sh).height = m.height;
            (*sh).stride = m.stride;
            (*sh).format = m.format;
            (*sh).slots = BGR_LINK2_SLOTS;
            (*sh).epoch = m.epoch;
            (*sh).window_id = m.window_id;
            (*sh).time = m.display_time;
            (*sh).window_x = m.window_x;
            (*sh).window_y = m.window_y;
            (*sh).slot_size = s.slot_size;
            (*sh).slot_off = s.slot_off;
            (*(std::ptr::addr_of_mut!((*sh).latest_frame) as *const AtomicU64)).store(m.frame, Ordering::Release);
            (*(std::ptr::addr_of_mut!((*sh).latest_slot) as *const AtomicU32)).store(slot as u32, Ordering::Release);
            (*(std::ptr::addr_of_mut!((*sh).publish_seq) as *const AtomicU64)).fetch_add(1, Ordering::Release);
        }
        self.publishes += 1;
        // SAFETY: the header's count
        unsafe {
            (*(std::ptr::addr_of_mut!((*self.hdr()).publishes) as *const AtomicU64))
                .store(self.publishes, Ordering::Relaxed)
        };
        let fm = bgr_link2_frame {
            type_: BGR_LINK2_FRAME,
            surface_id: m.surface_id,
            slot: slot as u32,
            reserved: 0,
            frame: m.frame,
            epoch: m.epoch,
        };
        for k in 0..self.clients.len() {
            let c = self.clients[k];
            if c.fd < 0 || !c.ready {
                continue;
            }
            let r = send(c.fd, bytes(&fm), None);
            if r == -libc::EAGAIN {
                self.dropped_doorbells += 1; // the viewer is behind: the header still has it
            } else if r < 0 {
                self.drop_client(k);
            } else {
                self.doorbells += 1;
            }
        }
        self.compact();
        0
    }

    /// An ACK from the viewer: frees the slot holding that frame, and tells `on_ack`.
    fn handle_ack(&mut self, a: &bgr_link2_ack, on_ack: &mut dyn FnMut(u32, u64, u64)) {
        let Some(i) = self.find(a.surface_id).filter(|&i| self.surf[i].epoch == a.epoch) else {
            self.ignored_acks += 1; // late, of a forgotten epoch, or an unknown surface
            return;
        };
        if let Some(k) = self.surf[i]
            .slot
            .iter_mut()
            .find(|k| k.in_flight && k.frame == a.frame && k.epoch == a.epoch)
        {
            k.in_flight = false;
            self.acks += 1;
            on_ack(a.surface_id, a.frame, a.epoch);
            return;
        }
        self.ignored_acks += 1; // a duplicate, or a frame this pool no longer holds
    }

    /// An INPUT from the relay: checked ([`input_valid`]), then its event's 32 bytes written to the input device. The
    /// device is opened at the first record (non-blocking: a full ring drops the record, never stops the loop); a failed
    /// open is logged once and counted, and a failed write closes it so that the next record opens it again.
    fn handle_input(&mut self, m: &bgr_link2_input) {
        let ev = m.event;
        if !input_valid(&ev) {
            self.input_invalid += 1;
            return;
        }
        if self.input_fd < 0 {
            let c = CString::new(self.input_path.as_str()).unwrap_or_default();
            // SAFETY: open(2) of a C string
            self.input_fd = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC | libc::O_NONBLOCK) };
            if self.input_fd < 0 {
                if !self.input_open_error {
                    eprintln!(
                        "beringia-gpud: input device {}: {}",
                        if self.input_path.is_empty() {
                            "(none)"
                        } else {
                            &self.input_path
                        },
                        std::io::Error::last_os_error()
                    );
                    self.input_open_error = true;
                }
                self.input_errors += 1;
                return;
            }
            self.input_open_error = false;
        }
        let b = bytes(&ev);
        // SAFETY: write(2) of the event's bytes
        let n = unsafe { libc::write(self.input_fd, b.as_ptr() as *const libc::c_void, b.len()) };
        if n == b.len() as isize {
            self.inputs += 1;
            return;
        }
        self.input_errors += 1;
        if n < 0 && errno() == libc::EAGAIN {
            return; // the guest's ring is full: this record is lost, the device stays open
        }
        eprintln!(
            "beringia-gpud: input device {}: write: {}",
            self.input_path,
            if n < 0 {
                std::io::Error::last_os_error().to_string()
            } else {
                format!("{n} of {} bytes", b.len())
            }
        );
        close(self.input_fd);
        self.input_fd = -1;
    }

    /// Withdraws `surface_id`'s epoch: its slots freed, its table entry cleared, its region back to the free list,
    /// UNMAP to the viewer. An epoch that is not the live one is ignored: a stale UNMAP never withdraws a resized
    /// surface. A later publish of the same id (a new epoch) revives it.
    pub fn unmap(&mut self, surface_id: u32, epoch: u64) {
        let Some(i) = self.find(surface_id).filter(|&i| self.surf[i].epoch == epoch) else {
            return;
        };
        self.surf[i].slot = [Slot::default(); SLOTS];
        // SAFETY: the header's entry i and count
        unsafe { std::ptr::write_bytes(self.hsurf(i), 0, 1) };
        self.free_region(i);
        self.surf[i] = Surface::default();
        // SAFETY: the header's count
        unsafe {
            let h = self.hdr();
            (*h).nsurfaces = (*h).nsurfaces.saturating_sub(1);
        }
        let m = bgr_link2_unmap {
            type_: BGR_LINK2_UNMAP,
            surface_id,
            epoch,
        };
        for k in 0..self.clients.len() {
            let c = self.clients[k];
            if c.fd < 0 || !c.ready {
                continue;
            }
            let r = send(c.fd, bytes(&m), None);
            if r < 0 && r != -libc::EAGAIN {
                self.drop_client(k);
            }
        }
        // no compaction here: a viewer's own UNMAP comes while poll() walks the clients; poll() compacts
    }

    fn alive(&self, i: usize) -> bool {
        let mut b = [0u8; 256];
        // SAFETY: a peek at the client's socket
        let n = unsafe {
            libc::recv(
                self.clients[i].fd,
                b.as_mut_ptr() as *mut libc::c_void,
                b.len(),
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        !(n == 0 || (n < 0 && errno() != libc::EAGAIN))
    }

    fn other_ready(&mut self, i: usize) -> bool {
        for k in 0..self.clients.len() {
            if k == i || self.clients[k].fd < 0 || !self.clients[k].ready {
                continue;
            }
            if !self.alive(k) {
                self.drop_client(k); // a viewer that just exited must not block a HELLO
                continue;
            }
            return true;
        }
        false
    }

    /// After SETUP: a FRAME for every slot still waiting for its ACK.
    fn replay(&mut self, i: usize) {
        for s in self.surf {
            if !s.used {
                continue;
            }
            for (k, slot) in s.slot.iter().enumerate() {
                if !slot.in_flight {
                    continue;
                }
                let fm = bgr_link2_frame {
                    type_: BGR_LINK2_FRAME,
                    surface_id: s.id,
                    slot: k as u32,
                    reserved: 0,
                    frame: slot.frame,
                    epoch: slot.epoch,
                };
                if send(self.clients[i].fd, bytes(&fm), None) < 0 {
                    self.drop_client(i);
                    return;
                }
                self.doorbells += 1;
            }
        }
    }

    fn hello(&mut self, i: usize, buf: &[u8]) {
        if buf.len() < size_of::<bgr_link2_hello>() {
            self.drop_client(i);
            return;
        }
        let h: bgr_link2_hello = read(buf);
        if h.type_ != BGR_LINK2_HELLO || h.version != BGR_LINK2_VERSION {
            let reason = if h.version != BGR_LINK2_VERSION {
                BGR_LINK2_BYE_VERSION
            } else {
                BGR_LINK2_BYE_DENIED
            };
            send(
                self.clients[i].fd,
                bytes(&bgr_link2_bye {
                    type_: BGR_LINK2_BYE,
                    reason,
                }),
                None,
            );
            self.drop_client(i);
            return;
        }
        if self.other_ready(i) {
            // one presenter owns the pool and every ACK in it
            send(
                self.clients[i].fd,
                bytes(&bgr_link2_bye {
                    type_: BGR_LINK2_BYE,
                    reason: BGR_LINK2_BYE_DENIED,
                }),
                None,
            );
            self.drop_client(i);
            self.denied += 1;
            return;
        }
        self.clients[i].ready = true;
        self.send_setup(i);
        if self.clients[i].fd >= 0 {
            self.replay(i);
        }
    }

    /// Every record client `i` has sent: None when it was dropped, else how many.
    fn service(&mut self, i: usize, on_ack: &mut dyn FnMut(u32, u64, u64)) -> Option<i32> {
        let mut processed = 0;
        loop {
            if self.clients[i].fd < 0 {
                return None;
            }
            let mut buf = [0u8; 256];
            let n = match seqpacket::recv(self.clients[i].fd, &mut buf) {
                Err(libc::EAGAIN) => return Some(processed),
                Err(_) | Ok(0) => {
                    self.drop_client(i);
                    return None;
                }
                Ok(n) => n,
            };
            processed += 1;
            if !self.clients[i].ready {
                self.hello(i, &buf[..n]);
                if self.clients[i].fd < 0 {
                    return None;
                }
                continue;
            }
            if n < 4 {
                continue;
            }
            match read::<u32>(&buf) {
                BGR_LINK2_ACK if n >= size_of::<bgr_link2_ack>() => self.handle_ack(&read(&buf), on_ack),
                BGR_LINK2_INPUT if n >= size_of::<bgr_link2_input>() => self.handle_input(&read(&buf)),
                BGR_LINK2_UNMAP if n >= size_of::<bgr_link2_unmap>() => {
                    let u: bgr_link2_unmap = read(&buf);
                    self.unmap(u.surface_id, u.epoch);
                }
                BGR_LINK2_BYE => {
                    self.drop_client(i);
                    return None;
                }
                _ => {} // HELLO again, FRAME from a viewer, or junk: ignored
            }
        }
    }

    fn accept(&mut self, on_ack: &mut dyn FnMut(u32, u64, u64)) -> i32 {
        let mut accepted = 0;
        while let Some((fd, uid)) = seqpacket::accept(self.listen) {
            let allowed = matches!(uid, Some(u) if u == 0 || u == self.owner);
            if !allowed || self.clients.len() >= BGR_LINK2_MAX_CLIENTS as usize {
                send(
                    fd,
                    bytes(&bgr_link2_bye {
                        type_: BGR_LINK2_BYE,
                        reason: BGR_LINK2_BYE_DENIED,
                    }),
                    None,
                );
                close(fd);
                continue;
            }
            self.clients.push(Client { fd, ready: false });
            let i = self.clients.len() - 1;
            let _ = self.service(i, on_ack); // the HELLO is usually already pending
            accepted += 1;
        }
        accepted
    }

    /// Polls the socket and the viewer for up to `timeout_ms`: new viewers, HELLOs, ACKs (each one accepted told to
    /// `on_ack`: surface, frame, epoch), hangups. The events processed.
    pub fn poll(&mut self, timeout_ms: i32, on_ack: &mut dyn FnMut(u32, u64, u64)) -> i32 {
        let mut pf = vec![libc::pollfd {
            fd: self.listen,
            events: libc::POLLIN,
            revents: 0,
        }];
        let map: Vec<usize> = (0..self.clients.len()).filter(|&i| self.clients[i].fd >= 0).collect();
        pf.extend(map.iter().map(|&i| libc::pollfd {
            fd: self.clients[i].fd,
            events: libc::POLLIN,
            revents: 0,
        }));
        let r = loop {
            // SAFETY: poll over pf
            let r = unsafe { libc::poll(pf.as_mut_ptr(), pf.len() as libc::nfds_t, timeout_ms) };
            if r < 0 && errno() == libc::EINTR {
                continue;
            }
            break r;
        };
        if r <= 0 {
            return if r < 0 { -errno() } else { 0 };
        }
        let mut events = 0;
        // the viewers first: one that just exited is dropped before a new HELLO is judged a second viewer
        for (k, &i) in map.iter().enumerate() {
            if self.clients[i].fd < 0 {
                continue;
            }
            let ev = pf[1 + k].revents;
            if ev & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                self.drop_client(i);
                events += 1;
            } else if ev & libc::POLLIN != 0 {
                events += self.service(i, on_ack).unwrap_or(1);
            }
        }
        if pf[0].revents & libc::POLLIN != 0 {
            events += self.accept(on_ack);
        }
        self.compact();
        events
    }

    pub fn stats(&self) -> Stats {
        Stats {
            clients: self.clients.iter().filter(|c| c.fd >= 0 && c.ready).count() as u64,
            surfaces: self.surf.iter().filter(|s| s.used).count() as u64,
            publishes: self.publishes,
            dropped: self.dropped,
            acks: self.acks,
            ignored_acks: self.ignored_acks,
            denied: self.denied,
            doorbells: self.doorbells,
            dropped_doorbells: self.dropped_doorbells,
            pool_bytes: self.map_size as u64,
            desktop_dropped: self.desktop_dropped,
            inputs: self.inputs,
            input_invalid: self.input_invalid,
            input_errors: self.input_errors,
        }
    }

    /// The descriptors to poll (the listening socket and each viewer's), so that an ACK or an INPUT wakes the daemon's
    /// loop, which then calls [`Link2Server::poll`].
    pub fn pollfds(&self) -> Vec<libc::pollfd> {
        let mut v = vec![libc::pollfd {
            fd: self.listen,
            events: libc::POLLIN,
            revents: 0,
        }];
        v.extend(self.clients.iter().filter(|c| c.fd >= 0).map(|c| libc::pollfd {
            fd: c.fd,
            events: libc::POLLIN,
            revents: 0,
        }));
        v
    }

    /// In a forked serving process: stops holding the sockets and the pool (the socket must go when the supervisor
    /// exits); the path and the pool are the supervisor's, so nothing is unlinked and no BYE sent.
    pub fn child(&mut self) {
        for c in self.clients.drain(..) {
            close(c.fd);
        }
        self.unmap_pool();
        close(self.listen);
        self.listen = -1;
        self.path.clear();
        close(self.input_fd);
        self.input_fd = -1;
    }

    fn unmap_pool(&mut self) {
        if !self.base.is_null() {
            // SAFETY: the pool's mapping
            unsafe { libc::munmap(self.base as *mut libc::c_void, self.map_size) };
            self.base = std::ptr::null_mut();
        }
        close(self.pool_fd);
        self.pool_fd = -1;
    }
}

impl Drop for Link2Server {
    /// BYE(SERVER_EXIT) to the viewers, the socket unlinked, the pool closed.
    fn drop(&mut self) {
        for c in &self.clients {
            if c.fd < 0 {
                continue;
            }
            if c.ready {
                send(
                    c.fd,
                    bytes(&bgr_link2_bye {
                        type_: BGR_LINK2_BYE,
                        reason: BGR_LINK2_BYE_SERVER_EXIT,
                    }),
                    None,
                );
            }
            close(c.fd);
        }
        self.unmap_pool();
        close(self.listen);
        close(self.input_fd);
        if !self.path.is_empty() {
            seqpacket::unlink(&self.path);
        }
    }
}
