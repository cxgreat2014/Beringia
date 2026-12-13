// SPDX-License-Identifier: GPL-2.0-only
//! `cpio` in the portable ASCII format (`odc`, magic `070707`), which is what a pbzx payload of an Apple package
//! holds.
//!
//! Each entry: a 76-byte header of octal fields (magic, dev, ino, mode, uid, gid, nlink, rdev, mtime, name size, file
//! size), the name with its terminating NUL, then the file's bytes. The archive ends with the entry `TRAILER!!!`.
use std::io::{self, Read};

use crate::error::{read_all, read_or_end};
use crate::FormatError;

/// A name past this is refused.
const MAX_NAME: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    /// st_mode: type bits and permissions
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub ino: u64,
    pub nlink: u32,
    pub mtime: u64,
    pub size: u64,
}

pub const S_IFMT: u32 = 0o170000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFLNK: u32 = 0o120000;

impl Header {
    pub fn is_dir(&self) -> bool {
        self.mode & S_IFMT == S_IFDIR
    }
    pub fn is_file(&self) -> bool {
        self.mode & S_IFMT == S_IFREG
    }
    pub fn is_symlink(&self) -> bool {
        self.mode & S_IFMT == S_IFLNK
    }
}

pub struct Reader<R> {
    inner: R,
    offset: u64,
    /// bytes of the current entry's data not read yet
    left: u64,
    ended: bool,
}

fn octal(field: &[u8], what: &'static str, at: u64) -> Result<u64, FormatError> {
    let s = std::str::from_utf8(field).map_err(|_| FormatError::invalid(what, at, "not ASCII"))?;
    u64::from_str_radix(s, 8).map_err(|_| FormatError::invalid(what, at, format!("{s:?} is not octal")))
}

impl<R: Read> Reader<R> {
    pub fn new(inner: R) -> Self {
        Reader {
            inner,
            offset: 0,
            left: 0,
            ended: false,
        }
    }

    /// The next entry's header; its data is then read from this reader (`data`). `None` after the trailer.
    pub fn next_entry(&mut self) -> Result<Option<Header>, FormatError> {
        if self.ended {
            return Ok(None);
        }
        io::copy(&mut self.data(), &mut io::sink())?;
        let at = self.offset;
        let mut h = [0u8; 76];
        if !read_or_end(&mut self.inner, &mut h, "cpio header", at)? {
            return Err(FormatError::truncated("cpio archive (no trailer)", at));
        }
        if &h[..6] != b"070707" {
            return Err(FormatError::invalid(
                "cpio header",
                at,
                format!("magic {:?}", String::from_utf8_lossy(&h[..6])),
            ));
        }
        let f = |a: usize, b: usize| octal(&h[a..b], "cpio header", at);
        let (ino, mode, uid, gid, nlink) = (f(12, 18)?, f(18, 24)?, f(24, 30)?, f(30, 36)?, f(36, 42)?);
        let (mtime, namesize, size) = (f(48, 59)?, f(59, 65)?, f(65, 76)?);
        if namesize == 0 || namesize > MAX_NAME {
            return Err(FormatError::invalid(
                "cpio header",
                at,
                format!("a name of {namesize} bytes"),
            ));
        }
        let mut name = vec![0u8; namesize as usize];
        read_all(&mut self.inner, &mut name, "cpio name", at + 76)?;
        if name.pop() != Some(0) {
            return Err(FormatError::invalid("cpio name", at + 76, "not NUL-terminated"));
        }
        let name = String::from_utf8(name).map_err(|_| FormatError::invalid("cpio name", at + 76, "not UTF-8"))?;
        self.offset = at + 76 + namesize;
        if name == "TRAILER!!!" {
            self.ended = true;
            return Ok(None);
        }
        self.left = size;
        Ok(Some(Header {
            name,
            mode: mode as u32,
            uid: uid as u32,
            gid: gid as u32,
            ino,
            nlink: nlink as u32,
            mtime,
            size,
        }))
    }

    /// The current entry's data.
    pub fn data(&mut self) -> Data<'_, R> {
        Data { r: self }
    }
}

pub struct Data<'a, R> {
    r: &'a mut Reader<R>,
}

impl<R: Read> Read for Data<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.r.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = buf.len().min(self.r.left.min(usize::MAX as u64) as usize);
        let n = self.r.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(FormatError::truncated("cpio data", self.r.offset).into());
        }
        self.r.left -= n as u64;
        self.r.offset += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An odc archive of (name, mode, data), with the trailer.
    pub(crate) fn build(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut put = |name: &str, mode: u32, data: &[u8], ino: u64| {
            out.extend(
                format!(
                    "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
                    1,
                    ino,
                    mode,
                    0,
                    80,
                    1,
                    0,
                    1_700_000_000u64,
                    name.len() + 1,
                    data.len()
                )
                .as_bytes(),
            );
            out.extend(name.as_bytes());
            out.push(0);
            out.extend(data);
        };
        for (i, (name, mode, data)) in entries.iter().enumerate() {
            put(name, *mode, data, i as u64 + 1);
        }
        put("TRAILER!!!", 0, b"", 0);
        out
    }

    #[test]
    fn entries_and_their_data_in_order_and_skipping_unread_data() {
        let a = build(&[
            (".", S_IFDIR | 0o755, b""),
            ("./System/Library/Kernels/kernel", S_IFREG | 0o644, b"MZ-not-really"),
            ("./usr/lib/link", S_IFLNK | 0o755, b"../target"),
            ("./big", S_IFREG | 0o600, &[7u8; 5000]),
        ]);
        let mut r = Reader::new(&a[..]);
        let h = r.next_entry().unwrap().unwrap();
        assert!(h.is_dir() && h.name == ".");
        let h = r.next_entry().unwrap().unwrap();
        assert!(h.is_file() && h.name == "./System/Library/Kernels/kernel" && h.size == 13 && h.gid == 80);
        let mut v = Vec::new();
        r.data().read_to_end(&mut v).unwrap();
        assert_eq!(v, b"MZ-not-really");
        let h = r.next_entry().unwrap().unwrap();
        assert!(h.is_symlink());
        // the symlink's target and the big file's data are skipped without being read
        let h = r.next_entry().unwrap().unwrap();
        assert_eq!((h.name.as_str(), h.mode & 0o7777), ("./big", 0o600));
        assert!(r.next_entry().unwrap().is_none());
        assert!(r.next_entry().unwrap().is_none());
    }

    #[test]
    fn broken_archives_are_errors() {
        let a = build(&[("./x", S_IFREG | 0o644, b"data")]);
        // no trailer
        let cut = &a[..76 + 4 + 4];
        let mut r = Reader::new(cut);
        r.next_entry().unwrap();
        assert!(matches!(r.next_entry(), Err(FormatError::Truncated { .. })));
        // bad magic, non-octal field, name without NUL
        let mut b = a.clone();
        b[0] = b'1';
        assert!(matches!(
            Reader::new(&b[..]).next_entry(),
            Err(FormatError::Invalid { .. })
        ));
        let mut b = a.clone();
        b[20] = b'9';
        assert!(matches!(
            Reader::new(&b[..]).next_entry(),
            Err(FormatError::Invalid { .. })
        ));
        let mut b = a.clone();
        b[76 + 3] = b'z';
        assert!(matches!(
            Reader::new(&b[..]).next_entry(),
            Err(FormatError::Invalid { what: "cpio name", .. })
        ));
        // data cut short
        let cut = &a[..76 + 4 + 2];
        let mut r = Reader::new(cut);
        r.next_entry().unwrap();
        let mut v = Vec::new();
        assert!(r.data().read_to_end(&mut v).is_err());
    }
}
