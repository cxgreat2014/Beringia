// SPDX-License-Identifier: GPL-2.0-only
//! `pbze`: a stream cut into blocks, each compressed with LZFSE by itself (the sibling of `pbzx`, which uses xz).
//!
//! Layout, read from the manifest of macOS 26.0 (25A353) and big-endian throughout: the four bytes `pbze`, the block
//! size (8 bytes), then for each block its size when unpacked (8 bytes), its size as stored (8 bytes) and the stored
//! bytes. A block stored at its unpacked size is taken as not compressed, as in `pbzx`; the 25A353 manifest has no
//! such block, so that case is untested against a real file.
use std::io::{self, Read};

use crate::error::{read_all, read_or_end};
use crate::FormatError;

/// A block size past this is refused: the reader holds one block in memory.
const MAX_BLOCK: u64 = 256 << 20;

pub struct Reader<R> {
    inner: R,
    block_size: u64,
    block: Vec<u8>,
    stored: Vec<u8>,
    pos: usize,
    /// bytes of the stored stream read so far
    offset: u64,
    ended: bool,
}

impl<R: Read> Reader<R> {
    pub fn new(mut inner: R) -> Result<Self, FormatError> {
        let mut head = [0u8; 12];
        read_all(&mut inner, &mut head, "pbze header", 0)?;
        if &head[..4] != b"pbze" {
            return Err(FormatError::invalid(
                "pbze header",
                0,
                format!("starts with {:02x?}", &head[..4]),
            ));
        }
        let block_size = u64::from_be_bytes(head[4..].try_into().expect("8 bytes"));
        if block_size == 0 {
            return Err(FormatError::invalid("pbze header", 4, "a block size of 0"));
        }
        if block_size > MAX_BLOCK {
            return Err(FormatError::unsupported(
                "pbze header",
                4,
                format!("blocks of {block_size} bytes"),
            ));
        }
        Ok(Reader {
            inner,
            block_size,
            block: Vec::new(),
            stored: Vec::new(),
            pos: 0,
            offset: 12,
            ended: false,
        })
    }

    /// Unpacks the next block. `Ok(false)`: there is none.
    fn next_block(&mut self) -> Result<bool, FormatError> {
        let at = self.offset;
        let mut head = [0u8; 16];
        if !read_or_end(&mut self.inner, &mut head, "pbze block header", at)? {
            return Ok(false);
        }
        let unpacked = u64::from_be_bytes(head[..8].try_into().expect("8 bytes"));
        let stored = u64::from_be_bytes(head[8..].try_into().expect("8 bytes"));
        if unpacked == 0 || unpacked > self.block_size {
            let detail = format!("{unpacked} bytes unpacked, with blocks of {}", self.block_size);
            return Err(FormatError::invalid("pbze block header", at, detail));
        }
        // LZFSE gives up on what it cannot shrink and stores it with a few bytes of framing
        if stored == 0 || stored > self.block_size + 4096 {
            return Err(FormatError::invalid(
                "pbze block header",
                at,
                format!("{stored} bytes stored"),
            ));
        }
        let data_at = at + 16;
        self.stored.resize(stored as usize, 0);
        read_all(&mut self.inner, &mut self.stored, "pbze block", data_at)?;
        self.offset = data_at + stored;
        self.block.clear();
        self.pos = 0;
        if stored == unpacked {
            self.block.extend_from_slice(&self.stored);
            return Ok(true);
        }
        if !self.stored.starts_with(b"bvx") {
            let magic = &self.stored[..self.stored.len().min(4)];
            return Err(FormatError::unsupported(
                "pbze block",
                data_at,
                format!("compression {magic:02x?}, not LZFSE"),
            ));
        }
        self.block.reserve(unpacked as usize);
        if let Err(e) = lzfse_rust::decode_bytes(&self.stored, &mut self.block) {
            return Err(FormatError::invalid("pbze block", data_at, format!("LZFSE: {e}")));
        }
        if self.block.len() as u64 != unpacked {
            let detail = format!("unpacks to {} bytes, its header says {unpacked}", self.block.len());
            return Err(FormatError::invalid("pbze block", data_at, detail));
        }
        Ok(true)
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.pos == self.block.len() {
            if self.ended {
                return Ok(0);
            }
            if !self.next_block()? {
                self.ended = true;
                self.block.clear();
                self.pos = 0;
                return Ok(0);
            }
        }
        let n = buf.len().min(self.block.len() - self.pos);
        buf[..n].copy_from_slice(&self.block[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beringia_testdata::{noise, pbze};

    fn unpack(stored: &[u8]) -> Result<Vec<u8>, FormatError> {
        let mut out = Vec::new();
        Reader::new(stored)?.read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn round_trip_over_many_blocks() {
        let text: Vec<u8> = (0..40_000u32)
            .flat_map(|i| format!("line {i} of a manifest\n").into_bytes())
            .collect();
        for block in [1 << 12, 1 << 16, text.len(), text.len() + 1] {
            let stored = pbze(&text, block);
            assert!(stored.len() < text.len() / 2, "the test data is compressed");
            assert_eq!(unpack(&stored).unwrap(), text, "blocks of {block}");
        }
        assert_eq!(unpack(&pbze(b"", 4096)).unwrap(), b"");
    }

    #[test]
    fn a_block_that_does_not_shrink() {
        let data = noise(10_000, 1);
        assert_eq!(unpack(&pbze(&data, 4096)).unwrap(), data);
    }

    #[test]
    fn a_block_stored_at_its_own_size_is_taken_as_it_is() {
        let mut stored = b"pbze".to_vec();
        stored.extend(8u64.to_be_bytes());
        for block in [&b"bvx2 is "[..], b"not it"] {
            stored.extend((block.len() as u64).to_be_bytes());
            stored.extend((block.len() as u64).to_be_bytes());
            stored.extend(block);
        }
        assert_eq!(unpack(&stored).unwrap(), b"bvx2 is not it");
    }

    #[test]
    fn every_cut_is_truncated() {
        let text = b"some text that is long enough to be worth compressing, compressing, compressing".repeat(40);
        let stored = pbze(&text, 1024);
        let blocks: Vec<usize> = {
            let (mut at, mut starts) = (12, Vec::new());
            while at < stored.len() {
                starts.push(at);
                at += 16 + u64::from_be_bytes(stored[at + 8..at + 16].try_into().unwrap()) as usize;
            }
            starts
        };
        assert!(blocks.len() > 2);
        for cut in 0..stored.len() {
            match unpack(&stored[..cut]) {
                Err(FormatError::Truncated { .. }) => assert!(!blocks.contains(&cut), "cut at {cut}"),
                // a cut between two blocks is a shorter stream, not a broken one
                Ok(out) => assert!(blocks.contains(&cut) && text.starts_with(&out), "cut at {cut}"),
                other => panic!("cut at {cut}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_block_of_another_compression_is_named_with_its_offset() {
        let mut stored = b"pbze".to_vec();
        stored.extend(4096u64.to_be_bytes());
        stored.extend(100u64.to_be_bytes());
        stored.extend(6u64.to_be_bytes());
        stored.extend(b"\xfd7zXZ\0");
        match unpack(&stored) {
            Err(FormatError::Unsupported {
                what: "pbze block",
                offset: 28,
                detail,
            }) => assert!(detail.contains("fd")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn headers_that_lie() {
        assert!(matches!(
            unpack(b"pbzx\0\0\0\0\0\0\x10\0"),
            Err(FormatError::Invalid {
                what: "pbze header",
                ..
            })
        ));
        assert!(matches!(
            unpack(b"pbze\0\0\0\0\0\0\0\0"),
            Err(FormatError::Invalid { .. })
        ));
        assert!(matches!(
            unpack(b"pbze\xff\0\0\0\0\0\0\0"),
            Err(FormatError::Unsupported { .. })
        ));
        // a block larger than the block size; a stored size that would be an allocation of its own
        let block = |unpacked: u64, stored: u64| {
            let mut s = b"pbze".to_vec();
            s.extend(4096u64.to_be_bytes());
            s.extend(unpacked.to_be_bytes());
            s.extend(stored.to_be_bytes());
            s.extend(b"bvx2");
            s
        };
        assert!(matches!(
            unpack(&block(4097, 4)),
            Err(FormatError::Invalid {
                what: "pbze block header",
                offset: 12,
                ..
            })
        ));
        assert!(matches!(
            unpack(&block(4096, u64::MAX)),
            Err(FormatError::Invalid { .. })
        ));
        assert!(matches!(unpack(&block(4096, 0)), Err(FormatError::Invalid { .. })));
        // LZFSE that is not LZFSE, and LZFSE that unpacks to another size than the header's
        assert!(matches!(
            unpack(&block(4096, 4)),
            Err(FormatError::Invalid {
                what: "pbze block",
                offset: 28,
                ..
            })
        ));
        let mut short = pbze(&[b'a'; 3000], 4096);
        short[12..20].copy_from_slice(&2999u64.to_be_bytes());
        assert!(matches!(
            unpack(&short),
            Err(FormatError::Invalid { what: "pbze block", .. })
        ));
    }
}
