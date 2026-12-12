// SPDX-License-Identifier: GPL-2.0-only
//! The mtree(5) text Apple ships as the manifest of a sealed system volume.
//!
//! It is the nested form: a directory's entry is followed by its children and closed by a line `..`; `/set` gives
//! keywords their defaults; a line that ends in a backslash goes on in the next. Names are vis(3)-encoded. For
//! macOS 26.0 (25A353) the keywords are `type` (default `file`), `inode`, `siblingid`, `nxattr` and `xattrsdigest`,
//! and times on a few entries: there is no owner, mode, size or link target in it. Keywords not named here are
//! passed over.
use std::io::BufRead;

use crate::FormatError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
    /// Another `type=`: `char`, `block`, `fifo`, `socket`.
    Other(String),
}

impl Kind {
    /// As the manifest writes it.
    pub fn name(&self) -> &str {
        match self {
            Kind::File => "file",
            Kind::Dir => "dir",
            Kind::Link => "link",
            Kind::Other(name) => name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    /// From the tree's root, which is the empty path; the bytes of the names, not their vis(3) form.
    pub path: Vec<u8>,
    /// `None`: neither the entry nor a `/set` says.
    pub kind: Option<Kind>,
    /// The file's number on Apple's volume: names with the same one are hard links to one file.
    pub inode: Option<u64>,
    pub sibling_id: Option<u64>,
    pub nxattr: Option<u32>,
    pub xattrs_digest: Option<Vec<u8>>,
}

/// Turns the manifest's lines into records, one line at a time.
#[derive(Default)]
pub struct Parser {
    defaults: Vec<(Vec<u8>, Vec<u8>)>,
    /// the names of the directories the next entry is in; the root's is empty
    stack: Vec<Vec<u8>>,
    /// the lines so far of an entry that goes on
    pending: Vec<u8>,
    pending_at: u64,
    offset: u64,
}

impl Parser {
    pub fn new() -> Self {
        Parser::default()
    }

    /// Takes the next line, with or without its newline. A record comes back when the line ends an entry.
    pub fn line(&mut self, line: &[u8]) -> Result<Option<Record>, FormatError> {
        let at = self.offset;
        self.offset += line.len() as u64;
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        if self.pending.is_empty() {
            self.pending_at = at;
        }
        if let Some(more) = line.strip_suffix(b"\\") {
            self.pending.extend_from_slice(more);
            self.pending.push(b' ');
            return Ok(None);
        }
        self.pending.extend_from_slice(line);
        let whole = std::mem::take(&mut self.pending);
        self.entry(&whole, self.pending_at)
    }

    /// After the last line: an entry that was still going on.
    pub fn finish(&mut self) -> Result<Option<Record>, FormatError> {
        let whole = std::mem::take(&mut self.pending);
        self.entry(&whole, self.pending_at)
    }

    fn entry(&mut self, line: &[u8], at: u64) -> Result<Option<Record>, FormatError> {
        let mut words = line.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
        let Some(first) = words.next() else {
            return Ok(None);
        };
        if first.starts_with(b"#") {
            return Ok(None);
        }
        let pair = |word: &[u8]| match word.iter().position(|&b| b == b'=') {
            Some(eq) => (word[..eq].to_vec(), word[eq + 1..].to_vec()),
            None => (word.to_vec(), Vec::new()),
        };
        match first {
            b"/set" => {
                for (key, value) in words.map(pair) {
                    self.defaults.retain(|(k, _)| *k != key);
                    self.defaults.push((key, value));
                }
                return Ok(None);
            }
            b"/unset" => {
                for word in words {
                    self.defaults.retain(|(k, _)| k != word);
                }
                return Ok(None);
            }
            b".." => {
                if self.stack.pop().is_none() {
                    return Err(FormatError::invalid("mtree line", at, "'..' above the root"));
                }
                return Ok(None);
            }
            _ => {}
        }
        let name = unvis(first, at)?;
        let root = name == b"." && self.stack.is_empty();
        if !root && (name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') || name.contains(&0)) {
            let detail = format!("the name {:?}", String::from_utf8_lossy(&name));
            return Err(FormatError::invalid("mtree line", at, detail));
        }
        let mut keywords = self.defaults.clone();
        keywords.extend(words.map(pair));
        let mut record = Record::default();
        for (key, value) in &keywords {
            let number = |what: &'static str| {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|text| text.parse::<u64>().ok())
                    .ok_or_else(|| FormatError::invalid(what, at, String::from_utf8_lossy(value)))
            };
            match key.as_slice() {
                b"type" => {
                    record.kind = Some(match value.as_slice() {
                        b"file" => Kind::File,
                        b"dir" => Kind::Dir,
                        b"link" => Kind::Link,
                        other => Kind::Other(String::from_utf8_lossy(other).into_owned()),
                    })
                }
                b"inode" => record.inode = Some(number("mtree inode")?),
                b"siblingid" => record.sibling_id = Some(number("mtree siblingid")?),
                b"nxattr" => {
                    let n = number("mtree nxattr")?;
                    let Ok(n) = u32::try_from(n) else {
                        return Err(FormatError::invalid("mtree nxattr", at, n.to_string()));
                    };
                    record.nxattr = Some(n);
                }
                b"xattrsdigest" => record.xattrs_digest = Some(value.clone()),
                _ => {}
            }
        }
        if !root {
            for dir in self.stack.iter().filter(|dir| !dir.is_empty()) {
                record.path.extend_from_slice(dir);
                record.path.push(b'/');
            }
            record.path.extend_from_slice(&name);
        }
        if record.kind == Some(Kind::Dir) {
            self.stack.push(if root { Vec::new() } else { name });
        }
        Ok(Some(record))
    }
}

/// A name as it is on the disk, from its vis(3) form.
fn unvis(text: &[u8], at: u64) -> Result<Vec<u8>, FormatError> {
    let bad = |escape: &[u8]| {
        let detail = format!(
            "the escape {:?} in {:?}",
            String::from_utf8_lossy(escape),
            String::from_utf8_lossy(text)
        );
        FormatError::invalid("mtree line", at, detail)
    };
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&b, after)) = rest.split_first() {
        if b != b'\\' {
            out.push(b);
            rest = after;
            continue;
        }
        let octal = after.len() >= 3 && after[..3].iter().all(|d| (b'0'..=b'7').contains(d));
        let used = match after {
            _ if octal => {
                let value = after[..3].iter().fold(0u32, |v, d| v * 8 + u32::from(d - b'0'));
                out.push(u8::try_from(value).map_err(|_| bad(&rest[..4]))?);
                3
            }
            [b'M', b'-', c, ..] => {
                out.push(c | 0x80);
                3
            }
            [b'M', b'^', c, ..] => {
                out.push(if *c == b'?' { 0xff } else { (c & 0x1f) | 0x80 });
                3
            }
            [b'^', c, ..] => {
                out.push(if *c == b'?' { 0x7f } else { c & 0x1f });
                2
            }
            [c, ..] => {
                out.push(match *c {
                    b'\\' => b'\\',
                    b's' => b' ',
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'v' => 0x0b,
                    b'f' => 0x0c,
                    b'E' => 0x1b,
                    b'0' => 0,
                    _ => return Err(bad(&rest[..2])),
                });
                1
            }
            [] => return Err(bad(rest)),
        };
        rest = &after[used..];
    }
    Ok(out)
}

/// The records of a manifest read from `lines`.
pub fn records<R: BufRead>(lines: R) -> Records<R> {
    Records {
        lines,
        parser: Parser::new(),
        line: Vec::new(),
        ended: false,
    }
}

pub struct Records<R> {
    lines: R,
    parser: Parser,
    line: Vec<u8>,
    ended: bool,
}

impl<R: BufRead> Iterator for Records<R> {
    type Item = Result<Record, FormatError>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.ended {
            self.line.clear();
            let step = match self.lines.read_until(b'\n', &mut self.line) {
                Ok(0) => {
                    self.ended = true;
                    self.parser.finish()
                }
                Ok(_) => self.parser.line(&self.line),
                Err(e) => Err(e.into()),
            };
            match step {
                Ok(None) => {}
                Ok(Some(record)) => return Some(Ok(record)),
                Err(e) => {
                    self.ended = true;
                    return Some(Err(e));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Vec<Record>, FormatError> {
        records(text.as_bytes()).collect()
    }

    fn brief(text: &str) -> Vec<(String, String, u64)> {
        parse(text)
            .unwrap()
            .into_iter()
            .map(|r| {
                (
                    String::from_utf8(r.path).unwrap(),
                    r.kind.unwrap().name().to_string(),
                    r.inode.unwrap_or(0),
                )
            })
            .collect()
    }

    const TREE: &str = "#\t   user: root\n\
        \n\
        /set type=file xattrsdigest=none.0\n\
        .               type=dir time=1757231558.000000000 \\\n\
        \t\tinode=2 siblingid=0 nxattr=0\n\
        \x20   .file           inode=18 siblingid=0 nxattr=0\n\
        \n\
        # ./usr\n\
        \x20   usr             type=dir inode=20 siblingid=0 nxattr=0\n\
        \x20       lib             type=dir inode=21 siblingid=0 nxattr=0\n\
        \x20           a\\040b.dylib \\\n\
        \x20               xattrsdigest=Zm9v.1 inode=30 \\\n\
        \x20               siblingid=1152921500311879701 nxattr=1\n\
        \x20       # ./usr/lib\n\
        \x20       ..\n\
        \x20       same            inode=30 siblingid=1152921500311879702 nxattr=1\n\
        \x20   ..\n\
        \x20   etc             type=link inode=40 siblingid=0 nxattr=0\n\
        ..\n";

    #[test]
    fn the_nested_form_with_defaults_and_continued_lines() {
        assert_eq!(
            brief(TREE),
            [
                ("".to_string(), "dir".to_string(), 2),
                (".file".to_string(), "file".to_string(), 18),
                ("usr".to_string(), "dir".to_string(), 20),
                ("usr/lib".to_string(), "dir".to_string(), 21),
                ("usr/lib/a b.dylib".to_string(), "file".to_string(), 30),
                ("usr/same".to_string(), "file".to_string(), 30),
                ("etc".to_string(), "link".to_string(), 40),
            ]
        );
        let all = parse(TREE).unwrap();
        assert_eq!(all[4].sibling_id, Some(1152921500311879701));
        assert_eq!(
            (all[4].nxattr, all[4].xattrs_digest.as_deref()),
            (Some(1), Some(&b"Zm9v.1"[..]))
        );
        assert_eq!(
            (all[1].nxattr, all[1].xattrs_digest.as_deref()),
            (Some(0), Some(&b"none.0"[..]))
        );
    }

    #[test]
    fn names_come_back_as_their_bytes() {
        let name = |vis: &str| parse(&format!(". type=dir\n{vis} type=file\n")).map(|r| r[1].path.clone());
        assert_eq!(name(r"a\040b").unwrap(), b"a b");
        assert_eq!(name(r"back\\slash").unwrap(), b"back\\slash");
        assert_eq!(name(r"\M-C\M-)t\M^X").unwrap(), [0xc3, 0xa9, b't', 0x98]);
        assert_eq!(name(r"tab\there\^A\^?\sx").unwrap(), b"tab\there\x01\x7f x");
        assert_eq!(name(r"\303\251").unwrap(), "é".as_bytes());
        assert_eq!(name("é\u{3000}中").unwrap(), "é\u{3000}中".as_bytes());
        for vis in [r"\777", r"\q", "end\\\\\\"] {
            assert!(
                matches!(name(vis), Err(FormatError::Invalid { what: "mtree line", .. })),
                "{vis}"
            );
        }
    }

    #[test]
    fn set_and_unset() {
        let text = "/set type=dir nxattr=3\n. inode=1\n/unset nxattr\n/set type=file\nf inode=2\n/set type=socket\ns\n";
        let all = parse(text).unwrap();
        assert_eq!((all[0].kind.clone(), all[0].nxattr), (Some(Kind::Dir), Some(3)));
        assert_eq!(
            (all[1].kind.clone(), all[1].nxattr, all[1].path.as_slice()),
            (Some(Kind::File), None, &b"f"[..])
        );
        assert_eq!(all[2].kind, Some(Kind::Other("socket".to_string())));
        assert_eq!(parse("x inode=5\n").unwrap()[0].kind, None);
    }

    #[test]
    fn a_tree_without_a_root_entry_keeps_its_first_directory_in_the_paths() {
        assert_eq!(
            brief("usr type=dir\nbin type=dir\nls type=file\n..\n..\n")[2].0,
            "usr/bin/ls"
        );
    }

    #[test]
    fn lines_that_are_not_a_tree() {
        for (text, at) in [
            ("..\n", 0),
            (". type=dir\n..\n..\n", 14),
            (". type=dir\na/b type=file\n", 11),
            (". type=dir\n. type=dir\n", 11),
            (". type=dir\nf inode=x\n", 11),
            (". type=dir\nf inode=-1\n", 11),
            (". type=dir\nf nxattr=4294967296\n", 11),
            ("# c\n. type=dir \\\n inode=1 \\\n inode=2x\n", 4),
        ] {
            match parse(text) {
                Err(FormatError::Invalid { offset, .. }) => assert_eq!(offset, at, "{text:?}"),
                other => panic!("{text:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn the_last_line_may_lack_its_newline_or_still_go_on() {
        assert_eq!(
            brief(". type=dir\n/set type=file\nf inode=7"),
            [
                ("".to_string(), "dir".to_string(), 0),
                ("f".to_string(), "file".to_string(), 7)
            ]
        );
        let all = parse(". type=dir\n/set type=file\nf inode=7 \\\n").unwrap();
        assert_eq!((all[1].path.as_slice(), all[1].inode), (&b"f"[..], Some(7)));
        assert_eq!(parse("").unwrap(), []);
        assert_eq!(parse("\n# only a comment").unwrap(), []);
    }
}
