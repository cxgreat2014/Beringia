// SPDX-License-Identifier: GPL-2.0-only
//! Counts an update's system payload by the first two components of each path, and its bytes: a developer's look at
//! what a payload holds before it is written (`cargo run --release -p beringia-image --example payload-list -- DIR`,
//! DIR the update's payloadv2).
use std::collections::BTreeMap;
use std::io;

use beringia_formats::aar::{EntryKind, Reader};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("usage: payload-list PAYLOADV2_DIR")?;
    let mut r = Reader::new(beringia_image::extract::payload_reader(std::path::Path::new(&dir))?);
    let mut by: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let (mut entries, mut bytes) = (0u64, 0u64);
    while let Some(e) = r.next_entry()? {
        let path = String::from_utf8_lossy(&e.path).into_owned();
        let key: Vec<&str> = path.split('/').take(2).collect();
        let slot = by.entry(key.join("/")).or_default();
        slot.0 += 1;
        if e.kind == EntryKind::File {
            let n = io::copy(&mut r.data(), &mut io::sink())?;
            slot.1 += n;
            bytes += n;
        }
        entries += 1;
    }
    for (k, (n, b)) in &by {
        println!("{n:>8} {:>8} MiB  {k}", b >> 20);
    }
    println!("{entries} entries, {bytes} bytes");
    Ok(())
}
