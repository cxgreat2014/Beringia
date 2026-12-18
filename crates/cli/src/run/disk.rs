// SPDX-License-Identifier: GPL-2.0-only
//! `beringia disk copy RUN_ID` and `beringia disk attach RUN_ID`: the disk of one run, made from the golden image,
//! which itself is never booted or written. Moved from scripts/run/disk-copy.sh (migration step 5).
//!
//! The golden image (BERINGIA_GOLDEN; keep it immutable, chattr +i) must be a sealed image (beringia image prepare or
//! beringia image warm, its .provenance file beside it) of the APFS container the image builder (beringia image build) builds: one without a Preboot
//! volume is refused before any disk is made. The disk is one of (BERINGIA_DISK_MODE):
//! - snapshot (the default, as root): a device-mapper snapshot of the golden image, made in under a second: the golden
//!   image on a read-only loop device every run shares, the run's writes in a sparse file $BERINGIA_WORK/runs/RUN_ID/
//!   disk.cow as big as the image, over which a persistent "snapshot" target is /dev/mapper/beringia-RUN_ID; both loop
//!   devices on direct I/O. dm-snapshot: the kernel's own module (modprobe), else BERINGIA_DM_SNAPSHOT_KO, else the one
//!   built in LINUX_KDIR, else scripts/host/dm-snapshot.sh's. Without it, or if the snapshot cannot be made, a copy.
//! - copy: a sparse copy, $BERINGIA_WORK/runs/RUN_ID/system.img, on the Linux file system.
//! - device: the user's own system disk, a VHDX beringia-ui.exe attached (BERINGIA_SYSTEM_UUID): booted as it is.
//! - file: the user's own system as a file, $BERINGIA_WORK/system/macos.img ([`system_file`]): a sparse copy of the
//!   golden image made at the first start, booted as it is at every start after it (what the user did in macOS's
//!   setup and since is on it). It is no run's disk: BERINGIA_KEEP_COPIES never counts or removes it; `beringia disk
//!   reset --yes` does.
//!
//! At most BERINGIA_KEEP_COPIES disks of each instance (default 2, this one included) exist at a time, not counting
//! those of runs that are loaded; older ones are removed before the new one is made. Then at least
//! BERINGIA_DISK_FREE_GIB (default 16) GiB must be free (for a copy, that much besides the copy): a snapshot whose
//! copy-on-write file cannot grow is invalidated, and the run's disk then fails with I/O errors. After removing old
//! disks the file system is trimmed (WSL's ext4.vhdx shrinks only when it is sparse and the blocks are trimmed).
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use beringia_core::Env;

use super::common::{num, var};
use super::machine;
use super::sys::Sys;

/// Sectors of 512 bytes: 16 KiB copied from the image the first time a run writes into it.
const CHUNK: u64 = 32;

/// The instance a run belongs to, from its id (instance N >= 1's end in -iN).
/// What kind of golden image this is, from the provenance file beside it: `own` (beringia image prepare: its user
/// sets macOS up) or `warm` (beringia image warm, whose file has no kind line). None: no provenance file, no golden
/// image.
pub fn kind(golden: &str) -> Option<String> {
    let text = std::fs::read_to_string(format!("{golden}.provenance")).ok()?;
    Some(
        text.lines()
            .find_map(|l| l.strip_prefix("kind="))
            .unwrap_or("warm")
            .trim()
            .to_string(),
    )
}

pub fn instance_of(run_id: &str) -> u32 {
    match run_id.rsplit_once("-i") {
        Some((_, n)) if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() => n.parse().unwrap_or(0),
        _ => 0,
    }
}

struct Disk<'a> {
    env: &'a Env,
    sys: &'a Sys,
    golden: String,
    runs: String,
    removed: bool,
}

impl Disk<'_> {
    fn has_snapshot_target(&self) -> bool {
        self.sys
            .text("dmsetup", ["targets"])
            .is_some_and(|t| t.lines().any(|l| l.starts_with("snapshot ")))
    }

    fn have_dm_snapshot(&self) -> bool {
        if !self.sys.is_root() || self.sys.text("which", ["dmsetup"]).is_none() {
            return false;
        }
        if self.has_snapshot_target() {
            return true;
        }
        // the kernel's own module where WSL ships its modules (Microsoft's kernel does: /lib/modules/<release>)
        self.sys.quiet("modprobe", ["-q", "dm_snapshot"]);
        if self.has_snapshot_target() {
            return true;
        }
        let work = var(self.env, "BERINGIA_WORK");
        for ko in [
            var(self.env, "BERINGIA_DM_SNAPSHOT_KO").to_string(),
            format!("{}/drivers/md/dm-snapshot.ko", var(self.env, "LINUX_KDIR")),
            format!("{work}/deps/dm-snapshot/dm-snapshot.ko"),
        ] {
            if ko.is_empty() || !Path::new(&ko).is_file() {
                continue;
            }
            self.sys.quiet("insmod", [&ko]);
            if self.has_snapshot_target() {
                return true;
            }
        }
        false
    }

    /// Detaches the read-only loop devices of golden images (this one, and those the kept snapshots were made of)
    /// that no snapshot uses any more. A loop still mounted is only marked to go away.
    fn golden_loops_gc(&self) {
        let mut goldens = vec![self.golden.clone()];
        if let Ok(d) = fs::read_dir(&self.runs) {
            for e in d.flatten() {
                if let Ok(t) = fs::read_to_string(e.path().join("disk.table")) {
                    goldens.extend(t.lines().filter_map(|l| l.strip_prefix("golden=")).map(str::to_string));
                }
            }
        }
        let table = self.sys.text("dmsetup", ["table"]).unwrap_or_default();
        let loops = self
            .sys
            .text("losetup", ["-n", "-O", "NAME,RO,BACK-FILE"])
            .unwrap_or_default();
        for l in loops.lines() {
            let mut w = l.split_whitespace();
            let (Some(dev), Some(ro)) = (w.next(), w.next()) else {
                continue;
            };
            let back = w.collect::<Vec<_>>().join(" ");
            let back = back.trim_end_matches(" (deleted)");
            if ro != "1" || !goldens.iter().any(|g| g == back) {
                continue;
            }
            let mm = self
                .sys
                .text("lsblk", ["-dn", "-o", "MAJ:MIN", dev])
                .unwrap_or_default()
                .replace(' ', "");
            if mm.is_empty() || table.contains(&format!(" {mm} ")) {
                continue;
            }
            if self.sys.quiet("losetup", ["-d", dev]) {
                eprintln!("disk-copy: detached {dev} ({back}), no snapshot uses it");
            }
        }
    }

    /// Direct I/O on a loop device: what a run reads and writes goes to the file past Linux's page cache, as the
    /// loader's own reads and writes of the snapshot do (native/linux/host/main.c, bh_disk_open).
    fn loop_direct(&self, dev: &str) {
        self.sys.quiet("losetup", ["--direct-io=on", dev]);
        if self
            .sys
            .text("losetup", ["-n", "-O", "DIO", dev])
            .map(|s| s.replace(' ', ""))
            .as_deref()
            != Some("1")
        {
            eprintln!("disk-copy: no direct I/O on {dev}: Linux caches what the run reads from it");
        }
    }

    /// The read-only loop device of the golden image, shared by every snapshot (made if there is none).
    fn golden_loop(&self) -> Option<String> {
        let found = self
            .sys
            .text("losetup", ["-n", "-O", "NAME,RO", "-j", &self.golden])
            .unwrap_or_default();
        let l = found
            .lines()
            .find_map(|l| {
                let mut w = l.split_whitespace();
                let (n, ro) = (w.next()?, w.next()?);
                (ro == "1").then(|| n.to_string())
            })
            .or_else(|| self.sys.text("losetup", ["-f", "--show", "-r", &self.golden]))?;
        self.loop_direct(&l);
        Some(l)
    }

    /// Puts the snapshot of run directory `d` together: its copy-on-write file's loop device and the target.
    fn snapshot_up(&self, d: &Path) -> Option<String> {
        let name = format!("beringia-{}", d.file_name()?.to_string_lossy());
        let cow = d.join("disk.cow").display().to_string();
        let mut made = None;
        if !self.sys.quiet("dmsetup", ["info", &name]) {
            let size = fs::metadata(self.sys.path(&self.golden)).ok()?.len();
            let gl = self.golden_loop()?;
            let cl = self
                .sys
                .text("losetup", ["-n", "-O", "NAME", "-j", &cow])
                .and_then(|t| t.lines().next().map(str::to_string))
                .filter(|l| !l.is_empty())
                .or_else(|| self.sys.text("losetup", ["-f", "--show", &cow]))?;
            self.loop_direct(&cl);
            // persistent (P): the exceptions are kept in the file, so the snapshot can be made again after a restart;
            // no udev sync: where udev does not answer, dmsetup would wait for it for good (mknodes makes the node)
            let table = format!("0 {} snapshot {gl} {cl} P {CHUNK}", size / 512);
            if !self.sys.quiet(
                "timeout",
                ["60", "dmsetup", "create", "--noudevsync", &name, "--table", &table],
            ) {
                self.sys.quiet("losetup", ["-d", &cl]);
                return None;
            }
            made = Some(cl);
            let _ = fs::write(
                d.join("disk.table"),
                format!(
                    "golden={}\ntable=0 {} snapshot <golden> <cow> P {CHUNK}\n",
                    self.golden,
                    size / 512
                ),
            );
        }
        self.sys.quiet("dmsetup", ["mknodes", &name]);
        let node = format!("/dev/mapper/{name}");
        let is_block = fs::metadata(self.sys.path(&node)).is_ok_and(|m| {
            use std::os::unix::fs::FileTypeExt;
            m.file_type().is_block_device()
        });
        if !is_block {
            // no node to give the loader: take down what was made, so no device and loop stay behind the fallback
            if let Some(cl) = made {
                self.sys
                    .quiet("timeout", ["60", "dmsetup", "remove", "--noudevsync", &name]);
                self.sys.quiet("losetup", ["-d", &cl]);
            }
            return None;
        }
        Some(node)
    }

    /// Takes down and deletes the disk of run directory `d` (snapshot or copy), unless a loaded run uses it.
    fn remove_disk(&mut self, d: &Path) {
        let name = format!("beringia-{}", d.file_name().unwrap_or_default().to_string_lossy());
        if d.join("disk.cow").exists() {
            let node = format!("/dev/mapper/{name}");
            if self.sys.exists(&node) && machine::disk_in_use(self.sys, &node) {
                return;
            }
            if self.sys.quiet("dmsetup", ["info", &name])
                && !self
                    .sys
                    .quiet("timeout", ["60", "dmsetup", "remove", "--noudevsync", &name])
            {
                eprintln!("disk-copy: {name} is busy, kept");
                return;
            }
            let cow = d.join("disk.cow").display().to_string();
            for l in self
                .sys
                .text("losetup", ["-n", "-O", "NAME", "-j", &cow])
                .unwrap_or_default()
                .lines()
            {
                if !l.is_empty() {
                    self.sys.quiet("losetup", ["-d", l]);
                }
            }
            let _ = fs::remove_file(d.join("disk.cow"));
            let _ = fs::remove_file(d.join("disk.table"));
            self.removed = true;
        }
        for f in [d.join("system.img"), d.join("system.img.tmp")] {
            if !f.exists() || fs::canonicalize(&f).is_ok_and(|p| p == Path::new(&self.golden)) {
                continue;
            }
            if machine::disk_in_use(self.sys, &f.display().to_string()) {
                continue;
            }
            if fs::remove_file(&f).is_ok() {
                self.removed = true;
            }
        }
    }
}

fn realpath_m(p: &str) -> String {
    fs::canonicalize(p)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| p.to_string())
}

/// The system disk of the device mode: found by its APFS container's GUID (`beringia disk find`).
fn device(env: &Env, sys: &Sys) -> Result<String, String> {
    let uuid = var(env, "BERINGIA_SYSTEM_UUID");
    if uuid.is_empty() {
        return Err("device mode needs BERINGIA_SYSTEM_UUID (the config key disk.uuid)".into());
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    sys.text(&me.display().to_string(), ["disk", "find", uuid]).ok_or_else(|| {
        format!("the system disk (APFS container {uuid}) is not attached: beringia-ui.exe attaches it (wsl --mount --vhd PATH --bare)")
    })
}

/// The file mode's disk.
pub fn system_path(env: &Env) -> PathBuf {
    PathBuf::from(format!("{}/system/macos.img", var(env, "BERINGIA_WORK")))
}

/// Beside the file mode's disk: written when a start of it reached the desktop, so macOS's setup is finished
/// (the run's id inside); `beringia disk reset` removes it with the disk.
pub const SET_UP_MARK: &str = "set-up";

/// Where the file mode's disk stands: "not made yet", "being set up" (the disk is there and no start of it has
/// reached the desktop) or "set up".
pub fn system_state(work: &str) -> &'static str {
    let dir = PathBuf::from(format!("{work}/system"));
    if !dir.join("macos.img").is_file() {
        "not made yet"
    } else if dir.join(SET_UP_MARK).is_file() {
        "set up"
    } else {
        "being set up"
    }
}

/// A start of the file mode's disk reached the desktop.
pub fn mark_set_up(work: &str, run_id: &str) {
    let mark = PathBuf::from(format!("{work}/system/{SET_UP_MARK}"));
    if !mark.exists() {
        let _ = fs::write(&mark, format!("{run_id}\n"));
    }
}

/// The system disk of the file mode: as it is when it exists (whatever the golden image is by now), else a sparse
/// copy of the golden image, made once. Refused, with the figures, when the file system has less free than the
/// image's used size and BERINGIA_DISK_FREE_GIB.
pub fn system_file(env: &Env, sys: &Sys) -> Result<String, String> {
    let disk = system_path(env);
    if disk.is_file() {
        return Ok(disk.display().to_string());
    }
    let golden_var = var(env, "BERINGIA_GOLDEN");
    if golden_var.is_empty() {
        return Err(
            "BERINGIA_GOLDEN is empty: no golden image to make the system disk from (scripts/lib/env.sh)".into(),
        );
    }
    if !Path::new(golden_var).is_file() {
        return Err(format!("no golden image at {golden_var} (beringia setup makes it)"));
    }
    let golden = realpath_m(golden_var);
    sealed(golden_var, &golden)?;
    let dir = disk.parent().expect("a file in a directory").to_path_buf();
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dir_s = dir.display().to_string();
    let floor: u64 = num::<u64>(env, "BERINGIA_DISK_FREE_GIB", 16) << 30;
    let used = fs::metadata(&golden).map(|m| m.blocks() * 512).unwrap_or(0);
    let avail: Option<u64> = sys
        .text("df", ["--output=avail", "-B1", &dir_s])
        .and_then(|t| t.lines().last().and_then(|l| l.trim().parse().ok()));
    if let Some(avail) = avail.filter(|a| *a < used + floor) {
        let target = sys
            .text("df", ["--output=target", &dir_s])
            .and_then(|t| t.lines().last().map(str::to_string))
            .unwrap_or_default();
        let _ = fs::remove_dir(&dir);
        return Err(format!(
            "only {} GiB free on {target} for the system disk, want {} (the image's {} GiB and BERINGIA_DISK_FREE_GIB)",
            avail >> 30,
            (used + floor) >> 30,
            used >> 30
        ));
    }
    eprintln!(
        "disk: making the system disk {} from {golden_var} (once)",
        disk.display()
    );
    let tmp = dir.join("macos.img.tmp");
    let copied = sys
        .tool("cp")
        .arg("--sparse=always")
        .arg(golden_var)
        .arg(&tmp)
        .status()
        .is_ok_and(|s| s.success());
    if !copied {
        let _ = fs::remove_file(&tmp);
        return Err(format!("copying {golden_var} to {} failed", disk.display()));
    }
    // the golden image is immutable and root's; the disk is written by every boot
    let _ = sys.quiet("chattr", ["-i", &tmp.display().to_string()]);
    fs::rename(&tmp, &disk).map_err(|e| format!("{}: {e}", disk.display()))?;
    Ok(disk.display().to_string())
}

/// Why a start of the user's own system cannot go on without the golden image, when that is so: the disk exists and
/// the image is gone. Every start's image patch reads macOS's System volume from the golden image (the disk's own
/// cannot be mounted beside its Data volume), so the image stays needed after the disk is made.
pub fn golden_gone(env: &Env) -> Option<String> {
    let golden = var(env, "BERINGIA_GOLDEN");
    if var(env, "BERINGIA_DISK_MODE") != "file"
        || golden.is_empty()
        || Path::new(golden).is_file()
        || !system_path(env).is_file()
    {
        return None;
    }
    Some(format!(
        "the golden image {golden} is gone: your system disk is kept ({}), but every start reads macOS's System \
         volume from the golden image; make it again with beringia setup --only image.prepare",
        system_path(env).display()
    ))
}

/// Whether `beringia disk reset` must run again through sudo: the disk exists (`owner`, its uid) and is not the
/// caller's, who is not root. Every boot writes the disk as root, so a user's own disk is root's.
pub fn reset_needs_root(owner: Option<u32>, euid: u32) -> bool {
    euid != 0 && owner.is_some_and(|o| o != euid)
}

/// The uid that owns the file mode's disk; None while there is none.
pub fn system_owner(env: &Env) -> Option<u32> {
    fs::metadata(system_path(env)).ok().map(|m| m.uid())
}

/// `beringia disk reset --yes`: the system disk removed, so that the next start makes a new one from the golden
/// image (macOS's setup starts over; everything in the old one is gone). Refused while a run is loaded.
pub fn reset(env: &Env, sys: &Sys, yes: bool) -> Result<String, (u8, String)> {
    let disk = system_path(env);
    if !yes {
        return Err((
            2,
            format!(
                "this removes {} with everything in it (the account, the files, the apps); say --yes",
                disk.display()
            ),
        ));
    }
    if !machine::loaded(sys).is_empty() {
        return Err((1, "a run is loaded: end it with beringia stop".into()));
    }
    // a start copies and patches the disk before any module is loaded, under the experiment's lock
    let state = var(env, "BERINGIA_STATE");
    let _lock = match super::lock::Flock::take(&sys.path(format!("{state}/experiment.lock")), 0) {
        Ok(None) => {
            return Err((
                1,
                "a start is under way: wait for it, or end it with beringia stop".into(),
            ))
        }
        Ok(Some(l)) => Some(l),
        // no state directory yet: nothing has started
        Err(_) => None,
    };
    let mut gone = false;
    for f in [
        disk.clone(),
        disk.with_extension("img.tmp"),
        disk.with_file_name(SET_UP_MARK),
    ] {
        match fs::remove_file(&f) {
            Ok(()) => gone = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err((1, format!("{}: {e}", f.display()))),
        }
    }
    Ok(if gone {
        format!("removed {}: the next start makes a new one", disk.display())
    } else {
        format!("no {}: nothing to remove", disk.display())
    })
}

/// A golden image is a sealed one: beringia image prepare (the user sets macOS up) and beringia image warm (the
/// ready-made account) write the provenance file beside the image they seal; a container straight from the image
/// builder (setup's image.build) has none, and has neither the hosted settings nor this tree's Metal bundle. And it
/// has a Preboot volume.
fn sealed(golden_var: &str, golden: &str) -> Result<(), String> {
    if kind(golden).is_none() {
        return Err(format!(
            "{golden_var} is not a golden image: no {golden}.provenance (make it with beringia setup: image.prepare, or image.warm for the ready-made account)"
        ));
    }
    let volumes = beringia_image::apfs::read(Path::new(golden))
        .map_err(|e| format!("{golden_var} is no golden image: {golden}: {e}"))?
        .volumes;
    if !beringia_image::apfs::missing_roles(&volumes, &["preboot"]).is_empty() {
        return Err(format!(
            "{golden_var} is no golden image: it has no Preboot volume (build it with beringia setup: image.build, then image.prepare or image.warm)"
        ));
    }
    Ok(())
}

/// RUN_ID's disk, made again from its files if needed (a snapshot is gone after a restart of the WSL VM; its
/// files are not).
pub fn attach(env: &Env, sys: &Sys, run_id: &str) -> Result<String, String> {
    match var(env, "BERINGIA_DISK_MODE") {
        "device" => return device(env, sys),
        "file" => return system_file(env, sys),
        _ => {}
    }
    let golden_var = var(env, "BERINGIA_GOLDEN");
    if golden_var.is_empty() {
        return Err("BERINGIA_GOLDEN is empty: no golden image to copy (scripts/lib/env.sh)".into());
    }
    let runs = format!("{}/runs", var(env, "BERINGIA_WORK"));
    let dir = PathBuf::from(format!("{runs}/{run_id}"));
    let mut d = Disk {
        env,
        sys,
        golden: realpath_m(golden_var),
        runs,
        removed: false,
    };
    if dir.join("disk.cow").exists() {
        // over the image it was made of (a demo boots another golden image than local.env's)
        if let Ok(t) = fs::read_to_string(dir.join("disk.table")) {
            if let Some(g) = t.lines().find_map(|l| l.strip_prefix("golden=")) {
                d.golden = g.to_string();
            }
        }
        if !Path::new(&d.golden).is_file() {
            return Err(format!(
                "no {}, the image the snapshot of {run_id} was made of",
                d.golden
            ));
        }
        if !d.have_dm_snapshot() {
            return Err(format!(
                "no dm-snapshot module to put the snapshot of {run_id} together"
            ));
        }
        return d
            .snapshot_up(&dir)
            .ok_or_else(|| format!("cannot put the snapshot of {run_id} together"));
    }
    if dir.join("system.img").exists() {
        return Ok(dir.join("system.img").display().to_string());
    }
    Err(format!("run {run_id} has no disk any more (pruned?)"))
}

/// Makes RUN_ID's disk; its path.
pub fn copy(env: &Env, sys: &Sys, run_id: &str) -> Result<String, String> {
    match var(env, "BERINGIA_DISK_MODE") {
        "device" => return device(env, sys),
        "file" => {
            if let Some(why) = golden_gone(env) {
                return Err(why);
            }
            // one macOS at a time on the user's system: the start's image patch mounts this disk read-write
            let disk = system_file(env, sys)?;
            if machine::disk_in_use(sys, &disk) {
                return Err(format!(
                    "{disk} is the disk of a macOS that is running (another instance): end it with beringia stop"
                ));
            }
            return Ok(disk);
        }
        _ => {}
    }
    let golden_var = var(env, "BERINGIA_GOLDEN");
    if golden_var.is_empty() {
        return Err("BERINGIA_GOLDEN is empty: no golden image to copy (scripts/lib/env.sh)".into());
    }
    if !Path::new(golden_var).is_file() {
        return Err(format!("no golden image at {golden_var}"));
    }
    let golden = realpath_m(golden_var);
    sealed(golden_var, &golden)?;
    let runs = format!("{}/runs", var(env, "BERINGIA_WORK"));
    let dir = PathBuf::from(format!("{runs}/{run_id}"));
    if dir.join("system.img").exists() || dir.join("disk.cow").exists() {
        return Err(format!("{} has a disk already", dir.display()));
    }
    let keep: i64 = num(env, "BERINGIA_KEEP_COPIES", 2);
    if keep < 1 {
        return Err("BERINGIA_KEEP_COPIES must be 1 or more".into());
    }
    let mut d = Disk {
        env,
        sys,
        golden: golden.clone(),
        runs: runs.clone(),
        removed: false,
    };
    // this instance's disks only (the other instance's last one may still be waiting for its harvest), oldest first by
    // modification time; never the golden image itself, never a disk a loaded run uses (counted as kept)
    let me = instance_of(run_id);
    let mut olds: Vec<(f64, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&runs) {
        for e in entries.flatten() {
            let rd = e.path();
            let newest = ["system.img", "system.img.tmp", "disk.cow"]
                .iter()
                .filter_map(|f| fs::metadata(rd.join(f)).ok())
                .map(|m| m.mtime() as f64 + m.mtime_nsec() as f64 / 1e9)
                .reduce(f64::max);
            if let Some(t) = newest {
                olds.push((t, rd));
            }
        }
    }
    olds.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut live = Vec::new();
    for (_, rd) in olds {
        let id = rd.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if instance_of(&id) != me {
            continue;
        }
        let node = format!("/dev/mapper/beringia-{id}");
        if sys.exists(&node) && machine::disk_in_use(sys, &node) {
            continue;
        }
        let img = rd.join("system.img");
        if img.exists() && machine::disk_in_use(sys, &img.display().to_string()) {
            continue;
        }
        live.push(rd);
    }
    let n = live.len() as i64 - (keep - 1);
    for rd in live.iter().take(n.max(0) as usize) {
        d.remove_disk(rd);
    }
    if d.removed && sys.is_root() {
        // ext4 frees the blocks at the journal commit: before that, fstrim skips them
        sys.quiet("sync", ["-f", &runs]);
        if let Some(target) = sys
            .text("df", ["--output=target", &runs])
            .and_then(|t| t.lines().last().map(str::to_string))
        {
            sys.quiet("fstrim", [&target]);
        }
    }

    let mode = match var(env, "BERINGIA_DISK_MODE") {
        "" => "snapshot",
        m => m,
    };
    let floor: u64 = num::<u64>(env, "BERINGIA_DISK_FREE_GIB", 16) << 30;
    let avail: Option<u64> = sys
        .text("df", ["--output=avail", "-B1", &runs])
        .and_then(|t| t.lines().last().and_then(|l| l.trim().parse().ok()));
    let golden_size = fs::metadata(&golden).map(|m| m.len()).unwrap_or(0);
    let need = if mode == "copy" {
        floor + fs::metadata(&golden).map(|m| m.blocks() * 512).unwrap_or(0)
    } else {
        floor
    };
    if let Some(avail) = avail {
        if avail < need {
            let target = sys
                .text("df", ["--output=target", &runs])
                .and_then(|t| t.lines().last().map(str::to_string))
                .unwrap_or_default();
            return Err(format!(
                "only {} GiB free on {target} for run {run_id}'s disk, want {} (BERINGIA_DISK_FREE_GIB): a full file system invalidates a snapshot mid-run",
                avail >> 30,
                need >> 30
            ));
        }
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if mode == "snapshot" {
        if d.have_dm_snapshot() {
            // room for every chunk of the image plus the exception store's own metadata (one 16-byte entry per chunk)
            let cow = dir.join("disk.cow");
            let f = fs::File::create(&cow).map_err(|e| format!("{}: {e}", cow.display()))?;
            f.set_len(golden_size + golden_size / 512 + (16 << 20))
                .map_err(|e| format!("{}: {e}", cow.display()))?;
            if let Some(node) = d.snapshot_up(&dir) {
                d.golden_loops_gc();
                return Ok(node);
            }
            let _ = fs::remove_file(&cow);
            let _ = fs::remove_file(dir.join("disk.table"));
            eprintln!("disk-copy: the snapshot could not be made; copying the image instead");
        } else {
            eprintln!("disk-copy: no dm-snapshot (root, dmsetup and the module: scripts/host/dm-snapshot.sh); copying the image");
        }
    } else if mode != "copy" {
        return Err(format!("BERINGIA_DISK_MODE={mode}: want snapshot or copy"));
    }
    d.golden_loops_gc();
    let copy = dir.join("system.img");
    let tmp = dir.join("system.img.tmp");
    if !sys
        .tool("cp")
        .arg("--sparse=always")
        .arg(golden_var)
        .arg(&tmp)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err(format!("copying {golden_var} failed"));
    }
    fs::rename(&tmp, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
    let _ = UNIX_EPOCH;
    Ok(copy.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The system disk is root's (every boot writes it as root): a user's `beringia disk reset` goes through sudo,
    /// as their start and stop do. A disk that is the caller's own (a test's) is removed as they are.
    #[test]
    fn a_users_reset_of_roots_disk_goes_through_sudo() {
        assert!(reset_needs_root(Some(0), 1000));
        assert!(!reset_needs_root(Some(0), 0));
        assert!(!reset_needs_root(Some(1000), 1000));
        // no disk: nothing to remove, said as the user
        assert!(!reset_needs_root(None, 1000));
    }

    #[test]
    fn where_the_system_disk_stands() {
        let d = std::env::temp_dir().join(format!("beringia-sysstate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let work = d.display().to_string();
        assert_eq!(system_state(&work), "not made yet");
        fs::create_dir_all(d.join("system")).unwrap();
        fs::write(d.join("system/macos.img"), "x").unwrap();
        assert_eq!(system_state(&work), "being set up");
        mark_set_up(&work, "20261217-162339");
        assert_eq!(system_state(&work), "set up");
        assert_eq!(
            fs::read_to_string(d.join("system").join(SET_UP_MARK)).unwrap(),
            "20261217-162339\n"
        );
        // the first run that reached the desktop stays named
        mark_set_up(&work, "20261218-000000");
        assert!(fs::read_to_string(d.join("system/set-up"))
            .unwrap()
            .starts_with("20261217"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_instance_of_a_run() {
        assert_eq!(instance_of("20261214-100000"), 0);
        assert_eq!(instance_of("20261214-100000-i1"), 1);
        assert_eq!(instance_of("x-i12"), 0);
    }
}
