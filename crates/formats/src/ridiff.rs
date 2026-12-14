// SPDX-License-Identifier: GPL-2.0-only
//! `RIDIFF10`: the image patches of an update's cryptexes (`AssetData/payloadv2/image_patches/cryptex-system-x86_64`,
//! `cryptex-app`), which macOS's RawImagePatch (libParallelCompression) turns into the cryptex disk images.
//!
//! Layout (docs/research/2026-12-12-image-builder-phase0.md, "OS 映像的还原"; checked against both patches of 25A353
//! and 25F80): a little-endian header, the magic `RIDIFF10`, the number of variants (u16), flags (u64), the number of
//! controls (u64), the excess space (u32), the offsets of the metadata and the controls streams (u64 each), one offset
//! per variant's data stream (u64 each) and the patch's size (u64); then the streams, each [`crate::pbzx`].
//!
//! The metadata stream: a digest (32 bytes), the image's size, a count this reader does not use, the number of
//! extents and of forks (u64 each); the extents (offset and size, u64 each); then one record per fork: its size, its
//! compressed size, its variant, its first extent and their number (u64 each), its algorithm (u8), the size of its
//! chunk header (u64), one (u32 size, u64 running total) per chunk but the last, and the last chunk's size (u32).
//!
//! A full replacement (one variant: what the updates ship) has, in its data stream, every fork's bytes uncompressed and
//! in fork order, then the image's template (its metadata, the forks' extents zeroed). This reader gives the forks;
//! it does not rebuild the image (that takes Apple's own compressor: RawImagePatch).
use crate::pbzx;
use crate::FormatError;
use std::io::{self, Read, Seek, SeekFrom};

pub const MAGIC: &[u8; 8] = b"RIDIFF10";
/// The header's fixed part, before the variants' offsets.
const FIXED: usize = 8 + 2 + 8 + 8 + 4 + 8 + 8;
/// No update's metadata comes near this (25F80's OS patch: 1.2 MB).
const MAX_METADATA: u64 = 256 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub variants: u16,
    pub metadata_offset: u64,
    pub controls_offset: u64,
    /// one per variant
    pub data_offsets: Vec<u64>,
    pub patch_size: u64,
}

/// One file fork of the image, as the patch lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fork {
    /// its uncompressed size
    pub size: u64,
    /// where its bytes start in the data stream
    pub raw_offset: u64,
    /// its size in the image, compressed
    pub compressed: u64,
    pub algorithm: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// the image's size
    pub total_bytes: u64,
    pub forks: Vec<Fork>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().expect("2 bytes"))
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

impl Header {
    /// The header at the start of `r`.
    pub fn read(r: &mut impl Read) -> Result<Header, FormatError> {
        let mut fixed = [0u8; FIXED];
        r.read_exact(&mut fixed)
            .map_err(|_| FormatError::truncated("RIDIFF10 header", 0))?;
        if &fixed[..8] != MAGIC {
            return Err(FormatError::invalid(
                "RIDIFF10 header",
                0,
                format!("starts with {:02x?}", &fixed[..8]),
            ));
        }
        let variants = u16_at(&fixed, 8);
        if variants == 0 || variants > 64 {
            return Err(FormatError::invalid(
                "RIDIFF10 header",
                8,
                format!("{variants} variants"),
            ));
        }
        let mut rest = vec![0u8; 8 * variants as usize + 8];
        r.read_exact(&mut rest)
            .map_err(|_| FormatError::truncated("RIDIFF10 header", FIXED as u64))?;
        let data_offsets: Vec<u64> = (0..variants as usize).map(|i| u64_at(&rest, 8 * i)).collect();
        let h = Header {
            variants,
            metadata_offset: u64_at(&fixed, 30),
            controls_offset: u64_at(&fixed, 38),
            patch_size: u64_at(&rest, 8 * variants as usize),
            data_offsets,
        };
        let end = (FIXED + rest.len()) as u64;
        let mut order = vec![end, h.metadata_offset, h.controls_offset];
        order.extend(&h.data_offsets);
        order.push(h.patch_size);
        if order.windows(2).any(|w| w[0] > w[1]) {
            return Err(FormatError::invalid(
                "RIDIFF10 header",
                30,
                format!("streams out of order: {order:?}"),
            ));
        }
        Ok(h)
    }
}

/// The metadata stream's contents (decompressed).
pub fn metadata(b: &[u8]) -> Result<Metadata, FormatError> {
    let need = |at: usize, n: usize, what: &'static str| {
        if at.checked_add(n).is_none_or(|e| e > b.len()) {
            Err(FormatError::truncated(what, at as u64))
        } else {
            Ok(())
        }
    };
    need(0, 64, "RIDIFF10 metadata")?;
    let total_bytes = u64_at(b, 32);
    let extents = u64_at(b, 48);
    let count = u64_at(b, 56);
    if extents > (b.len() / 16) as u64 || count > (b.len() / 53) as u64 {
        return Err(FormatError::invalid(
            "RIDIFF10 metadata",
            48,
            format!("{extents} extents, {count} forks"),
        ));
    }
    need(64, 16 * extents as usize, "RIDIFF10 extents")?;
    let extent_table: Vec<(u64, u64)> = (0..extents as usize)
        .map(|i| (u64_at(b, 64 + 16 * i), u64_at(b, 72 + 16 * i)))
        .collect();
    let mut at = 64 + 16 * extents as usize;
    let mut forks = Vec::with_capacity(count as usize);
    let mut raw_offset = 0u64;
    for i in 0..count as usize {
        need(at, 49, "RIDIFF10 fork")?;
        let (size, compressed) = (u64_at(b, at), u64_at(b, at + 8));
        let (first, n) = (u64_at(b, at + 24), u64_at(b, at + 32));
        let algorithm = b[at + 40];
        let chunk_header = u64_at(b, at + 41);
        if chunk_header < 8 || !(chunk_header - 8).is_multiple_of(4) || chunk_header > b.len() as u64 {
            return Err(FormatError::invalid(
                "RIDIFF10 fork",
                at as u64,
                format!("fork {i}: chunk header {chunk_header}"),
            ));
        }
        if first.checked_add(n).is_none_or(|e| e > extents) {
            return Err(FormatError::invalid(
                "RIDIFF10 fork",
                at as u64,
                format!("fork {i}: extents {first}+{n}"),
            ));
        }
        let capacity: u64 = extent_table[first as usize..(first + n) as usize]
            .iter()
            .map(|e| e.1)
            .sum();
        if compressed > capacity {
            return Err(FormatError::invalid(
                "RIDIFF10 fork",
                at as u64,
                format!("fork {i}: {compressed} > {capacity}"),
            ));
        }
        at += 49 + 12 * ((chunk_header - 8) / 4) as usize + 4;
        need(0, at, "RIDIFF10 fork chunks")?;
        forks.push(Fork {
            size,
            raw_offset,
            compressed,
            algorithm,
        });
        raw_offset = raw_offset
            .checked_add(size)
            .ok_or_else(|| FormatError::invalid("RIDIFF10 fork", at as u64, "sizes overflow"))?;
    }
    Ok(Metadata { total_bytes, forks })
}

/// The bytes of a pbzx stream from `start` to `end` of `r`.
fn stream<R: Read + Seek>(r: &mut R, start: u64, end: u64) -> Result<pbzx::Reader<io::Take<&mut R>>, FormatError> {
    r.seek(SeekFrom::Start(start))?;
    pbzx::Reader::new(r.take(end - start))
}

/// Each fork of a full-replacement patch, in order: `each(index, fork, its bytes)`; the bytes `each` leaves unread
/// are skipped. Returns the metadata.
pub fn forks<R: Read + Seek>(
    mut r: R,
    mut each: impl FnMut(usize, &Fork, &mut dyn Read) -> io::Result<()>,
) -> Result<Metadata, FormatError> {
    let h = Header::read(&mut r)?;
    if h.variants != 1 {
        return Err(FormatError::unsupported(
            "RIDIFF10 patch",
            8,
            format!("{} variants (not a full replacement)", h.variants),
        ));
    }
    if h.controls_offset - h.metadata_offset > MAX_METADATA {
        return Err(FormatError::invalid("RIDIFF10 header", 30, "metadata stream too large"));
    }
    let mut meta = Vec::new();
    stream(&mut r, h.metadata_offset, h.controls_offset)?.read_to_end(&mut meta)?;
    let m = metadata(&meta)?;
    let mut data = stream(&mut r, h.data_offsets[0], h.patch_size)?;
    for (i, f) in m.forks.iter().enumerate() {
        let mut part = (&mut data).take(f.size);
        each(i, f, &mut part)?;
        let left = io::copy(&mut part, &mut io::sink())?;
        if part.limit() != 0 {
            return Err(FormatError::truncated(
                "RIDIFF10 data stream",
                f.raw_offset + f.size - left,
            ));
        }
    }
    Ok(m)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A full-replacement patch of these forks (stored and xz chunks), with a template after them.
    pub(crate) fn build(forks: &[&[u8]]) -> Vec<u8> {
        let mut meta = vec![0u8; 32];
        let total: u64 = 1 << 20;
        meta.extend(total.to_le_bytes());
        meta.extend(0u64.to_le_bytes());
        meta.extend((forks.len() as u64).to_le_bytes()); // one extent per fork
        meta.extend((forks.len() as u64).to_le_bytes());
        for (i, f) in forks.iter().enumerate() {
            meta.extend((4096 * i as u64).to_le_bytes());
            meta.extend((f.len() as u64 + 64).to_le_bytes());
        }
        for (i, f) in forks.iter().enumerate() {
            meta.extend((f.len() as u64).to_le_bytes());
            meta.extend((f.len() as u64 / 2 + 12).to_le_bytes());
            meta.extend(0u64.to_le_bytes());
            meta.extend((i as u64).to_le_bytes());
            meta.extend(1u64.to_le_bytes());
            meta.push(14);
            meta.extend(8u64.to_le_bytes()); // one chunk: no intermediate entries
            meta.extend(((f.len() as u32) / 2 + 4).to_le_bytes());
        }
        let data: Vec<u8> = forks.concat().into_iter().chain(b"TEMPLATE".iter().copied()).collect();
        let ms = crate::pbzx::tests::build(&[(&meta, true)]);
        let cs = crate::pbzx::tests::build(&[(&[0u8; 16], false)]);
        let ds = crate::pbzx::tests::build(&[(&data, true)]);
        let head = FIXED + 16;
        let mo = head as u64;
        let co = mo + ms.len() as u64;
        let d0 = co + cs.len() as u64;
        let end = d0 + ds.len() as u64;
        let mut out = MAGIC.to_vec();
        out.extend(1u16.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.extend(1u64.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(mo.to_le_bytes());
        out.extend(co.to_le_bytes());
        out.extend(d0.to_le_bytes());
        out.extend(end.to_le_bytes());
        out.extend(ms);
        out.extend(cs);
        out.extend(ds);
        out
    }

    fn all(p: &[u8]) -> Result<(Metadata, Vec<Vec<u8>>), FormatError> {
        let mut got = Vec::new();
        let m = forks(io::Cursor::new(p), |_, _, r| {
            let mut v = Vec::new();
            r.read_to_end(&mut v)?;
            got.push(v);
            Ok(())
        })?;
        Ok((m, got))
    }

    #[test]
    fn each_fork_comes_out_whole_and_in_order() {
        let a = b"dyld_v1  x86_64h".repeat(300);
        let (m, got) = all(&build(&[&a, b"second", b""])).unwrap();
        assert_eq!(got, vec![a.clone(), b"second".to_vec(), Vec::new()]);
        assert_eq!(m.forks.len(), 3);
        assert_eq!(m.forks[1].raw_offset, a.len() as u64);
        assert_eq!(m.forks[1].algorithm, 14);
        assert_eq!(m.total_bytes, 1 << 20);
    }

    #[test]
    fn a_fork_read_in_part_leaves_the_next_in_place() {
        let mut firsts = Vec::new();
        forks(io::Cursor::new(build(&[b"aaaaaaaa", b"bbbb"])), |_, _, r| {
            let mut one = [0u8; 1];
            r.read_exact(&mut one)?;
            firsts.push(one[0]);
            Ok(())
        })
        .unwrap();
        assert_eq!(firsts, b"ab");
    }

    #[test]
    fn wrong_or_short_patches_are_errors() {
        assert!(matches!(
            Header::read(&mut &b"RIDIFF09xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"[..]),
            Err(FormatError::Invalid { .. })
        ));
        assert!(matches!(
            Header::read(&mut &b"RIDIFF10"[..]),
            Err(FormatError::Truncated { .. })
        ));
        let p = build(&[b"abc"]);
        assert!(all(&p[..p.len() - 10]).is_err());
        let mut two = p.clone();
        two[8] = 2;
        assert!(Header::read(&mut &two[..]).is_err() || all(&two).is_err());
    }

    #[test]
    fn metadata_that_does_not_fit_is_an_error() {
        let mut m = vec![0u8; 64];
        m[56..64].copy_from_slice(&1000u64.to_le_bytes());
        assert!(metadata(&m).is_err());
        assert!(metadata(&[0u8; 10]).is_err());
    }
}
