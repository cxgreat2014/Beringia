// SPDX-License-Identifier: GPL-2.0-only
//! An update's system payload written into a directory: the Apple Archive in `payloadv2/payload.NNN` (pbzx chunks)
//! and the hard links of `payloadv2/links.txt`.
//!
//! The directory is meant to be an APFS volume mounted through linux-apfs-rw, which keeps a macOS extended attribute
//! under the prefix `osx.`; the tests use `user.`. What Linux cannot set through a mount is returned instead: the BSD
//! flags of each inode (`Written::flags`), for the step that writes them into the unmounted volume.
//!
//! - Contents are written as the archive holds them, decompressed: `UF_COMPRESSED` (0x20) is dropped from the flags,
//!   and the attributes of a compressed file (`com.apple.decmpfs`, `com.apple.ResourceFork`) are not written.
//! - Owners (`Options::owners`) before modes: Linux clears set-user-ID on a chown.
//! - A directory's mode and time are set after everything under it, so a read-only directory can still be filled.
//! - links.txt: a line `=PATH` names a file the archive holds; each `+PATH` after it is another name of that file.
//!   The archive does not hold those names (25F80: 22 332 groups, 27 893 more names).
//! - Paths never leave the directory: the archive reader refuses `..` and absolute paths, and so does `parse_links`.
use std::collections::BTreeMap;
use std::ffi::{CString, OsStr};
use std::fmt;
use std::fs;
use std::io::{self, BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{lchown, symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use beringia_formats::aar::{EntryKind, Reader};
use beringia_formats::{pbzx, FormatError};

/// `UF_COMPRESSED`: the file's data is in a decmpfs attribute. Not true of what is written here.
const UF_COMPRESSED: u32 = 0x20;
/// The attributes that belong to a compressed file's storage, not to the file.
const COMPRESSION_XATTRS: &[&[u8]] = &[b"com.apple.decmpfs", b"com.apple.ResourceFork"];

pub struct Options {
    /// Put before each attribute's name: `osx.` for linux-apfs-rw.
    pub xattr_prefix: String,
    /// Set each entry's owner (needs root).
    pub owners: bool,
    /// Write only this directory of the archive and what is below it, as the root (the Data volume from the System
    /// volume's `System/Library/Templates/Data`). The links of links.txt follow the same rule.
    pub subtree: Option<Vec<u8>>,
}

/// `path` as it is written under `subtree`: `None` when it is outside it.
fn rebase(path: &[u8], subtree: Option<&[u8]>) -> Option<Vec<u8>> {
    let Some(sub) = subtree else {
        return Some(path.to_vec());
    };
    if path == sub {
        return Some(Vec::new());
    }
    let rest = path.strip_prefix(sub)?;
    rest.strip_prefix(b"/").map(<[u8]>::to_vec)
}

#[derive(Debug, Default)]
pub struct Written {
    pub dirs: u64,
    pub files: u64,
    pub symlinks: u64,
    /// Names made by links.txt.
    pub links: u64,
    pub bytes: u64,
    /// (inode, BSD flags) of every inode whose flags are not 0.
    pub flags: Vec<(u64, u32)>,
}

#[derive(Debug)]
pub enum ExtractError {
    Format(FormatError),
    /// Writing `path` failed.
    Io {
        path: String,
        err: io::Error,
    },
    /// links.txt names `path` as another name of a file that cannot be linked.
    Link {
        path: String,
        err: io::Error,
    },
    /// A line of links.txt.
    Links {
        line: usize,
        detail: String,
    },
    /// An entry of a kind this writer has no code for.
    Unsupported {
        path: String,
        kind: u8,
    },
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractError::Format(e) => write!(f, "{e}"),
            ExtractError::Io { path, err } => write!(f, "{path}: {err}"),
            ExtractError::Link { path, err } => write!(f, "{path} (links.txt): {err}"),
            ExtractError::Links { line, detail } => write!(f, "links.txt line {line}: {detail}"),
            ExtractError::Unsupported { path, kind } => write!(f, "{path}: an entry of kind {:?}", *kind as char),
        }
    }
}

impl std::error::Error for ExtractError {}

impl From<FormatError> for ExtractError {
    fn from(e: FormatError) -> Self {
        ExtractError::Format(e)
    }
}

/// A modification time: seconds since 1970 and nanoseconds.
type Mtime = (i64, u32);

/// One group of links.txt: the name the archive holds, then its other names.
pub type LinkGroup = (Vec<u8>, Vec<Vec<u8>>);

fn safe(path: &[u8]) -> bool {
    !path.is_empty()
        && !path.starts_with(b"/")
        && !path.contains(&0)
        && !path.split(|&b| b == b'/').any(|c| c == b".." || c.is_empty())
}

pub fn parse_links(text: &[u8]) -> Result<Vec<LinkGroup>, ExtractError> {
    let mut groups: Vec<LinkGroup> = Vec::new();
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        let bad = |detail: &str| ExtractError::Links {
            line: i + 1,
            detail: detail.to_string(),
        };
        let Some((&kind, path)) = line.split_first() else {
            continue;
        };
        if !safe(path) {
            return Err(bad("a path that is empty or leaves the root"));
        }
        match kind {
            b'=' => groups.push((path.to_vec(), Vec::new())),
            b'+' => groups
                .last_mut()
                .ok_or_else(|| bad("a + line before any = line"))?
                .1
                .push(path.to_vec()),
            _ => return Err(bad("a line that starts with neither = nor +")),
        }
    }
    Ok(groups)
}

/// The payload's chunks (`payload.000`, `payload.001`, ...; not their `.ecc` files), decoded, as one stream.
pub fn payload_reader(dir: &Path) -> io::Result<impl Read> {
    let mut chunks: Vec<(u32, PathBuf)> = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name();
        let name = name.to_string_lossy();
        if let Some(n) = name.strip_prefix("payload.") {
            if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) {
                chunks.push((n.parse().expect("digits"), e.path()));
            }
        }
    }
    chunks.sort();
    if chunks.is_empty() || chunks.iter().enumerate().any(|(i, (n, _))| *n as usize != i) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{}: payload chunks missing or not numbered from 000", dir.display()),
        ));
    }
    let mut stream: Box<dyn Read> = Box::new(io::empty());
    for (_, p) in chunks.into_iter().rev() {
        let next = Lazy { path: p, reader: None };
        stream = Box::new(next.chain(stream));
    }
    Ok(stream)
}

/// A chunk opened when it is first read: only one file is open at a time.
struct Lazy {
    path: PathBuf,
    reader: Option<pbzx::Reader<BufReader<fs::File>>>,
}

impl Read for Lazy {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.reader.is_none() {
            let f = BufReader::with_capacity(1 << 20, fs::File::open(&self.path)?);
            self.reader = Some(pbzx::Reader::new(f)?);
        }
        let n = self.reader.as_mut().expect("opened").read(buf)?;
        if n == 0 {
            self.reader = None;
        }
        Ok(n)
    }
}

fn io_err(path: &[u8]) -> impl Fn(io::Error) -> ExtractError + '_ {
    move |err| ExtractError::Io {
        path: String::from_utf8_lossy(path).into_owned(),
        err,
    }
}

fn set_mtime(path: &Path, (secs, nanos): Mtime) -> io::Result<()> {
    let c = CString::new(path.as_os_str().as_bytes())?;
    let t = libc::timespec {
        tv_sec: secs as libc::time_t,
        tv_nsec: nanos as libc::c_long,
    };
    let times = [t, t];
    // SAFETY: c is a valid NUL-terminated path; times points at two timespecs.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// An update's payloadv2 directory (its chunks and links.txt) or one Apple Archive (its firmlinks_payload), written
/// into `root`.
pub fn extract_path(payload: &Path, root: &Path, opts: &Options) -> Result<Written, String> {
    let (stream, links): (Box<dyn Read>, _) = if payload.is_file() {
        let file = fs::File::open(payload).map_err(|e| format!("{}: {e}", payload.display()))?;
        (Box::new(BufReader::new(file)), Vec::new())
    } else {
        let links_file = payload.join("links.txt");
        let links = match fs::read(&links_file) {
            Ok(text) => parse_links(&text).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", links_file.display())),
        };
        (Box::new(payload_reader(payload).map_err(|e| e.to_string())?), links)
    };
    extract(stream, &links, root, opts).map_err(|e| e.to_string())
}

pub fn extract<R: Read>(archive: R, links: &[LinkGroup], root: &Path, opts: &Options) -> Result<Written, ExtractError> {
    let mut r = Reader::new(archive);
    let mut w = Written::default();
    // directories get their mode and time after their contents; deepest first
    let mut dirs: BTreeMap<Vec<u8>, (u32, Option<Mtime>)> = BTreeMap::new();
    let mut flags: BTreeMap<u64, u32> = BTreeMap::new();
    let subtree = opts.subtree.as_deref();
    while let Some(e) = r.next_entry()? {
        // what is outside the subtree is not written; the reader steps over its contents
        let Some(rel) = rebase(&e.path, subtree) else {
            continue;
        };
        let path = if rel.is_empty() {
            root.to_path_buf()
        } else {
            root.join(OsStr::from_bytes(&rel))
        };
        let err = io_err(&rel);
        match e.kind {
            EntryKind::Directory => {
                match fs::create_dir(&path) {
                    Ok(()) => {}
                    Err(x) if x.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
                    Err(x) => return Err(err(x)),
                }
                dirs.insert(rel.clone(), (e.mode.unwrap_or(0o755) & 0o7777, e.mtime));
                w.dirs += 1;
            }
            EntryKind::File => {
                let mut f = fs::File::create(&path).map_err(&err)?;
                w.bytes += io::copy(&mut r.data(), &mut f).map_err(|x| match FormatError::from(x) {
                    FormatError::Io(x) => err(x),
                    other => ExtractError::Format(other),
                })?;
                drop(f);
                w.files += 1;
            }
            EntryKind::Symlink => {
                let target = e.link_target.clone().unwrap_or_default();
                symlink(OsStr::from_bytes(&target), &path).map_err(&err)?;
                w.symlinks += 1;
            }
            EntryKind::Other(kind) => {
                return Err(ExtractError::Unsupported {
                    path: String::from_utf8_lossy(&rel).into_owned(),
                    kind,
                })
            }
        }
        if opts.owners {
            lchown(&path, e.uid, e.gid).map_err(&err)?;
        }
        if e.kind == EntryKind::File {
            let mode = e.mode.unwrap_or(0o644) & 0o7777;
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(&err)?;
        }
        for (name, value) in &e.xattrs {
            if COMPRESSION_XATTRS.contains(&name.as_slice()) {
                continue;
            }
            let mut full = opts.xattr_prefix.as_bytes().to_vec();
            full.extend_from_slice(name);
            xattr::set(&path, OsStr::from_bytes(&full), value).map_err(&err)?;
        }
        if let Some(fl) = e.flags.map(|f| f & !UF_COMPRESSED).filter(|&f| f != 0) {
            let ino = fs::symlink_metadata(&path).map_err(&err)?.ino();
            flags.insert(ino, fl);
        }
        if e.kind != EntryKind::Directory {
            if let Some(t) = e.mtime {
                set_mtime(&path, t).map_err(&err)?;
            }
        }
    }
    for (first, others) in links {
        let Some(first) = rebase(first, subtree) else {
            continue;
        };
        let from = root.join(OsStr::from_bytes(&first));
        for name in others {
            let Some(rebased) = rebase(name, subtree) else {
                continue;
            };
            let to = root.join(OsStr::from_bytes(&rebased));
            fs::hard_link(&from, &to).map_err(|err| ExtractError::Link {
                path: String::from_utf8_lossy(name).into_owned(),
                err,
            })?;
            w.links += 1;
        }
    }
    for (rel, (mode, mtime)) in dirs.iter().rev() {
        let path = if rel.is_empty() {
            root.to_path_buf()
        } else {
            root.join(OsStr::from_bytes(rel))
        };
        let err = io_err(rel);
        fs::set_permissions(&path, fs::Permissions::from_mode(*mode)).map_err(&err)?;
        if let Some(t) = mtime {
            set_mtime(&path, *t).map_err(&err)?;
        }
    }
    w.flags = flags.into_iter().collect();
    Ok(w)
}
