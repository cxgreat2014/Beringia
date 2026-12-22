// SPDX-License-Identifier: GPL-2.0-only
//! The player's socket (AF_VSOCK from the desktop window, or a Unix socket in the tests). One player at a time: a new
//! connection replaces the old one. A connection starts with struct beringia_audio_hello, then the frames as they
//! come. The socket is never waited on; what it does not take waits in the backlog, and a frame it took only part of
//! is finished before anything else, so that the stream stays whole frames.
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use beringia_abi::{
    beringia_audio_hello, BERINGIA_AUDIO_CHANNELS, BERINGIA_AUDIO_FRAME_BYTES, BERINGIA_AUDIO_HELLO_VERSION,
    BERINGIA_AUDIO_RATE,
};

use crate::say;

const FRAME: usize = BERINGIA_AUDIO_FRAME_BYTES as usize;

/// The hello as it goes on the wire (little-endian, the ABI's layout).
pub fn hello() -> [u8; 16] {
    const _: () = assert!(std::mem::size_of::<beringia_audio_hello>() == 16);
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(b"BRAU");
    b[4..6].copy_from_slice(&(BERINGIA_AUDIO_HELLO_VERSION as u16).to_le_bytes());
    b[6..8].copy_from_slice(&(BERINGIA_AUDIO_CHANNELS as u16).to_le_bytes());
    b[8..12].copy_from_slice(&BERINGIA_AUDIO_RATE.to_le_bytes());
    b[12..16].copy_from_slice(&BERINGIA_AUDIO_FRAME_BYTES.to_le_bytes());
    b
}

pub struct Out {
    listen: OwnedFd,
    client: Option<OwnedFd>,
    carry: [u8; FRAME],
    carry_len: usize,
}

fn send(fd: RawFd, b: &[u8]) -> io::Result<usize> {
    // SAFETY: a valid descriptor and buffer
    let n = unsafe { libc::send(fd, b.as_ptr().cast(), b.len(), libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn last<T>(r: libc::c_int, what: T) -> io::Result<T> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(what)
    }
}

impl Out {
    /// Listening on AF_VSOCK `port` (any CID).
    pub fn vsock(port: u32) -> io::Result<Out> {
        // SAFETY: plain socket calls on a descriptor we own; the address is a valid sockaddr_vm
        unsafe {
            let fd = libc::socket(
                libc::AF_VSOCK,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            );
            let fd = last(fd, fd)?;
            let fd = OwnedFd::from_raw_fd(fd);
            let mut a: libc::sockaddr_vm = std::mem::zeroed();
            a.svm_family = libc::AF_VSOCK as libc::sa_family_t;
            a.svm_cid = libc::VMADDR_CID_ANY;
            a.svm_port = port;
            let r = libc::bind(
                fd.as_raw_fd(),
                (&a as *const libc::sockaddr_vm).cast(),
                std::mem::size_of_val(&a) as u32,
            );
            last(r, ())?;
            last(libc::listen(fd.as_raw_fd(), 2), ())?;
            Ok(Out::on(fd))
        }
    }

    /// Listening on the Unix socket `path` (a stale one is removed first).
    pub fn unix(path: &std::path::Path) -> io::Result<Out> {
        let _ = std::fs::remove_file(path);
        let l = std::os::unix::net::UnixListener::bind(path)?;
        l.set_nonblocking(true)?;
        // UnixListener's backlog is 128; the C daemon's was 2 (one player at a time either way)
        Ok(Out::on(OwnedFd::from(l)))
    }

    fn on(listen: OwnedFd) -> Out {
        Out {
            listen,
            client: None,
            carry: [0; FRAME],
            carry_len: 0,
        }
    }

    pub fn listen_fd(&self) -> RawFd {
        self.listen.as_raw_fd()
    }

    pub fn client_fd(&self) -> Option<RawFd> {
        self.client.as_ref().map(|c| c.as_raw_fd())
    }

    pub fn drop_client(&mut self, why: &str) {
        if self.client.take().is_some() {
            say(&format!("player: {why}"));
            self.carry_len = 0;
        }
    }

    /// Take waiting connections (each replaces the one there was) and greet them; whether a player is connected.
    pub fn accept_new(&mut self) -> bool {
        let h = hello();
        loop {
            // SAFETY: accept on our listening socket, no address wanted
            let fd = unsafe {
                libc::accept4(
                    self.listen.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                )
            };
            if fd < 0 {
                break;
            }
            // SAFETY: accept4 gave us this descriptor
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            self.drop_client("replaced by a new connection");
            // a fresh socket's buffer always takes 16 bytes
            if send(fd.as_raw_fd(), &h).ok() != Some(h.len()) {
                continue;
            }
            self.client = Some(fd);
            say("player: connected");
        }
        self.client.is_some()
    }

    /// Send what the socket takes now: Some(bytes of `buf` consumed: whole frames, a split one finished from carry),
    /// or None after the connection broke (the player is dropped).
    pub fn play(&mut self, buf: &[u8]) -> Option<usize> {
        let fd = self.client_fd()?;
        let r: io::Result<usize> = (|| {
            while self.carry_len > 0 {
                let w = send(fd, &self.carry[FRAME - self.carry_len..])?;
                self.carry_len -= w;
            }
            let w = send(fd, buf)?;
            if w % FRAME == 0 {
                return Ok(w);
            }
            // finish that frame from carry, so that the stream stays whole frames
            let start = w - w % FRAME;
            self.carry_len = FRAME - w % FRAME;
            self.carry[FRAME - self.carry_len..].copy_from_slice(&buf[start + FRAME - self.carry_len..start + FRAME]);
            Ok(start + FRAME)
        })();
        match r {
            Ok(n) => Some(n),
            Err(e) if matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EINTR)) => Some(0),
            Err(e) => {
                self.drop_client(&os_text(&e));
                None
            }
        }
    }
}

/// Microphone input socket (AF_VSOCK or Unix): one capture client at a time.
/// Linux -> client: 1-byte state updates (`1` = capture active, `0` = stopped).
/// Client -> Linux: raw 48 kHz stereo f32le PCM frames (8 bytes/frame).
pub struct MicIn {
    listen: OwnedFd,
    client: Option<OwnedFd>,
    active: bool,
    carry: [u8; FRAME],
    carry_len: usize,
}

impl MicIn {
    pub fn vsock(port: u32) -> io::Result<MicIn> {
        // SAFETY: plain socket calls on a descriptor we own; the address is a valid sockaddr_vm
        unsafe {
            let fd = libc::socket(
                libc::AF_VSOCK,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            );
            let fd = last(fd, fd)?;
            let fd = OwnedFd::from_raw_fd(fd);
            let mut a: libc::sockaddr_vm = std::mem::zeroed();
            a.svm_family = libc::AF_VSOCK as libc::sa_family_t;
            a.svm_cid = libc::VMADDR_CID_ANY;
            a.svm_port = port;
            let r = libc::bind(
                fd.as_raw_fd(),
                (&a as *const libc::sockaddr_vm).cast(),
                std::mem::size_of_val(&a) as u32,
            );
            last(r, ())?;
            last(libc::listen(fd.as_raw_fd(), 2), ())?;
            Ok(MicIn::on(fd))
        }
    }

    pub fn unix(path: &std::path::Path) -> io::Result<MicIn> {
        let _ = std::fs::remove_file(path);
        let l = std::os::unix::net::UnixListener::bind(path)?;
        l.set_nonblocking(true)?;
        Ok(MicIn::on(OwnedFd::from(l)))
    }

    fn on(listen: OwnedFd) -> MicIn {
        MicIn {
            listen,
            client: None,
            active: false,
            carry: [0; FRAME],
            carry_len: 0,
        }
    }

    pub fn listen_fd(&self) -> RawFd {
        self.listen.as_raw_fd()
    }

    pub fn client_fd(&self) -> Option<RawFd> {
        self.client.as_ref().map(|c| c.as_raw_fd())
    }

    pub fn drop_client(&mut self, why: &str) {
        if self.client.take().is_some() {
            say(&format!("mic: {why}"));
            self.carry_len = 0;
        }
    }

    fn send_state(&mut self) {
        let Some(fd) = self.client_fd() else { return };
        let b = [u8::from(self.active)];
        if let Err(e) = send(fd, &b) {
            if !matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EINTR)) {
                self.drop_client(&os_text(&e));
            }
        }
    }

    pub fn set_active(&mut self, active: bool) {
        if self.active != active {
            self.active = active;
            self.send_state();
        }
    }

    pub fn accept_new(&mut self) -> bool {
        loop {
            // SAFETY: accept on our listening socket, no address wanted
            let fd = unsafe {
                libc::accept4(
                    self.listen.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                )
            };
            if fd < 0 {
                break;
            }
            // SAFETY: accept4 gave us this descriptor
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            self.drop_client("replaced by a new connection");
            self.client = Some(fd);
            say("mic: connected");
            self.send_state();
        }
        self.client.is_some()
    }

    /// Reads available PCM bytes from the mic client into `out` as whole frames; drops the client on EOF/error.
    pub fn recv_frames(&mut self, out: &mut Vec<u8>) {
        out.clear();
        let Some(fd) = self.client_fd() else { return };
        let mut tmp = [0u8; 16 * 1024];
        loop {
            // SAFETY: valid descriptor and writable buffer
            let n = unsafe { libc::recv(fd, tmp.as_mut_ptr().cast(), tmp.len(), libc::MSG_DONTWAIT) };
            if n == 0 {
                self.drop_client("disconnected");
                break;
            }
            if n < 0 {
                let e = io::Error::last_os_error();
                if !matches!(e.raw_os_error(), Some(libc::EAGAIN) | Some(libc::EINTR)) {
                    self.drop_client(&os_text(&e));
                }
                break;
            }
            let mut slice = &tmp[..n as usize];
            if self.carry_len > 0 {
                let need = FRAME - self.carry_len;
                let take = need.min(slice.len());
                self.carry[self.carry_len..self.carry_len + take].copy_from_slice(&slice[..take]);
                self.carry_len += take;
                slice = &slice[take..];
                if self.carry_len == FRAME {
                    out.extend_from_slice(&self.carry);
                    self.carry_len = 0;
                }
            }
            let whole = slice.len() - slice.len() % FRAME;
            out.extend_from_slice(&slice[..whole]);
            let rem = slice.len() - whole;
            if rem > 0 {
                self.carry[..rem].copy_from_slice(&slice[whole..]);
                self.carry_len = rem;
            }
            if out.len() >= 32 * 1024 {
                break;
            }
        }
    }
}

/// strerror's text, as the C daemon logged it ("Broken pipe", not Rust's "Broken pipe (os error 32)").
pub fn os_text(e: &io::Error) -> String {
    match e.raw_os_error() {
        // SAFETY: strerror returns a static, NUL-terminated string
        Some(n) => unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)) }
            .to_string_lossy()
            .into_owned(),
        None => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    #[test]
    fn the_hello_is_the_abis() {
        let h = hello();
        assert_eq!(&h[0..4], b"BRAU");
        assert_eq!(u16::from_le_bytes([h[4], h[5]]), 1);
        assert_eq!(u16::from_le_bytes([h[6], h[7]]), 2);
        assert_eq!(u32::from_le_bytes(h[8..12].try_into().unwrap()), 48000);
        assert_eq!(u32::from_le_bytes(h[12..16].try_into().unwrap()), 8);
    }

    #[test]
    fn a_split_frame_is_finished_before_anything_else() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut o = Out::on(OwnedFd::from(UnixStream::pair().unwrap().0));
        a.set_nonblocking(true).unwrap();
        // a small send buffer, then fill it until a send stops part way through a frame
        let n: libc::c_int = 4096;
        // SAFETY: a valid socket and an int option
        unsafe {
            libc::setsockopt(
                a.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&n as *const libc::c_int).cast(),
                4,
            )
        };
        o.client = Some(OwnedFd::from(a));
        let frames: Vec<u8> = (0u32..100_000)
            .flat_map(|i| [i.to_le_bytes(), [7; 4]].concat())
            .collect();
        let mut sent = 0;
        while sent < frames.len() {
            let k = o.play(&frames[sent..]).unwrap();
            assert_eq!(k % FRAME, 0, "the caller is always told whole frames");
            if k == 0 {
                break;
            }
            sent += k;
        }
        // read what arrived, let the carry go, and read again: still whole frames, in order
        b.set_nonblocking(true).unwrap();
        let mut got = Vec::new();
        let mut buf = vec![0u8; 1 << 16];
        for _ in 0..4 {
            while let Ok(k) = b.read(&mut buf) {
                if k == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..k]);
            }
            let _ = o.play(&[]);
        }
        assert_eq!(got.len(), sent);
        assert!(got == frames[..sent]);
    }

    #[test]
    fn mic_in_sends_state_and_reassembles_whole_frames() {
        use std::io::Write;
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut m = MicIn::on(OwnedFd::from(UnixStream::pair().unwrap().0));
        a.set_nonblocking(true).unwrap();
        m.client = Some(OwnedFd::from(a));
        m.set_active(true);
        let mut st = [0u8; 1];
        b.read_exact(&mut st).unwrap();
        assert_eq!(st[0], 1);
        b.write_all(&[1, 2, 3]).unwrap();
        let mut out = Vec::new();
        m.recv_frames(&mut out);
        assert!(out.is_empty());
        b.write_all(&[4, 5, 6, 7, 8, 9, 10]).unwrap();
        m.recv_frames(&mut out);
        assert_eq!(out, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        m.set_active(false);
        b.read_exact(&mut st).unwrap();
        assert_eq!(st[0], 0);
    }
}
