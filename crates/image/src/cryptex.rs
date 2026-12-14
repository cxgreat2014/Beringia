// SPDX-License-Identifier: GPL-2.0-only
//! The OS cryptex's dyld shared cache, from the update's image patch (beringia_formats::ridiff): the files a bootstrap
//! system needs on its System volume to boot once without the OS cryptex, so that macOS's own RawImagePatch can then
//! restore the cryptex images (tools/disk/restore-cryptexes.sh). The patch has no names: each fork that is a cache file
//! is named from the caches' own headers (beringia_formats::dyld).
use beringia_formats::{dyld, im4p, ridiff};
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

/// What tools/disk/build-native.sh takes as CRYPTEX1, as (source, name): the restored `os.dmg` and `app.dmg` from
/// `restored`, and from the update's `boot/Firmware` each image's root hash and trust cache, told apart by the root
/// hash's IM4P type (`cssy` the OS cryptex's, `casy` the App cryptex's: the entries the Cryptex1 ticket signs,
/// docs/research/2026-12-12-image-builder-phase0.md), with the ticket (Manifests/Boot/restore/cryptex1).
pub fn cryptex1_files(firmware: &Path, restored: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let mut out = vec![
        (restored.join("os.dmg"), "os.dmg".to_string()),
        (restored.join("app.dmg"), "app.dmg".to_string()),
        (
            firmware.join("Manifests/Boot/restore/cryptex1/apticket.x86legacyap.im4m"),
            "apticket.x86legacyap.im4m".to_string(),
        ),
    ];
    let rd = fs::read_dir(firmware).map_err(|e| format!("{}: {e}", firmware.display()))?;
    let mut roots: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".dmg.root_hash"))
        })
        .collect();
    roots.sort();
    for p in roots {
        let bytes = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let kind = im4p::parse(&bytes).map_err(|e| format!("{}: {e}", p.display()))?.kind;
        let which = match &kind {
            b"cssy" => "os",
            b"casy" => "app",
            _ => continue, // the system volume's own (xsys), not a cryptex's
        };
        if out.iter().any(|(_, n)| n == &format!("{which}.dmg.root_hash")) {
            return Err(format!("{}: a second {which} cryptex root hash", p.display()));
        }
        let name = p.file_name().and_then(|n| n.to_str()).expect("checked above");
        let trust = p.with_file_name(name.replace(".root_hash", ".trustcache"));
        out.push((p.clone(), format!("{which}.dmg.root_hash")));
        out.push((trust, format!("{which}.dmg.trustcache")));
    }
    for want in ["os.dmg.root_hash", "app.dmg.root_hash"] {
        if !out.iter().any(|(_, n)| n == want) {
            return Err(format!(
                "{}: no {want} (an IM4P of type {})",
                firmware.display(),
                if want.starts_with("os") { "cssy" } else { "casy" }
            ));
        }
    }
    if let Some((p, _)) = out.iter().find(|(p, _)| !p.is_file()) {
        return Err(format!("no {}", p.display()));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(out)
}
