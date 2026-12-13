// SPDX-License-Identifier: GPL-2.0-only
//! The relay's end of viewer link v2 (native/include/beringia/link2.h): HELLO, the pool's memfd mapped at each SETUP,
//! FRAME read from the header's surface table and the slot it names, UNMAP, BYE; ACK and INPUT sent up. One record
//! per SOCK_SEQPACKET message; the socket is non-blocking and read until EAGAIN.
use beringia_abi::beringia_input_event;
use beringia_wire::{
    bgr_link2_ack, bgr_link2_frame, bgr_link2_hello, bgr_link2_input, bgr_link2_setup, bgr_link2_shm,
    bgr_link2_surface, bgr_link2_unmap, BGR_LINK2_ACK, BGR_LINK2_BYE, BGR_LINK2_FRAME, BGR_LINK2_HDR, BGR_LINK2_HELLO,
    BGR_LINK2_INPUT, BGR_LINK2_MAGIC, BGR_LINK2_MAX_SURFACES, BGR_LINK2_POOL_MAX, BGR_LINK2_SETUP, BGR_LINK2_SLOTS,
    BGR_LINK2_STATE_READY, BGR_LINK2_UNMAP, BGR_LINK2_VERSION,
};
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn bytes<T>(v: &T) -> &[u8] {
    // SAFETY: a repr(C) record of integers viewed as its bytes
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, size_of::<T>()) }
}

pub fn read<T: Copy + Default>(b: &[u8]) -> T {
    let mut v = T::default();
    let n = size_of::<T>().min(b.len());
    // SAFETY: at most size_of::<T>() bytes into a repr(C) record of integers
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), &mut v as *mut T as *mut u8, n) };
    v
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

/// What the daemon sent.
pub enum Rec {
    Setup,
    Frame(bgr_link2_frame),
    Unmap(u32, u64),
    /// BYE, EOF or an unusable SETUP: the daemon is gone.
    Gone,
}

/// A frame as the pool holds it: the header's record and the slot's bytes (stride * height).
pub struct View<'a> {
    pub surface: bgr_link2_surface,
    pub pixels: &'a [u8],
}

pub struct Link {
    fd: RawFd,
    pool_fd: RawFd,
    base: *const u8,
    map_size: usize,
}

impl Link {
    /// Connects to `path`, checks that the daemon is root or `owner` (SO_PEERCRED), says HELLO.
    pub fn connect(path: &str, owner: u32) -> Result<Link, String> {
        // SAFETY: a socket, connect and getsockopt on it
        unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
            if fd < 0 {
                return Err(format!("socket: {}", std::io::Error::last_os_error()));
            }
            let mut sa: libc::sockaddr_un = std::mem::zeroed();
            sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
            if path.len() >= sa.sun_path.len() {
                libc::close(fd);
                return Err(format!("{path}: too long"));
            }
            for (i, b) in path.bytes().enumerate() {
                sa.sun_path[i] = b as libc::c_char;
            }
            if libc::connect(
                fd,
                &sa as *const _ as *const libc::sockaddr,
                size_of::<libc::sockaddr_un>() as u32,
            ) < 0
            {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(format!("connect {path}: {e}"));
            }
            let mut uc: libc::ucred = std::mem::zeroed();
            let mut len = size_of::<libc::ucred>() as libc::socklen_t;
            if libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut uc as *mut _ as *mut libc::c_void,
                &mut len,
            ) < 0
            {
                let e = std::io::Error::last_os_error();
                libc::close(fd);
                return Err(format!("{path}: SO_PEERCRED: {e}"));
            }
            if uc.uid != 0 && uc.uid != owner {
                libc::close(fd);
                return Err(format!("{path}: served by uid {}, not root or {owner}", uc.uid));
            }
            let link = Link {
                fd,
                pool_fd: -1,
                base: std::ptr::null(),
                map_size: 0,
            };
            let h = bgr_link2_hello {
                type_: BGR_LINK2_HELLO,
                version: BGR_LINK2_VERSION,
                flags: 0,
                reserved: 0,
            };
            if libc::send(
                fd,
                bytes(&h).as_ptr() as *const libc::c_void,
                size_of::<bgr_link2_hello>(),
                0,
            ) < 0
            {
                return Err(format!("hello {path}: {}", std::io::Error::last_os_error()));
            }
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
            Ok(link)
        }
    }

    pub fn fd(&self) -> RawFd {
        self.fd
    }

    /// One record with the descriptor it carries: Ok(None) when nothing is waiting.
    fn recv(&self, buf: &mut [u8]) -> Result<Option<(usize, RawFd)>, ()> {
        // SAFETY: recvmsg into buf and a control buffer for one descriptor
        unsafe {
            let mut iov = libc::iovec {
                iov_base: buf.as_mut_ptr() as *mut libc::c_void,
                iov_len: buf.len(),
            };
            let mut cbuf = [0u64; 8];
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
            msg.msg_controllen = std::mem::size_of_val(&cbuf) as _;
            let n = libc::recvmsg(self.fd, &mut msg, libc::MSG_CMSG_CLOEXEC);
            if n < 0 {
                return if errno() == libc::EAGAIN || errno() == libc::EINTR {
                    Ok(None)
                } else {
                    Err(())
                };
            }
            if n == 0 {
                return Err(());
            }
            let mut got = -1;
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let fd = std::ptr::read_unaligned(libc::CMSG_DATA(c) as *const RawFd);
                    if got >= 0 {
                        libc::close(got);
                    }
                    got = fd;
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
            Ok(Some((n as usize, got)))
        }
    }

    /// Maps the SETUP's memfd (the size the header says now: the pool may have grown since this SETUP was sent) and
    /// checks that every live surface's slots lie inside it. Takes `fd`.
    fn apply_setup(&mut self, m: &bgr_link2_setup, fd: RawFd) -> bool {
        if fd < 0 {
            return false;
        }
        let ok_size = |s: u64| (BGR_LINK2_HDR as u64..=BGR_LINK2_POOL_MAX as u64).contains(&s);
        if m.version != BGR_LINK2_VERSION
            || m.hdr_size != BGR_LINK2_HDR
            || m.nslots != BGR_LINK2_SLOTS
            || !ok_size(m.map_size)
        {
            // SAFETY: the descriptor the SETUP brought
            unsafe { libc::close(fd) };
            return false;
        }
        // SAFETY: mapping the pool read-only; the header read through the mapping
        unsafe {
            let map = |size: usize| libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ, libc::MAP_SHARED, fd, 0);
            let mut size = m.map_size as usize;
            let mut base = map(size);
            if base != libc::MAP_FAILED {
                let grown = (*(std::ptr::addr_of!((*(base as *const bgr_link2_shm)).map_size) as *const AtomicU64))
                    .load(Ordering::Acquire);
                if grown != size as u64 && ok_size(grown) {
                    libc::munmap(base, size);
                    size = grown as usize;
                    base = map(size);
                }
            }
            if base == libc::MAP_FAILED {
                libc::close(fd);
                return false;
            }
            let h = &*(base as *const bgr_link2_shm);
            let good = h.magic == BGR_LINK2_MAGIC
                && h.version == BGR_LINK2_VERSION
                && h.state == BGR_LINK2_STATE_READY
                && h.nslots == BGR_LINK2_SLOTS
                && h.surf
                    .iter()
                    .all(|s| s.slots != BGR_LINK2_SLOTS || surface_fits(s, size));
            if !good {
                libc::munmap(base, size);
                libc::close(fd);
                return false;
            }
            self.unmap_pool();
            self.base = base as *const u8;
            self.map_size = size;
            self.pool_fd = fd;
        }
        true
    }

    fn unmap_pool(&mut self) {
        // SAFETY: the pool's mapping and descriptor
        unsafe {
            if !self.base.is_null() {
                libc::munmap(self.base as *mut libc::c_void, self.map_size);
                self.base = std::ptr::null();
            }
            if self.pool_fd >= 0 {
                libc::close(self.pool_fd);
                self.pool_fd = -1;
            }
        }
    }

    /// The next record, or None when none is waiting.
    pub fn next(&mut self) -> Option<Rec> {
        loop {
            let mut buf = [0u8; 256];
            let (n, fd) = match self.recv(&mut buf) {
                Ok(None) => return None,
                Err(()) => return Some(Rec::Gone),
                Ok(Some(r)) => r,
            };
            let ty = if n >= 4 { read::<u32>(&buf) } else { 0 };
            if ty == BGR_LINK2_SETUP && n >= size_of::<bgr_link2_setup>() {
                return Some(if self.apply_setup(&read(&buf), fd) {
                    Rec::Setup
                } else {
                    Rec::Gone
                });
            }
            if fd >= 0 {
                // SAFETY: a descriptor nothing asked for
                unsafe { libc::close(fd) };
            }
            match ty {
                BGR_LINK2_FRAME if n >= size_of::<bgr_link2_frame>() => return Some(Rec::Frame(read(&buf))),
                BGR_LINK2_UNMAP if n >= size_of::<bgr_link2_unmap>() => {
                    let u: bgr_link2_unmap = read(&buf);
                    return Some(Rec::Unmap(u.surface_id, u.epoch));
                }
                BGR_LINK2_BYE => return Some(Rec::Gone),
                _ => {} // a HELLO from a server, junk: ignored
            }
        }
    }

    /// The pixels a FRAME names, checked against the mapping (never outside the memfd, whatever the header says);
    /// None for a surface or slot that is not there (withdrawn, or a frame of an epoch already replaced).
    pub fn view(&self, f: &bgr_link2_frame) -> Option<View<'_>> {
        if self.base.is_null() {
            return None;
        }
        // SAFETY: the header at the start of the mapping
        let h = unsafe { &*(self.base as *const bgr_link2_shm) };
        let s = *h.surf[..BGR_LINK2_MAX_SURFACES as usize]
            .iter()
            .find(|s| s.slots == BGR_LINK2_SLOTS && s.id == f.surface_id)?;
        if s.epoch != f.epoch || f.slot >= s.slots || !surface_fits(&s, self.map_size) {
            return None;
        }
        let len = s.stride as usize * s.height as usize;
        // SAFETY: surface_fits: the slot lies inside the mapping
        let pixels = unsafe { std::slice::from_raw_parts(self.base.add(s.slot_off[f.slot as usize] as usize), len) };
        Some(View { surface: s, pixels })
    }

    fn send(&self, b: &[u8]) -> Result<(), i32> {
        for _ in 0..20 {
            // SAFETY: one record
            let n = unsafe { libc::send(self.fd, b.as_ptr() as *const libc::c_void, b.len(), libc::MSG_NOSIGNAL) };
            if n == b.len() as isize {
                return Ok(());
            }
            let e = errno();
            if e != libc::EAGAIN {
                return Err(e);
            }
            let mut pf = libc::pollfd {
                fd: self.fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: poll of one descriptor
            if unsafe { libc::poll(&mut pf, 1, 25) } <= 0 {
                return Err(libc::EAGAIN);
            }
        }
        Err(libc::EAGAIN)
    }

    /// {surface, frame, epoch} is free here: the daemon may reuse its slot.
    pub fn ack(&self, surface_id: u32, frame: u64, epoch: u64) -> Result<(), i32> {
        self.send(bytes(&bgr_link2_ack {
            type_: BGR_LINK2_ACK,
            surface_id,
            frame,
            epoch,
        }))
    }

    /// A keyboard or pointer record for gpud to write to the input device.
    pub fn input(&self, surface_id: u32, event: beringia_input_event) -> Result<(), i32> {
        self.send(bytes(&bgr_link2_input {
            type_: BGR_LINK2_INPUT,
            surface_id,
            reserved: 0,
            event,
        }))
    }
}

/// A live surface's two slots inside a mapping of `map` bytes.
fn surface_fits(s: &bgr_link2_surface, map: usize) -> bool {
    let map = map as u64;
    s.width != 0
        && s.height != 0
        && s.stride as u64 >= s.width as u64 * 4
        && s.slot_size >= s.stride as u64 * s.height as u64
        && s.slot_size <= map
        && s.slot_off
            .iter()
            .all(|&o| o >= BGR_LINK2_HDR as u64 && o <= map - s.slot_size)
}

impl Drop for Link {
    fn drop(&mut self) {
        self.unmap_pool();
        // SAFETY: the socket
        unsafe { libc::close(self.fd) };
    }
}
