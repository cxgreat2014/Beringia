// SPDX-License-Identifier: GPL-2.0-or-later
//! beringia-gpud's side of /dev/beringia-gpu (native/linux/host/gpu.c, native/include/beringia/gpu_dev.h), and a
//! stand-in for it on a unix socket that needs no host module (spec `loop:PATH`; [`crate::loopdev`] is the client's
//! half). The daemon sees the same thing either way:
//!
//! - records: OPEN {id, ring_size, flags} when the guest registered a ring (flags: struct beringia_gpu_open's,
//!   BERINGIA_GPU_OPEN_DISPLAY for the display pipe's ring), CLOSE {id} when it closes it (or its process died);
//!   [`Device::fd`] is readable while one waits;
//! - [`Device::map`]: the ring's pages, shared with the guest;
//! - [`Device::bell`]: an eventfd that the guest's doorbell for that ring makes readable;
//! - [`Device::kick`]: ring the guest;
//! - [`Device::closed`]: the ring's client is gone from the daemon, and its mapping too.
//!
//! With the loopback device the daemon also plays the host's part: it marks a closed ring CLOSED, and its own death
//! reaches the client as a hang-up of the socket (the host marks every ring DEAD). Its OPEN record carries the open's
//! flags, and an unknown flag is refused with -EINVAL, as the host refuses it.
use crate::loopdev::{ioc, recv_msg, send_msg, LoopMsg, GPULOOP_CLOSE, GPULOOP_CLOSED, GPULOOP_OPEN, GPULOOP_OPENED};
use crate::ring::{data_size, HDR_PAGE};
use beringia_abi::{
    beringia_gpu_ring_hdr, BERINGIA_GPU_CLOSED, BERINGIA_GPU_GUEST_MAP_BASE, BERINGIA_GPU_OPEN_CAPTURE,
    BERINGIA_GPU_OPEN_DISPLAY, BERINGIA_GPU_OPEN_STATE, BERINGIA_GPU_OPEN_VDEC, BERINGIA_GPU_RING_MAGIC,
    BERINGIA_GPU_RING_VERSION,
};
use beringia_wire::{
    beringia_gpu_eventfd, beringia_gpu_rec, beringia_gpu_rec_type_BERINGIA_GPU_REC_CLOSE as REC_CLOSE,
    beringia_gpu_rec_type_BERINGIA_GPU_REC_OPEN as REC_OPEN, BERINGIA_GPU_MAX_RINGS, BERINGIA_GPU_RING_STRIDE,
};
use std::collections::VecDeque;
use std::io;
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, Ordering};

pub const MAX_RINGS: usize = BERINGIA_GPU_MAX_RINGS as usize;
pub const IOC_KICK: libc::c_ulong = ioc(0, 0xbe, 1, 0);
pub const IOC_CLOSED: libc::c_ulong = ioc(0, 0xbe, 2, 0);
pub const IOC_EVENTFD: libc::c_ulong = ioc(1, 0xbe, 3, size_of::<beringia_gpu_eventfd>());
/// What a serving process needs of one ring at most (the loopback: its memfd and both eventfds).
pub const RING_FDS: usize = 3;

const QUEUE: usize = 256;
const LISTEN_TAG: u64 = 0xffff_ffff;

pub type Rec = beringia_gpu_rec;

#[derive(Clone, Copy, PartialEq, Eq)]
enum L {
    Free,
    Pending,
    Open,
    Closing,
}

#[derive(Clone, Copy)]
struct LRing {
    state: L,
    sock: RawFd, // the client's connection, -1 once it hung up
    memfd: RawFd,
    guest_bell: RawFd,
    host_bell: RawFd,
    ring_size: u32,
}

const NO_RING: LRing = LRing {
    state: L::Free,
    sock: -1,
    memfd: -1,
    guest_bell: -1,
    host_bell: -1,
    ring_size: 0,
};

pub struct Device {
    is_loop: bool,
    fd: RawFd,                 // the device, or the loopback's epoll
    bells: [RawFd; MAX_RINGS], // the device: the eventfd registered for each ring, or -1
    listen: RawFd,             // the loopback's socket
    ring: [LRing; MAX_RINGS],
    q: VecDeque<Rec>, // the loopback's records not yet taken
    qfull_logged: bool,
}

fn close_fd(fd: &mut RawFd) {
    if *fd >= 0 {
        // SAFETY: a descriptor this Device owns, closed once (then -1)
        unsafe { libc::close(*fd) };
    }
    *fd = -1;
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

fn reply(sock: RawFd, kind: u32, id: u32, status: i32, fd: RawFd) {
    let m = LoopMsg {
        type_: kind,
        id,
        status,
        ..Default::default()
    };
    let fds: &[RawFd] = if fd >= 0 { &[fd] } else { &[] };
    if let Err(e) = send_msg(sock, &m, fds, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) {
        if e.raw_os_error() != Some(libc::EPIPE) {
            eprintln!("gpudev: answering a loopback client: {e}");
        }
    }
}

/// What the host checks at BERINGIA_CALL_GPU_OPEN, for a ring in a memfd: T1's sizes and the header the guest wrote.
fn check_ring(memfd: RawFd, ring_size: u32) -> i32 {
    let d = data_size(ring_size as u64);
    // SAFETY: fstat into a zeroed stat; a read-only mapping of the header page, unmapped before returning
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if d == 0 || libc::fstat(memfd, &mut st) != 0 || (st.st_size as u64) < ring_size as u64 {
            return -libc::EINVAL;
        }
        let p = libc::mmap(
            std::ptr::null_mut(),
            HDR_PAGE as usize,
            libc::PROT_READ,
            libc::MAP_SHARED,
            memfd,
            0,
        );
        if p == libc::MAP_FAILED {
            return -errno();
        }
        let h = &*(p as *const beringia_gpu_ring_hdr);
        let ok = h.magic == BERINGIA_GPU_RING_MAGIC
            && h.version == BERINGIA_GPU_RING_VERSION
            && h.data_size as u64 == d
            && h.state == BERINGIA_GPU_OPEN_STATE;
        libc::munmap(p, HDR_PAGE as usize);
        if ok {
            0
        } else {
            -libc::EINVAL
        }
    }
}

impl Device {
    /// /dev/beringia-gpuN (or another device's path), or `loop:PATH`: the stand-in, on a socket only this user may use.
    pub fn open(spec: &str) -> Result<Device, String> {
        let mut d = Device {
            is_loop: false,
            fd: -1,
            bells: [-1; MAX_RINGS],
            listen: -1,
            ring: [NO_RING; MAX_RINGS],
            q: VecDeque::new(),
            qfull_logged: false,
        };
        let Some(path) = spec.strip_prefix("loop:") else {
            let c = std::ffi::CString::new(spec).map_err(|_| format!("{spec}: a NUL in the path"))?;
            // SAFETY: open(2) of a C string
            d.fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC | libc::O_NONBLOCK) };
            if d.fd < 0 {
                return Err(format!("{spec}: {}", io::Error::last_os_error()));
            }
            return Ok(d);
        };
        d.is_loop = true;
        // SAFETY: socket, bind, listen and epoll calls on descriptors this Device owns
        unsafe {
            let mut sa: libc::sockaddr_un = std::mem::zeroed();
            sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
            if path.len() >= sa.sun_path.len() {
                return Err(format!("{spec}: the path is too long"));
            }
            for (i, b) in path.bytes().enumerate() {
                sa.sun_path[i] = b as libc::c_char;
            }
            let c = std::ffi::CString::new(path).map_err(|_| format!("{spec}: a NUL in the path"))?;
            libc::unlink(c.as_ptr());
            d.listen = libc::socket(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                0,
            );
            let old = libc::umask(0o077);
            let bad = d.listen < 0
                || libc::bind(
                    d.listen,
                    &sa as *const _ as *const libc::sockaddr,
                    size_of::<libc::sockaddr_un>() as u32,
                ) != 0
                || libc::listen(d.listen, 16) != 0;
            let e = io::Error::last_os_error();
            libc::umask(old);
            if bad {
                return Err(format!("{spec}: {e}"));
            }
            d.fd = libc::epoll_create1(libc::EPOLL_CLOEXEC);
            let mut ev = libc::epoll_event {
                events: libc::EPOLLIN as u32,
                u64: LISTEN_TAG,
            };
            libc::epoll_ctl(d.fd, libc::EPOLL_CTL_ADD, d.listen, &mut ev);
        }
        Ok(d)
    }

    /// Readable while a record waits (the device), or while the loopback has something to look at.
    pub fn fd(&self) -> RawFd {
        self.fd
    }

    /// 0, or -ENOSPC when the queue is full: never abort, one client's burst must not end the daemon and every client
    /// with it.
    fn put(&mut self, kind: u32, id: u32, ring_size: u32, flags: u32) -> i32 {
        if self.q.len() >= QUEUE {
            return -libc::ENOSPC;
        }
        self.q.push_back(Rec {
            type_: kind,
            id,
            ring_size,
            flags,
        });
        0
    }

    /// The queue overflowed: say so once (twice makes a log storm, not more information); the caller refuses the
    /// request.
    fn queue_full(&mut self) {
        if !self.qfull_logged {
            self.qfull_logged = true;
            eprintln!("gpudev: record queue full ({QUEUE} records): refusing the request, not aborting");
        }
    }

    fn lring_free(&mut self, id: usize) {
        let l = &mut self.ring[id];
        if l.sock >= 0 {
            // SAFETY: removing a descriptor this Device added
            unsafe { libc::epoll_ctl(self.fd, libc::EPOLL_CTL_DEL, l.sock, std::ptr::null_mut()) };
        }
        close_fd(&mut l.sock);
        close_fd(&mut l.memfd);
        close_fd(&mut l.guest_bell);
        close_fd(&mut l.host_bell);
        l.state = L::Free;
    }

    fn loop_conn(&mut self, id: usize, events: u32) {
        let mut m = LoopMsg::default();
        let sock = self.ring[id].sock;
        let r = recv_msg(sock, &mut m, libc::MSG_DONTWAIT);
        let (n, fds) = match r {
            Ok((n, fds)) => (n as isize, fds),
            Err(e) => {
                if e.raw_os_error() == Some(libc::EAGAIN) && events & (libc::EPOLLHUP | libc::EPOLLERR) as u32 == 0 {
                    return;
                }
                (-1, Vec::new())
            }
        };
        if n == size_of::<LoopMsg>() as isize
            && m.type_ == GPULOOP_OPEN
            && self.ring[id].state == L::Pending
            && fds.len() == 2
        {
            // the host's rule (native/linux/host/gpu.c): a flag it does not know is -EINVAL, the known ones go to the
            // record
            let mut err = if m.flags
                & !(BERINGIA_GPU_OPEN_DISPLAY | BERINGIA_GPU_OPEN_CAPTURE | BERINGIA_GPU_OPEN_VDEC)
                != 0
            {
                -libc::EINVAL
            } else {
                check_ring(fds[0], m.ring_size)
            };
            if err == 0 {
                // SAFETY: a plain syscall
                let hb = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
                if hb < 0 {
                    err = -errno();
                } else {
                    self.ring[id].host_bell = hb;
                }
            }
            if err != 0 {
                reply(sock, GPULOOP_OPENED, id as u32, err, -1);
                // SAFETY: the two descriptors that came with the message, not kept
                unsafe {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                }
                self.lring_free(id);
                return;
            }
            self.ring[id].memfd = fds[0];
            self.ring[id].guest_bell = fds[1];
            self.ring[id].ring_size = m.ring_size;
            // the record before the answer: an OPEN the daemon is never told about would be a ring the guest maps and
            // nobody serves. No room for it now: fail this open, with the -ENOSPC a full device answers (loop_accept)
            if self.put(REC_OPEN, id as u32, m.ring_size, m.flags) != 0 {
                self.queue_full();
                reply(sock, GPULOOP_OPENED, id as u32, -libc::ENOSPC, -1);
                self.lring_free(id);
                return;
            }
            self.ring[id].state = L::Open;
            reply(sock, GPULOOP_OPENED, id as u32, 0, self.ring[id].host_bell);
            return;
        }
        for fd in fds {
            // SAFETY: descriptors that came with a message this Device does not take
            unsafe { libc::close(fd) };
        }
        // anything else (a CLOSE, a hang-up, nonsense) ends the client's ring, as BERINGIA_CALL_GPU_CLOSE or the
        // death of the process that had it does
        match self.ring[id].state {
            L::Pending => self.lring_free(id),
            L::Open => {
                let hung_up = n <= 0 || m.type_ != GPULOOP_CLOSE; // nobody to tell CLOSED, and the socket goes now
                                                                  // the record is what frees the ring in the daemon: with no room for it the close is refused, not lost
                if self.put(REC_CLOSE, id as u32, 0, 0) != 0 {
                    self.queue_full();
                    if !hung_up {
                        // the client may ask again; a hang-up is retried by the next epoll pass
                        reply(sock, GPULOOP_CLOSED, id as u32, -libc::EAGAIN, -1);
                    }
                    return;
                }
                self.ring[id].state = L::Closing;
                if hung_up {
                    // SAFETY: removing a descriptor this Device added
                    unsafe { libc::epoll_ctl(self.fd, libc::EPOLL_CTL_DEL, sock, std::ptr::null_mut()) };
                    close_fd(&mut self.ring[id].sock);
                }
            }
            L::Closing if sock >= 0 => {
                // SAFETY: as above
                unsafe { libc::epoll_ctl(self.fd, libc::EPOLL_CTL_DEL, sock, std::ptr::null_mut()) };
                close_fd(&mut self.ring[id].sock);
            }
            _ => {}
        }
    }

    fn loop_accept(&mut self) {
        loop {
            // SAFETY: accept4 on the listening socket
            let s = unsafe {
                libc::accept4(
                    self.listen,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                )
            };
            if s < 0 {
                return;
            }
            let Some(id) = self.ring.iter().position(|l| l.state == L::Free) else {
                reply(s, GPULOOP_OPENED, 0, -libc::ENOSPC, -1);
                // SAFETY: the connection just accepted, not kept
                unsafe { libc::close(s) };
                continue;
            };
            self.ring[id].state = L::Pending;
            self.ring[id].sock = s;
            let mut ev = libc::epoll_event {
                events: (libc::EPOLLIN | libc::EPOLLRDHUP) as u32,
                u64: id as u64,
            };
            // SAFETY: adding a descriptor this Device owns
            unsafe { libc::epoll_ctl(self.fd, libc::EPOLL_CTL_ADD, s, &mut ev) };
        }
    }

    /// The next record: Ok(Some), Ok(None) when none waits, Err(errno) when the device failed.
    pub fn next_record(&mut self) -> Result<Option<Rec>, i32> {
        if !self.is_loop {
            let mut rec = Rec::default();
            // SAFETY: a read of one 16-byte record
            let n = unsafe { libc::read(self.fd, &mut rec as *mut Rec as *mut libc::c_void, size_of::<Rec>()) };
            if n == size_of::<Rec>() as isize {
                return Ok(Some(rec));
            }
            if n < 0 {
                let e = errno();
                return if e == libc::EAGAIN { Ok(None) } else { Err(e) };
            }
            return Err(libc::EIO);
        }
        if self.q.is_empty() {
            let mut ev = [libc::epoll_event { events: 0, u64: 0 }; 16];
            // SAFETY: epoll_wait into ev
            let n = unsafe { libc::epoll_wait(self.fd, ev.as_mut_ptr(), 16, 0) };
            for e in ev.iter().take(n.max(0) as usize) {
                let (tag, events) = (e.u64, e.events);
                if tag == LISTEN_TAG {
                    self.loop_accept();
                } else if (tag as usize) < MAX_RINGS && self.ring[tag as usize].sock >= 0 {
                    self.loop_conn(tag as usize, events);
                }
            }
        }
        Ok(self.q.pop_front())
    }

    /// `len` bytes of ring `id` from its start (its ring_size, or 4096 for the header alone).
    pub fn map(&self, id: u32, len: usize) -> Option<*mut u8> {
        let id = id as usize;
        if id >= MAX_RINGS {
            return None;
        }
        // SAFETY: a shared mapping of the ring's memfd or of the device at the ring's offset
        let p = unsafe {
            if self.is_loop {
                if self.ring[id].memfd < 0 {
                    return None;
                }
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    self.ring[id].memfd,
                    0,
                )
            } else {
                let off = id as u64 * BERINGIA_GPU_RING_STRIDE as u64;
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    self.fd,
                    off as i64,
                )
            }
        };
        (p != libc::MAP_FAILED).then_some(p as *mut u8)
    }

    /// `len` bytes of the guest's physical range `pa` (a display PRESENT's phys), read-only; None on the loopback
    /// device, which has no guest RAM.
    pub fn map_guest(&self, pa: u64, len: usize) -> Option<*const u8> {
        if self.is_loop || pa == 0 || pa & 4095 != 0 || len == 0 {
            return None;
        }
        // SAFETY: a read-only mapping of the device's guest-RAM window
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                self.fd,
                (BERINGIA_GPU_GUEST_MAP_BASE + pa) as i64,
            )
        };
        (p != libc::MAP_FAILED).then_some(p as *const u8)
    }

    /// The eventfd the guest's doorbell for ring `id` makes readable (made and registered at the first call).
    pub fn bell(&mut self, id: u32) -> Option<RawFd> {
        let i = id as usize;
        if i >= MAX_RINGS {
            return None;
        }
        if self.is_loop {
            return (self.ring[i].host_bell >= 0).then_some(self.ring[i].host_bell);
        }
        if self.bells[i] >= 0 {
            return Some(self.bells[i]);
        }
        // SAFETY: an eventfd and the ioctl that registers it with the device
        unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            let mut e = beringia_gpu_eventfd { id, fd };
            if fd < 0 || libc::ioctl(self.fd, IOC_EVENTFD, &mut e) != 0 {
                if fd >= 0 {
                    libc::close(fd);
                }
                return None;
            }
            self.bells[i] = fd;
        }
        Some(self.bells[i])
    }

    /// Rings the guest: 0, or -1.
    pub fn kick(&self, id: u32) -> i32 {
        let i = id as usize;
        if i >= MAX_RINGS {
            return -1;
        }
        if !self.is_loop {
            // SAFETY: the device's KICK ioctl
            return if unsafe { libc::ioctl(self.fd, IOC_KICK, id as libc::c_ulong) } != 0 {
                -1
            } else {
                0
            };
        }
        let gb = self.ring[i].guest_bell;
        if gb < 0 {
            return -1;
        }
        let one = 1u64;
        // SAFETY: an 8-byte write to the client's eventfd
        let r = unsafe { libc::write(gb, &one as *const u64 as *const libc::c_void, 8) };
        if r == 8 || errno() == libc::EAGAIN {
            0
        } else {
            -1
        }
    }

    /// What rings the guest for ring `id`, for a serving process (which keeps only that ring's descriptors).
    pub fn kicker(&self, id: u32) -> Box<dyn Fn() -> i32 + Send + Sync> {
        let i = id as usize;
        let (is_loop, fd) = if self.is_loop {
            (true, self.ring.get(i).map(|l| l.guest_bell).unwrap_or(-1))
        } else {
            (false, self.fd)
        };
        Box::new(move || {
            if fd < 0 {
                return -1;
            }
            if !is_loop {
                // SAFETY: the device's KICK ioctl
                return if unsafe { libc::ioctl(fd, IOC_KICK, id as libc::c_ulong) } != 0 {
                    -1
                } else {
                    0
                };
            }
            let one = 1u64;
            // SAFETY: an 8-byte write to the client's eventfd
            let r = unsafe { libc::write(fd, &one as *const u64 as *const libc::c_void, 8) };
            if r == 8 || errno() == libc::EAGAIN {
                0
            } else {
                -1
            }
        })
    }

    /// The ring's client is gone from the daemon, and its mapping too: 0, or -1. On the loopback this is also the
    /// host's part: the ring is marked CLOSED.
    pub fn closed(&mut self, id: u32) -> i32 {
        let i = id as usize;
        if i >= MAX_RINGS {
            return -1;
        }
        if !self.is_loop {
            // SAFETY: the device's CLOSED ioctl
            let r = unsafe { libc::ioctl(self.fd, IOC_CLOSED, id as libc::c_ulong) };
            close_fd(&mut self.bells[i]);
            return if r != 0 { -1 } else { 0 };
        }
        if self.ring[i].state == L::Free {
            return -1;
        }
        if self.ring[i].memfd >= 0 {
            // SAFETY: the header page of the client's memfd, mapped to store the state and unmapped
            unsafe {
                let p = libc::mmap(
                    std::ptr::null_mut(),
                    HDR_PAGE as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    self.ring[i].memfd,
                    0,
                );
                if p != libc::MAP_FAILED {
                    let h = p as *mut beringia_gpu_ring_hdr;
                    (*(std::ptr::addr_of_mut!((*h).state) as *const AtomicU32))
                        .store(BERINGIA_GPU_CLOSED, Ordering::Release);
                    libc::munmap(p, HDR_PAGE as usize);
                }
            }
            self.kick(id);
        }
        if self.ring[i].sock >= 0 {
            reply(self.ring[i].sock, GPULOOP_CLOSED, id, 0, -1);
        }
        self.lring_free(i);
        0
    }

    /// A serving process forked before its ring is known (the warm process): drops every ring's descriptors (and the
    /// loopback's socket and epoll), keeping the device.
    pub fn spare(&mut self) {
        for i in 0..MAX_RINGS {
            close_fd(&mut self.bells[i]);
            if self.is_loop {
                let l = &mut self.ring[i];
                close_fd(&mut l.sock);
                close_fd(&mut l.memfd);
                close_fd(&mut l.guest_bell);
                close_fd(&mut l.host_bell);
            }
        }
        if self.is_loop {
            close_fd(&mut self.listen);
            close_fd(&mut self.fd);
        }
    }

    /// What a serving process needs of ring `id` (the device: its eventfd; the loopback: its memfd and both
    /// eventfds), to hand to the warm process; None when one is missing.
    pub fn ring_fds(&mut self, id: u32) -> Option<Vec<RawFd>> {
        let i = id as usize;
        if i >= MAX_RINGS {
            return None;
        }
        if !self.is_loop {
            return self.bell(id).map(|b| vec![b]);
        }
        let l = &self.ring[i];
        let fds = vec![l.memfd, l.host_bell, l.guest_bell];
        fds.iter().all(|&f| f >= 0).then_some(fds)
    }

    /// Takes ring_fds's descriptors in the warm process, in the same order.
    pub fn ring_adopt(&mut self, id: u32, fds: &[RawFd]) {
        let i = id as usize;
        if i >= MAX_RINGS {
            return;
        }
        if !self.is_loop {
            if let Some(&b) = fds.first() {
                self.bells[i] = b;
            }
            return;
        }
        if fds.len() >= RING_FDS {
            self.ring[i].memfd = fds[0];
            self.ring[i].host_bell = fds[1];
            self.ring[i].guest_bell = fds[2];
        }
    }

    /// In the process forked to serve ring `id`: lets go of everything that belongs to the others and to the records.
    pub fn child(&mut self, id: u32) {
        let id = id as usize;
        for i in 0..MAX_RINGS {
            if i == id {
                continue;
            }
            close_fd(&mut self.bells[i]);
            if self.is_loop {
                let l = &mut self.ring[i];
                close_fd(&mut l.sock);
                close_fd(&mut l.memfd);
                close_fd(&mut l.guest_bell);
                close_fd(&mut l.host_bell);
            }
        }
        if self.is_loop {
            if id < MAX_RINGS {
                close_fd(&mut self.ring[id].sock); // the hang-up the supervisor waits for must not wait for this process
            }
            close_fd(&mut self.listen);
            close_fd(&mut self.fd);
        }
    }
}
