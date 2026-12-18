// SPDX-License-Identifier: GPL-2.0-only
//! The system image in macOS's native layout, written volume by volume (`beringia image build`; was
//! tools/disk/build-native.sh): an APFS container with BeringiaSystem (role System) and "BeringiaSystem - Data" (role
//! Data) in a volume group, Preboot and VM.
//!
//! - System: the update's payload as the update writes it (extract: hard links from links.txt, owners, modes, extended
//!   attributes, times; BSD flags returned, set offline afterwards), then its firmlinks_payload over it (the firmlinked
//!   directories with SF_FIRMLINK and their com.apple.fs.firmlink attributes). What the payload holds under a firmlinked
//!   path goes to the Data volume instead, under the firmlink's target, as the installer writes it through the firmlink.
//!   Nothing of the OS cryptex is on the System volume (pure native, the user's decision of 2026-12-14): dyld grafts it
//!   from Preboot.
//! - Data: the System volume's own template of it (System/Library/Templates/Data), plus the firmlinked content above;
//!   firmlink targets the template lacks are empty directories.
//! - Preboot: <volume group UUID>/cryptex1/current with CRYPTEX1's files and os.clone.dmg, a copy of os.dmg of its own
//!   (the pre-reboot OS cryptex libignition asks for; a hard link fails the graft with EMLINK, run 20261213-235253).
//! - [`Kind::Bootstrap`]: the system that restores the cryptexes on a machine that has none yet: CRYPTEX1 is the OS
//!   cryptex's dyld shared cache (`beringia image dyld-cache`), put on the System volume with SF_RESTRICTED as Apple's
//!   images give the cache's files (0x00080000); Preboot gets no cryptex1, and libignition, finding no OS cryptex to
//!   graft, takes the System volume's cache (docs/research/2026-12-12-image-builder-phase0.md, the B experiment).
//! - [`Kind::Update`]: a macOS update over the user's own system: the System volume emptied and written as above; the
//!   Data volume keeps everything of the user's and gets only what the update writes through the firmlinks (the
//!   update's entries replace the old system's of the same names, a bundle whole); the template is not applied again.
//! - The hosted deviations, each with its reason, and nothing else differs from what the update writes:
//!   * BTAudioHALPlugin.driver moved out of /System/Library/Audio/Plug-Ins/HAL: with bluetoothd disabled (as it was
//!     until 2026-12-18) the plug-in retried bluetoothd's service without pause, about 7000 log entries a second;
//!     whether it is quiet now that bluetoothd runs is not verified;
//!   * cloudd disabled: it aborts at boot on a volume without data protection (SIGILL, run 20261203-134432).
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::{lchown, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::apfs_write::firmlink_paths;
use crate::extract::{self, Options};
use crate::patch::Owner;

/// The container's volumes, mounted read-write one at a time (linux-apfs-rw 0.3.22 oopsed with two): 0 System, 1 Data,
/// 2 Preboot.
pub trait Volumes {
    fn mount(&mut self, n: usize) -> Result<PathBuf, String>;
    fn umount(&mut self) -> Result<(), String>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Image,
    Bootstrap,
    Update,
}

/// What a Mac keeps in Preboot/<volume group>/cryptex1/current.
pub const CRYPTEX1: [&str; 7] = [
    "os.dmg",
    "app.dmg",
    "os.dmg.root_hash",
    "app.dmg.root_hash",
    "os.dmg.trustcache",
    "app.dmg.trustcache",
    "apticket.x86legacyap.im4m",
];
const BOOTSTRAP_CACHE: &str = "System/Library/dyld/dyld_shared_cache_x86_64h";
/// SF_RESTRICTED, as Apple's images give the dyld cache's files.
const SF_RESTRICTED: u32 = 0x0008_0000;

/// What the build reads, there and whole, before anything is written.
pub fn check_inputs(payload: &Path, cryptex1: &Path, kind: Kind) -> Result<(), String> {
    if !["payload.000", "links.txt", "firmlinks_payload"]
        .iter()
        .all(|f| payload.join(f).is_file())
    {
        return Err(format!(
            "{}: not an update's payloadv2 (payload.000, links.txt, firmlinks_payload)",
            payload.display()
        ));
    }
    if kind == Kind::Bootstrap {
        if !cryptex1.join(BOOTSTRAP_CACHE).is_file() {
            return Err(format!(
                "no {}/{BOOTSTRAP_CACHE} (beringia image dyld-cache)",
                cryptex1.display()
            ));
        }
    } else if let Some(f) = CRYPTEX1.iter().find(|f| !cryptex1.join(f).is_file()) {
        return Err(format!("no {}/{f}", cryptex1.display()));
    }
    Ok(())
}

/// How the volumes are written: `xattr_prefix` and `owners` as extract's (linux-apfs-rw keeps macOS's attributes under
/// osx.; as root); `owner` for what is copied in (root:wheel in an image).
pub struct Inputs<'a> {
    pub payload: &'a Path,
    pub cryptex1: &'a Path,
    /// The volume group's UUID, upper case: Preboot's directory.
    pub group: &'a str,
    pub kind: Kind,
    pub xattr_prefix: String,
    pub owners: bool,
    pub owner: Owner,
}

/// The BSD flags to set offline on the System and the Data volume (only inodes still in the volume: the firmlinked
/// content moved to Data is gone from System).
pub type Flags = [BTreeMap<u64, u32>; 2];

fn e(p: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |x| format!("{}: {x}", p.display())
}

fn merge(into: &mut BTreeMap<u64, u32>, from: Vec<(u64, u32)>) {
    for (ino, f) in from {
        *into.entry(ino).or_insert(0) |= f;
    }
}

fn extract_into(payload: &Path, root: &Path, i: &Inputs, subtree: Option<&str>) -> Result<Vec<(u64, u32)>, String> {
    let opts = Options {
        xattr_prefix: i.xattr_prefix.clone(),
        owners: i.owners,
        subtree: subtree.map(|s| s.trim_matches('/').as_bytes().to_vec()),
    };
    Ok(extract::extract_path(payload, root, &opts)?.flags)
}

/// Everything under `dir` (not crossing into another file system), `dir` itself too.
fn inodes(dir: &Path) -> Result<BTreeSet<u64>, String> {
    let dev = fs::symlink_metadata(dir).map_err(e(dir))?.dev();
    let mut out = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        let m = fs::symlink_metadata(&p).map_err(e(&p))?;
        if m.dev() != dev {
            continue;
        }
        out.insert(m.ino());
        if m.is_dir() {
            for d in fs::read_dir(&p).map_err(e(&p))? {
                stack.push(d.map_err(e(&p))?.path());
            }
        }
    }
    Ok(out)
}

fn count(dir: &Path) -> Result<usize, String> {
    Ok(inodes(dir)?.len().saturating_sub(1))
}

fn remove(p: &Path) -> Result<(), String> {
    let m = fs::symlink_metadata(p).map_err(e(p))?;
    if m.is_dir() {
        fs::remove_dir_all(p).map_err(e(p))
    } else {
        fs::remove_file(p).map_err(e(p))
    }
}

fn clear(dir: &Path) -> Result<(), String> {
    for d in fs::read_dir(dir).map_err(e(dir))? {
        remove(&d.map_err(e(dir))?.path())?;
    }
    Ok(())
}

/// The firmlinks to make: the system's usr/share/firmlinks lines ("PATH<TAB>TARGET") whose path the update's
/// firmlinks_payload makes (/AppleInternal is in the list, not in the update).
pub fn firmlinks(list: &str, payload: &[u8]) -> Vec<(String, String)> {
    let made: BTreeSet<String> = firmlink_paths(payload).into_iter().collect();
    list.lines()
        .filter_map(|l| {
            let (p, t) = l.split_once('\t')?;
            (p.starts_with('/') && p.len() > 1 && !t.is_empty() && !t.contains('\t') && made.contains(p))
                .then(|| (p.to_string(), t.to_string()))
        })
        .collect()
}

/// The three volumes written; the BSD flags to set offline. `say` gets each step's line.
pub fn write_volumes(v: &mut dyn Volumes, i: &Inputs, say: &mut dyn FnMut(String)) -> Result<Flags, String> {
    let update = i.kind == Kind::Update;
    let mut flags: Flags = [BTreeMap::new(), BTreeMap::new()];

    say("== System".into());
    let t = v.mount(0)?;
    if update {
        // the old system goes whole: nothing on the System volume is the user's
        say(format!("the old System volume: {} entries removed", count(&t)?));
        clear(&t)?;
    }
    merge(&mut flags[0], extract_into(i.payload, &t, i, None)?);
    let fp = i.payload.join("firmlinks_payload");
    merge(&mut flags[0], extract_into(&fp, &t, i, None)?);
    let list_path = t.join("usr/share/firmlinks");
    let list = fs::read_to_string(&list_path).map_err(e(&list_path))?;
    let fl = firmlinks(&list, &fs::read(&fp).map_err(e(&fp))?);
    say(format!("firmlinks: {}", fl.len()));
    let mut moved = Vec::new();
    for (path, target) in &fl {
        let d = t.join(&path[1..]);
        if !d.is_dir() {
            return Err(format!("firmlink {path} is not a directory on the System volume"));
        }
        let n = count(&d)?;
        if n > 0 {
            say(format!(
                "the payload's content of {path} goes to the Data volume's {target}: {n} entries"
            ));
            moved.push((path[1..].to_string(), target.clone()));
            clear(&d)?;
        }
    }
    for d in ["System/Volumes/Data", "System/Volumes/Preboot", "System/Volumes/VM"] {
        fs::create_dir_all(t.join(d)).map_err(e(&t))?;
    }
    // deviation: BTAudioHALPlugin out of the HAL plug-ins
    let hal = t.join("System/Library/Audio/Plug-Ins/HAL");
    if hal.join("BTAudioHALPlugin.driver").is_dir() {
        let off = t.join("System/Library/Audio/Plug-Ins/HAL.beringia-disabled");
        fs::create_dir_all(&off).map_err(e(&off))?;
        fs::rename(hal.join("BTAudioHALPlugin.driver"), off.join("BTAudioHALPlugin.driver")).map_err(e(&off))?;
    }
    // pure native: the System volume carries nothing of the OS cryptex
    for p in [BOOTSTRAP_CACHE, "usr/lib/libSystem.B.dylib"] {
        if fs::symlink_metadata(t.join(p)).is_ok() {
            return Err(format!("/{p} is on the System volume: it belongs to the OS cryptex"));
        }
    }
    if i.kind == Kind::Bootstrap {
        // the bootstrap: the OS cryptex's dyld cache on the System volume, SF_RESTRICTED as Apple's images have it
        let mut files = Vec::new();
        let mut stack = vec![PathBuf::new()];
        while let Some(rel) = stack.pop() {
            let p = i.cryptex1.join(&rel);
            for d in fs::read_dir(&p).map_err(e(&p))? {
                let d = d.map_err(e(&p))?;
                let r = rel.join(d.file_name());
                if d.file_type().map_err(e(&p))?.is_dir() {
                    stack.push(r);
                } else {
                    files.push(r);
                }
            }
        }
        for f in &files {
            let dst = t.join(f);
            fs::create_dir_all(dst.parent().unwrap_or(&t)).map_err(e(&dst))?;
            fs::copy(i.cryptex1.join(f), &dst).map_err(e(&dst))?;
            lchown(&dst, Some(i.owner.uid), Some(i.owner.gid)).map_err(e(&dst))?;
            fs::set_permissions(&dst, fs::Permissions::from_mode(0o644)).map_err(e(&dst))?;
            let ino = fs::symlink_metadata(&dst).map_err(e(&dst))?.ino();
            *flags[0].entry(ino).or_insert(0) |= SF_RESTRICTED;
        }
        say(format!("the bootstrap's dyld cache: {} files", files.len()));
    }
    let kept = inodes(&t)?;
    flags[0].retain(|ino, _| kept.contains(ino));
    v.umount()?;

    say("== Data".into());
    let t = v.mount(1)?;
    if !update {
        merge(
            &mut flags[1],
            extract_into(i.payload, &t, i, Some("System/Library/Templates/Data"))?,
        );
    }
    for (path, target) in &moved {
        let dst = t.join(target);
        if update && dst.is_dir() {
            // what the update writes through this firmlink replaces the old system's entries of the same names, one by
            // one (a bundle whole: a file the new one lacks would break its signature); the user's own stay
            let names = std::env::temp_dir().join(format!("beringia-build-names-{}", std::process::id()));
            let _ = fs::remove_dir_all(&names);
            fs::create_dir_all(&names).map_err(e(&names))?;
            let probe = Inputs {
                xattr_prefix: "user.".into(),
                owners: false,
                ..*i
            };
            let got = extract_into(i.payload, &names, &probe, Some(path));
            let entries: Vec<_> = fs::read_dir(&names).map_err(e(&names))?.flatten().collect();
            for n in entries {
                let name = n.file_name();
                say(format!("the update replaces {target}/{}", name.to_string_lossy()));
                if fs::symlink_metadata(dst.join(&name)).is_ok() {
                    remove(&dst.join(&name))?;
                }
            }
            let _ = fs::remove_dir_all(&names);
            got?;
        }
        fs::create_dir_all(&dst).map_err(e(&dst))?;
        merge(&mut flags[1], extract_into(i.payload, &dst, i, Some(path))?);
    }
    for (_, target) in &fl {
        if fs::symlink_metadata(t.join(target)).is_err() {
            say(format!("firmlink target not in the template: {target}"));
            fs::create_dir_all(t.join(target)).map_err(e(&t))?;
        }
    }
    // deviation: cloudd disabled. bluetoothd runs (IOBluetoothFamily is in the kernel collection, so it finds its
    // controller and answers "Unsupported"); an image of before 2026-12-18 had it disabled, and an update takes that
    // override away: with bluetoothd disabled IOBluetooth's clients can lose their one wake-up and wait forever
    crate::settings::launchd_disabled(&t, &["com.apple.bluetoothd"], None, None, i.owner)?;
    let d = crate::settings::launchd_disabled(&t, &["com.apple.cloudd"], Some(true), None, i.owner)?;
    say(crate::settings::overrides_summary(&t, None, &d));
    let kept = inodes(&t)?;
    flags[1].retain(|ino, _| kept.contains(ino));
    v.umount()?;

    say("== Preboot".into());
    let t = v.mount(2)?;
    if i.kind != Kind::Bootstrap {
        let g = t.join(i.group);
        let c = g.join("cryptex1/current");
        if c.exists() {
            fs::remove_dir_all(&c).map_err(e(&c))?;
        }
        fs::create_dir_all(&c).map_err(e(&c))?;
        for f in CRYPTEX1 {
            fs::copy(i.cryptex1.join(f), c.join(f)).map_err(e(&c.join(f)))?;
        }
        // a copy of its own: the graft refuses a file with two links (EMLINK)
        fs::copy(c.join("os.dmg"), c.join("os.clone.dmg")).map_err(e(&c))?;
        let mut stack = vec![g.clone()];
        while let Some(p) = stack.pop() {
            let m = fs::symlink_metadata(&p).map_err(e(&p))?;
            lchown(&p, Some(i.owner.uid), Some(i.owner.gid)).map_err(e(&p))?;
            let mode = if m.is_dir() { 0o755 } else { 0o644 };
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).map_err(e(&p))?;
            if m.is_dir() {
                for d in fs::read_dir(&p).map_err(e(&p))? {
                    stack.push(d.map_err(e(&p))?.path());
                }
            }
        }
        say(format!(
            "cryptex1: {} files in {}/cryptex1/current",
            CRYPTEX1.len() + 1,
            i.group
        ));
    } else {
        say("bootstrap: no cryptex1".into());
    }
    v.umount()?;
    Ok(flags)
}
