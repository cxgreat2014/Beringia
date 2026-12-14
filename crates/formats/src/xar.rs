// SPDX-License-Identifier: GPL-2.0-only
//! `xar`: the archive inside a `.pkg` (Apple's installer packages, the Kernel Debug Kit).
//!
//! Layout: a header (`xar!`, its own size, version, the table of contents' sizes compressed and not, the checksum
//! algorithm), the table of contents as zlib-compressed XML, then the heap that the TOC's `<data>` elements point
//! into (offset from the heap's start, length as stored, size when extracted, an encoding). Files nest inside
//! directories in the XML; a path is the names joined with `/`. Only the encodings Apple's packages use are read:
//! `application/octet-stream` (stored) and `application/x-gzip` (a zlib stream, despite the name).
//!
//! The signature and the checksums are not checked here: whoever needs them reads them from the TOC.
use std::io::{self, Read, Seek, SeekFrom};

use crate::error::read_all;
use crate::FormatError;

/// A TOC past this is refused: it is read into memory whole.
const MAX_TOC: u64 = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Stored,
    Zlib,
}

/// Where a file's bytes are in the heap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Data {
    /// from the heap's start
    pub offset: u64,
    /// as stored
    pub length: u64,
    /// when extracted
    pub size: u64,
    pub encoding: Encoding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
    pub data: Option<Data>,
}

pub struct Archive<R> {
    inner: R,
    heap: u64,
    entries: Vec<Entry>,
    toc: String,
}

impl<R: Read + Seek> Archive<R> {
    pub fn open(mut inner: R) -> Result<Self, FormatError> {
        let mut head = [0u8; 28];
        read_all(&mut inner, &mut head, "xar header", 0)?;
        if &head[..4] != b"xar!" {
            return Err(FormatError::invalid(
                "xar header",
                0,
                format!("starts with {:02x?}", &head[..4]),
            ));
        }
        let header_size = u16::from_be_bytes([head[4], head[5]]) as u64;
        if header_size < 28 {
            return Err(FormatError::invalid(
                "xar header",
                4,
                format!("a header of {header_size} bytes"),
            ));
        }
        let toc_stored = u64::from_be_bytes(head[8..16].try_into().expect("8 bytes"));
        let toc_size = u64::from_be_bytes(head[16..24].try_into().expect("8 bytes"));
        if toc_stored > MAX_TOC || toc_size > MAX_TOC {
            let detail = format!("a table of contents of {toc_stored} bytes stored, {toc_size} extracted");
            return Err(FormatError::unsupported("xar header", 8, detail));
        }
        inner.seek(SeekFrom::Start(header_size))?;
        let mut stored = vec![0u8; toc_stored as usize];
        read_all(&mut inner, &mut stored, "xar table of contents", header_size)?;
        let mut toc = String::with_capacity(toc_size as usize);
        let mut z = flate2::read::ZlibDecoder::new(&stored[..]).take(toc_size + 1);
        if let Err(e) = z.read_to_string(&mut toc) {
            return Err(FormatError::invalid(
                "xar table of contents",
                header_size,
                format!("zlib/UTF-8: {e}"),
            ));
        }
        if toc.len() as u64 != toc_size {
            let detail = format!("extracts to {} bytes, the header says {toc_size}", toc.len());
            return Err(FormatError::invalid("xar table of contents", header_size, detail));
        }
        let entries = parse_toc(&toc, header_size)?;
        Ok(Archive {
            inner,
            heap: header_size + toc_stored,
            entries,
            toc,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn find(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.path == path)
    }

    /// The table of contents, as XML.
    pub fn toc(&self) -> &str {
        &self.toc
    }

    /// The extracted bytes of `entry`. The reader ends after `data.size` bytes and fails if the stored bytes give
    /// another size.
    pub fn open_entry(&mut self, entry: &Entry) -> Result<EntryReader<'_>, FormatError> {
        let Some(d) = entry.data.clone() else {
            return Err(FormatError::invalid(
                "xar entry",
                0,
                format!("{} has no data", entry.path),
            ));
        };
        let at = self
            .heap
            .checked_add(d.offset)
            .ok_or_else(|| FormatError::invalid("xar entry", 0, "offset"))?;
        self.inner.seek(SeekFrom::Start(at))?;
        let stored = (&mut self.inner).take(d.length);
        let body: Box<dyn Read + '_> = match d.encoding {
            Encoding::Stored => Box::new(stored),
            Encoding::Zlib => Box::new(flate2::read::ZlibDecoder::new(stored)),
        };
        Ok(EntryReader {
            body,
            left: d.size,
            at,
            path: entry.path.clone(),
            extra_checked: false,
        })
    }
}

pub struct EntryReader<'a> {
    body: Box<dyn Read + 'a>,
    left: u64,
    at: u64,
    path: String,
    extra_checked: bool,
}

impl Read for EntryReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            if !self.extra_checked {
                self.extra_checked = true;
                let mut one = [0u8; 1];
                if self.body.read(&mut one)? != 0 {
                    let detail = format!("{} extracts to more than its size", self.path);
                    return Err(FormatError::invalid("xar entry", self.at, detail).into());
                }
            }
            return Ok(0);
        }
        let want = buf.len().min(self.left.min(usize::MAX as u64) as usize);
        let n = self.body.read(&mut buf[..want])?;
        if n == 0 {
            let detail = format!("{} ends {} bytes before its size", self.path, self.left);
            return Err(FormatError::invalid("xar entry", self.at, detail).into());
        }
        self.left -= n as u64;
        Ok(n)
    }
}

fn parse_toc(toc: &str, at: u64) -> Result<Vec<Entry>, FormatError> {
    let doc = roxmltree::Document::parse(toc)
        .map_err(|e| FormatError::invalid("xar table of contents", at, format!("XML: {e}")))?;
    let root = doc.root_element();
    let toc_el = root
        .children()
        .find(|n| n.has_tag_name("toc"))
        .ok_or_else(|| FormatError::invalid("xar table of contents", at, "no <toc>"))?;
    let mut out = Vec::new();
    walk(toc_el, "", &mut out, at)?;
    Ok(out)
}

fn text<'a>(n: roxmltree::Node<'a, 'a>, tag: &str) -> Option<&'a str> {
    n.children().find(|c| c.has_tag_name(tag)).and_then(|c| c.text())
}

fn number(n: roxmltree::Node, tag: &str, path: &str, at: u64) -> Result<u64, FormatError> {
    let t =
        text(n, tag).ok_or_else(|| FormatError::invalid("xar table of contents", at, format!("{path}: no <{tag}>")))?;
    t.trim()
        .parse()
        .map_err(|_| FormatError::invalid("xar table of contents", at, format!("{path}: <{tag}> is {t:?}")))
}

fn walk(parent: roxmltree::Node, prefix: &str, out: &mut Vec<Entry>, at: u64) -> Result<(), FormatError> {
    for f in parent.children().filter(|n| n.has_tag_name("file")) {
        let name = text(f, "name").unwrap_or("");
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(FormatError::invalid(
                "xar table of contents",
                at,
                format!("a file named {name:?}"),
            ));
        }
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        let kind = match text(f, "type").unwrap_or("file") {
            "file" => Kind::File,
            "directory" => Kind::Directory,
            "symlink" => Kind::Symlink,
            _ => Kind::Other,
        };
        let data = match f.children().find(|c| c.has_tag_name("data")) {
            None => None,
            Some(d) => {
                let style = d
                    .children()
                    .find(|c| c.has_tag_name("encoding"))
                    .and_then(|e| e.attribute("style"))
                    .unwrap_or("application/octet-stream");
                let encoding = match style {
                    "application/octet-stream" => Encoding::Stored,
                    "application/x-gzip" => Encoding::Zlib,
                    other => {
                        return Err(FormatError::unsupported(
                            "xar entry",
                            at,
                            format!("{path}: encoding {other}"),
                        ))
                    }
                };
                Some(Data {
                    offset: number(d, "offset", &path, at)?,
                    length: number(d, "length", &path, at)?,
                    size: number(d, "size", &path, at)?,
                    encoding,
                })
            }
        };
        out.push(Entry {
            path: path.clone(),
            kind,
            data,
        });
        walk(f, &path, out, at)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    /// A xar archive with the given files (path, bytes, compressed?), directories made from the paths.
    pub(crate) fn build(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut heap = Vec::new();
        // a nested XML tree from the paths
        fn file_xml(name: &str, id: &mut u32, inner: &str) -> String {
            *id += 1;
            format!("<file id=\"{id}\"><name>{name}</name>{inner}</file>")
        }
        let mut id = 0u32;
        let mut tree: std::collections::BTreeMap<String, Vec<(String, String)>> = Default::default();
        for (path, bytes, z) in files {
            let stored = if *z {
                let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(bytes).unwrap();
                e.finish().unwrap()
            } else {
                bytes.to_vec()
            };
            let style = if *z {
                "application/x-gzip"
            } else {
                "application/octet-stream"
            };
            let data = format!(
                "<type>file</type><data><offset>{}</offset><length>{}</length><size>{}</size><encoding style=\"{style}\"/></data>",
                heap.len(),
                stored.len(),
                bytes.len()
            );
            heap.extend(stored);
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            tree.entry(dir.to_string()).or_default().push((name.to_string(), data));
        }
        fn emit(dir: &str, tree: &std::collections::BTreeMap<String, Vec<(String, String)>>, id: &mut u32) -> String {
            let mut s = String::new();
            let subdirs: std::collections::BTreeSet<String> = tree
                .keys()
                .filter_map(|k| {
                    let rest = if dir.is_empty() {
                        k.as_str()
                    } else {
                        k.strip_prefix(&format!("{dir}/"))?
                    };
                    (!rest.is_empty() && k != dir).then(|| rest.split('/').next().unwrap().to_string())
                })
                .collect();
            for sd in subdirs {
                let full = if dir.is_empty() {
                    sd.clone()
                } else {
                    format!("{dir}/{sd}")
                };
                let inner = format!("<type>directory</type>{}", emit(&full, tree, id));
                s += &file_xml(&sd, id, &inner);
            }
            for (name, data) in tree.get(dir).into_iter().flatten() {
                s += &file_xml(name, id, data);
            }
            s
        }
        let toc = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xar><toc>{}</toc></xar>",
            emit("", &tree, &mut id)
        );
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(toc.as_bytes()).unwrap();
        let ztoc = e.finish().unwrap();
        let mut out = b"xar!".to_vec();
        out.extend(28u16.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend((ztoc.len() as u64).to_be_bytes());
        out.extend((toc.len() as u64).to_be_bytes());
        out.extend(1u32.to_be_bytes());
        out.extend(ztoc);
        out.extend(heap);
        out
    }

    fn read(a: &mut Archive<Cursor<Vec<u8>>>, path: &str) -> Result<Vec<u8>, FormatError> {
        let e = a.find(path).cloned().expect("listed");
        let mut v = Vec::new();
        a.open_entry(&e)?.read_to_end(&mut v)?;
        Ok(v)
    }

    #[test]
    fn lists_nested_files_and_reads_stored_and_zlib_data() {
        let bytes = build(&[
            ("KDK.pkg/Payload", b"pbzx-bytes", false),
            ("KDK.pkg/Bom", b"bom bom bom bom", true),
            ("Distribution", b"<x/>", false),
        ]);
        let mut a = Archive::open(Cursor::new(bytes)).unwrap();
        let paths: Vec<&str> = a.entries().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["KDK.pkg", "KDK.pkg/Payload", "KDK.pkg/Bom", "Distribution"]);
        assert_eq!(a.find("KDK.pkg").unwrap().kind, Kind::Directory);
        assert_eq!(read(&mut a, "KDK.pkg/Payload").unwrap(), b"pbzx-bytes");
        assert_eq!(read(&mut a, "KDK.pkg/Bom").unwrap(), b"bom bom bom bom");
        assert_eq!(read(&mut a, "Distribution").unwrap(), b"<x/>");
        assert!(a.toc().contains("<toc>"));
    }

    #[test]
    fn a_size_that_does_not_match_the_stored_bytes_is_an_error() {
        let bytes = build(&[("a", b"0123456789", false)]);
        let mut a = Archive::open(Cursor::new(bytes)).unwrap();
        let mut e = a.find("a").cloned().unwrap();
        e.data.as_mut().unwrap().size = 20;
        let mut v = Vec::new();
        assert!(a.open_entry(&e).unwrap().read_to_end(&mut v).is_err());
        e.data.as_mut().unwrap().size = 4;
        let mut v = Vec::new();
        assert!(a.open_entry(&e).unwrap().read_to_end(&mut v).is_err());
    }

    #[test]
    fn headers_and_tables_that_lie() {
        assert!(matches!(
            Archive::open(Cursor::new(b"xyz!".repeat(8))),
            Err(FormatError::Invalid { .. })
        ));
        let mut bytes = build(&[("a", b"x", false)]);
        bytes[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(matches!(
            Archive::open(Cursor::new(bytes)),
            Err(FormatError::Unsupported { .. })
        ));
        let mut bytes = build(&[("a", b"x", false)]);
        bytes[16..24].copy_from_slice(&3u64.to_be_bytes());
        assert!(matches!(
            Archive::open(Cursor::new(bytes)),
            Err(FormatError::Invalid { .. })
        ));
        assert!(matches!(
            Archive::open(Cursor::new(b"xar!".to_vec())),
            Err(FormatError::Truncated { .. })
        ));
    }
}
