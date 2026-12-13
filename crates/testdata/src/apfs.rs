// SPDX-License-Identifier: GPL-2.0-only
//! A made-up APFS container for the free-space reader's and `beringia disk reclaim`'s tests: 40000 blocks of 4096
//! bytes in two chunks. Used: 0..17, 22..30 (the layout; the internal pool's 17..22 is left free in the bitmap on
//! purpose) and 1000..1010; free: the rest (chunk 1, 32768..40000, has no bitmap). Only the blocks listed are
//! written; the others are zero.
pub const BLOCK: usize = 4096;
pub const BLOCKS: u64 = 40000;
/// what the space manager counts free
pub const FREE: u64 = (22 - 17) + (1000 - 30) + (32768 - 1010) + 7232;
/// the free runs a reader gives, the layout left out
pub const RUNS: [(u64, u64); 2] = [(30, 970), (1010, BLOCKS - 1010)];

fn fletcher64(object: &[u8]) -> u64 {
    let (mut s1, mut s2) = (0u64, 0u64);
    for w in object[8..].as_chunks::<4>().0 {
        s1 = (s1 + u32::from_le_bytes(*w) as u64) % 0xffff_ffff;
        s2 = (s2 + s1) % 0xffff_ffff;
    }
    let c1 = 0xffff_ffff - ((s1 + s2) % 0xffff_ffff);
    let c2 = 0xffff_ffff - ((s1 + c1) % 0xffff_ffff);
    (c2 << 32) | c1
}

fn put(b: &mut [u8], o: usize, v: &[u8]) {
    b[o..o + v.len()].copy_from_slice(v);
}

fn seal(mut b: Vec<u8>) -> Vec<u8> {
    let c = fletcher64(&b);
    put(&mut b, 0, &c.to_le_bytes());
    b
}

fn obj(ty: u32, xid: u64) -> Vec<u8> {
    let mut b = vec![0u8; BLOCK];
    put(&mut b, 16, &xid.to_le_bytes());
    put(&mut b, 24, &(ty | 0x8000_0000).to_le_bytes()); // a storage-type flag in the high bits, as APFS sets
    b
}

fn superblock(xid: u64) -> Vec<u8> {
    let mut b = obj(1, xid);
    put(&mut b, 32, b"NXSB");
    put(&mut b, 36, &(BLOCK as u32).to_le_bytes());
    put(&mut b, 40, &BLOCKS.to_le_bytes());
    put(&mut b, 104, &8u32.to_le_bytes()); // descriptor blocks 1..9
    put(&mut b, 108, &8u32.to_le_bytes()); // data blocks 9..17
    put(&mut b, 112, &1u64.to_le_bytes());
    put(&mut b, 120, &9u64.to_le_bytes());
    put(&mut b, 136, &0u32.to_le_bytes()); // the checkpoint: the map (index 0), then the superblock
    put(&mut b, 140, &2u32.to_le_bytes());
    put(&mut b, 152, &0x400u64.to_le_bytes()); // the space manager's oid
    seal(b)
}

/// The container's written blocks, `(block, bytes)`; `free_count` is what its space manager says is free.
pub fn container(free_count: u64) -> Vec<(u64, Vec<u8>)> {
    let mut v = vec![(0, superblock(1)), (2, superblock(2))]; // block 0: an older copy
    let mut m = obj(0x0c, 2);
    put(&mut m, 36, &1u32.to_le_bytes());
    put(&mut m, 40, &5u32.to_le_bytes());
    put(&mut m, 48, &(BLOCK as u32).to_le_bytes());
    put(&mut m, 64, &0x400u64.to_le_bytes());
    put(&mut m, 72, &9u64.to_le_bytes());
    v.push((1, seal(m)));
    let mut sm = obj(5, 2);
    put(&mut sm, 32, &(BLOCK as u32).to_le_bytes());
    put(&mut sm, 36, &(BLOCK as u32 * 8).to_le_bytes());
    put(&mut sm, 48, &BLOCKS.to_le_bytes());
    put(&mut sm, 56, &2u64.to_le_bytes());
    put(&mut sm, 64, &1u32.to_le_bytes());
    put(&mut sm, 72, &free_count.to_le_bytes());
    put(&mut sm, 80, &0x200u32.to_le_bytes());
    put(&mut sm, 152, &4u64.to_le_bytes()); // internal pool 17..21
    put(&mut sm, 164, &1u32.to_le_bytes()); // its bitmap 21
    put(&mut sm, 168, &21u64.to_le_bytes());
    put(&mut sm, 176, &17u64.to_le_bytes());
    put(&mut sm, 0x200, &10u64.to_le_bytes());
    v.push((9, seal(sm)));
    let mut cib = obj(7, 2);
    put(&mut cib, 36, &2u32.to_le_bytes());
    let chunk0_free = ((22 - 17) + (1000 - 30) + (32768 - 1010)) as u32;
    for (i, (first, count, free, bm)) in [(0u64, 32768u32, chunk0_free, 11u64), (32768, 7232, 7232, 0)]
        .into_iter()
        .enumerate()
    {
        let e = 40 + i * 32;
        put(&mut cib, e + 8, &first.to_le_bytes());
        put(&mut cib, e + 16, &count.to_le_bytes());
        put(&mut cib, e + 20, &free.to_le_bytes());
        put(&mut cib, e + 24, &bm.to_le_bytes());
    }
    v.push((10, seal(cib)));
    let mut bm = vec![0u8; BLOCK];
    for k in (0..17).chain(22..30).chain(1000..1010) {
        bm[k / 8] |= 1 << (k % 8);
    }
    v.push((11, bm));
    v
}
