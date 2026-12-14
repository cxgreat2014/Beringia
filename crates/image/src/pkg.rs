// SPDX-License-Identifier: GPL-2.0-only
//! A member of an Apple `.pkg` expanded into a directory (the KDK's KDK.pkg and KDK_SDK.pkg: crates/cli/src/install/kdk.rs).
use std::fs;
use std::io::{self, BufReader, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use beringia_formats::{cpio, pbzx, xar};

fn inside(out: &Path, name: &str) -> Option<PathBuf> {
    let mut p = out.to_path_buf();
    for c in Path::new(name).components() {
        match c {
            Component::CurDir => {}
            Component::Normal(n) => p.push(n),
            _ => return None,
        }
    }
    Some(p)
}

/// Expand `member`'s payload of the package at `pkg` into `out` (xar → `<member>/Payload` → pbzx → cpio → files):
/// regular files, directories and symlinks with their permission bits (owners and times are not set); a name that
/// would leave `out` (absolute, `..`) is refused; hard links come out as separate copies. Returns (files, bytes).
pub fn expand(pkg: &Path, member: &str, out: &Path) -> Result<(u64, u64), Box<dyn std::error::Error>> {
    let mut a = xar::Archive::open(BufReader::new(fs::File::open(pkg)?))?;
    let path = format!("{member}/Payload");
    let entry = a
        .find(&path)
        .cloned()
        .ok_or_else(|| format!("{} has no {path}", pkg.display()))?;
    let payload = a.open_entry(&entry)?;
    let mut c = cpio::Reader::new(pbzx::Reader::new(BufReader::with_capacity(1 << 20, payload))?);
    fs::create_dir_all(out)?;
    let (mut files, mut bytes) = (0u64, 0u64);
    while let Some(h) = c.next_entry()? {
        let Some(dst) = inside(out, &h.name) else {
            return Err(format!("{}: a name outside the output directory", h.name).into());
        };
        let perm = fs::Permissions::from_mode(h.mode & 0o7777);
        if h.is_dir() {
            fs::create_dir_all(&dst)?;
            fs::set_permissions(&dst, fs::Permissions::from_mode((h.mode & 0o7777) | 0o700))?;
        } else if h.is_symlink() {
            let mut target = Vec::new();
            io::copy(&mut c.data(), &mut target)?;
            if let Some(d) = dst.parent() {
                fs::create_dir_all(d)?;
            }
            let _ = fs::remove_file(&dst);
            symlink(String::from_utf8(target)?, &dst)?;
        } else if h.is_file() {
            if let Some(d) = dst.parent() {
                fs::create_dir_all(d)?;
            }
            let mut f = fs::File::create(&dst)?;
            bytes += io::copy(&mut c.data(), &mut f)?;
            f.flush()?;
            fs::set_permissions(&dst, perm)?;
            files += 1;
        }
    }
    Ok((files, bytes))
}
