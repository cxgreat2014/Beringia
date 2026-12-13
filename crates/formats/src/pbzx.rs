// SPDX-License-Identifier: GPL-2.0-only
//! `pbzx`: a stream cut into chunks, each compressed with xz by itself (the payloads of Apple's packages and of the
//! update's `payloadv2/payload.NNN`).
//!
//! Layout, big-endian: the four bytes `pbzx`, the chunk size (8 bytes), then for each chunk two 8-byte fields (flags
//! and the stored length) and the stored bytes. A chunk that does not start with xz's magic is stored as it is.
use std::io::{self, Read};

use crate::error::{read_all, read_or_end};
use crate::FormatError;

/// A stored chunk past this is refused: the reader holds one chunk in memory.
const MAX_CHUNK: u64 = 256 << 20;
const XZ_MAGIC: &[u8] = b"\xfd7zXZ\0";

pub struct Reader<R> {
    inner: R,
    chunk: Vec<u8>,
    stored: Vec<u8>,
    pos: usize,
    offset: u64,
}

impl<R: Read> Reader<R> {
    pub fn new(mut inner: R) -> Result<Self, FormatError> {
        let mut head = [0u8; 12];
        read_all(&mut inner, &mut head, "pbzx header", 0)?;
        if &head[..4] != b"pbzx" {
            return Err(FormatError::invalid(
                "pbzx header",
                0,
                format!("starts with {:02x?}", &head[..4]),
            ));
        }
        Ok(Reader {
            inner,
            chunk: Vec::new(),
            stored: Vec::new(),
            pos: 0,
            offset: 12,
        })
    }

    fn next_chunk(&mut self) -> Result<bool, FormatError> {
        let at = self.offset;
        let mut head = [0u8; 16];
        if !read_or_end(&mut self.inner, &mut head, "pbzx chunk header", at)? {
            return Ok(false);
        }
        let stored = u64::from_be_bytes(head[8..].try_into().expect("8 bytes"));
        if stored == 0 || stored > MAX_CHUNK {
            return Err(FormatError::invalid(
                "pbzx chunk header",
                at,
                format!("{stored} bytes stored"),
            ));
        }
        let data_at = at + 16;
        self.stored.resize(stored as usize, 0);
        read_all(&mut self.inner, &mut self.stored, "pbzx chunk", data_at)?;
        self.offset = data_at + stored;
        self.chunk.clear();
        self.pos = 0;
        if !self.stored.starts_with(XZ_MAGIC) {
            std::mem::swap(&mut self.chunk, &mut self.stored);
            return Ok(true);
        }
        let mut input = io::BufReader::new(&self.stored[..]);
        if let Err(e) = lzma_rs::xz_decompress(&mut input, &mut self.chunk) {
            return Err(FormatError::invalid("pbzx chunk", data_at, format!("xz: {e:?}")));
        }
        Ok(true)
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.pos == self.chunk.len() {
            if !self.next_chunk()? {
                return Ok(0);
            }
        }
        let n = buf.len().min(self.chunk.len() - self.pos);
        buf[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A pbzx stream of these chunks, each xz-compressed or stored.
    pub(crate) fn build(chunks: &[(&[u8], bool)]) -> Vec<u8> {
        let mut out = b"pbzx".to_vec();
        out.extend((16u64 << 20).to_be_bytes());
        for (bytes, xz) in chunks {
            let stored = if *xz {
                let mut v = Vec::new();
                lzma_rs::xz_compress(&mut &bytes[..], &mut v).unwrap();
                v
            } else {
                bytes.to_vec()
            };
            out.extend((1u64 << 24).to_be_bytes());
            out.extend((stored.len() as u64).to_be_bytes());
            out.extend(stored);
        }
        out
    }

    fn unpack(b: &[u8]) -> Result<Vec<u8>, FormatError> {
        let mut v = Vec::new();
        Reader::new(b)?.read_to_end(&mut v)?;
        Ok(v)
    }

    #[test]
    fn xz_and_stored_chunks_come_out_in_order() {
        let a = b"hello ".repeat(1000);
        let b = b"stored".to_vec();
        let got = unpack(&build(&[(&a, true), (&b, false), (b"!", true)])).unwrap();
        assert_eq!(got, [a, b, b"!".to_vec()].concat());
        assert_eq!(unpack(&build(&[])).unwrap(), b"");
    }

    #[test]
    fn broken_streams_are_errors_with_offsets() {
        assert!(matches!(
            unpack(b"pbze\0\0\0\0\0\0\0\0"),
            Err(FormatError::Invalid {
                what: "pbzx header",
                ..
            })
        ));
        let mut s = build(&[(b"abc", false)]);
        s.truncate(s.len() - 1);
        assert!(matches!(
            unpack(&s),
            Err(FormatError::Truncated {
                what: "pbzx chunk",
                offset: 28
            })
        ));
        let mut s = b"pbzx".to_vec();
        s.extend(0u64.to_be_bytes());
        s.extend(0u64.to_be_bytes());
        s.extend(u64::MAX.to_be_bytes());
        assert!(matches!(
            unpack(&s),
            Err(FormatError::Invalid {
                what: "pbzx chunk header",
                offset: 12,
                ..
            })
        ));
        // a chunk that starts with xz's magic but is not xz
        let s = build(&[(b"\xfd7zXZ\0 not really xz", false)]);
        assert!(matches!(
            unpack(&s),
            Err(FormatError::Invalid { what: "pbzx chunk", .. })
        ));
    }
}
