// SPDX-License-Identifier: GPL-2.0-only
//! Lists an Apple Archive read from standard input: kind, mode, owner, flags, size, extended attributes, path.
//! A developer's check of the reader against a real archive: `cargo run --example aar-list < ARCHIVE`.
use std::io::{self, Write};

use beringia_formats::aar::{EntryKind, Reader};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut archive = Reader::new(io::stdin().lock());
    let mut out = io::BufWriter::new(io::stdout().lock());
    while let Some(entry) = archive.next_entry()? {
        let kind = match entry.kind {
            EntryKind::Directory => 'D',
            EntryKind::File => 'F',
            EntryKind::Symlink => 'L',
            EntryKind::Other(letter) => letter as char,
        };
        let number = |n: Option<u32>| n.map_or("-".to_string(), |n| n.to_string());
        let names: Vec<_> = entry
            .xattrs
            .iter()
            .map(|(name, value)| format!("{}:{}", String::from_utf8_lossy(name), value.len()))
            .collect();
        writeln!(
            out,
            "{kind} {} {}:{} {} {} [{}] {}{}",
            entry.mode.map_or("-".to_string(), |mode| format!("{mode:o}")),
            number(entry.uid),
            number(entry.gid),
            entry.flags.map_or("-".to_string(), |flags| format!("{flags:#x}")),
            entry.size,
            names.join(","),
            String::from_utf8_lossy(&entry.path),
            entry.link_target.map_or(String::new(), |target| format!(
                " -> {}",
                String::from_utf8_lossy(&target)
            )),
        )?;
    }
    Ok(())
}
