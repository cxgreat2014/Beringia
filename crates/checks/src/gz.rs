// SPDX-License-Identifier: GPL-2.0-only
//! A gzip file's text lines as `gzip.open(path, "rt", errors="replace")` gave them to logcheck.py and login_check.py:
//! one member after another (zero bytes between members skipped), invalid UTF-8 replaced, \r\n and a lone \r read as
//! \n. Its errors are told apart as Python's were, because login_check.py caught an OSError (a file it cannot open,
//! one that is not gzip, a bad checksum) but not a file cut short (EOFError) or a corrupt stream (zlib.error).
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};

use flate2::bufread::GzDecoder;

use crate::py::{self, Lines};

/// What kind of Python exception an error was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// OSError (gzip.BadGzipFile is one).
    Os,
    /// EOFError, zlib.error: not an OSError.
    Other,
}

/// An error reading the file: its kind and Python's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
}

const EOF: &str = "Compressed file ended before the end-of-stream marker was reached";

/// `repr(bytes)`.
fn repr_bytes(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut s = format!("b{quote}");
    for &c in b {
        match c {
            b'\\' => s.push_str("\\\\"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            b'\t' => s.push_str("\\t"),
            c if c as char == quote => {
                s.push('\\');
                s.push(c as char);
            }
            0x20..=0x7e => s.push(c as char),
            c => s.push_str(&format!("\\x{c:02x}")),
        }
    }
    s.push(quote);
    s
}

/// A member's input: its magic, read to look at it, then the rest of the file.
type Input = io::Chain<io::Cursor<Vec<u8>>, BufReader<File>>;

/// The decompressed bytes of the members, one after another.
struct Members {
    reader: Option<BufReader<File>>,
    member: Option<GzDecoder<Input>>,
}

impl Members {
    /// The next member's start: zero padding skipped, then its magic; false at the end of the file.
    fn next_member(&mut self, first: bool) -> io::Result<bool> {
        let mut r = self.reader.take().expect("a reader between members");
        if !first {
            loop {
                let buf = r.fill_buf()?;
                let zeros = buf.iter().take_while(|&&b| b == 0).count();
                let len = buf.len();
                r.consume(zeros);
                if zeros < len || len == 0 {
                    break;
                }
            }
        }
        let mut magic = Vec::new();
        while magic.len() < 2 {
            let buf = r.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            let n = buf.len().min(2 - magic.len());
            magic.extend_from_slice(&buf[..n]);
            r.consume(n);
        }
        if magic.is_empty() {
            self.reader = Some(r);
            return Ok(false);
        }
        if magic != [0x1f, 0x8b] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Not a gzipped file ({})", repr_bytes(&magic)),
            ));
        }
        // the decoder reads the header itself, the magic first
        self.member = Some(GzDecoder::new(io::Cursor::new(magic).chain(r)));
        Ok(true)
    }
}

impl Read for Members {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let Some(m) = self.member.as_mut() else {
                return Ok(0);
            };
            let n = m.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let m = self.member.take().unwrap();
            self.reader = Some(m.into_inner().into_inner().1);
            if !self.next_member(false)? {
                return Ok(0);
            }
        }
    }
}

/// An io::Error of the decompression as the Python exception it was.
fn classify(e: &io::Error) -> Error {
    let text = e.to_string();
    if e.kind() == io::ErrorKind::UnexpectedEof {
        return Error {
            kind: Kind::Other,
            message: EOF.into(),
        };
    }
    if text.starts_with("Not a gzipped file") {
        return Error {
            kind: Kind::Os,
            message: text,
        };
    }
    if text.contains("header") || text.contains("checksum") || text.contains("footer") || text.contains("crc") {
        return Error {
            kind: Kind::Os,
            message: format!("not a valid gzip member: {text}"),
        };
    }
    if e.raw_os_error().is_some() {
        return Error {
            kind: Kind::Os,
            message: text,
        };
    }
    Error {
        kind: Kind::Other,
        message: format!("Error -3 while decompressing data: {text}"),
    }
}

/// The lines of a gzip file, read one at a time.
pub struct GzLines {
    lines: Lines<BufReader<Members>>,
}

impl GzLines {
    /// The file opened: an error if it cannot be opened, or a directory.
    pub fn open(path: &str) -> Result<GzLines, Error> {
        let os = |e: &io::Error| Error {
            kind: Kind::Os,
            message: py::os_error(e, path),
        };
        let f = File::open(path).map_err(|e| os(&e))?;
        if f.metadata().map(|m| m.is_dir()).unwrap_or(false) {
            return Err(os(&io::Error::from_raw_os_error(21)));
        }
        let mut m = Members {
            reader: Some(BufReader::new(f)),
            member: None,
        };
        m.next_member(true).map_err(|e| classify(&e))?;
        Ok(GzLines {
            lines: Lines::new(BufReader::new(m)),
        })
    }

    /// The next line, with its \n; None at the end.
    pub fn next_line(&mut self) -> Result<Option<String>, Error> {
        self.lines.next_line().map_err(|e| classify(&e))
    }
}
