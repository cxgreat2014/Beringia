// SPDX-License-Identifier: GPL-2.0-or-later
//! The daemon's listening SOCK_SEQPACKET sockets (the viewer links, native/include/beringia/link.h and link2.h): one
//! record per message, at most one descriptor with it, never blocking.
use crate::loopdev::{recv_fds, send_fds};
use std::ffi::CString;
use std::io;
use std::mem::size_of;
use std::os::fd::RawFd;

/// A repr(C) message as its bytes.
pub fn bytes<T>(v: &T) -> &[u8] {
    // SAFETY: a repr(C) message of integers viewed as its bytes
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, size_of::<T>()) }
}

/// A repr(C) message from the start of `b` (which holds at least its size).
pub fn read<T: Copy>(b: &[u8]) -> T {
    assert!(b.len() >= size_of::<T>());
    // SAFETY: size_of::<T>() bytes of a repr(C) message of integers
    unsafe { std::ptr::read_unaligned(b.as_ptr() as *const T) }
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

/// One message (and `pass`, for a SETUP) without blocking: 0 or -errno.
pub fn send(fd: RawFd, msg: &[u8], pass: Option<RawFd>) -> i32 {
    let fds: Vec<RawFd> = pass.into_iter().collect();
    match send_fds(fd, msg, &fds, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) {
        Ok(n) if n == msg.len() => 0,
        Ok(_) => -libc::EIO,
        Err(e) => -e.raw_os_error().unwrap_or(libc::EIO),
    }
}

/// The next record without blocking (a descriptor that came with it is closed: no peer of the daemon's sends one):
/// Ok(0) at EOF, Err(errno).
pub fn recv(fd: RawFd, buf: &mut [u8]) -> Result<usize, i32> {
    recv_fds(fd, buf, 0, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC)
        .map(|(n, _)| n)
        .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))
}

pub fn close(fd: RawFd) {
    if fd >= 0 {
        // SAFETY: a descriptor its owner gives up
        unsafe { libc::close(fd) };
    }
}

fn sockaddr(path: &str) -> Option<libc::sockaddr_un> {
    // SAFETY: a zeroed sockaddr_un
    let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if path.len() >= sa.sun_path.len() {
        return None;
    }
    for (i, b) in path.bytes().enumerate() {
        sa.sun_path[i] = b as libc::c_char;
    }
    Some(sa)
}

/// A socket that answers at `path`: Ok(true) live, Ok(false) stale or absent.
fn probe(path: &str, sa: &libc::sockaddr_un) -> Result<bool, String> {
    // SAFETY: a socket connected and closed
    unsafe {
        let fd = libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        );
        if fd < 0 {
            return Err(format!("{path}: {}", io::Error::last_os_error()));
        }
        let r = libc::connect(
            fd,
            sa as *const _ as *const libc::sockaddr,
            size_of::<libc::sockaddr_un>() as u32,
        );
        let e = errno();
        libc::close(fd);
        if r == 0 {
            Ok(true)
        } else if e == libc::ECONNREFUSED || e == libc::ENOENT {
            Ok(false)
        } else {
            Err(format!("{path}: {}", io::Error::from_raw_os_error(e)))
        }
    }
}

/// Binds and listens at `path` (mode 0600, `backlog`). A socket that is there already and answers is another
/// daemon's (an error); a stale one, left by a daemon that died, is replaced; anything else there is an error.
pub fn listen(path: &str, backlog: u32) -> Result<RawFd, String> {
    let sa = sockaddr(path).ok_or_else(|| "socket path too long".to_string())?;
    let c = CString::new(path).map_err(|_| "socket path has a NUL".to_string())?;
    // SAFETY: lstat, unlink, socket, bind, listen and chmod on this path and descriptor
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::lstat(c.as_ptr(), &mut st) == 0 {
            if st.st_mode & libc::S_IFMT != libc::S_IFSOCK {
                return Err(format!("{path} exists and is not a socket"));
            }
            if probe(path, &sa)? {
                return Err(format!("{path}: another daemon serves it"));
            }
            libc::unlink(c.as_ptr());
        }
        let fd = libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        );
        if fd < 0 {
            return Err(format!("socket: {}", io::Error::last_os_error()));
        }
        if libc::bind(
            fd,
            &sa as *const _ as *const libc::sockaddr,
            size_of::<libc::sockaddr_un>() as u32,
        ) < 0
            || libc::listen(fd, backlog as i32) < 0
        {
            let e = io::Error::last_os_error();
            libc::close(fd);
            return Err(format!("bind {path}: {e}"));
        }
        libc::chmod(c.as_ptr(), 0o600);
        Ok(fd)
    }
}

/// The next pending connection and its peer's uid (SO_PEERCRED; None when it cannot be read), or None when there is
/// none.
pub fn accept(listen: RawFd) -> Option<(RawFd, Option<u32>)> {
    loop {
        // SAFETY: accept4 on a listening socket
        let fd = unsafe {
            libc::accept4(
                listen,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            )
        };
        if fd < 0 {
            if errno() == libc::EINTR {
                continue;
            }
            return None;
        }
        let mut uc = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = size_of::<libc::ucred>() as u32;
        // SAFETY: SO_PEERCRED into uc
        let r = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut uc as *mut _ as *mut libc::c_void,
                &mut len,
            )
        };
        return Some((fd, (r == 0).then_some(uc.uid)));
    }
}

pub fn unlink(path: &str) {
    if let Ok(c) = CString::new(path) {
        // SAFETY: unlinking a path the daemon bound
        unsafe { libc::unlink(c.as_ptr()) };
    }
}
