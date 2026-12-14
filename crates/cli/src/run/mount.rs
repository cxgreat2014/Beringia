// SPDX-License-Identifier: GPL-2.0-only
//! A system image mounted for the tools written for one root (the image patches, harvest, run-files), so that they find
//! /private, /Library, /Users and the rest where they always were (as root): `beringia image mount [-o ro|readwrite]
//! IMAGE MOUNTPOINT` and `beringia image mount -u MOUNTPOINT`. Moved from tools/disk/container-mount.sh (migration
//! step 6). The one volume of an old single-volume image; for a container (docs/adr/0011-apfs-container-image.md),
//! read-only, its System volume with the Data volume over the firmlinked directories and Preboot at
//! /System/Volumes/Preboot, as macOS sees it, or, with -o readwrite, its Data volume alone (below).
//!
//! IMAGE is a file (mounted through a loop device) or a block device (a run's snapshot). The firmlinks are the System
//! volume's /usr/share/firmlinks ("PATH<TAB>TARGET", TARGET relative to the Data volume). -u unmounts everything below
//! MOUNTPOINT and MOUNTPOINT itself. Used in a private mount namespace (unshare -m), as the callers do. Every mount and
//! umount has 300 s: a wedged linux-apfs-rw hangs them for good (2026-12-02), and nothing after that should touch APFS
//! until WSL has restarted. A failure (not a timeout) undoes what this call mounted and its loop device.
use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::process::Stdio;

use beringia_core::Env;

use super::common::var;
use super::sys::Sys;

enum Fail {
    /// A mount or umount that did not end: nothing may touch APFS any more.
    Wedged(String),
    Other(String),
}

/// `timeout 300 PROGRAM ARGS...`.
fn t(sys: &Sys, args: &[&str]) -> Result<(), Fail> {
    let o = sys
        .tool("timeout")
        .arg("300")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Fail::Other(format!("{}: {e}", args[0])))?;
    match o.status.code() {
        Some(0) => Ok(()),
        Some(124) => Err(Fail::Wedged(format!(
            "{} timed out: linux-apfs-rw may be wedged; WSL needs a restart (no more APFS work before)",
            args[0]
        ))),
        _ => Err(Fail::Other(format!(
            "{} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ))),
    }
}

pub(crate) fn apfs_module(env: &Env, sys: &Sys) -> Result<(), String> {
    let loaded = |sys: &Sys| {
        sys.read("/proc/modules")
            .is_ok_and(|m| m.lines().any(|l| l.starts_with("apfs ")))
    };
    if loaded(sys) {
        return Ok(());
    }
    let ko = std::env::var("BERINGIA_APFS_KO").unwrap_or_else(|_| var(env, "BERINGIA_APFS_KO").to_string());
    // or another instance's harvest loaded it meanwhile
    let ok = if ko.is_empty() {
        sys.quiet("modprobe", ["apfs"])
    } else {
        sys.quiet("insmod", [ko.as_str()]) || loaded(sys)
    };
    ok.then_some(())
        .ok_or_else(|| "no apfs module: set BERINGIA_APFS_KO to linux-apfs-rw's apfs.ko".into())
}

pub fn unmount(sys: &Sys, m: &str) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root".into());
    }
    t(sys, &["umount", "-R", m]).map_err(|f| match f {
        Fail::Wedged(e) | Fail::Other(e) => e,
    })
}

pub fn mount(env: &Env, sys: &Sys, opt: &str, img: &str, m: &str) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root".into());
    }
    if opt != "ro" && opt != "readwrite" {
        return Err("-o ro or -o readwrite".into());
    }
    apfs_module(env, sys)?;
    let nvol = beringia_image::apfs::read(&sys.path(img))
        .map_err(|e| format!("{img}: {e}"))?
        .volumes
        .len();
    // One block device for every volume: linux-apfs-rw shares a container between the mounts of one device, and two
    // loop devices on one file would be two containers writing the same blocks. A read-only device for a read-only
    // mount: the golden image is chattr +i.
    let block = fs::metadata(sys.path(img)).is_ok_and(|md| md.file_type().is_block_device());
    let looped = if block {
        None
    } else {
        let mut a = vec![];
        if opt == "ro" {
            a.push("-r");
        }
        a.extend(["-f", "--show", img]);
        Some(
            sys.text("losetup", &a)
                .filter(|d| !d.is_empty())
                .ok_or(format!("losetup {img} failed"))?,
        )
    };
    let dev = looped.as_deref().unwrap_or(img);
    // detaching a loop device that is in use only marks it to go with its last mount, as mount -o loop does
    let lazy = || {
        if let Some(d) = &looped {
            let _ = sys.quiet("losetup", ["-d", d.as_str()]);
        }
    };
    let mut mounted = false;
    let r = (|| -> Result<(), Fail> {
        if nvol == 1 {
            t(sys, &["mount", "-t", "apfs", "-o", opt, dev, m])?;
            mounted = true;
            return Ok(());
        }
        // A container: volume 0 is the System volume, 1 the Data volume, 2 Preboot (the image builder's order, beringia image build's mkapfs -V).
        // linux-apfs-rw 0.3.22 must never write a container that has another mount open (two oopses and a machine-wide
        // wedge, 2026-12-02): with -o readwrite only the Data volume is mounted, at MOUNTPOINT. Its root has the
        // firmlinks' targets (private, Library, Users, Applications, usr/local, ...), so a run's image patch finds
        // everything it writes where it would on one volume; what it reads from the System volume it takes from
        // BERINGIA_SYSTEM_ROOT (beringia experiment mounts the golden image's System volume read-only there).
        if opt == "readwrite" {
            t(sys, &["mount", "-t", "apfs", "-o", "readwrite,vol=1", dev, m])?;
            mounted = true;
            return Ok(());
        }
        t(sys, &["mount", "-t", "apfs", "-o", "ro", dev, m])?;
        mounted = true;
        let root = Path::new(m);
        let data = root.join("System/Volumes/Data");
        if !data.is_dir() {
            return Err(Fail::Other(format!(
                "{img}: no /System/Volumes/Data in volume 0 (not from the image builder?)"
            )));
        }
        let ds = data.display().to_string();
        t(sys, &["mount", "-t", "apfs", "-o", "ro,vol=1", dev, &ds])?;
        let preboot = root.join("System/Volumes/Preboot");
        if preboot.is_dir() {
            t(
                sys,
                &[
                    "mount",
                    "-t",
                    "apfs",
                    "-o",
                    "ro,vol=2",
                    dev,
                    &preboot.display().to_string(),
                ],
            )?;
        }
        let links = fs::read_to_string(root.join("usr/share/firmlinks"))
            .map_err(|e| Fail::Other(format!("{m}/usr/share/firmlinks: {e}")))?;
        for line in links.lines() {
            let Some((path, target)) = line.split_once('\t') else {
                continue;
            };
            if !path.starts_with('/') {
                continue;
            }
            let (from, to) = (data.join(target), format!("{m}{path}"));
            if from.is_dir() && Path::new(&to).is_dir() {
                t(sys, &["mount", "--bind", &from.display().to_string(), &to])?;
            }
        }
        Ok(())
    })();
    match r {
        Ok(()) => {
            lazy();
            Ok(())
        }
        Err(Fail::Wedged(e)) => Err(e),
        Err(Fail::Other(e)) => {
            if mounted {
                let _ = t(sys, &["umount", "-R", m]);
            }
            lazy();
            Err(e)
        }
    }
}
