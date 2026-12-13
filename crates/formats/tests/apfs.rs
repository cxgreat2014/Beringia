// SPDX-License-Identifier: GPL-2.0-only
//! The free space of a made-up APFS container: two chunks (one with a bitmap, one without), the layout excluded
//! even where a bitmap says free, the newest checkpoint read, and every inconsistency refused.
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};

use beringia_formats::apfs::free_space;

use beringia_testdata::apfs::{container as blocks, BLOCK as BS, BLOCKS, FREE, RUNS};

/// A container whose blocks not written read as zeros.
#[derive(Clone, Default)]
struct Sparse {
    blocks: HashMap<u64, Vec<u8>>,
    pos: u64,
}

impl Read for Sparse {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= BLOCKS * BS as u64 {
            return Ok(0);
        }
        let (b, o) = (self.pos / BS as u64, (self.pos % BS as u64) as usize);
        let n = buf.len().min(BS - o);
        match self.blocks.get(&b) {
            Some(d) => buf[..n].copy_from_slice(&d[o..o + n]),
            None => buf[..n].fill(0),
        }
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Sparse {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        if let SeekFrom::Start(s) = p {
            self.pos = s;
        }
        Ok(self.pos)
    }
}

fn container(free_count: u64) -> Sparse {
    Sparse {
        blocks: blocks(free_count).into_iter().collect(),
        pos: 0,
    }
}

#[test]
fn the_free_runs_without_the_layout() {
    let f = free_space(&mut container(FREE)).unwrap();
    assert_eq!(f.xid, 2, "the newest checkpoint, not block 0's copy");
    assert_eq!(f.free_count, FREE);
    // 17..22 is free in the bitmap but the internal pool and its bitmap: never given back
    assert_eq!(f.runs, RUNS.to_vec());
    assert_eq!(f.free_blocks(), FREE - 5);
}

#[test]
fn a_count_that_does_not_add_up_is_refused() {
    assert!(free_space(&mut container(FREE - 1)).is_err());
}

#[test]
fn a_bad_checksum_is_refused() {
    let mut c = container(FREE);
    c.blocks.get_mut(&10).unwrap()[100] ^= 1; // the chunk-info block
    assert!(free_space(&mut c).is_err());
    let mut c = container(FREE);
    c.blocks.get_mut(&9).unwrap()[72] ^= 1; // the space manager
    assert!(free_space(&mut c).is_err());
}

#[test]
fn not_a_container() {
    assert!(free_space(&mut Sparse::default()).is_err());
}

/// The real golden image (read-only), when there is one: the bitmaps agree with the space manager.
/// `BERINGIA_APFS_IMAGE=/path cargo test -p beringia-formats --test apfs -- --ignored`
#[test]
#[ignore]
fn a_real_container() {
    let p = std::env::var("BERINGIA_APFS_IMAGE").expect("BERINGIA_APFS_IMAGE");
    let mut f = std::fs::File::open(p).unwrap();
    let s = free_space(&mut f).unwrap();
    eprintln!(
        "xid {} block size {} blocks {} free {} in {} runs (counted {})",
        s.xid,
        s.block_size,
        s.block_count,
        s.free_blocks(),
        s.runs.len(),
        s.free_count
    );
    assert!(s.free_blocks() <= s.free_count && s.free_blocks() > 0);
}
