// SPDX-License-Identifier: GPL-2.0-only
//! A BeringiaFS client for tests: the kext's side of the protocol (native/include/beringia/bfs.h), moved from
//! tests/fs/bfsclient.py. Requests go out on a byte stream (a Unix socket to `beringia-fsd -l`, or tests/fs/kmod's
//! /dev/beringia-fs-guest); a reader thread matches replies to waiting callers by unique, so several threads can call
//! at once. The layouts are written out here, not taken from the daemon's definitions, so that a wrong definition
//! shows.
#![allow(dead_code)]
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const LOOKUP: u32 = 1;
pub const FORGET: u32 = 2;
pub const GETATTR: u32 = 3;
pub const SETATTR: u32 = 4;
pub const READLINK: u32 = 5;
pub const SYMLINK: u32 = 6;
pub const MKDIR: u32 = 9;
pub const UNLINK: u32 = 10;
pub const RMDIR: u32 = 11;
pub const LINK: u32 = 13;
pub const OPEN: u32 = 14;
pub const READ: u32 = 15;
pub const WRITE: u32 = 16;
pub const STATFS: u32 = 17;
pub const RELEASE: u32 = 18;
pub const FSYNC: u32 = 20;
pub const INIT: u32 = 26;
pub const OPENDIR: u32 = 27;
pub const READDIR: u32 = 28;
pub const RELEASEDIR: u32 = 29;
pub const CREATE: u32 = 35;
pub const READDIRPLUS: u32 = 44;
pub const RENAME2: u32 = 45;
pub const ATTACH: u32 = 4096;
const FATTR_MODE: u32 = 1;
const FATTR_SIZE: u32 = 8;
const FATTR_MTIME: u32 = 32;
const FATTR_FH: u32 = 64;
pub const MAX_IO: usize = 256 * 1024;
pub const O_RDONLY: u32 = 0;
pub const O_WRONLY: u32 = 1;
pub const O_RDWR: u32 = 2;
pub const O_EXCL: u32 = 0o200;
pub const O_TRUNC: u32 = 0o1000;

const IN_HDR: usize = 40; // len, opcode, unique, nodeid, uid, gid, pid, total_extlen, padding
const OUT_HDR: usize = 16; // len, error, unique
const ATTR: usize = 88; // ino size blocks atime mtime ctime (u64), atimensec mtimensec ctimensec mode nlink uid gid rdev blksize flags (u32)
const ENTRY: usize = 40; // nodeid generation entry_valid attr_valid (u64), evnsec avnsec (u32), then the attr
const DIRENT: usize = 24; // ino off (u64), namelen type (u32)

fn align(n: usize) -> usize {
    (n + 7) & !7
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// A request that failed with errno (positive).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Errno(pub i32);

#[derive(Debug, Clone, Copy)]
pub struct Attr {
    pub ino: u64,
    pub size: u64,
    pub mode: u32,
    pub nlink: u32,
}
fn attr_of(b: &[u8], o: usize) -> Attr {
    Attr {
        ino: u64_at(b, o),
        size: u64_at(b, o + 8),
        mode: u32_at(b, o + 60),
        nlink: u32_at(b, o + 64),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub nodeid: u64,
    pub attr: Attr,
}
fn entry_of(b: &[u8], o: usize) -> Entry {
    Entry {
        nodeid: u64_at(b, o),
        attr: attr_of(b, o + ENTRY),
    }
}

pub struct Attach {
    pub root: u64,
    pub flags: u32,
    pub drive: u32,
    pub linux_root: String,
}

#[derive(Clone)]
enum Io {
    Sock(Arc<UnixStream>),
    Dev(Arc<File>),
}
impl Io {
    fn read(&self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Io::Sock(s) => (&**s).read(b),
            Io::Dev(f) => (&**f).read(b),
        }
    }
    fn write_all(&self, b: &[u8]) -> std::io::Result<()> {
        match self {
            Io::Sock(s) => (&**s).write_all(b),
            Io::Dev(f) => (&**f).write_all(b),
        }
    }
}

#[derive(Default)]
struct Shared {
    replies: HashMap<u64, (i32, Vec<u8>)>,
    dead: Option<String>,
}

pub struct Client {
    io: Mutex<Option<Io>>,
    unique: Mutex<u64>,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    closing: Arc<std::sync::atomic::AtomicBool>,
    reader: libc::pthread_t,
}

impl Client {
    pub fn socket(s: UnixStream) -> Client {
        Client::new(Io::Sock(Arc::new(s)))
    }
    pub fn device(f: File) -> Client {
        Client::new(Io::Dev(Arc::new(f)))
    }
    fn new(io: Io) -> Client {
        let shared: Arc<(Mutex<Shared>, Condvar)> = Arc::default();
        let (r, sh) = (io.clone(), shared.clone());
        let closing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = closing.clone();
        wake_signal();
        let reader = std::thread::spawn(move || {
            let mut buf: Vec<u8> = Vec::new();
            let mut chunk = vec![0u8; 1 << 20];
            let why = loop {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break "closed".to_string();
                }
                let n = match r.read(&mut chunk) {
                    Ok(0) => break "the stream ended".to_string(),
                    Ok(n) => n,
                    Err(e) => break e.to_string(),
                };
                buf.extend_from_slice(&chunk[..n]);
                let mut off = 0;
                while buf.len() - off >= OUT_HDR {
                    let ln = u32_at(&buf, off) as usize;
                    if ln < OUT_HDR || buf.len() - off < align(ln) {
                        break;
                    }
                    let err = u32_at(&buf, off + 4) as i32;
                    let unique = u64_at(&buf, off + 8);
                    let payload = buf[off + OUT_HDR..off + ln].to_vec();
                    off += align(ln);
                    let (m, cv) = &*sh;
                    m.lock().unwrap().replies.insert(unique, (err, payload));
                    cv.notify_all();
                }
                buf.drain(..off);
            };
            let (m, cv) = &*sh;
            m.lock().unwrap().dead = Some(why);
            cv.notify_all();
        });
        Client {
            io: Mutex::new(Some(io)),
            unique: Mutex::new(0),
            shared,
            closing,
            reader: std::os::unix::thread::JoinHandleExt::as_pthread_t(&reader),
        }
    }

    /// End the stream. A socket is shut down, and the reader sees it end. A device is released only once no read of
    /// it is in progress, and the stand-in kext's read (tests/fs/kmod/fsguest.c, g_read) waits for as long as the ring
    /// lives: the reader is woken with a signal (its read fails with EINTR) until it has gone.
    pub fn close(&self) {
        match self.io.lock().unwrap().take() {
            Some(Io::Sock(s)) => {
                let _ = s.shutdown(Shutdown::Both);
            }
            Some(Io::Dev(_)) => {
                self.closing.store(true, std::sync::atomic::Ordering::SeqCst);
                for _ in 0..500 {
                    if self.shared.0.lock().unwrap().dead.is_some() {
                        break;
                    }
                    // SAFETY: the reader thread's own handle; it is detached, and a signal to one that has just ended
                    // is caught by the check above on the next round.
                    unsafe { libc::pthread_kill(self.reader, libc::SIGUSR1) };
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            None => {}
        }
    }

    /// Bytes as they are, for the bad-frame check.
    pub fn send_raw(&self, b: &[u8]) {
        if let Some(io) = self.io.lock().unwrap().as_ref() {
            io.write_all(b).unwrap();
        }
    }

    pub fn call(&self, opcode: u32, nodeid: u64, payload: &[u8], reply: bool) -> Result<Vec<u8>, Errno> {
        let unique = {
            let mut u = self.unique.lock().unwrap();
            *u += 1;
            let unique = *u;
            let mut msg = Vec::with_capacity(align(IN_HDR + payload.len()));
            msg.extend_from_slice(&((IN_HDR + payload.len()) as u32).to_le_bytes());
            msg.extend_from_slice(&opcode.to_le_bytes());
            msg.extend_from_slice(&unique.to_le_bytes());
            msg.extend_from_slice(&nodeid.to_le_bytes());
            msg.extend_from_slice(&[0u8; 8]); // uid, gid
            msg.extend_from_slice(&std::process::id().to_le_bytes());
            msg.extend_from_slice(&[0u8; 4]); // total_extlen, padding
            msg.extend_from_slice(payload);
            msg.resize(align(msg.len()), 0);
            let io = self.io.lock().unwrap();
            io.as_ref()
                .expect("the client was closed")
                .write_all(&msg)
                .expect("send");
            unique
        };
        if !reply {
            return Ok(Vec::new());
        }
        let (m, cv) = &*self.shared;
        let end = Instant::now() + Duration::from_secs(60);
        let mut g = m.lock().unwrap();
        loop {
            if let Some((err, data)) = g.replies.remove(&unique) {
                return if err != 0 { Err(Errno(-err)) } else { Ok(data) };
            }
            if let Some(d) = &g.dead {
                panic!("no reply to opcode {opcode}: {d}");
            }
            let now = Instant::now();
            if now >= end {
                panic!("no reply to opcode {opcode}: timeout");
            }
            g = cv.wait_timeout(g, end - now).unwrap().0;
        }
    }

    // the operations

    pub fn init(&self) -> (u32, u32, u32, u32) {
        let mut p = Vec::new();
        for v in [7u32, 31, MAX_IO as u32, 0] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        let d = self.call(INIT, 0, &p, true).expect("INIT");
        (u32_at(&d, 0), u32_at(&d, 4), u32_at(&d, 8), u32_at(&d, 12))
    }

    pub fn attach(&self, name: &str) -> Attach {
        let d = self.call(ATTACH, 0, &cstr(name), true).expect("ATTACH");
        let lr = &d[16..16 + 256];
        let end = lr.iter().position(|&c| c == 0).unwrap_or(lr.len());
        Attach {
            root: u64_at(&d, 0),
            flags: u32_at(&d, 8),
            drive: u32_at(&d, 12),
            linux_root: String::from_utf8_lossy(&lr[..end]).into_owned(),
        }
    }

    pub fn lookup(&self, dir: u64, name: &str) -> Result<Entry, Errno> {
        self.call(LOOKUP, dir, &cstr(name), true).map(|d| entry_of(&d, 0))
    }

    pub fn forget(&self, node: u64, n: u64) {
        let _ = self.call(FORGET, node, &n.to_le_bytes(), false);
    }

    pub fn getattr(&self, node: u64) -> Result<Attr, Errno> {
        self.call(GETATTR, node, &[0u8; 16], true).map(|d| attr_of(&d, 16))
    }

    pub fn setattr(&self, node: u64, size: Option<u64>, mode: Option<u32>, mtime: Option<u64>) -> Result<Attr, Errno> {
        let valid = size.map_or(0, |_| FATTR_SIZE) | mode.map_or(0, |_| FATTR_MODE) | mtime.map_or(0, |_| FATTR_MTIME);
        let mut p = Vec::new();
        p.extend_from_slice(&valid.to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes());
        for v in [0u64, size.unwrap_or(0), 0, 0, mtime.unwrap_or(0), 0] {
            p.extend_from_slice(&v.to_le_bytes()); // fh, size, lock_owner, atime, mtime, ctime
        }
        for v in [0u32, 0, 0, mode.unwrap_or(0), 0, 0, 0, 0] {
            p.extend_from_slice(&v.to_le_bytes()); // atimensec mtimensec ctimensec mode unused uid gid unused
        }
        let _ = FATTR_FH;
        self.call(SETATTR, node, &p, true).map(|d| attr_of(&d, 16))
    }

    pub fn mkdir(&self, dir: u64, name: &str) -> Result<Entry, Errno> {
        let mut p = Vec::new();
        p.extend_from_slice(&0o755u32.to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes());
        p.extend_from_slice(&cstr(name));
        self.call(MKDIR, dir, &p, true).map(|d| entry_of(&d, 0))
    }

    pub fn create(&self, dir: u64, name: &str, flags: u32) -> Result<(Entry, u64), Errno> {
        let mut p = Vec::new();
        for v in [flags, 0o644, 0, 0] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        p.extend_from_slice(&cstr(name));
        self.call(CREATE, dir, &p, true)
            .map(|d| (entry_of(&d, 0), u64_at(&d, ENTRY + ATTR)))
    }

    pub fn open(&self, node: u64, flags: u32) -> Result<u64, Errno> {
        let mut p = flags.to_le_bytes().to_vec();
        p.extend_from_slice(&0u32.to_le_bytes());
        self.call(OPEN, node, &p, true).map(|d| u64_at(&d, 0))
    }

    pub fn release_op(&self, fh: u64, op: u32) {
        let mut p = fh.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 16]);
        self.call(op, 0, &p, true).expect("RELEASE");
    }
    pub fn release(&self, fh: u64) {
        self.release_op(fh, RELEASE)
    }

    fn io_args(fh: u64, off: u64, size: u32) -> Vec<u8> {
        let mut p = fh.to_le_bytes().to_vec();
        p.extend_from_slice(&off.to_le_bytes());
        p.extend_from_slice(&size.to_le_bytes());
        p.extend_from_slice(&[0u8; 20]);
        p
    }

    pub fn read(&self, fh: u64, off: u64, size: u32) -> Result<Vec<u8>, Errno> {
        self.call(READ, 0, &Client::io_args(fh, off, size), true)
    }

    pub fn write(&self, fh: u64, off: u64, data: &[u8], node: u64) -> Result<u32, Errno> {
        let mut p = Client::io_args(fh, off, data.len() as u32);
        p.extend_from_slice(data);
        self.call(WRITE, node, &p, true).map(|d| u32_at(&d, 0))
    }

    pub fn unlink(&self, dir: u64, name: &str) -> Result<(), Errno> {
        self.call(UNLINK, dir, &cstr(name), true).map(|_| ())
    }

    pub fn rmdir(&self, dir: u64, name: &str) -> Result<(), Errno> {
        self.call(RMDIR, dir, &cstr(name), true).map(|_| ())
    }

    pub fn rename(&self, dir: u64, old: &str, newdir: u64, new: &str) -> Result<(), Errno> {
        let mut p = newdir.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 8]); // flags, padding
        p.extend_from_slice(&cstr(old));
        p.extend_from_slice(&cstr(new));
        self.call(RENAME2, dir, &p, true).map(|_| ())
    }

    pub fn link(&self, old: u64, newdir: u64, name: &str) -> Result<Entry, Errno> {
        let mut p = old.to_le_bytes().to_vec();
        p.extend_from_slice(&cstr(name));
        self.call(LINK, newdir, &p, true).map(|d| entry_of(&d, 0))
    }

    pub fn symlink(&self, dir: u64, name: &str, target: &str) -> Result<Entry, Errno> {
        let mut p = cstr(name);
        p.extend_from_slice(&cstr(target));
        self.call(SYMLINK, dir, &p, true).map(|d| entry_of(&d, 0))
    }

    pub fn readlink(&self, node: u64) -> Result<String, Errno> {
        self.call(READLINK, node, &[], true)
            .map(|d| String::from_utf8_lossy(&d).into_owned())
    }

    /// blocks bfree bavail files ffree, bsize namelen frsize
    pub fn statfs(&self, node: u64) -> Result<([u64; 5], [u32; 3]), Errno> {
        self.call(STATFS, node, &[], true).map(|d| {
            (
                [0, 8, 16, 24, 32].map(|o| u64_at(&d, o)),
                [40, 44, 48].map(|o| u32_at(&d, o)),
            )
        })
    }

    pub fn fsync(&self, fh: u64) -> Result<(), Errno> {
        let mut p = fh.to_le_bytes().to_vec();
        p.extend_from_slice(&[0u8; 8]);
        self.call(FSYNC, 0, &p, true).map(|_| ())
    }

    /// Every entry: (name, type, entry with plus); with plus, the caller owns one lookup of each entry.
    pub fn listdir(&self, dir: u64, plus: bool) -> Result<Vec<(String, u32, Option<Entry>)>, Errno> {
        let fh = self.call(OPENDIR, dir, &[0u8; 8], true).map(|d| u64_at(&d, 0))?;
        let mut out = Vec::new();
        let mut off = 0u64;
        let r = loop {
            let d = match self.call(
                if plus { READDIRPLUS } else { READDIR },
                dir,
                &Client::io_args(fh, off, 65536),
                true,
            ) {
                Ok(d) => d,
                Err(e) => break Err(e),
            };
            if d.is_empty() {
                break Ok(());
            }
            let mut p = 0;
            while p < d.len() {
                let (entry, head) = if plus {
                    (Some(entry_of(&d, p)), ENTRY + ATTR)
                } else {
                    (None, 0)
                };
                let noff = u64_at(&d, p + head + 8);
                let nl = u32_at(&d, p + head + 16) as usize;
                let typ = u32_at(&d, p + head + 20);
                let s = p + head + DIRENT;
                out.push((String::from_utf8_lossy(&d[s..s + nl]).into_owned(), typ, entry));
                p += align(head + DIRENT + nl);
                off = noff;
            }
        };
        self.release_op(fh, RELEASEDIR);
        r.map(|_| out)
    }
}

/// A client dropped ends its stream, as fstest.py's closed it: the daemon serves one stream at a time, and the reader
/// thread's handle would keep this one open.
/// SIGUSR1 interrupts a read (no SA_RESTART) and does nothing else: how a device client's close wakes its reader.
fn wake_signal() {
    extern "C" fn nothing(_: libc::c_int) {}
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: a handler that does nothing, installed once; sa_mask empty, no SA_RESTART.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = nothing as *const () as usize;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(libc::SIGUSR1, &sa, std::ptr::null_mut());
        }
    });
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

/// `r` must fail with one of `codes` (any errno when empty); the one it gave.
#[track_caller]
pub fn expect_errno<T: std::fmt::Debug>(r: Result<T, Errno>, codes: &[i32]) -> i32 {
    match r {
        Err(Errno(e)) if codes.is_empty() || codes.contains(&e) => e,
        Err(Errno(e)) => panic!("expected one of {codes:?}, got {e}"),
        Ok(v) => panic!("expected an error, got success: {v:?}"),
    }
}
