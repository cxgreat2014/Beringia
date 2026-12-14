// SPDX-License-Identifier: GPL-2.0-only
//! The operations: one function per opcode, named after tools/fs/beringia-fsd.c's op_* (semantics kept one for one).
//! Arguments are checked against the message's length before use; errors are positive errno values here and go out
//! negative in the reply's header (FUSE).
use std::ffi::CString;
use std::mem::size_of;
use std::os::fd::{AsRawFd, OwnedFd};

use beringia_abi::*;

use crate::confine::{openat2, take_name};
use crate::drives::{fstat, Drive};
use crate::handles::{self, Ent, Handle};
use crate::log::{errno, log, strerror};
use crate::nodes::{self, join, Info};

const VALID_SECS: u64 = 1; // names and attributes may be cached this long (ADR 0010)
const MAX_IO: usize = BFS_MAX_IO as usize;
const PATH_MAX: usize = libc::PATH_MAX as usize;

pub struct State {
    pub drives: Vec<Drive>,
    pub nodes: &'static nodes::Table,
    pub handles: handles::Table,
    pub verbose: bool,
}

/// The room for bfs_out_header at the front of a reply's buffer: the header is written in place, the reply sent
/// whole without a copy.
pub const OUT_HDR: usize = size_of::<bfs_out_header>();

pub struct Reply {
    /// OUT_HDR bytes for the header, then the payload; one buffer per worker, reused (a READ's 256 KiB allocated anew
    /// each time is an mmap and its page faults every time)
    pub buf: Vec<u8>,
    /// negative errno, 0 when it worked
    pub error: i32,
    /// FORGET: no reply
    pub none: bool,
}

impl Reply {
    pub fn new() -> Reply {
        Reply {
            buf: vec![0; OUT_HDR],
            error: 0,
            none: false,
        }
    }

    /// For the next request.
    pub fn reset(&mut self) {
        self.buf.truncate(OUT_HDR);
        self.error = 0;
        self.none = false;
    }
}

impl Default for Reply {
    fn default() -> Self {
        Reply::new()
    }
}

type R = Result<(), i32>;

/// A request's structure read from its bytes (they are plain data of the ABI).
fn get<T: Copy>(p: &[u8]) -> Option<T> {
    // SAFETY: T is one of the ABI's plain-data structures and p holds at least its size
    (p.len() >= size_of::<T>()).then(|| unsafe { std::ptr::read_unaligned(p.as_ptr().cast::<T>()) })
}

/// A reply's structure as bytes.
fn put<T: Copy>(out: &mut Vec<u8>, v: &T) {
    // SAFETY: T is one of the ABI's plain-data structures, read as its bytes
    out.extend_from_slice(unsafe { std::slice::from_raw_parts((v as *const T).cast::<u8>(), size_of::<T>()) });
}

fn zeroed<T: Copy>() -> T {
    // SAFETY: the ABI's structures are plain data, for which all-zero is valid
    unsafe { std::mem::zeroed() }
}

fn align(n: usize) -> usize {
    (n + 7) & !7
}

fn cstr(b: &[u8]) -> Result<CString, i32> {
    CString::new(b).map_err(|_| libc::EINVAL)
}

fn ok_or_errno(r: libc::c_int) -> R {
    if r != 0 {
        Err(errno())
    } else {
        Ok(())
    }
}

fn is(typ: u32, kind: u32) -> bool {
    typ & libc::S_IFMT == kind
}

fn fill_attr(st: &libc::stat) -> bfs_attr {
    let mut a: bfs_attr = zeroed();
    a.ino = st.st_ino;
    a.size = st.st_size as u64;
    a.blocks = st.st_blocks as u64;
    a.atime = st.st_atime as u64;
    a.mtime = st.st_mtime as u64;
    a.ctime = st.st_ctime as u64;
    a.atimensec = st.st_atime_nsec as u32;
    a.mtimensec = st.st_mtime_nsec as u32;
    a.ctimensec = st.st_ctime_nsec as u32;
    a.mode = st.st_mode;
    a.nlink = st.st_nlink as u32;
    a.uid = st.st_uid;
    a.gid = st.st_gid;
    a.rdev = st.st_rdev as u32;
    a.blksize = st.st_blksize as u32;
    a
}

fn fill_entry(id: u64, st: &libc::stat) -> bfs_entry_out {
    let mut e: bfs_entry_out = zeroed();
    e.nodeid = id;
    e.entry_valid = VALID_SECS;
    e.attr_valid = VALID_SECS;
    e.attr = fill_attr(st);
    e
}

impl State {
    fn readonly(&self, n: &Info) -> bool {
        self.drives[n.drive].ro
    }

    /// A path of the drive opened from its root, confined.
    fn open_path(&self, drive: usize, path: &[u8], flags: i32, mode: u32) -> Result<OwnedFd, i32> {
        openat2(
            self.drives[drive].root.as_raw_fd(),
            if path.is_empty() { b"." } else { path },
            flags,
            mode,
        )
    }

    /// The node opened (O_PATH | O_NOFOLLOW: a link is the link itself; other flags: a link fails with ELOOP).
    fn node_open(&self, n: &Info, flags: i32) -> Result<OwnedFd, i32> {
        let p = self.nodes.path(n.id).ok_or(libc::ENOENT)?; // its name went (unlinked, or renamed over)
        self.open_path(n.drive, &p, flags, 0)
    }

    fn dir_open(&self, dir: &Info) -> Result<OwnedFd, i32> {
        if !is(dir.typ, libc::S_IFDIR) {
            return Err(libc::ENOTDIR);
        }
        self.node_open(dir, libc::O_PATH | libc::O_DIRECTORY)
    }

    /// The node's parent directory opened, and its last name, for the *at() calls that must not follow it.
    fn parent_open(&self, n: &Info) -> Result<(OwnedFd, Vec<u8>), i32> {
        let p = self.nodes.path(n.id).ok_or(libc::ENOENT)?;
        let (dir, base) = match p.iter().rposition(|&c| c == b'/') {
            Some(i) => (&p[..i], &p[i + 1..]),
            None => (&b""[..], &p[..]),
        };
        Ok((
            self.open_path(n.drive, dir, libc::O_PATH | libc::O_DIRECTORY, 0)?,
            base.to_vec(),
        ))
    }

    fn node_stat(&self, n: &Info) -> Result<libc::stat, i32> {
        let fd = self.node_open(n, libc::O_PATH | libc::O_NOFOLLOW)?;
        fstat(fd.as_raw_fd())
    }

    /// Look `name` up in the directory node: a new lookup of its node, its stat.
    fn lookup_at(&self, dir: &Info, name: &[u8]) -> Result<(u64, libc::stat), i32> {
        if !is(dir.typ, libc::S_IFDIR) {
            return Err(libc::ENOTDIR);
        }
        let dp = self.nodes.path(dir.id).ok_or(libc::ENOENT)?;
        let full = join(&dp, name).ok_or(libc::ENAMETOOLONG)?;
        let fd = self.open_path(dir.drive, &full, libc::O_PATH | libc::O_NOFOLLOW, 0)?;
        let st = fstat(fd.as_raw_fd())?;
        Ok((self.nodes.add(dir.drive, full, st.st_dev, st.st_ino, st.st_mode), st))
    }

    fn reply_entry(&self, r: &mut Reply, dir: &Info, name: &[u8]) -> R {
        let (id, st) = self.lookup_at(dir, name)?;
        put(&mut r.buf, &fill_entry(id, &st));
        Ok(())
    }

    fn new_handle(&self, r: &mut Reply, h: Handle) -> R {
        let mut o: bfs_open_out = zeroed();
        o.fh = self.handles.add(h);
        put(&mut r.buf, &o);
        Ok(())
    }

    fn op_attach(&self, r: &mut Reply, p: &[u8]) -> R {
        let z = p.iter().position(|&c| c == 0).ok_or(libc::EINVAL)?;
        let name = &p[..z];
        for (i, d) in self.drives.iter().enumerate() {
            if !d.name.as_bytes().eq_ignore_ascii_case(name) {
                continue;
            }
            let st = fstat(d.root.as_raw_fd())?;
            let mut o: bfs_attach_out = zeroed();
            o.root = 1 + i as u64;
            o.flags = if d.ro { BFS_ATTACH_READONLY } else { 0 };
            o.drive = i as u32;
            for (k, &c) in d.path.as_bytes().iter().take(o.linux_root.len() - 1).enumerate() {
                o.linux_root[k] = c as libc::c_char;
            }
            o.attr = fill_attr(&st);
            put(&mut r.buf, &o);
            log(&format!("attach {} (node {})", d.name, o.root));
            return Ok(());
        }
        Err(libc::ENOENT)
    }

    /// GETATTR: from an open handle when the client names one (an unlinked file that is still open), else by path.
    fn op_getattr(&self, r: &mut Reply, n: &Info, inp: Option<bfs_getattr_in>) -> R {
        let h = inp
            .filter(|i| i.getattr_flags & 1 != 0)
            .and_then(|i| self.handles.get(i.fh));
        let st = match h.as_ref().and_then(|h| h.fd.as_ref()) {
            Some(fd) => fstat(fd.as_raw_fd())?,
            None => self.node_stat(n)?,
        };
        let mut o: bfs_attr_out = zeroed();
        o.attr_valid = VALID_SECS;
        o.attr = fill_attr(&st);
        put(&mut r.buf, &o);
        Ok(())
    }

    fn op_setattr(&self, r: &mut Reply, n: &Info, inp: &bfs_setattr_in) -> R {
        let times = BFS_FATTR_ATIME | BFS_FATTR_MTIME | BFS_FATTR_ATIME_NOW | BFS_FATTR_MTIME_NOW;
        if self.readonly(n) && inp.valid & (BFS_FATTR_MODE | BFS_FATTR_SIZE | times) != 0 {
            return Err(libc::EROFS);
        }
        if inp.valid & BFS_FATTR_SIZE != 0 {
            let h = if inp.valid & BFS_FATTR_FH != 0 {
                self.handles.get(inp.fh)
            } else {
                None
            };
            // SAFETY (both): ftruncate on a descriptor we hold
            match h.as_ref().and_then(|h| h.fd.as_ref()) {
                Some(fd) => ok_or_errno(unsafe { libc::ftruncate(fd.as_raw_fd(), inp.size as libc::off_t) })?,
                None => {
                    let fd = self.node_open(n, libc::O_WRONLY)?;
                    ok_or_errno(unsafe { libc::ftruncate(fd.as_raw_fd(), inp.size as libc::off_t) })?;
                }
            }
        }
        if inp.valid & (BFS_FATTR_MODE | times) != 0 && !is(n.typ, libc::S_IFLNK) {
            // the confined O_PATH descriptor, named through /proc/self/fd: the very object, nothing else
            let fd = self.node_open(n, libc::O_PATH | libc::O_NOFOLLOW)?;
            let path = cstr(format!("/proc/self/fd/{}", fd.as_raw_fd()).as_bytes())?;
            // SAFETY: chmod of a valid path
            if inp.valid & BFS_FATTR_MODE != 0 && unsafe { libc::chmod(path.as_ptr(), inp.mode & 0o7777) } != 0 {
                let e = errno();
                if e != libc::EPERM {
                    return Err(e); // drvfs keeps no mode without its metadata option: EPERM is not an error
                }
            }
            if inp.valid & times != 0 {
                let omit = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: libc::UTIME_OMIT,
                };
                let mut ts = [omit, omit];
                if inp.valid & BFS_FATTR_ATIME_NOW != 0 {
                    ts[0].tv_nsec = libc::UTIME_NOW;
                } else if inp.valid & BFS_FATTR_ATIME != 0 {
                    ts[0] = libc::timespec {
                        tv_sec: inp.atime as libc::time_t,
                        tv_nsec: inp.atimensec as i64,
                    };
                }
                if inp.valid & BFS_FATTR_MTIME_NOW != 0 {
                    ts[1].tv_nsec = libc::UTIME_NOW;
                } else if inp.valid & BFS_FATTR_MTIME != 0 {
                    ts[1] = libc::timespec {
                        tv_sec: inp.mtime as libc::time_t,
                        tv_nsec: inp.mtimensec as i64,
                    };
                }
                // SAFETY: utimensat of a valid path with two timespecs
                ok_or_errno(unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), ts.as_ptr(), 0) })?;
            }
        }
        // uid and gid: macOS shows every file as the mounting user's (MNT_IGNORE_OWNERSHIP); nothing to change here
        self.op_getattr(r, n, None)
    }

    fn op_readlink(&self, r: &mut Reply, n: &Info) -> R {
        if !is(n.typ, libc::S_IFLNK) {
            return Err(libc::EINVAL);
        }
        let fd = self.node_open(n, libc::O_PATH | libc::O_NOFOLLOW)?;
        let mut buf = vec![0u8; PATH_MAX];
        // SAFETY: readlinkat of our O_PATH descriptor into our buffer
        let len = unsafe { libc::readlinkat(fd.as_raw_fd(), c"".as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if len < 0 {
            return Err(errno());
        }
        r.buf.extend_from_slice(&buf[..len as usize]);
        Ok(())
    }

    fn op_mkdir(&self, r: &mut Reply, dir: &Info, p: &[u8]) -> R {
        let inp: bfs_mkdir_in = get(p).ok_or(libc::EINVAL)?;
        let name = take_name(&p[size_of::<bfs_mkdir_in>()..]).ok_or(libc::EINVAL)?;
        if self.readonly(dir) {
            return Err(libc::EROFS);
        }
        let fd = self.dir_open(dir)?;
        let c = cstr(name)?;
        // SAFETY: mkdirat on our directory descriptor
        ok_or_errno(unsafe { libc::mkdirat(fd.as_raw_fd(), c.as_ptr(), inp.mode & !inp.umask & 0o7777) })?;
        self.reply_entry(r, dir, name)
    }

    fn op_symlink(&self, r: &mut Reply, dir: &Info, p: &[u8]) -> R {
        let name = take_name(p).ok_or(libc::EINVAL)?;
        let rest = &p[name.len() + 1..];
        let z = rest.iter().position(|&c| c == 0).ok_or(libc::EINVAL)?;
        let target = &rest[..z];
        if target.is_empty() || target.len() >= PATH_MAX {
            return Err(libc::EINVAL);
        }
        if self.readonly(dir) {
            return Err(libc::EROFS);
        }
        let fd = self.dir_open(dir)?;
        let (t, c) = (cstr(target)?, cstr(name)?);
        // SAFETY: symlinkat on our directory descriptor
        ok_or_errno(unsafe { libc::symlinkat(t.as_ptr(), fd.as_raw_fd(), c.as_ptr()) })?;
        self.reply_entry(r, dir, name)
    }

    fn op_remove(&self, dir: &Info, p: &[u8], flags: i32) -> R {
        let name = take_name(p).ok_or(libc::EINVAL)?;
        if self.readonly(dir) {
            return Err(libc::EROFS);
        }
        let fd = self.dir_open(dir)?;
        let c = cstr(name)?;
        // SAFETY: unlinkat on our directory descriptor
        ok_or_errno(unsafe { libc::unlinkat(fd.as_raw_fd(), c.as_ptr(), flags) })?;
        if let Some(full) = self.nodes.path(dir.id).and_then(|dp| join(&dp, name)) {
            self.nodes.removed(dir.drive, &full);
        }
        Ok(())
    }

    fn op_rename(&self, dir: &Info, newdir: u64, flags: u32, p: &[u8]) -> R {
        let from = take_name(p).ok_or(libc::EINVAL)?;
        let to = take_name(&p[from.len() + 1..]).ok_or(libc::EINVAL)?;
        if flags & !(BFS_RENAME_NOREPLACE | BFS_RENAME_EXCHANGE) != 0 {
            return Err(libc::EINVAL);
        }
        if self.readonly(dir) {
            return Err(libc::EROFS);
        }
        let nd = self.nodes.get(newdir).ok_or(libc::ENOENT)?;
        let r = (|| {
            if nd.drive != dir.drive {
                return Err(libc::EXDEV);
            }
            let ofd = self.dir_open(dir)?;
            let nfd = self.dir_open(&nd)?;
            let (op, np) = (self.nodes.path(dir.id), self.nodes.path(nd.id));
            let (Some(op), Some(np)) = (op, np) else {
                return Err(libc::ENOENT);
            };
            let (Some(fp), Some(tp)) = (join(&op, from), join(&np, to)) else {
                return Err(libc::ENOENT);
            };
            let (f, t) = (cstr(from)?, cstr(to)?);
            // SAFETY: renameat / renameat2 on our directory descriptors
            let rc = unsafe {
                if flags == 0 {
                    libc::renameat(ofd.as_raw_fd(), f.as_ptr(), nfd.as_raw_fd(), t.as_ptr())
                } else {
                    libc::syscall(
                        libc::SYS_renameat2,
                        ofd.as_raw_fd(),
                        f.as_ptr(),
                        nfd.as_raw_fd(),
                        t.as_ptr(),
                        flags,
                    ) as libc::c_int
                }
            };
            ok_or_errno(rc)?;
            self.nodes.renamed(dir.drive, &fp, &tp);
            Ok(())
        })();
        self.nodes.put(nd.id);
        r
    }

    fn op_link(&self, r: &mut Reply, dir: &Info, p: &[u8]) -> R {
        let inp: bfs_link_in = get(p).ok_or(libc::EINVAL)?;
        let name = take_name(&p[size_of::<bfs_link_in>()..]).ok_or(libc::EINVAL)?;
        if self.readonly(dir) {
            return Err(libc::EROFS);
        }
        let old = self.nodes.get(inp.oldnodeid).ok_or(libc::ENOENT)?;
        let res = (|| {
            if old.drive != dir.drive {
                return Err(libc::EXDEV);
            }
            if is(old.typ, libc::S_IFDIR) || old.root {
                return Err(libc::EPERM);
            }
            let (ofd, base) = self.parent_open(&old)?;
            let dfd = self.dir_open(dir)?;
            let (b, c) = (cstr(&base)?, cstr(name)?);
            // SAFETY: linkat on our directory descriptors; 0: a link's last name is not followed
            ok_or_errno(unsafe { libc::linkat(ofd.as_raw_fd(), b.as_ptr(), dfd.as_raw_fd(), c.as_ptr(), 0) })
        })();
        self.nodes.put(old.id);
        res?;
        self.reply_entry(r, dir, name)
    }

    fn op_open(&self, r: &mut Reply, n: &Info, inp: &bfs_open_in) -> R {
        let flags = open_flags(inp.flags);
        if !is(n.typ, libc::S_IFREG) {
            return Err(if is(n.typ, libc::S_IFDIR) {
                libc::EISDIR
            } else {
                libc::EINVAL
            });
        }
        if self.readonly(n) && (flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_TRUNC != 0) {
            return Err(libc::EROFS);
        }
        let fd = self.node_open(n, flags)?;
        let st = fstat(fd.as_raw_fd())?; // drvfs: Windows is deleting it
        if !is(st.st_mode, libc::S_IFREG) {
            return Err(libc::EINVAL);
        }
        self.new_handle(
            r,
            Handle {
                fd: Some(fd),
                drive: n.drive,
                dir: None,
                ents: Vec::new(),
                nodes: self.nodes,
            },
        )
    }

    fn op_create(&self, r: &mut Reply, dir: &Info, p: &[u8]) -> R {
        let inp: bfs_create_in = get(p).ok_or(libc::EINVAL)?;
        let name = take_name(&p[size_of::<bfs_create_in>()..]).ok_or(libc::EINVAL)?;
        if self.readonly(dir) {
            return Err(libc::EROFS);
        }
        let dfd = self.dir_open(dir)?;
        let flags = open_flags(inp.flags) | (inp.flags as i32 & libc::O_EXCL) | libc::O_CREAT | libc::O_NOFOLLOW;
        let fd = openat2(dfd.as_raw_fd(), name, flags, inp.mode & !inp.umask & 0o7777)?;
        drop(dfd);
        let st = fstat(fd.as_raw_fd())?;
        let full = self
            .nodes
            .path(dir.id)
            .and_then(|dp| join(&dp, name))
            .ok_or(libc::ENOENT)?;
        let id = self.nodes.add(dir.drive, full, st.st_dev, st.st_ino, st.st_mode);
        put(&mut r.buf, &fill_entry(id, &st));
        self.new_handle(
            r,
            Handle {
                fd: Some(fd),
                drive: dir.drive,
                dir: None,
                ents: Vec::new(),
                nodes: self.nodes,
            },
        )
    }

    fn op_opendir(&self, r: &mut Reply, n: &Info) -> R {
        if !is(n.typ, libc::S_IFDIR) {
            return Err(libc::ENOTDIR);
        }
        let fd = self.node_open(n, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let mut ents = Vec::new();
        // SAFETY: fdopendir takes the descriptor; readdir64 until NULL; closedir closes it
        unsafe {
            use std::os::fd::IntoRawFd;
            let raw = fd.into_raw_fd();
            let d = libc::fdopendir(raw);
            if d.is_null() {
                let e = errno();
                libc::close(raw);
                return Err(e);
            }
            loop {
                let de = libc::readdir64(d);
                if de.is_null() {
                    break;
                }
                let name = std::ffi::CStr::from_ptr((*de).d_name.as_ptr()).to_bytes();
                if name == b"." || name == b".." {
                    continue;
                }
                ents.push(Ent {
                    name: name.to_vec(),
                    typ: (*de).d_type,
                    ino: (*de).d_ino,
                });
            }
            libc::closedir(d);
        }
        // a snapshot: offsets are indexes into it; the node held for READDIRPLUS's lookups
        let dir = self.nodes.get(n.id);
        self.new_handle(
            r,
            Handle {
                fd: None,
                drive: n.drive,
                dir,
                ents,
                nodes: self.nodes,
            },
        )
    }

    fn op_readdir(&self, r: &mut Reply, inp: &bfs_read_in, plus: bool) -> R {
        let h = self.handles.get(inp.fh).ok_or(libc::EBADF)?;
        let dir = h.dir.ok_or(libc::ENOTDIR)?;
        let size = (inp.size as usize).min(MAX_IO);
        let mut used = 0;
        for (i, e) in h.ents.iter().enumerate().skip(inp.offset as usize) {
            let nl = e.name.len();
            let rec = if plus {
                align(size_of::<bfs_direntplus>() + nl)
            } else {
                align(size_of::<bfs_dirent>() + nl)
            };
            if used + rec > size {
                break;
            }
            let start = r.buf.len();
            if plus {
                let Ok((id, st)) = self.lookup_at(&dir, &e.name) else {
                    continue; // gone since the snapshot
                };
                let mut dp: bfs_direntplus = zeroed();
                dp.entry_out = fill_entry(id, &st);
                dp.dirent.ino = st.st_ino;
                dp.dirent.type_ = (st.st_mode & libc::S_IFMT) >> 12; // IFTODT
                dp.dirent.off = i as u64 + 1;
                dp.dirent.namelen = nl as u32;
                put(&mut r.buf, &dp);
            } else {
                let mut de: bfs_dirent = zeroed();
                de.ino = e.ino;
                de.type_ = e.typ as u32;
                de.off = i as u64 + 1;
                de.namelen = nl as u32;
                put(&mut r.buf, &de);
            }
            r.buf.extend_from_slice(&e.name);
            r.buf.resize(start + rec, 0);
            used += rec;
        }
        Ok(())
    }

    fn op_read(&self, r: &mut Reply, inp: &bfs_read_in) -> R {
        let h = self.handles.get(inp.fh).ok_or(libc::EBADF)?;
        let fd = h.fd.as_ref().ok_or(libc::EISDIR)?;
        let size = (inp.size as usize).min(MAX_IO);
        r.buf.reserve(size);
        let room = r.buf.spare_capacity_mut();
        // SAFETY: pread writes at most `size` bytes into the reserved, not yet initialised room
        let n = unsafe { libc::pread(fd.as_raw_fd(), room.as_mut_ptr().cast(), size, inp.offset as i64) };
        if n < 0 {
            return Err(errno());
        }
        // SAFETY: pread initialised the first n bytes of the room
        unsafe { r.buf.set_len(r.buf.len() + n as usize) };
        Ok(())
    }

    fn op_write(&self, r: &mut Reply, p: &[u8]) -> R {
        let inp: bfs_write_in = get(p).ok_or(libc::EINVAL)?;
        let data = &p[size_of::<bfs_write_in>()..];
        if inp.size as usize > data.len() || inp.size as usize > MAX_IO {
            return Err(libc::EINVAL);
        }
        let h = self.handles.get(inp.fh).ok_or(libc::EBADF)?;
        let fd = h.fd.as_ref().ok_or(libc::EISDIR)?;
        if self.drives[h.drive].ro {
            return Err(libc::EROFS);
        }
        // SAFETY: pwrite from the request's bytes
        let done = unsafe {
            libc::pwrite(
                fd.as_raw_fd(),
                data.as_ptr().cast(),
                inp.size as usize,
                inp.offset as i64,
            )
        };
        if done < 0 {
            return Err(errno());
        }
        let mut o: bfs_write_out = zeroed();
        o.size = done as u32;
        put(&mut r.buf, &o);
        Ok(())
    }

    fn op_statfs(&self, r: &mut Reply, n: &Info) -> R {
        // SAFETY: fstatfs into a structure we own
        let sf = unsafe {
            let mut sf: libc::statfs = std::mem::zeroed();
            ok_or_errno(libc::fstatfs(self.drives[n.drive].root.as_raw_fd(), &mut sf))?;
            sf
        };
        let mut o: bfs_kstatfs = zeroed();
        o.blocks = sf.f_blocks;
        o.bfree = sf.f_bfree;
        o.bavail = sf.f_bavail;
        o.files = sf.f_files;
        o.ffree = sf.f_ffree;
        o.bsize = sf.f_bsize as u32;
        o.namelen = sf.f_namelen as u32;
        o.frsize = if sf.f_frsize != 0 {
            sf.f_frsize as u32
        } else {
            sf.f_bsize as u32
        };
        if o.ffree > o.files {
            o.files = o.ffree; // drvfs reports more free inodes than inodes; macOS's df then shows negative use
        }
        put(&mut r.buf, &o);
        Ok(())
    }

    fn op_fsync(&self, inp: &bfs_fsync_in) -> R {
        let h = self.handles.get(inp.fh).ok_or(libc::EBADF)?;
        match &h.fd {
            // SAFETY: fsync on a descriptor we hold
            Some(fd) => ok_or_errno(unsafe { libc::fsync(fd.as_raw_fd()) }),
            None => Ok(()),
        }
    }

    fn op_init(&self, r: &mut Reply, inp: &bfs_init_in) -> R {
        if inp.major != BFS_MAJOR {
            return Err(libc::EPROTO);
        }
        let mut o: bfs_init_out = zeroed();
        o.major = BFS_MAJOR;
        o.minor = BFS_MINOR;
        o.max_readahead = BFS_MAX_IO;
        o.max_write = BFS_MAX_IO;
        o.time_gran = 100; // NTFS keeps 100 ns
        o.max_pages = (BFS_MAX_IO / 4096) as u16;
        put(&mut r.buf, &o);
        Ok(())
    }

    /// One request (header and arguments) into `r` (reset first).
    #[allow(non_upper_case_globals)] // bindgen's names for bfs.h's enum bfs_opcode, as patterns
    pub fn handle_request(&self, msg: &[u8], r: &mut Reply) {
        let ih: bfs_in_header = get(msg).expect("the reader passes whole headers");
        let p = &msg[size_of::<bfs_in_header>()..];
        r.reset();
        let r = &mut *r;
        let need = |sz: usize| if p.len() < sz { Err(libc::EINVAL) } else { Ok(()) };
        let mut held: Option<Info> = None;
        let res: R = (|| match ih.opcode {
            bfs_opcode_BFS_INIT => {
                need(16)?;
                self.op_init(r, &get(p).ok_or(libc::EINVAL)?)
            }
            bfs_opcode_BFS_ATTACH => self.op_attach(r, p),
            bfs_opcode_BFS_FORGET => {
                r.none = true;
                if let Some(f) = get::<bfs_forget_in>(p) {
                    self.nodes.forget(ih.nodeid, f.nlookup);
                }
                Ok(())
            }
            bfs_opcode_BFS_BATCH_FORGET => {
                r.none = true;
                let Some(inp) = get::<bfs_batch_forget_in>(p) else {
                    return Ok(());
                };
                let rest = &p[size_of::<bfs_batch_forget_in>()..];
                let one = size_of::<bfs_forget_one>();
                if inp.count as usize > rest.len() / one {
                    return Ok(());
                }
                for i in 0..inp.count as usize {
                    let f: bfs_forget_one = get(&rest[i * one..]).expect("counted");
                    self.nodes.forget(f.nodeid, f.nlookup);
                }
                Ok(())
            }
            bfs_opcode_BFS_READ => self.op_read(r, &get(p).ok_or(libc::EINVAL)?),
            bfs_opcode_BFS_WRITE => self.op_write(r, p),
            bfs_opcode_BFS_READDIR | bfs_opcode_BFS_READDIRPLUS => {
                self.op_readdir(r, &get(p).ok_or(libc::EINVAL)?, ih.opcode == bfs_opcode_BFS_READDIRPLUS)
            }
            bfs_opcode_BFS_RELEASE | bfs_opcode_BFS_RELEASEDIR => {
                let inp: bfs_release_in = get(p).ok_or(libc::EINVAL)?;
                self.handles.release(inp.fh);
                Ok(())
            }
            bfs_opcode_BFS_FSYNC => self.op_fsync(&get(p).ok_or(libc::EINVAL)?),
            bfs_opcode_BFS_FLUSH => Ok(()),
            op => {
                // the rest work on a node
                let n = self.nodes.get(ih.nodeid).ok_or(libc::ENOENT)?;
                held = Some(n);
                match op {
                    bfs_opcode_BFS_LOOKUP => {
                        let name = take_name(p).ok_or(libc::EINVAL)?;
                        self.reply_entry(r, &n, name)
                    }
                    bfs_opcode_BFS_GETATTR => self.op_getattr(r, &n, get(p)),
                    bfs_opcode_BFS_SETATTR => self.op_setattr(r, &n, &get(p).ok_or(libc::EINVAL)?),
                    bfs_opcode_BFS_READLINK => self.op_readlink(r, &n),
                    bfs_opcode_BFS_SYMLINK => self.op_symlink(r, &n, p),
                    bfs_opcode_BFS_MKDIR => self.op_mkdir(r, &n, p),
                    bfs_opcode_BFS_UNLINK => self.op_remove(&n, p, 0),
                    bfs_opcode_BFS_RMDIR => self.op_remove(&n, p, libc::AT_REMOVEDIR),
                    bfs_opcode_BFS_RENAME => {
                        need(8)?;
                        self.op_rename(&n, u64::from_le_bytes(p[..8].try_into().unwrap()), 0, &p[8..])
                    }
                    bfs_opcode_BFS_RENAME2 => {
                        let inp: bfs_rename2_in = get(p).ok_or(libc::EINVAL)?;
                        self.op_rename(&n, inp.newdir, inp.flags, &p[size_of::<bfs_rename2_in>()..])
                    }
                    bfs_opcode_BFS_LINK => self.op_link(r, &n, p),
                    bfs_opcode_BFS_OPEN => self.op_open(r, &n, &get(p).ok_or(libc::EINVAL)?),
                    bfs_opcode_BFS_CREATE => self.op_create(r, &n, p),
                    bfs_opcode_BFS_OPENDIR => self.op_opendir(r, &n),
                    bfs_opcode_BFS_STATFS => self.op_statfs(r, &n),
                    _ => Err(libc::ENOSYS),
                }
            }
        })();
        if let Some(n) = held {
            self.nodes.put(n.id);
        }
        let mut e = res.err().unwrap_or(0);
        if e == libc::ENODATA {
            e = libc::ENOENT; // drvfs's answer for a file Windows is deleting
        }
        r.error = -e;
        if e != 0 {
            r.buf.truncate(OUT_HDR);
        }
        if self.verbose && e != 0 && e != libc::ENOENT {
            log(&format!("op {} node {}: {}", ih.opcode, ih.nodeid, strerror(e)));
        }
    }
}

fn open_flags(f: u32) -> i32 {
    f as i32 & (libc::O_ACCMODE | libc::O_APPEND | libc::O_TRUNC)
}
