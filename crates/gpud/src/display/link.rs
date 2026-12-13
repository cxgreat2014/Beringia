// SPDX-License-Identifier: GPL-2.0-or-later
//! The daemon's end of the viewer link (native/include/beringia/link.h: the protocol, the pool, the lifecycle): the
//! presented frames' handoff to beringia-viewer, one socket per instance. A viewer connects (root or the daemon's own
//! uid: SO_PEERCRED), says HELLO, gets SETUP with the pool's memfd, and a FRAME doorbell per publish; the pool's
//! resident header and three slots carry the pixels (a seqlock: the slot, then the frame counter, both release
//! stores). The viewer's end is still C (tools/viewer, until the migration's step 3).
use crate::seqpacket::{self, bytes, close, send};
use beringia_wire::{
    bgr_link_bye, bgr_link_frame, bgr_link_hello, bgr_link_setup, bgr_link_shm, BGR_LINK_BYE, BGR_LINK_BYE_DENIED,
    BGR_LINK_BYE_SERVER_EXIT, BGR_LINK_BYE_VERSION, BGR_LINK_FMT_XRGB8888, BGR_LINK_FRAME, BGR_LINK_HDR,
    BGR_LINK_HELLO, BGR_LINK_MAGIC, BGR_LINK_MAX_CLIENTS, BGR_LINK_SETUP, BGR_LINK_SLOTS, BGR_LINK_STATE_READY,
    BGR_LINK_VERSION,
};
use std::ffi::CString;
use std::mem::size_of;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into t
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

/// mkdir 0700 and check that it is a real directory of `owner`'s, private.
fn private_dir(dir: &str, owner: u32) -> bool {
    let c = CString::new(dir).unwrap_or_default();
    // SAFETY: mkdir and lstat of a C string
    unsafe {
        if libc::mkdir(c.as_ptr(), 0o700) < 0 && errno() != libc::EEXIST {
            return false;
        }
        is_private_dir(&c, owner)
    }
}

/// # Safety
/// `c` is a C string.
unsafe fn is_private_dir(c: &CString, owner: u32) -> bool {
    let mut st: libc::stat = std::mem::zeroed();
    libc::lstat(c.as_ptr(), &mut st) == 0
        && st.st_mode & libc::S_IFMT == libc::S_IFDIR
        && st.st_uid == owner
        && st.st_mode & 0o077 == 0
}

/// The private directory of `owner`'s for instance `instance`'s viewer sockets: the first of /run/user/UID/beringia,
/// /run/beringia[N]/gpud-UID and /tmp/beringia-UID that is one (made when `for_bind`).
pub fn socket_dir(instance: u32, owner: u32, for_bind: bool) -> Option<String> {
    let run = if instance > 0 {
        format!("/run/beringia{instance}/gpud-{owner}")
    } else {
        format!("/run/beringia/gpud-{owner}")
    };
    let dirs = [
        format!("/run/user/{owner}/beringia"),
        run,
        format!("/tmp/beringia-{owner}"),
    ];
    dirs.into_iter().find(|d| {
        if for_bind {
            private_dir(d, owner)
        } else {
            let c = CString::new(d.as_str()).unwrap_or_default();
            // SAFETY: a C string
            unsafe { is_private_dir(&c, owner) }
        }
    })
}

/// The viewer link's socket for `instance` (BERINGIA_VIEWER_SOCK overrides): viewer.sock (viewerN.sock for instance
/// N) in [`socket_dir`].
pub fn socket_path(instance: u32, owner: u32, for_bind: bool) -> Option<String> {
    if let Ok(e) = std::env::var("BERINGIA_VIEWER_SOCK") {
        if !e.is_empty() {
            return Some(e);
        }
    }
    let dir = socket_dir(instance, owner, for_bind)?;
    Some(if instance > 0 {
        format!("{dir}/viewer{instance}.sock")
    } else {
        format!("{dir}/viewer.sock")
    })
}

#[derive(Clone, Copy)]
struct Client {
    fd: RawFd,
    ready: bool, // HELLO accepted: SETUP and doorbells go here
}

struct Pool {
    fd: RawFd,
    base: *mut u8,
    map_size: usize,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
}

pub struct LinkServer {
    listen: RawFd,
    path: String,
    owner: u32,
    clients: Vec<Client>,
    pool: Option<Pool>,
    publishes: u64,
    doorbells: u64,
    dropped: u64,
}

impl LinkServer {
    /// Binds the socket at `path` (0600); `owner` is the uid allowed to connect besides root. A socket that is there
    /// already and answers is another daemon's (an error); a stale one is replaced.
    pub fn create(path: &str, owner: u32) -> Result<LinkServer, String> {
        let listen = seqpacket::listen(path, BGR_LINK_MAX_CLIENTS)?;
        Ok(LinkServer {
            listen,
            path: path.to_string(),
            owner,
            clients: Vec::new(),
            pool: None,
            publishes: 0,
            doorbells: 0,
            dropped: 0,
        })
    }

    fn hdr(&self) -> Option<*mut bgr_link_shm> {
        self.pool.as_ref().map(|p| p.base as *mut bgr_link_shm)
    }

    fn drop_client(&mut self, i: usize) {
        close(self.clients[i].fd);
        self.clients[i].fd = -1;
    }

    fn compact(&mut self) {
        self.clients.retain(|c| c.fd >= 0);
    }

    fn send_setup(&mut self, i: usize) {
        let (Some(h), Some(p)) = (self.hdr(), self.pool.as_ref()) else {
            return;
        };
        // SAFETY: the pool's resident header, this server's mapping
        let m = unsafe {
            bgr_link_setup {
                type_: BGR_LINK_SETUP,
                version: BGR_LINK_VERSION,
                width: (*h).width,
                height: (*h).height,
                stride: (*h).stride,
                format: (*h).format,
                nslots: (*h).nslots,
                hdr_size: BGR_LINK_HDR,
                slot_size: (*h).slot_size,
                map_size: p.map_size as u64,
                frame: (*(std::ptr::addr_of_mut!((*h).frame) as *const AtomicU64)).load(Ordering::Acquire),
                seq: (*h).seq,
            }
        };
        if send(self.clients[i].fd, bytes(&m), Some(p.fd)) < 0 {
            self.drop_client(i); // it will reconnect and get a fresh SETUP
        }
    }

    fn pool_create(&mut self, width: u32, height: u32, stride: u32, format: u32) -> i32 {
        if width == 0 || height == 0 || (stride as u64) < width as u64 * 4 || format != BGR_LINK_FMT_XRGB8888 {
            return -libc::EINVAL;
        }
        let slot = (stride as usize * height as usize + 4095) & !4095;
        if slot == 0 || slot > (2usize << 30) / BGR_LINK_SLOTS as usize {
            return -libc::EINVAL; // a 2 GiB pool is not a display
        }
        let map_size = BGR_LINK_HDR as usize + BGR_LINK_SLOTS as usize * slot;
        // SAFETY: a memfd of map_size bytes, mapped shared; the header written before anyone has the fd
        unsafe {
            let fd = libc::memfd_create(c"beringia-viewer-frame".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return -errno();
            }
            if libc::ftruncate(fd, map_size as i64) < 0 {
                let e = errno();
                libc::close(fd);
                return -e;
            }
            let base = libc::mmap(
                std::ptr::null_mut(),
                map_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if base == libc::MAP_FAILED {
                let e = errno();
                libc::close(fd);
                return -e;
            }
            std::ptr::write_bytes(base as *mut u8, 0, BGR_LINK_HDR as usize);
            let h = base as *mut bgr_link_shm;
            (*h).magic = BGR_LINK_MAGIC;
            (*h).version = BGR_LINK_VERSION;
            (*h).state = BGR_LINK_STATE_READY;
            (*h).nslots = BGR_LINK_SLOTS;
            (*h).width = width;
            (*h).height = height;
            (*h).stride = stride;
            (*h).format = format;
            (*h).slot_size = slot as u64;
            for i in 0..BGR_LINK_SLOTS as usize {
                (*h).offset[i] = BGR_LINK_HDR as u64 + (i * slot) as u64;
            }
            // a fresh memfd reads as zeros: slot 0 is black, and the first publish fills slot 1
            if let Some(old) = self.pool.take() {
                libc::munmap(old.base as *mut libc::c_void, old.map_size);
                libc::close(old.fd);
            }
            self.pool = Some(Pool {
                fd,
                base: base as *mut u8,
                map_size,
                width,
                height,
                stride,
                format,
            });
        }
        for i in 0..self.clients.len() {
            if self.clients[i].fd >= 0 && self.clients[i].ready {
                self.send_setup(i);
            }
        }
        0
    }

    /// One frame into the next slot, then a FRAME doorbell to each viewer (a full viewer socket drops the doorbell,
    /// not the frame: the header has it). A geometry the pool has not got makes a new pool (and a SETUP). 0 or -errno.
    #[allow(clippy::too_many_arguments)]
    pub fn publish(
        &mut self,
        pixels: &[u8],
        width: u32,
        height: u32,
        stride: u32,
        format: u32,
        seq: u64,
        vbl: u64,
        flags: u32,
    ) -> i32 {
        let same = matches!(&self.pool, Some(p) if p.width == width && p.height == height && p.stride == stride && p.format == format);
        if !same {
            let r = self.pool_create(width, height, stride, format);
            if r < 0 {
                return r;
            }
        }
        let p = self.pool.as_ref().unwrap();
        let h = p.base as *mut bgr_link_shm;
        // SAFETY: the pool's header and slots, this server's mapping; rows within the source and the slot
        let frame = unsafe {
            let slot_word = &*(std::ptr::addr_of_mut!((*h).slot) as *const AtomicU32);
            let slot = (slot_word.load(Ordering::Relaxed) + 1) % (*h).nslots;
            let rowbytes = (stride.min((*h).stride)).min(width * 4) as usize;
            let dst = p.base.add((*h).offset[slot as usize] as usize);
            for y in 0..height as usize {
                let src = y * stride as usize;
                if src + rowbytes > pixels.len() {
                    break;
                }
                std::ptr::copy_nonoverlapping(pixels.as_ptr().add(src), dst.add(y * (*h).stride as usize), rowbytes);
            }
            // the metadata first, then the seqlock: slot (release), frame (release)
            (*h).seq = seq;
            (*h).vbl = vbl;
            (*h).flags = flags;
            (*h).publish_ns = now_ns();
            slot_word.store(slot, Ordering::Release);
            (*(std::ptr::addr_of_mut!((*h).frame) as *const AtomicU64)).fetch_add(1, Ordering::Release) + 1
        };
        self.publishes += 1;
        for i in 0..self.clients.len() {
            let c = self.clients[i];
            if c.fd < 0 || !c.ready {
                continue;
            }
            let m = bgr_link_frame {
                type_: BGR_LINK_FRAME,
                reserved: 0,
                frame,
            };
            let r = send(c.fd, bytes(&m), None);
            if r == -libc::EAGAIN {
                self.dropped += 1; // the viewer is behind: the header still has the frame
                continue;
            }
            if r < 0 {
                self.drop_client(i);
                continue;
            }
            self.doorbells += 1;
        }
        self.compact();
        // SAFETY: the header
        unsafe {
            (*(std::ptr::addr_of_mut!((*h).publishes) as *const AtomicU64)).store(self.publishes, Ordering::Relaxed)
        };
        0
    }

    pub fn stats(&self) -> String {
        let n = self.clients.iter().filter(|c| c.fd >= 0 && c.ready).count();
        format!(
            "link: {n} client{}, {} published, {} doorbells, {} dropped",
            if n == 1 { "" } else { "s" },
            self.publishes,
            self.doorbells,
            self.dropped
        )
    }

    /// The descriptors to poll: the listening socket, then each client's, in the order [`LinkServer::polled`] reads.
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

    fn hello(&mut self, i: usize) {
        let mut h = bgr_link_hello::default();
        // SAFETY: the HELLO's bytes
        let buf = unsafe {
            std::slice::from_raw_parts_mut(&mut h as *mut bgr_link_hello as *mut u8, size_of::<bgr_link_hello>())
        };
        let n = match seqpacket::recv(self.clients[i].fd, buf) {
            Err(libc::EAGAIN) => return,
            Err(_) => {
                self.drop_client(i);
                return;
            }
            Ok(n) => n,
        };
        if n == 0 {
            self.drop_client(i);
            return;
        }
        if n < size_of::<bgr_link_hello>() || h.type_ != BGR_LINK_HELLO || h.version != BGR_LINK_VERSION {
            let reason = if h.version != BGR_LINK_VERSION {
                BGR_LINK_BYE_VERSION
            } else {
                BGR_LINK_BYE_DENIED
            };
            let b = bgr_link_bye {
                type_: BGR_LINK_BYE,
                reason,
            };
            send(self.clients[i].fd, bytes(&b), None);
            self.drop_client(i);
            return;
        }
        self.clients[i].ready = true;
        if self.pool.is_some() {
            self.send_setup(i);
        }
    }

    fn accept(&mut self) {
        while let Some((fd, uid)) = seqpacket::accept(self.listen) {
            let allowed = matches!(uid, Some(u) if u == 0 || u == self.owner);
            if !allowed || self.clients.len() >= BGR_LINK_MAX_CLIENTS as usize {
                let b = bgr_link_bye {
                    type_: BGR_LINK_BYE,
                    reason: BGR_LINK_BYE_DENIED,
                };
                send(fd, bytes(&b), None);
                close(fd);
                continue;
            }
            self.clients.push(Client { fd, ready: false });
            let i = self.clients.len() - 1;
            self.hello(i); // usually already pending
            self.compact();
        }
    }

    /// After poll(2) over [`LinkServer::pollfds`]'s descriptors.
    pub fn polled(&mut self, pf: &[libc::pollfd]) {
        if pf.is_empty() {
            return;
        }
        if pf[0].revents & libc::POLLIN != 0 {
            self.accept();
        }
        let n = (pf.len() - 1).min(self.clients.len());
        for i in 0..n {
            if self.clients[i].fd < 0 || self.clients[i].fd != pf[1 + i].fd {
                continue;
            }
            let ev = pf[1 + i].revents;
            if ev & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                self.drop_client(i);
                continue;
            }
            if ev & libc::POLLIN != 0 {
                self.hello(i); // only HELLO is expected; a stranger is dropped
            }
        }
        self.compact();
    }

    /// In a forked serving process: lets go of everything (the supervisor's to unlink; this process never destroys it).
    pub fn child(&mut self) {
        for i in 0..self.clients.len() {
            self.drop_client(i);
        }
        self.clients.clear();
        if let Some(p) = self.pool.take() {
            // SAFETY: the pool's mapping and fd
            unsafe {
                libc::munmap(p.base as *mut libc::c_void, p.map_size);
                libc::close(p.fd);
            }
        }
        close(self.listen);
        self.listen = -1;
        self.path.clear();
    }
}

impl Drop for LinkServer {
    /// BYE to the viewers, socket unlinked, pool closed.
    fn drop(&mut self) {
        for c in &self.clients {
            if c.fd < 0 {
                continue;
            }
            if c.ready {
                let b = bgr_link_bye {
                    type_: BGR_LINK_BYE,
                    reason: BGR_LINK_BYE_SERVER_EXIT,
                };
                send(c.fd, bytes(&b), None);
            }
            close(c.fd);
        }
        if let Some(p) = self.pool.take() {
            // SAFETY: the pool's mapping and fd
            unsafe {
                libc::munmap(p.base as *mut libc::c_void, p.map_size);
                libc::close(p.fd);
            }
        }
        close(self.listen);
        if !self.path.is_empty() {
            seqpacket::unlink(&self.path);
        }
    }
}
