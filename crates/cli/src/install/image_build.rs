// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image build [--size SIZE] [--bootstrap | --update] PAYLOADV2 CRYPTEX1 OUTPUT` (was
//! tools/disk/build-native.sh), as root: the container made with mkapfs (or, with --update, the user's own), its
//! volumes written through linux-apfs-rw one at a time in a private mount namespace (beringia_image::build), then what
//! Linux cannot write set in the unmounted container (beringia_image::apfs_write): the BSD flags, the firmlink
//! attribute's FILE_SYSTEM_OWNED, INODE_NO_RSRC_FORK on every directory (Apple's fsck_apfs wants it). Then apfsck and
//! the image made immutable (chattr +i); with --update no apfsck (it cannot read a container macOS has booted: "Keybag
//! entry: is too big."), the volume list instead. Queue it as a job that holds the whole machine (r0's run queue).
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use beringia_core::Env;
use beringia_image::build::{self, Inputs, Kind, Volumes};
use beringia_image::{apfs, apfs_write, patch};

use crate::run::common::var;
use crate::run::sys::Sys;

pub struct Args {
    pub size: String,
    pub kind: Kind,
    pub payload: PathBuf,
    pub cryptex1: PathBuf,
    pub out: PathBuf,
}

fn log(s: &str) {
    println!("{} {s}", chrono_now());
}

fn chrono_now() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{:02}:{:02}:{:02}", (t / 3600) % 24, (t / 60) % 60, t % 60)
}

/// Any hosted macOS instance is currently active (`/sys/class/beringia/inst*`).
fn guest_loaded(sys: &Sys) -> bool {
    !crate::run::machine::instances(sys).is_empty()
}

/// Every mount and umount with a limit: a wedged linux-apfs-rw hangs them for good.
fn limited(sys: &Sys, args: &[&str]) -> Result<(), String> {
    let o = sys
        .tool("timeout")
        .arg("300")
        .args(args)
        .output()
        .map_err(|e| format!("{}: {e}", args[0]))?;
    match o.status.code() {
        Some(0) => Ok(()),
        Some(124) => Err(format!(
            "{} timed out: linux-apfs-rw may be wedged; WSL needs a restart",
            args[0]
        )),
        _ => Err(format!(
            "{} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
    }
}

/// The container's volumes through a loop device, mounted read-write at one directory.
struct Loop<'a> {
    sys: &'a Sys,
    dev: String,
    at: PathBuf,
    mounted: bool,
}

impl Volumes for Loop<'_> {
    fn mount(&mut self, n: usize) -> Result<PathBuf, String> {
        let at = self.at.display().to_string();
        limited(
            self.sys,
            &[
                "mount",
                "-t",
                "apfs",
                "-o",
                &format!("readwrite,vol={n}"),
                &self.dev,
                &at,
            ],
        )?;
        self.mounted = true;
        let rw = self
            .sys
            .read("/proc/mounts")
            .is_ok_and(|m| m.lines().any(|l| l.contains(&format!(" {at} apfs rw"))));
        if !rw {
            return Err(format!("volume {n} did not mount read-write"));
        }
        Ok(self.at.clone())
    }

    fn umount(&mut self) -> Result<(), String> {
        limited(self.sys, &["umount", &self.at.display().to_string()])?;
        self.mounted = false;
        Ok(())
    }
}

impl Drop for Loop<'_> {
    fn drop(&mut self) {
        if self.mounted {
            let _ = limited(self.sys, &["umount", &self.at.display().to_string()]);
        }
        let _ = self.sys.tool("losetup").args(["-d", &self.dev]).status();
        let _ = std::fs::remove_dir(&self.at);
    }
}

pub fn run(a: &Args, env: &Env, sys: &Sys) -> Result<ExitCode, String> {
    if !sys.is_root() {
        return Err("run as root".into());
    }
    build::check_inputs(&a.payload, &a.cryptex1, a.kind)?;
    let progs = PathBuf::from(var(env, "BERINGIA_APFSPROGS"));
    let (mkapfs, apfsck) = (progs.join("mkapfs/mkapfs"), progs.join("apfsck/apfsck"));
    if !mkapfs.is_file() || !apfsck.is_file() {
        return Err(format!("no {} (tools/disk/build-apfsprogs.sh)", mkapfs.display()));
    }
    let update = a.kind == Kind::Update;
    let target = if update {
        let real = std::fs::canonicalize(&a.out).map_err(|_| format!("{}: no such disk", a.out.display()))?;
        if guest_loaded(sys) {
            return Err("a run is loaded: macOS must be shut down".into());
        }
        let real_s = real.display().to_string();
        if sys
            .read("/proc/mounts")
            .is_ok_and(|m| m.lines().any(|l| l.split(' ').next() == Some(real_s.as_str())))
        {
            return Err(format!("{} is mounted", a.out.display()));
        }
        // System, Data and Preboot are written by slot (vol=0, 1, 2): a container laid out otherwise would have its Data
        // volume emptied as the System one
        let c = apfs::read(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;
        if let Some(why) = apfs::roles_at(&c.volumes, &["system", "data", "preboot"]) {
            return Err(format!(
                "{} is not laid out as this builder lays out a container: {why}",
                a.out.display()
            ));
        }
        log(&format!("the update of {}", a.out.display()));
        a.out.clone()
    } else {
        if std::fs::symlink_metadata(&a.out).is_ok() {
            return Err(format!("{} exists (remove it first: chattr -i, rm)", a.out.display()));
        }
        let t = PathBuf::from(format!("{}.tmp", a.out.display()));
        if std::fs::symlink_metadata(&t).is_ok() {
            return Err(format!("{} exists: a failed build's (chattr -i, rm)", t.display()));
        }
        log(&format!("the container: {} ({})", a.out.display(), a.size));
        let ok = sys.quiet("truncate", ["-s", a.size.as_str(), &t.display().to_string()])
            && sys
                .tool(&mkapfs.display().to_string())
                .args([
                    "-V",
                    "BeringiaSystem:system:group",
                    "-V",
                    "BeringiaSystem - Data:data:group",
                    "-V",
                    "Preboot:preboot",
                    "-V",
                    "VM:vm",
                ])
                .arg(&t)
                .status()
                .is_ok_and(|s| s.success());
        if !ok {
            return Err(format!("mkapfs could not make {}", t.display()));
        }
        t
    };
    crate::run::mount::apfs_module(env, sys)?;
    let c = apfs::read(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let group = apfs::boot_group(&c.volumes)
        .map_err(|e| format!("no boot volume group in {}: {e}", target.display()))?
        .to_uppercase();

    sys.private_mounts()?;
    let dev = sys
        .text("losetup", ["-f", "--show", &target.display().to_string()])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or("losetup found no free loop device")?;
    let at = std::env::temp_dir().join(format!("beringia-build-{}", std::process::id()));
    std::fs::create_dir_all(&at).map_err(|e| e.to_string())?;
    let mut vols = Loop {
        sys,
        dev,
        at,
        mounted: false,
    };
    // Free memory above the watermarks while ~20 GB go through linux-apfs-rw (an allocation failure in apfs_create_node
    // turned the mount read-only); never while a macOS guest is loaded.
    let stop = Arc::new(AtomicBool::new(false));
    let dropper = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let sys = Sys::from_env();
            while !stop.load(Ordering::Relaxed) {
                if !guest_loaded(&sys) {
                    let _ = sys.tool("sync").status();
                    let _ = sys.write("/proc/sys/vm/drop_caches", "3");
                }
                for _ in 0..20 {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        })
    };
    let inputs = Inputs {
        payload: &a.payload,
        cryptex1: &a.cryptex1,
        group: &group,
        kind: a.kind,
        xattr_prefix: "osx.".into(),
        owners: true,
        owner: patch::ROOT,
    };
    let written = build::write_volumes(&mut vols, &inputs, &mut |s| log(&s));
    stop.store(true, Ordering::Relaxed);
    let _ = dropper.join();
    drop(vols);
    let flags = written?;

    // BSD flags, offline: only the inodes still in each volume
    for (v, f) in flags.iter().enumerate() {
        log(&format!("volume {v}: BSD flags on {} inodes", f.len()));
        if !f.is_empty() {
            log(&apfs_write::inode_flags_from(&target, v, f)?);
        }
    }
    // Leave com.apple.fs.firmlink with XATTR_DATA_EMBEDDED (0x2) only — do NOT set XATTR_FILE_SYSTEM_OWNED (0x4).
    // Apple's apfs.kext _handle_firmlink_ctl(SET) writes 0x2 only; setting 0x4 causes _handle_firmlink_ctl(CLEAR)
    // -> fs_remove_xattr(..., 0) to return EINVAL during macOS Software Update's eraseVolumeWithError:.
    for v in 0..4 {
        log(&apfs_write::dirs_internal_flags(&target, v, 0x8000)?);
    }
    // Match Apple newfs_apfs's private-dir (inode 3) mode 0o40644 so native OTA apfs_sealvolume computes the exact
    // Apple SSV Merkle root hash.
    log(&apfs_write::fix_private_dir_mode(&target, 0)?);
    let listing = |p: &Path| apfs::read(p).map(|c| apfs::listing(&c));
    if update {
        print!("{}", listing(&target)?);
        log(&format!("updated {} (volume group {group})", a.out.display()));
        return Ok(ExitCode::SUCCESS);
    }
    log("apfsck");
    if !sys
        .tool(&apfsck.display().to_string())
        .arg(&target)
        .status()
        .is_ok_and(|s| s.success())
    {
        log(&format!(
            "warning: apfsck found problems in {} (above)",
            target.display()
        ));
    }
    print!("{}", listing(&target)?);
    std::fs::rename(&target, &a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;
    if !sys.quiet("chattr", ["+i", &a.out.display().to_string()]) {
        log(&format!("warning: could not make {} immutable", a.out.display()));
    }
    log(&format!("built {} (volume group {group})", a.out.display()));
    Ok(ExitCode::SUCCESS)
}
