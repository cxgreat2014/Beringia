// SPDX-License-Identifier: GPL-2.0-or-later
//! The guest's side of a ring without macOS, for tests: on beringia-gpud's loopback device (a unix socket standing in
//! for /dev/beringia-gpu, [`crate::device`]'s `loop:PATH`) or on the test module's stand-in for the guest's end
//! (tests/gpu/kmod/gputest.h, `/dev/beringia-gpu9-guest`), with the ring made as the kext makes one. And the loopback
//! device's messages, which only beringia-gpud and this client speak.
use crate::ring::{data_size, init_header, HDR_PAGE};
use crate::ringio::{RingIo, Side};
use std::io;
use std::mem::size_of;
use std::os::fd::RawFd;

/// The loopback device's messages (SOCK_SEQPACKET).
pub const GPULOOP_OPEN: u32 = 1; // client: ring_size, flags; with the ring's memfd and the eventfd that rings the client
pub const GPULOOP_CLOSE: u32 = 2; // client: it closes its ring
pub const GPULOOP_OPENED: u32 = 3; // device: id, status; with the eventfd that rings the daemon
pub const GPULOOP_CLOSED: u32 = 4; // device: the ring is closed

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct LoopMsg {
    pub kind: u32,
    pub id: u32,
    pub ring_size: u32,
    pub status: i32,
    pub flags: u32, // GPULOOP_OPEN: struct beringia_gpu_open's flags; otherwise 0
}

/// `_IOC(dir, type, nr, size)` as asm-generic/ioctl.h makes it (x86): dir 0 none, 1 write, 2 read, 3 both.
pub(crate) const fn ioc(dir: u32, ty: u32, nr: u32, size: usize) -> libc::c_ulong {
    ((dir << 30) | ((size as u32) << 16) | (ty << 8) | nr) as libc::c_ulong
}

/// tests/gpu/kmod/gputest.h's struct gputest_open.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct GputestOpen {
    pub data_size: u32, // in
    pub ring_size: u32, // out
    pub id: u32,        // out
    pub status: i32,    // out: bh_gpu_open's result
    pub flags: u32,     // in
}

pub const GPUTEST_IOC_OPEN: libc::c_ulong = ioc(3, 0xbf, 1, size_of::<GputestOpen>());
pub const GPUTEST_IOC_KICK: libc::c_ulong = ioc(0, 0xbf, 2, 0);

/// Sends `buf` as one message with `fds` (SCM_RIGHTS, at most four).
pub fn send_fds(sock: RawFd, buf: &[u8], fds: &[RawFd], flags: i32) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: buf.as_ptr() as *mut libc::c_void,
        iov_len: buf.len(),
    };
    let mut cbuf = [0u64; 8]; // room for CMSG_SPACE(4 * sizeof(int)), aligned
                              // SAFETY: a msghdr over iov and cbuf, both live for the call; the cmsg written fits cbuf (asserted)
    unsafe {
        let mut mh: libc::msghdr = std::mem::zeroed();
        mh.msg_iov = &mut iov;
        mh.msg_iovlen = 1;
        if !fds.is_empty() {
            let len = libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) as usize;
            assert!(len <= std::mem::size_of_val(&cbuf));
            mh.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
            mh.msg_controllen = len;
            let c = libc::CMSG_FIRSTHDR(&mh);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as usize;
            std::ptr::copy_nonoverlapping(fds.as_ptr(), libc::CMSG_DATA(c) as *mut RawFd, fds.len());
        }
        let n = libc::sendmsg(sock, &mh, flags);
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(n as usize)
        }
    }
}

/// Receives one message into `buf` and the descriptors that came with it (at most `max` kept; any more are closed).
pub fn recv_fds(sock: RawFd, buf: &mut [u8], max: usize, flags: i32) -> io::Result<(usize, Vec<RawFd>)> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr() as *mut libc::c_void,
        iov_len: buf.len(),
    };
    let mut cbuf = [0u64; 8];
    let mut fds = Vec::new();
    // SAFETY: as send_fds; the kernel fills at most msg_controllen bytes of cbuf
    unsafe {
        let mut mh: libc::msghdr = std::mem::zeroed();
        mh.msg_iov = &mut iov;
        mh.msg_iovlen = 1;
        mh.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
        mh.msg_controllen = std::mem::size_of_val(&cbuf);
        let n = libc::recvmsg(sock, &mut mh, flags | libc::MSG_CMSG_CLOEXEC);
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut c = libc::CMSG_FIRSTHDR(&mh);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let k = ((*c).cmsg_len - libc::CMSG_LEN(0) as usize) / size_of::<RawFd>();
                let p = libc::CMSG_DATA(c) as *const RawFd;
                for i in 0..k {
                    let fd = *p.add(i);
                    if fds.len() < max {
                        fds.push(fd);
                    } else {
                        libc::close(fd);
                    }
                }
            }
            c = libc::CMSG_NXTHDR(&mh, c);
        }
        Ok((n as usize, fds))
    }
}

fn bytes_of<T>(v: &T) -> &[u8] {
    // SAFETY: a plain-data repr(C) value viewed as its bytes
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, size_of::<T>()) }
}

fn bytes_of_mut<T>(v: &mut T) -> &mut [u8] {
    // SAFETY: as bytes_of; every bit pattern is a valid LoopMsg (integers)
    unsafe { std::slice::from_raw_parts_mut(v as *mut T as *mut u8, size_of::<T>()) }
}

/// Sends one loopback message with up to two descriptors.
pub fn send_msg(sock: RawFd, m: &LoopMsg, fds: &[RawFd], flags: i32) -> io::Result<usize> {
    send_fds(sock, bytes_of(m), fds, flags)
}

/// Receives one loopback message and the descriptors that came with it (at most two kept).
pub fn recv_msg(sock: RawFd, m: &mut LoopMsg, flags: i32) -> io::Result<(usize, Vec<RawFd>)> {
    recv_fds(sock, bytes_of_mut(m), 2, flags)
}

fn last() -> io::Error {
    io::Error::last_os_error()
}

fn eventfd() -> io::Result<RawFd> {
    // SAFETY: a plain syscall
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 {
        Err(last())
    } else {
        Ok(fd)
    }
}

fn ring_bell(fd: RawFd) -> i32 {
    let one = 1u64;
    // SAFETY: an 8-byte write to an eventfd
    let r = unsafe { libc::write(fd, &one as *const u64 as *const libc::c_void, 8) };
    if r == 8 || io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN) {
        0
    } else {
        -1
    }
}

/// A guest's ring: its mapping, its descriptors, and the reading and writing over it.
pub struct ClientRing {
    pub io: RingIo,
    base: *mut u8,
    size: u64,
    fds: Vec<RawFd>, // closed with it
}

// SAFETY: the mapping lives as long as the ClientRing; RingIo is Send and Sync on that condition
unsafe impl Send for ClientRing {}
unsafe impl Sync for ClientRing {}

impl Drop for ClientRing {
    fn drop(&mut self) {
        // SAFETY: base maps size bytes (open_*); the descriptors are this ring's
        unsafe {
            libc::munmap(self.base as *mut libc::c_void, self.size as usize);
            for &fd in &self.fds {
                libc::close(fd);
            }
        }
    }
}

/// A ring of `data` bytes a direction (T1: a power of two, 64 KiB to 4 MiB) registered with the loopback device at
/// `path`, as BERINGIA_CALL_GPU_OPEN registers one: made in a memfd as the kext makes it, then the OPEN with the memfd
/// and the eventfd that rings this side; the answer brings the eventfd that rings the daemon. The socket's hang-up
/// stands for the host marking the ring DEAD.
pub fn open_loop(path: &str, data: u64, flags: u32) -> io::Result<ClientRing> {
    let size = HDR_PAGE + 2 * data;
    if data_size(size) == 0 {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    // SAFETY: syscalls on descriptors this function owns until they go into the ClientRing or are closed
    unsafe {
        let s = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
        if s < 0 {
            return Err(last());
        }
        let mut fds = vec![s];
        let fail = |fds: &[RawFd], e: io::Error| -> io::Result<ClientRing> {
            for &fd in fds {
                libc::close(fd);
            }
            Err(e)
        };
        let mut sa: libc::sockaddr_un = std::mem::zeroed();
        sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
        if path.len() >= sa.sun_path.len() {
            return fail(&fds, io::Error::from_raw_os_error(libc::EINVAL));
        }
        for (i, b) in path.bytes().enumerate() {
            sa.sun_path[i] = b as libc::c_char;
        }
        if libc::connect(
            s,
            &sa as *const _ as *const libc::sockaddr,
            size_of::<libc::sockaddr_un>() as u32,
        ) != 0
        {
            return fail(&fds, last());
        }
        let memfd = libc::memfd_create(c"beringia-gpu-ring".as_ptr(), libc::MFD_CLOEXEC);
        if memfd < 0 || libc::ftruncate(memfd, size as i64) != 0 {
            let e = last();
            if memfd >= 0 {
                libc::close(memfd);
            }
            return fail(&fds, e);
        }
        let base = libc::mmap(
            std::ptr::null_mut(),
            size as usize,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            memfd,
            0,
        );
        if base == libc::MAP_FAILED {
            let e = last();
            libc::close(memfd);
            return fail(&fds, e);
        }
        let unmap_fail = |fds: &[RawFd], e: io::Error| {
            libc::munmap(base, size as usize);
            fail(fds, e)
        };
        let bell = match eventfd() {
            Ok(b) => b,
            Err(e) => {
                libc::close(memfd);
                return unmap_fail(&fds, e);
            }
        };
        fds.push(bell);
        init_header(base as *mut u8, data);
        let m = LoopMsg {
            kind: GPULOOP_OPEN,
            ring_size: size as u32,
            flags,
            ..Default::default()
        };
        let sent = send_msg(s, &m, &[memfd, bell], libc::MSG_NOSIGNAL);
        libc::close(memfd); // the mapping holds it
        match sent {
            Ok(n) if n == size_of::<LoopMsg>() => {}
            Ok(_) => return unmap_fail(&fds, io::Error::from_raw_os_error(libc::EPROTO)),
            Err(e) => return unmap_fail(&fds, e),
        }
        let mut a = LoopMsg::default();
        let (n, got) = match recv_msg(s, &mut a, 0) {
            Ok(r) => r,
            Err(e) => return unmap_fail(&fds, e),
        };
        fds.extend_from_slice(&got);
        if n != size_of::<LoopMsg>() || a.kind != GPULOOP_OPENED || a.status != 0 {
            let e = if a.status != 0 { -a.status } else { libc::EPROTO };
            return unmap_fail(&fds, io::Error::from_raw_os_error(e));
        }
        let Some(&daemon_bell) = got.first() else {
            return unmap_fail(&fds, io::Error::from_raw_os_error(libc::EPROTO));
        };
        let io = RingIo::new(
            base as *mut u8,
            size,
            Side::Guest,
            bell,
            Some(s),
            Box::new(move || ring_bell(daemon_bell)),
        );
        match io {
            Some(io) => Ok(ClientRing {
                io,
                base: base as *mut u8,
                size,
                fds,
            }),
            None => unmap_fail(&fds, io::Error::from_raw_os_error(libc::EPROTO)),
        }
    }
}

/// A ring on the test module's stand-in for the guest's end (`path`, normally `/dev/beringia-gpu9-guest`), where the
/// ring is in kernel pages that native/linux/host/gpu.c registered as a host call does, the doorbell toward the daemon
/// is bh_gpu_kick, and the doorbell back is a device event (the device's file is readable after one).
pub fn open_dev(path: &str, data: u64, flags: u32) -> io::Result<ClientRing> {
    let cpath = std::ffi::CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: syscalls on a descriptor this function owns until it goes into the ClientRing or is closed
    unsafe {
        let dev = libc::open(cpath.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC | libc::O_NONBLOCK);
        if dev < 0 {
            return Err(last());
        }
        let mut o = GputestOpen {
            data_size: data as u32,
            flags,
            ..Default::default()
        };
        if libc::ioctl(dev, GPUTEST_IOC_OPEN, &mut o) != 0 {
            let e = last();
            libc::close(dev);
            return Err(e);
        }
        let size = o.ring_size as u64;
        let base = libc::mmap(
            std::ptr::null_mut(),
            size as usize,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            dev,
            0,
        );
        if base == libc::MAP_FAILED {
            let e = last();
            libc::close(dev);
            return Err(e);
        }
        let kick = Box::new(move || if libc::ioctl(dev, GPUTEST_IOC_KICK) != 0 { -1 } else { 0 });
        match RingIo::new(base as *mut u8, size, Side::Guest, dev, None, kick) {
            Some(io) => Ok(ClientRing {
                io,
                base: base as *mut u8,
                size,
                fds: vec![dev],
            }),
            None => {
                libc::munmap(base, size as usize);
                libc::close(dev);
                Err(io::Error::from_raw_os_error(libc::EPROTO))
            }
        }
    }
}
