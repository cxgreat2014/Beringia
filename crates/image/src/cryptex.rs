// SPDX-License-Identifier: GPL-2.0-only
//! The OS cryptex's dyld shared cache, from the update's image patch (beringia_formats::ridiff): the files a bootstrap
//! system needs on its System volume to boot once without the OS cryptex, so that macOS's own RawImagePatch can then
//! restore the cryptex images (tools/disk/restore-cryptexes.sh). The patch has no names: each fork that is a cache file
//! is named from the caches' own headers (beringia_formats::dyld).
use beringia_formats::{dyld, ridiff};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

/// How much of each fork is read to know whether it is a cache file, and to read its head.
const HEAD: u64 = 4 << 20;

/// Every dyld cache file of the patch at `patch`, written under `out` at its place on a Mac
/// (`System/Library/dyld/dyld_shared_cache_x86_64h`, `.01`, …). Returns (path under `out`, size), sorted.
pub fn dyld_caches(patch: &Path, out: &Path) -> Result<Vec<(String, u64)>, String> {
    let tmp = out.join(".forks");
    fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let f = File::open(patch).map_err(|e| format!("{}: {e}", patch.display()))?;
    let mut found: Vec<(dyld::Head, PathBuf, u64)> = Vec::new();
    ridiff::forks(BufReader::with_capacity(1 << 20, f), |i, fork, data| {
        // a cache's sub-cache table can lie well past its first page (25F80's: at 227 KiB)
        let mut first = vec![0u8; fork.size.min(HEAD) as usize];
        data.read_exact(&mut first)?;
        let Some(head) = dyld::head(&first).map_err(|e| io::Error::other(format!("fork {i}: {e}")))? else {
            return Ok(());
        };
        let p = tmp.join(i.to_string());
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&p)?);
        w.write_all(&first)?;
        io::copy(data, &mut w)?;
        w.flush()?;
        found.push((head, p, fork.size));
        Ok(())
    })
    .map_err(|e| format!("{}: {e}", patch.display()))?;
    let heads: Vec<dyld::Head> = found.iter().map(|f| f.0.clone()).collect();
    let names = dyld::names(&heads).map_err(|e| format!("{}: {e}", patch.display()))?;
    if names.is_empty() {
        return Err(format!("{}: no dyld cache in it", patch.display()));
    }
    let mut done = Vec::new();
    for (j, name) in names {
        let dst = out.join(&name);
        fs::create_dir_all(dst.parent().expect("a file under out")).map_err(|e| e.to_string())?;
        fs::rename(&found[j].1, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        done.push((name, found[j].2));
    }
    fs::remove_dir(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    done.sort();
    Ok(done)
}
