// SPDX-License-Identifier: GPL-2.0-only
//! Apple Archive (`AA01`, and its older name `YAA1`): the container of a software update's file trees.
//!
//! An archive is a run of entries. Each has a header: the magic, the header's whole size (2 bytes, little-endian
//! like everything here), then fields. A field is a three-letter key and one letter that gives its shape, so a field
//! this reader does not know can still be stepped over:
//!
//! | letter | value |
//! |---|---|
//! | `*` | none: the key alone is the value |
//! | `1` `2` `4` `8` | an integer of that many bytes |
//! | `P` | text: 2 bytes of length, then the bytes |
//! | `F` `G` `H` `I` `J` | a checksum of 4, 20, 32, 48, 64 bytes |
//! | `S` `T` | a time of 8 or 12 bytes |
//! | `A` `B` `C` | a blob: its length in 2, 4, 8 bytes; the bytes come after the header, in the fields' order |
//!
//! Read here: `TYP` (kind), `PAT` (path), `LNK` (a link's target), `UID`, `GID`, `MOD`, `FLG`, `SIZ`, `MTM` (the
//! modification time: `S` seconds, or `T` seconds and nanoseconds), the blobs `DAT`
//! (contents) and `XAT` (extended attributes: each 4 bytes of length that count themselves, the name, a zero byte,
//! the value).
use std::io::{self, Read};

use crate::error::{read_all, read_or_end};
use crate::FormatError;

/// Extended attributes are held in memory; a blob of them past this is refused.
const MAX_XATTRS: u64 = 64 << 20;
/// An entry whose extended attributes come after its contents has its contents held in memory (25F80's payload has
/// such entries); contents past this are refused.
const MAX_BUFFERED: u64 = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    Symlink,
    /// Another `TYP` letter: a device, a socket, archive metadata.
    Other(u8),
}

/// An extended attribute: its name and its value.
pub type Xattr = (Vec<u8>, Vec<u8>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: EntryKind,
    /// Relative to the archive's root, which is the empty path; never absolute, never with a `..` in it.
    pub path: Vec<u8>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mode: Option<u32>,
    pub flags: Option<u32>,
    /// The modification time: seconds since 1970 and nanoseconds.
    pub mtime: Option<(i64, u32)>,
    /// The contents' length: what [`Reader::data`] will give.
    pub size: u64,
    pub xattrs: Vec<Xattr>,
    pub link_target: Option<Vec<u8>>,
}

pub struct Reader<R> {
    inner: R,
    offset: u64,
    /// of the current entry's contents, not read yet
    data_left: u64,
    /// blobs of the current entry that follow its contents
    after_data: u64,
    /// the current entry's contents, when they had to be read before its extended attributes
    held: Option<io::Cursor<Vec<u8>>>,
}

enum Value<'a> {
    Flag,
    Int(u64),
    Text(&'a [u8]),
    Time(i64, u32),
    Blob(u64),
    Skipped,
}

impl<R: Read> Reader<R> {
    pub fn new(inner: R) -> Self {
        Reader {
            inner,
            offset: 0,
            data_left: 0,
            after_data: 0,
            held: None,
        }
    }

    /// The next entry, past whatever of the current one's contents was not read. `None` at the archive's end.
    pub fn next_entry(&mut self) -> Result<Option<Entry>, FormatError> {
        // contents held in memory are already past in the stream
        let rest = if self.held.take().is_some() {
            self.after_data
        } else {
            self.data_left + self.after_data
        };
        self.skip(rest, "Apple Archive entry data")?;
        (self.data_left, self.after_data) = (0, 0);

        let at = self.offset;
        let mut head = [0u8; 6];
        if !read_or_end(&mut self.inner, &mut head, "Apple Archive header", at)? {
            return Ok(None);
        }
        if &head[..4] != b"AA01" && &head[..4] != b"YAA1" {
            return Err(FormatError::invalid(
                "Apple Archive header",
                at,
                format!("starts with {:02x?}", &head[..4]),
            ));
        }
        let size = usize::from(u16::from_le_bytes([head[4], head[5]]));
        if size < head.len() {
            return Err(FormatError::invalid(
                "Apple Archive header",
                at,
                format!("a header of {size} bytes"),
            ));
        }
        let mut fields = vec![0u8; size - head.len()];
        read_all(&mut self.inner, &mut fields, "Apple Archive header", at)?;
        self.offset += size as u64;

        let mut entry = Entry {
            kind: EntryKind::Other(0),
            path: Vec::new(),
            uid: None,
            gid: None,
            mode: None,
            flags: None,
            mtime: None,
            size: 0,
            xattrs: Vec::new(),
            link_target: None,
        };
        let (mut kind, mut declared, mut contents) = (None, None, None);
        let mut pos = 0;
        while pos < fields.len() {
            let field_at = at + (head.len() + pos) as u64;
            let (key, value) = field(&fields, &mut pos, field_at)?;
            let int = |what: &'static str| match value {
                Value::Int(v) => u32::try_from(v).map_err(|_| FormatError::invalid(what, field_at, format!("{v}"))),
                _ => Err(FormatError::invalid(what, field_at, "not a number")),
            };
            match (&key, &value) {
                (b"TYP", Value::Int(v)) => kind = Some(*v as u8),
                (b"PAT", Value::Text(t)) => entry.path = t.to_vec(),
                (b"LNK", Value::Text(t)) => entry.link_target = Some(t.to_vec()),
                (b"UID", _) => entry.uid = Some(int("Apple Archive UID field")?),
                (b"GID", _) => entry.gid = Some(int("Apple Archive GID field")?),
                (b"MOD", _) => entry.mode = Some(int("Apple Archive MOD field")?),
                (b"FLG", _) => entry.flags = Some(int("Apple Archive FLG field")?),
                (b"SIZ", Value::Int(v)) => declared = Some(*v),
                (b"MTM", Value::Time(secs, nanos)) => entry.mtime = Some((*secs, *nanos)),
                (b"TYP" | b"PAT" | b"LNK" | b"SIZ", _) => {
                    let detail = format!("{} of an unexpected shape", String::from_utf8_lossy(&key));
                    return Err(FormatError::invalid("Apple Archive field", field_at, detail));
                }
                (b"DAT", Value::Blob(len)) if contents.is_none() => contents = Some(*len),
                (b"XAT", Value::Blob(len)) => {
                    if let Some(data) = contents.filter(|_| self.held.is_none()) {
                        if data > MAX_BUFFERED {
                            let detail = format!("extended attributes stored after {data} bytes of contents");
                            return Err(FormatError::unsupported("Apple Archive entry", field_at, detail));
                        }
                        let mut held = vec![0u8; data as usize];
                        read_all(&mut self.inner, &mut held, "Apple Archive entry data", self.offset)?;
                        self.offset += data;
                        let between = std::mem::take(&mut self.after_data);
                        self.skip(between, "Apple Archive blob")?;
                        self.held = Some(io::Cursor::new(held));
                    }
                    if *len > MAX_XATTRS {
                        let detail = format!("{len} bytes of extended attributes");
                        return Err(FormatError::unsupported("Apple Archive entry", field_at, detail));
                    }
                    let blob_at = self.offset;
                    let mut blob = vec![0u8; *len as usize];
                    read_all(&mut self.inner, &mut blob, "Apple Archive extended attributes", blob_at)?;
                    self.offset += *len;
                    entry.xattrs = xattrs(&blob, blob_at)?;
                }
                (_, Value::Blob(len)) if contents.is_some() => self.after_data += *len,
                (_, Value::Blob(len)) => self.skip(*len, "Apple Archive blob")?,
                (_, Value::Flag | Value::Int(_) | Value::Text(_) | Value::Time(..) | Value::Skipped) => {}
            }
        }
        let Some(kind) = kind else {
            return Err(FormatError::invalid("Apple Archive entry", at, "no TYP field"));
        };
        entry.kind = match kind {
            b'D' => EntryKind::Directory,
            b'F' => EntryKind::File,
            b'L' => EntryKind::Symlink,
            other => EntryKind::Other(other),
        };
        if entry.path.starts_with(b"/")
            || entry.path.contains(&0)
            || entry.path.split(|&b| b == b'/').any(|c| c == b"..")
        {
            let detail = format!(
                "a path that leaves the archive's root: {:?}",
                String::from_utf8_lossy(&entry.path)
            );
            return Err(FormatError::invalid("Apple Archive entry", at, detail));
        }
        self.data_left = contents.unwrap_or(0);
        entry.size = contents.or(declared).unwrap_or(0);
        Ok(Some(entry))
    }

    /// The current entry's contents, from where the last read of them stopped.
    pub fn data(&mut self) -> Data<'_, R> {
        Data { reader: self }
    }

    /// The current entry's contents, with the archive: for a caller that reads one entry and nothing after it.
    pub fn into_data(self) -> IntoData<R> {
        IntoData { reader: self }
    }

    fn skip(&mut self, len: u64, what: &'static str) -> Result<(), FormatError> {
        let done = io::copy(&mut (&mut self.inner).take(len), &mut io::sink())?;
        self.offset += done;
        if done != len {
            return Err(FormatError::truncated(what, self.offset));
        }
        Ok(())
    }
}

/// One field of a header: its key and its value. `pos` moves past it.
fn field<'a>(fields: &'a [u8], pos: &mut usize, at: u64) -> Result<([u8; 3], Value<'a>), FormatError> {
    let cut = || FormatError::invalid("Apple Archive field", at, "it runs past its header");
    let mut take = |n: usize| {
        let bytes = fields.get(*pos..).and_then(|rest| rest.get(..n)).ok_or_else(cut)?;
        *pos += n;
        Ok::<_, FormatError>(bytes)
    };
    let int = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
    let name = take(4)?;
    let key = [name[0], name[1], name[2]];
    let value = match name[3] {
        b'*' => Value::Flag,
        shape @ (b'1' | b'2' | b'4' | b'8') => Value::Int(int(take(usize::from(shape - b'0'))?)),
        b'P' => {
            let len = int(take(2)?) as usize;
            Value::Text(take(len)?)
        }
        b'F' => take(4).map(|_| Value::Skipped)?,
        b'G' => take(20).map(|_| Value::Skipped)?,
        b'H' => take(32).map(|_| Value::Skipped)?,
        b'I' => take(48).map(|_| Value::Skipped)?,
        b'J' => take(64).map(|_| Value::Skipped)?,
        b'S' => Value::Time(int(take(8)?) as i64, 0),
        b'T' => {
            let t = take(12)?;
            Value::Time(int(&t[..8]) as i64, int(&t[8..]) as u32)
        }
        b'A' => Value::Blob(int(take(2)?)),
        b'B' => Value::Blob(int(take(4)?)),
        b'C' => Value::Blob(int(take(8)?)),
        _ => {
            let detail = format!("field {:?}", String::from_utf8_lossy(name));
            return Err(FormatError::unsupported("Apple Archive field", at, detail));
        }
    };
    Ok((key, value))
}

fn xattrs(blob: &[u8], at: u64) -> Result<Vec<Xattr>, FormatError> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < blob.len() {
        let bad = |detail: &str| FormatError::invalid("Apple Archive extended attribute", at + pos as u64, detail);
        let Some(len) = blob.get(pos..pos + 4) else {
            return Err(bad("its length is cut short"));
        };
        let len = u32::from_le_bytes(len.try_into().expect("4 bytes")) as usize;
        let Some(body) = len.checked_sub(4).and_then(|n| blob.get(pos + 4..pos + 4 + n)) else {
            return Err(bad("its length runs past the blob"));
        };
        let Some(zero) = body.iter().position(|&b| b == 0) else {
            return Err(bad("a name without an end"));
        };
        out.push((body[..zero].to_vec(), body[zero + 1..].to_vec()));
        pos += len;
    }
    Ok(out)
}

/// An entry's contents as a stream; it ends where they end.
pub struct Data<'a, R> {
    reader: &'a mut Reader<R>,
}

impl<R: Read> Read for Data<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let r = &mut *self.reader;
        if r.data_left == 0 || buf.is_empty() {
            return Ok(0);
        }
        if let Some(held) = r.held.as_mut() {
            let n = held.read(buf)?;
            r.data_left -= n as u64;
            return Ok(n);
        }
        let want = buf.len().min(usize::try_from(r.data_left).unwrap_or(usize::MAX));
        let n = r.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(FormatError::truncated("Apple Archive entry data", r.offset).into());
        }
        r.data_left -= n as u64;
        r.offset += n as u64;
        Ok(n)
    }
}

/// [`Reader::into_data`]'s stream.
pub struct IntoData<R> {
    reader: Reader<R>,
}

impl<R: Read> Read for IntoData<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.data().read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beringia_testdata::{Aar, Field};

    fn read_all_entries(bytes: &[u8]) -> Result<Vec<(Entry, Vec<u8>)>, FormatError> {
        let mut r = Reader::new(bytes);
        let mut out = Vec::new();
        while let Some(entry) = r.next_entry()? {
            let mut data = Vec::new();
            r.data().read_to_end(&mut data)?;
            out.push((entry, data));
        }
        Ok(out)
    }

    #[test]
    fn extended_attributes_after_the_contents() {
        // 25F80's payload has such entries (the first at byte 19 086 018 442 of the archive)
        let mut xat = Vec::new();
        xat.extend((4u32 + 4 + 1 + 2).to_le_bytes());
        xat.extend(b"name\0v2");
        let mut a = Aar::new();
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'F')),
            Field::Text("PAT", b"late".to_vec()),
            Field::Blob("DAT", b'A', b"contents".to_vec()),
            Field::Blob("XAT", b'A', xat),
        ]);
        a.file("next", b"after", &[]);
        let entries = read_all_entries(&a.finish()).unwrap();
        assert_eq!(entries[0].0.xattrs, vec![(b"name".to_vec(), b"v2".to_vec())]);
        assert_eq!(entries[0].1, b"contents");
        assert_eq!(entries[0].0.size, 8);
        assert_eq!(entries[1].1, b"after");
    }

    #[test]
    fn extended_attributes_after_contents_too_large_to_hold() {
        let mut a = Aar::new();
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'F')),
            Field::Text("PAT", b"big".to_vec()),
            Field::Raw("DAT", b'C', (MAX_BUFFERED + 1).to_le_bytes().to_vec()),
            Field::Blob("XAT", b'A', vec![0; 4]),
        ]);
        assert!(matches!(
            read_all_entries(&a.finish()),
            Err(FormatError::Unsupported { .. })
        ));
    }

    #[test]
    fn modification_times_in_both_shapes() {
        let mut a = Aar::new();
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'F')),
            Field::Text("PAT", b"seconds".to_vec()),
            Field::Raw("MTM", b'S', 1_779_350_222u64.to_le_bytes().to_vec()),
        ]);
        let mut t = 1_700_000_000u64.to_le_bytes().to_vec();
        t.extend(123_456_789u32.to_le_bytes());
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'D')),
            Field::Text("PAT", b"nanoseconds".to_vec()),
            Field::Raw("MTM", b'T', t),
        ]);
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'D')),
            Field::Text("PAT", b"none".to_vec()),
        ]);
        let entries = read_all_entries(&a.finish()).unwrap();
        assert_eq!(entries[0].0.mtime, Some((1_779_350_222, 0)));
        assert_eq!(entries[1].0.mtime, Some((1_700_000_000, 123_456_789)));
        assert_eq!(entries[2].0.mtime, None);
    }

    #[test]
    fn a_directory_a_file_a_link_and_extended_attributes() {
        let mut a = Aar::new();
        a.dir("");
        a.dir("usr");
        a.file("usr/a file", b"contents\n", &[]);
        a.symlink("usr/link", "a file");
        a.file(
            "usr/tagged",
            b"",
            &[
                ("com.apple.rootless", &b""[..]),
                ("com.example.note", &b"two\0parts"[..]),
            ],
        );
        let got = read_all_entries(&a.finish()).unwrap();
        let brief: Vec<_> = got.iter().map(|(e, d)| (e.kind, &e.path[..], e.size, &d[..])).collect();
        let row = |kind, path: &'static str, size, data: &'static str| (kind, path.as_bytes(), size, data.as_bytes());
        assert_eq!(
            brief,
            [
                row(EntryKind::Directory, "", 0, ""),
                row(EntryKind::Directory, "usr", 0, ""),
                row(EntryKind::File, "usr/a file", 9, "contents\n"),
                row(EntryKind::Symlink, "usr/link", 0, ""),
                row(EntryKind::File, "usr/tagged", 0, ""),
            ]
        );
        assert_eq!(got[3].0.link_target.as_deref(), Some(&b"a file"[..]));
        assert_eq!(got[2].0.link_target, None);
        assert_eq!(
            (got[2].0.uid, got[2].0.gid, got[2].0.mode, got[2].0.flags),
            (Some(0), Some(0), Some(0o644), Some(0))
        );
        assert_eq!(got[1].0.mode, Some(0o755));
        assert_eq!(
            got[4].0.xattrs,
            [
                (b"com.apple.rootless".to_vec(), vec![]),
                (b"com.example.note".to_vec(), b"two\0parts".to_vec())
            ]
        );
    }

    #[test]
    fn contents_not_read_are_stepped_over() {
        let mut a = Aar::new();
        a.file("one", &[1; 5000], &[]);
        a.file("two", &[2; 3000], &[]);
        a.file("three", b"3", &[]);
        let bytes = a.finish();
        let mut r = Reader::new(&bytes[..]);
        assert_eq!(r.next_entry().unwrap().unwrap().path, b"one");
        assert_eq!(r.next_entry().unwrap().unwrap().path, b"two");
        let mut part = [0u8; 100];
        r.data().read_exact(&mut part).unwrap();
        assert_eq!(part, [2; 100]);
        let last = r.next_entry().unwrap().unwrap();
        assert_eq!((last.path.as_slice(), last.size), (&b"three"[..], 1));
        let mut data = Vec::new();
        r.data().read_to_end(&mut data).unwrap();
        assert_eq!(data, b"3");
        assert!(r.next_entry().unwrap().is_none());
        assert!(r.next_entry().unwrap().is_none());
    }

    #[test]
    fn fields_this_reader_does_not_know_are_stepped_over_by_their_shape() {
        let mut a = Aar::with_magic(b"YAA1");
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'F')),
            Field::Flag("NEW"),
            Field::Int("IDX", 8, 77),
            Field::Raw("MTM", b'T', vec![0; 12]),
            Field::Raw("BTM", b'S', vec![0; 8]),
            Field::Raw("CKS", b'F', vec![0; 4]),
            Field::Raw("SH1", b'G', vec![0; 20]),
            Field::Raw("SH2", b'H', vec![0; 32]),
            Field::Raw("SH3", b'I', vec![0; 48]),
            Field::Raw("SH5", b'J', vec![0; 64]),
            Field::Blob("ACL", b'A', b"an access control list".to_vec()),
            Field::Text("PAT", b"dir/name".to_vec()),
            Field::Blob("DAT", b'C', b"the contents".to_vec()),
            Field::Blob("YEC", b'B', b"what follows the contents".to_vec()),
        ]);
        a.file("next", b"n", &[]);
        let got = read_all_entries(&a.finish()).unwrap();
        assert_eq!(
            (got[0].0.path.as_slice(), got[0].1.as_slice()),
            (&b"dir/name"[..], &b"the contents"[..])
        );
        assert_eq!(
            (got[1].0.path.as_slice(), got[1].1.as_slice()),
            (&b"next"[..], &b"n"[..])
        );
    }

    #[test]
    fn a_path_that_leaves_the_root_is_refused() {
        for path in ["/etc/passwd", "..", "../up", "a/../../b", "a/..", "a\0b"] {
            let mut a = Aar::new();
            a.file(path, b"x", &[]);
            match read_all_entries(&a.finish()) {
                Err(FormatError::Invalid {
                    what: "Apple Archive entry",
                    ..
                }) => {}
                other => panic!("{path:?}: {other:?}"),
            }
        }
        // names that only look like it
        for path in ["..a", "a..", "a/..b/c", "...", "a/b"] {
            let mut a = Aar::new();
            a.file(path, b"x", &[]);
            assert_eq!(
                read_all_entries(&a.finish()).unwrap()[0].0.path,
                path.as_bytes(),
                "{path:?}"
            );
        }
    }

    #[test]
    fn every_cut_is_an_error_or_a_shorter_archive() {
        let mut a = Aar::new();
        a.dir("d");
        a.file("d/f", &[7; 300], &[("k", &b"v"[..])]);
        a.symlink("d/l", "f");
        let bytes = a.finish();
        let whole = read_all_entries(&bytes).unwrap();
        for cut in 0..bytes.len() {
            match read_all_entries(&bytes[..cut]) {
                Err(FormatError::Truncated { .. }) => {}
                Ok(got) => assert!(got.len() < whole.len() && got[..] == whole[..got.len()], "cut at {cut}"),
                other => panic!("cut at {cut}: {other:?}"),
            }
        }
    }

    #[test]
    fn broken_headers() {
        assert!(matches!(
            read_all_entries(b"PK\x03\x04\0\0"),
            Err(FormatError::Invalid { offset: 0, .. })
        ));
        assert!(matches!(
            read_all_entries(b"AA01\x05\0"),
            Err(FormatError::Invalid { .. })
        ));
        // a field that runs past its header; a shape letter nobody has seen; no TYP; a number where text belongs
        assert!(matches!(
            read_all_entries(b"AA01\x0c\0PATP\xff\xff"),
            Err(FormatError::Invalid {
                what: "Apple Archive field",
                ..
            })
        ));
        assert!(matches!(
            read_all_entries(b"AA01\x0a\0TYPZ"),
            Err(FormatError::Unsupported { offset: 6, .. })
        ));
        let mut a = Aar::new();
        a.entry(&[Field::Text("PAT", b"x".to_vec())]);
        assert!(matches!(
            read_all_entries(&a.finish()),
            Err(FormatError::Invalid {
                what: "Apple Archive entry",
                ..
            })
        ));
        let mut a = Aar::new();
        a.entry(&[Field::Int("TYP", 1, u64::from(b'F')), Field::Int("PAT", 4, 1)]);
        assert!(matches!(
            read_all_entries(&a.finish()),
            Err(FormatError::Invalid {
                what: "Apple Archive field",
                ..
            })
        ));
        let mut a = Aar::new();
        a.entry(&[Field::Int("TYP", 1, u64::from(b'F')), Field::Int("UID", 8, u64::MAX)]);
        assert!(matches!(
            read_all_entries(&a.finish()),
            Err(FormatError::Invalid {
                what: "Apple Archive UID field",
                ..
            })
        ));
    }

    #[test]
    fn extended_attributes_that_lie_about_their_length() {
        let with = |blob: &[u8]| {
            let mut a = Aar::new();
            a.entry(&[
                Field::Int("TYP", 1, u64::from(b'F')),
                Field::Blob("XAT", b'B', blob.to_vec()),
            ]);
            read_all_entries(&a.finish())
        };
        assert_eq!(
            with(b"\x07\0\0\0k\0v").unwrap()[0].0.xattrs,
            [(b"k".to_vec(), b"v".to_vec())]
        );
        for blob in [&b"\x08\0\0\0k\0v"[..], b"\x03\0\0\0", b"\x06\0\0\0kv", b"\x07\0\0"] {
            assert!(
                matches!(
                    with(blob),
                    Err(FormatError::Invalid {
                        what: "Apple Archive extended attribute",
                        ..
                    })
                ),
                "{blob:?}"
            );
        }
        // attributes after the contents: the contents are held, the attributes come with the entry
        let mut a = Aar::new();
        a.entry(&[
            Field::Int("TYP", 1, u64::from(b'F')),
            Field::Blob("DAT", b'B', b"x".to_vec()),
            Field::Blob("XAT", b'B', b"\x07\0\0\0k\0v".to_vec()),
        ]);
        let entries = read_all_entries(&a.finish()).unwrap();
        assert_eq!(entries[0].0.xattrs, [(b"k".to_vec(), b"v".to_vec())]);
        assert_eq!(entries[0].1, b"x");
    }
}
