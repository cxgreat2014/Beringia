// SPDX-License-Identifier: GPL-2.0-only
//! The reader's control connection: beringia-windows connects over AF_HYPERV, which the relay's AF_VSOCK listener
//! takes (port 47839 + the instance); tests use an AF_UNIX stream socket (--control) with the same records. 32-byte
//! struct vail2_control records (ACK, STOP) and 64-byte struct vail2_input records share the stream; the type word
//! tells them apart. One reader at a time: a new connection replaces the old (a restarted window), and the records
//! are read without blocking, a partial one kept for the next read.
use crate::link::read;
use beringia_abi::beringia_input_event;
use beringia_wire::{vail2_control, vail2_input, VAIL2_CONTROL_ACK, VAIL2_CONTROL_STOP, VAIL2_CTRL_INPUT};
use std::ffi::CString;
use std::mem::size_of;
use std::os::fd::RawFd;

pub enum Rec {
    Ack(u32, u64, u64),
    Stop,
    Input(u32, beringia_input_event),
    Other,
}

pub struct Control {
    listener: RawFd,
    conn: RawFd,
    buf: Vec<u8>,
    path: Option<String>,
    pub connects: u64,
}

impl Control {
    /// Listens on the unix socket `path` (a test endpoint: a node that is there is replaced) or on AF_VSOCK `port`.
    pub fn listen(path: Option<&str>, port: u32) -> Result<Control, String> {
        // SAFETY: a listening socket of either family
        let listener = unsafe {
            if let Some(p) = path {
                let mut sa: libc::sockaddr_un = std::mem::zeroed();
                sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
                if p.len() >= sa.sun_path.len() {
                    return Err(format!("control path {p}: too long"));
                }
                for (i, b) in p.bytes().enumerate() {
                    sa.sun_path[i] = b as libc::c_char;
                }
                let fd = libc::socket(
                    libc::AF_UNIX,
                    libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                    0,
                );
                if let Ok(c) = CString::new(p) {
                    libc::unlink(c.as_ptr());
                }
                if fd < 0
                    || libc::bind(
                        fd,
                        &sa as *const _ as *const libc::sockaddr,
                        size_of::<libc::sockaddr_un>() as u32,
                    ) < 0
                    || libc::listen(fd, 1) < 0
                {
                    let e = std::io::Error::last_os_error();
                    if fd >= 0 {
                        libc::close(fd);
                    }
                    return Err(format!("control {p}: {e}"));
                }
                fd
            } else {
                let mut sa: libc::sockaddr_vm = std::mem::zeroed();
                sa.svm_family = libc::AF_VSOCK as libc::sa_family_t;
                sa.svm_cid = libc::VMADDR_CID_ANY;
                sa.svm_port = port;
                let fd = libc::socket(
                    libc::AF_VSOCK,
                    libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                    0,
                );
                if fd < 0
                    || libc::bind(
                        fd,
                        &sa as *const _ as *const libc::sockaddr,
                        size_of::<libc::sockaddr_vm>() as u32,
                    ) < 0
                    || libc::listen(fd, 1) < 0
                {
                    let e = std::io::Error::last_os_error();
                    if fd >= 0 {
                        libc::close(fd);
                    }
                    return Err(format!("AF_VSOCK port {port}: {e}"));
                }
                fd
            }
        };
        Ok(Control {
            listener,
            conn: -1,
            buf: Vec::new(),
            path: path.map(String::from),
            connects: 0,
        })
    }

    pub fn listener(&self) -> RawFd {
        self.listener
    }

    pub fn conn(&self) -> RawFd {
        self.conn
    }

    /// Takes a waiting connection, replacing the one there was.
    pub fn accept(&mut self) {
        // SAFETY: accept4 on the listener
        let fd = unsafe {
            libc::accept4(
                self.listener,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            )
        };
        if fd < 0 {
            return;
        }
        if self.conn >= 0 {
            self.close();
            println!("VAIL2_RELAY_CONTROL replaced");
        } else {
            println!("VAIL2_RELAY_CONTROL connected");
        }
        self.conn = fd;
        self.connects += 1;
    }

    fn close(&mut self) {
        // SAFETY: the connection
        unsafe { libc::close(self.conn) };
        self.conn = -1;
        self.buf.clear();
    }

    /// The whole records that came; the connection is closed (and None returned) when the reader went.
    pub fn read(&mut self) -> Option<Vec<Rec>> {
        let gone;
        loop {
            let mut b = [0u8; 4096];
            // SAFETY: recv into b
            let n = unsafe { libc::recv(self.conn, b.as_mut_ptr() as *mut libc::c_void, b.len(), 0) };
            if n > 0 {
                self.buf.extend_from_slice(&b[..n as usize]);
                continue;
            }
            let e = std::io::Error::last_os_error().raw_os_error();
            if n < 0 && (e == Some(libc::EINTR)) {
                continue;
            }
            gone = n == 0 || e != Some(libc::EAGAIN);
            break;
        }
        let mut out = Vec::new();
        let mut at = 0;
        while self.buf.len() - at >= size_of::<vail2_control>() {
            let c: vail2_control = read(&self.buf[at..]);
            if c.type_ == VAIL2_CTRL_INPUT {
                if self.buf.len() - at < size_of::<vail2_input>() {
                    break;
                }
                let m: vail2_input = read(&self.buf[at..]);
                out.push(Rec::Input(c.surface_id, m.event));
                at += size_of::<vail2_input>();
                continue;
            }
            out.push(match c.type_ {
                VAIL2_CONTROL_ACK => Rec::Ack(c.surface_id, c.frame, c.epoch),
                VAIL2_CONTROL_STOP => Rec::Stop,
                _ => Rec::Other,
            });
            at += size_of::<vail2_control>();
        }
        self.buf.drain(..at);
        if gone {
            self.close();
            println!("VAIL2_RELAY_CONTROL closed");
            if out.is_empty() {
                return None;
            }
        }
        Some(out)
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.conn >= 0 {
            self.close();
        }
        // SAFETY: the listener, and the test endpoint's node
        unsafe {
            libc::close(self.listener);
            if let Some(Ok(c)) = self.path.as_deref().map(CString::new) {
                libc::unlink(c.as_ptr());
            }
        }
    }
}
