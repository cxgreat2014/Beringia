// SPDX-License-Identifier: GPL-2.0-only
//! The free space of an APFS container, as its space manager records it, read without mounting anything: what a
//! host may give back to the disk below (TRIM from outside: macOS's APFS does not unmap the blocks it frees on
//! Beringia's disk, docs/control-panel.md).
//!
//! Read: the newest valid container superblock in the checkpoint descriptor area; that checkpoint's map; the space
//! manager it maps; the chunk-info blocks (through the chunk-info address blocks when there are any); each chunk's
//! bitmap (a set bit is a block in use). Structures and offsets: Apple's "Apple File System Reference" (nx_superblock_t,
//! checkpoint_map_phys_t, spaceman_phys_t, cib_address_block_t, chunk_info_block_t, chunk_info_t). Every object's
//! Fletcher-64 checksum is checked; the free blocks the bitmaps give must add up to the space manager's own count,
//! or nothing is returned: a reader whose answer is used to discard blocks does not guess.

use std::io::{Read, Seek, SeekFrom};

use crate::FormatError;

const NX_MAGIC: &[u8; 4] = b"NXSB";
const OBJECT_TYPE_SPACEMAN: u32 = 0x05;
const OBJECT_TYPE_CIB: u32 = 0x07;
const OBJECT_TYPE_CAB: u32 = 0x08;
const OBJECT_TYPE_CHECKPOINT_MAP: u32 = 0x0c;
const OBJECT_TYPE_MASK: u32 = 0x0000_ffff;
const CI_COUNT_MASK: u32 = 0x000f_ffff;

/// The container's free space: runs of free blocks `(first block, count)`, in block order, merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeSpace {
    pub block_size: u32,
    pub block_count: u64,
    /// the checkpoint read
    pub xid: u64,
    /// the space manager's count of free blocks (main device), which the runs add up to before layout is excluded
    pub free_count: u64,
    pub runs: Vec<(u64, u64)>,
}

impl FreeSpace {
    pub fn free_blocks(&self) -> u64 {
        self.runs.iter().map(|r| r.1).sum()
    }
}

/// Fletcher-64 as APFS computes it over an object (its first 8 bytes are the checksum).
pub fn fletcher64(object: &[u8]) -> u64 {
    let (mut s1, mut s2) = (0u64, 0u64);
    for w in object[8..].as_chunks::<4>().0 {
        s1 = (s1 + u32::from_le_bytes(*w) as u64) % 0xffff_ffff;
        s2 = (s2 + s1) % 0xffff_ffff;
    }
    let c1 = 0xffff_ffff - ((s1 + s2) % 0xffff_ffff);
    let c2 = 0xffff_ffff - ((s1 + c1) % 0xffff_ffff);
    (c2 << 32) | c1
}

fn valid(object: &[u8]) -> bool {
    object.len() >= 32 && fletcher64(object) == u64_at(object, 0)
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

struct Disk<'a, R> {
    r: &'a mut R,
    bs: u64,
    blocks: u64,
}

impl<R: Read + Seek> Disk<'_, R> {
    fn read(&mut self, block: u64, count: u64, what: &'static str) -> Result<Vec<u8>, FormatError> {
        if block >= self.blocks || count > self.blocks - block || count > 4096 {
            return Err(FormatError::invalid(
                what,
                block * self.bs,
                format!("block {block} (+{count}) is outside the container"),
            ));
        }
        let mut b = vec![0u8; (count * self.bs) as usize];
        self.r.seek(SeekFrom::Start(block * self.bs)).map_err(FormatError::Io)?;
        self.r
            .read_exact(&mut b)
            .map_err(|_| FormatError::truncated(what, block * self.bs))?;
        Ok(b)
    }

    fn object(&mut self, block: u64, count: u64, ty: u32, what: &'static str) -> Result<Vec<u8>, FormatError> {
        let b = self.read(block, count, what)?;
        if !valid(&b) {
            return Err(FormatError::invalid(what, block * self.bs, "bad checksum"));
        }
        if u32_at(&b, 24) & OBJECT_TYPE_MASK != ty {
            return Err(FormatError::invalid(
                what,
                block * self.bs,
                format!("object type {:#x}", u32_at(&b, 24)),
            ));
        }
        Ok(b)
    }
}

/// Reads the free space of the container on `r` (a device or an image; nothing is written).
pub fn free_space<R: Read + Seek>(r: &mut R) -> Result<FreeSpace, FormatError> {
    let mut b0 = vec![0u8; 4096];
    r.seek(SeekFrom::Start(0)).map_err(FormatError::Io)?;
    r.read_exact(&mut b0)
        .map_err(|_| FormatError::truncated("container superblock", 0))?;
    if &b0[32..36] != NX_MAGIC {
        return Err(FormatError::invalid("container superblock", 32, "no NXSB"));
    }
    let bs = u32_at(&b0, 36) as u64;
    let blocks = u64_at(&b0, 40);
    if !(4096..=65536).contains(&bs) || !bs.is_power_of_two() || blocks == 0 {
        return Err(FormatError::invalid(
            "container superblock",
            36,
            format!("block size {bs}, {blocks} blocks"),
        ));
    }
    let mut d = Disk { r, bs, blocks };
    let b0 = d.read(0, 1, "container superblock")?;
    let desc_blocks = u32_at(&b0, 104);
    if desc_blocks & 0x8000_0000 != 0 {
        return Err(FormatError::unsupported(
            "checkpoint descriptor area",
            104,
            "not contiguous (a B-tree)",
        ));
    }
    let desc_base = u64_at(&b0, 112);
    // the newest valid superblock in the descriptor area (block 0 may be older)
    let mut best: Option<(u64, u64, Vec<u8>)> = None;
    for i in 0..desc_blocks as u64 {
        let b = d.read(desc_base + i, 1, "checkpoint descriptor")?;
        if &b[32..36] == NX_MAGIC && valid(&b) {
            let xid = u64_at(&b, 16);
            if best.as_ref().map(|x| xid > x.0).unwrap_or(true) {
                best = Some((xid, i, b));
            }
        }
    }
    let (xid, sb_index, sb) =
        best.ok_or_else(|| FormatError::invalid("checkpoint descriptor area", desc_base * bs, "no valid superblock"))?;
    let data_blocks = u32_at(&sb, 108) as u64;
    let data_base = u64_at(&sb, 120);
    let desc_index = u32_at(&sb, 136) as u64;
    let desc_len = u32_at(&sb, 140) as u64;
    let spaceman_oid = u64_at(&sb, 152);
    if desc_len == 0 || desc_len > desc_blocks as u64 || (desc_index + desc_len - 1) % desc_blocks as u64 != sb_index {
        return Err(FormatError::invalid(
            "container superblock",
            sb_index * bs,
            "its checkpoint does not end with it",
        ));
    }
    // the checkpoint's maps: the blocks before its superblock
    let mut spaceman: Option<(u64, u64)> = None;
    for j in 0..desc_len - 1 {
        let at = desc_base + (desc_index + j) % desc_blocks as u64;
        let m = d.object(at, 1, OBJECT_TYPE_CHECKPOINT_MAP, "checkpoint map")?;
        let count = u32_at(&m, 36) as usize;
        if 40 + count * 40 > m.len() {
            return Err(FormatError::invalid(
                "checkpoint map",
                at * bs,
                format!("{count} mappings"),
            ));
        }
        for k in 0..count {
            let e = 40 + k * 40;
            if u64_at(&m, e + 24) == spaceman_oid && u32_at(&m, e) & OBJECT_TYPE_MASK == OBJECT_TYPE_SPACEMAN {
                spaceman = Some((u64_at(&m, e + 32), (u32_at(&m, e + 8) as u64).div_ceil(bs)));
            }
        }
    }
    let (sm_at, sm_blocks) =
        spaceman.ok_or_else(|| FormatError::invalid("checkpoint map", desc_base * bs, "no space manager"))?;
    let sm = d.object(sm_at, sm_blocks.max(1), OBJECT_TYPE_SPACEMAN, "space manager")?;
    if sm.len() < 200 {
        return Err(FormatError::truncated("space manager", sm_at * bs));
    }
    let blocks_per_chunk = u32_at(&sm, 36) as u64;
    let dev_blocks = u64_at(&sm, 48);
    let cib_count = u32_at(&sm, 64) as usize;
    let cab_count = u32_at(&sm, 68) as usize;
    let free_count = u64_at(&sm, 72);
    let addr_offset = u32_at(&sm, 80) as usize;
    let ip_blocks = u64_at(&sm, 152);
    let ip_bm_blocks = u32_at(&sm, 164) as u64;
    let ip_bm_base = u64_at(&sm, 168);
    let ip_base = u64_at(&sm, 176);
    if dev_blocks != blocks || blocks_per_chunk != bs * 8 {
        return Err(FormatError::unsupported(
            "space manager",
            sm_at * bs,
            format!("{dev_blocks} blocks, {blocks_per_chunk} a chunk"),
        ));
    }
    let n = if cab_count > 0 { cab_count } else { cib_count };
    if addr_offset + n * 8 > sm.len() {
        return Err(FormatError::invalid(
            "space manager",
            sm_at * bs,
            "its address array runs past it",
        ));
    }
    let mut cibs = Vec::with_capacity(cib_count);
    for k in 0..n {
        let a = u64_at(&sm, addr_offset + k * 8);
        if cab_count > 0 {
            let cab = d.object(a, 1, OBJECT_TYPE_CAB, "chunk-info address block")?;
            let c = u32_at(&cab, 36) as usize;
            if 40 + c * 8 > cab.len() {
                return Err(FormatError::invalid(
                    "chunk-info address block",
                    a * bs,
                    format!("{c} addresses"),
                ));
            }
            cibs.extend((0..c).map(|i| u64_at(&cab, 40 + i * 8)));
        } else {
            cibs.push(a);
        }
    }
    if cibs.len() != cib_count {
        return Err(FormatError::invalid(
            "space manager",
            sm_at * bs,
            format!("{} chunk-info blocks, {cib_count} counted", cibs.len()),
        ));
    }
    // the free runs the bitmaps give
    let mut runs: Vec<(u64, u64)> = Vec::new();
    let mut push = |start: u64, count: u64| match runs.last_mut() {
        Some(last) if last.0 + last.1 == start => last.1 += count,
        _ => runs.push((start, count)),
    };
    let mut free_seen = 0u64;
    for &cib_at in &cibs {
        let cib = d.object(cib_at, 1, OBJECT_TYPE_CIB, "chunk-info block")?;
        let c = u32_at(&cib, 36) as usize;
        if 40 + c * 32 > cib.len() {
            return Err(FormatError::invalid(
                "chunk-info block",
                cib_at * bs,
                format!("{c} chunks"),
            ));
        }
        for i in 0..c {
            let e = 40 + i * 32;
            let first = u64_at(&cib, e + 8);
            let count = (u32_at(&cib, e + 16) & CI_COUNT_MASK) as u64;
            let free = (u32_at(&cib, e + 20) & CI_COUNT_MASK) as u64;
            let bitmap = u64_at(&cib, e + 24);
            if count > blocks_per_chunk || first > blocks || count > blocks - first || free > count {
                return Err(FormatError::invalid(
                    "chunk info",
                    cib_at * bs + e as u64,
                    format!("{first}+{count}, {free} free"),
                ));
            }
            let mut chunk_free = 0;
            if bitmap == 0 {
                if free != count {
                    return Err(FormatError::invalid(
                        "chunk info",
                        cib_at * bs + e as u64,
                        "no bitmap, not all free",
                    ));
                }
                push(first, count);
                chunk_free = count;
            } else {
                let bm = d.read(bitmap, 1, "chunk bitmap")?;
                let mut run: Option<u64> = None;
                for k in 0..count {
                    let used = bm[(k / 8) as usize] & (1 << (k % 8)) != 0;
                    match (used, run) {
                        (false, None) => run = Some(k),
                        (true, Some(s)) => {
                            push(first + s, k - s);
                            chunk_free += k - s;
                            run = None;
                        }
                        _ => {}
                    }
                }
                if let Some(s) = run {
                    push(first + s, count - s);
                    chunk_free += count - s;
                }
                if chunk_free != free {
                    return Err(FormatError::invalid(
                        "chunk bitmap",
                        bitmap * bs,
                        format!("{chunk_free} free, the chunk says {free}"),
                    ));
                }
            }
            free_seen += chunk_free;
        }
    }
    if free_seen != free_count {
        return Err(FormatError::invalid(
            "space manager",
            sm_at * bs,
            format!("the bitmaps have {free_seen} free blocks, it counts {free_count}"),
        ));
    }
    // never the container's own layout, whatever a bitmap says
    let keep: [(u64, u64); 5] = [
        (0, 1),
        (desc_base, desc_blocks as u64),
        (data_base, data_blocks),
        (ip_base, ip_blocks),
        (ip_bm_base, ip_bm_blocks),
    ];
    let mut out = Vec::with_capacity(runs.len());
    for (s, c) in runs {
        let mut pieces = vec![(s, s + c)];
        for &(ks, kc) in &keep {
            let ke = ks + kc;
            pieces = pieces
                .into_iter()
                .flat_map(|(a, b)| {
                    if kc == 0 || b <= ks || a >= ke {
                        vec![(a, b)]
                    } else {
                        let mut v = Vec::new();
                        if a < ks {
                            v.push((a, ks));
                        }
                        if b > ke {
                            v.push((ke, b));
                        }
                        v
                    }
                })
                .collect();
        }
        out.extend(pieces.into_iter().map(|(a, b)| (a, b - a)));
    }
    Ok(FreeSpace {
        block_size: bs as u32,
        block_count: blocks,
        xid,
        free_count,
        runs: out,
    })
}
