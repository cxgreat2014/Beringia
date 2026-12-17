// SPDX-License-Identifier: GPL-2.0-only
//! `beringia disk find|status|init|grow`: the user's system disk, a VHDX on Windows (sparse or fixed; the control panel
//! makes it with virtdisk.dll) attached to WSL with `wsl --mount --vhd PATH --bare`. WSL shows it as one more /dev/sdX
//! "Virtual Disk", as its own disks are, so it is known by what it holds, never by its name: the golden image is a bare
//! APFS container (macOS boots it as rd=disk0, no partition table), and the disk is found by that container's UUID
//! (the config key disk.uuid, exported as BERINGIA_SYSTEM_UUID).
//!
//!     find UUID                 the attached disk's device (exit 1: not attached)
//!     status [--json]           the configured disk: its UUID, device, whether attached
//!     init DEVICE --size BYTES  (root) the golden image onto the disk the panel has just attached and made (BYTES: its
//!                               size, which names it); its UUID recorded; a disk larger than the image is taken by
//!                               macOS at its first start (disk.grow_pending)
//!     grow                      when disk.grow_pending: macOS's container takes the disk's space (diskutil apfs
//!                               resizeContainer over the console channel); `beringia desktop` runs it once a run on
//!                               the user's disk is up
use std::process::Command;

use serde_json::{json, Value};

use crate::desktop::runner::dumps;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub model: String,
    pub fstype: String,
    pub uuid: String,
}

pub const LSBLK: [&str; 5] = ["lsblk", "-J", "-b", "-d", "-o"];
pub const LSBLK_COLUMNS: &str = "NAME,TYPE,SIZE,MODEL,FSTYPE,UUID";

pub fn parse_lsblk(text: &str) -> Result<Vec<Disk>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("lsblk: {e}"))?;
    let s = |d: &Value, k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(v.get("blockdevices")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|d| Disk {
                    name: s(d, "name"),
                    kind: s(d, "type"),
                    size: d
                        .get("size")
                        .and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|t| t.parse().ok())))
                        .unwrap_or(0),
                    model: s(d, "model").trim().to_string(),
                    fstype: s(d, "fstype"),
                    uuid: s(d, "uuid").to_lowercase(),
                })
                .collect()
        })
        .unwrap_or_default())
}

pub fn lsblk() -> Result<Vec<Disk>, String> {
    let o = Command::new(LSBLK[0])
        .args(&LSBLK[1..])
        .arg(LSBLK_COLUMNS)
        .output()
        .map_err(|e| format!("lsblk: {e}"))?;
    if !o.status.success() {
        return Err(format!("lsblk: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    parse_lsblk(&String::from_utf8_lossy(&o.stdout))
}

/// The device of the one whole disk holding the APFS container with this UUID; None if none. Loop devices (the
/// golden image) and device-mapper snapshots (runs) hold the same container and are not disks.
pub fn find(uuid: &str, disks: &[Disk]) -> Result<Option<String>, String> {
    let want = uuid.trim().to_lowercase();
    let hits: Vec<&Disk> = disks
        .iter()
        .filter(|d| d.kind == "disk" && d.fstype == "apfs" && !want.is_empty() && d.uuid == want)
        .collect();
    if hits.len() > 1 {
        let names: Vec<String> = hits.iter().map(|d| format!("/dev/{}", d.name)).collect();
        return Err(format!(
            "{} attached disks hold the container {uuid} ({}): detach the copies",
            hits.len(),
            names.join(", ")
        ));
    }
    Ok(hits.first().map(|d| format!("/dev/{}", d.name)))
}

/// Whether a /proc/mounts or /proc/swaps source is the device or one of its partitions.
fn is_on(src: &str, device: &str) -> bool {
    src == device
        || src.strip_prefix(device).is_some_and(|r| {
            let r = r.trim_start_matches('p');
            !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Why the golden image must not be written onto `device`, or None. Only the disk just attached: a whole disk of
/// exactly `size` bytes (the panel made the VHDX that size), at least as big as the image, nothing of it mounted or
/// swapped on (WSL's own disks are mounted or swap).
pub fn init_refusal(
    device: &str,
    size: u64,
    disks: &[Disk],
    mounts: &str,
    swaps: &str,
    golden_size: u64,
) -> Option<String> {
    let name = device.rsplit('/').next().unwrap_or(device);
    let Some(d) = disks.iter().find(|x| x.name == name).filter(|x| x.kind == "disk") else {
        return Some(format!("{device} is not an attached disk"));
    };
    for line in mounts.lines() {
        let mut f = line.split(' ');
        let src = f.next().unwrap_or("");
        if is_on(src, device) {
            return Some(format!("{device} is mounted ({})", f.next().unwrap_or(src)));
        }
    }
    if swaps.lines().any(|l| is_on(l.split(' ').next().unwrap_or(""), device)) {
        return Some(format!("{device} is swap"));
    }
    if d.size != size {
        return Some(format!(
            "{device} has size {}, not the {size} bytes of the disk asked for",
            d.size
        ));
    }
    if size < golden_size {
        return Some(format!(
            "{device} ({size} bytes) is smaller than the golden image ({golden_size} bytes)"
        ));
    }
    None
}

/// The configuration keys disk init sets: the container's UUID, and whether macOS grows its container at its next
/// start (the image's container has the image's size; the disk may be larger).
pub fn init_config(uuid: &str, size: u64, golden_size: u64) -> [(&'static str, String); 2] {
    [
        ("disk.uuid", uuid.to_string()),
        ("disk.grow_pending", (size > golden_size).to_string()),
    ]
}

fn set_config(path: &std::path::Path, key: &str, text: &str) -> Result<(), String> {
    let cpus = beringia_core::env::linux_cpus();
    let mut c = beringia_core::config::load(path, cpus).map_err(|e| e.to_string())?;
    c.set_text(key, text).map_err(|e| e.to_string())?;
    beringia_core::config::save(&c, path).map_err(|e| e.to_string())
}

fn grow_pending(path: &std::path::Path) -> bool {
    beringia_core::config::load(path, beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("disk.grow_pending").ok().map(|v| v.to_string() == "true"))
        .unwrap_or(false)
}

pub fn cmd_find(uuid: &str) -> i32 {
    match lsblk().and_then(|d| find(uuid, &d)) {
        Err(e) => {
            eprintln!("{e}");
            2
        }
        Ok(None) => 1,
        Ok(Some(dev)) => {
            println!("{dev}");
            0
        }
    }
}

pub fn cmd_status(env: &beringia_core::Env, as_json: bool) -> i32 {
    let pt = env.get("BERINGIA_SYSTEM_UUID").unwrap_or("").to_string();
    let (mut device, mut error) = (None, None);
    if !pt.is_empty() {
        match lsblk().and_then(|d| find(&pt, &d)) {
            Ok(d) => device = d,
            Err(e) => error = Some(e),
        }
    }
    // the file an install whose user sets macOS up boots (crates/cli/src/run/disk.rs, the file mode)
    let file = crate::run::disk::system_path(env);
    let file_bytes = std::fs::metadata(&file)
        .ok()
        .map(|m| std::os::unix::fs::MetadataExt::blocks(&m) * 512);
    let file_line = match file_bytes {
        Some(b) => format!("{}: {:.1} GiB used", file.display(), b as f64 / (1u64 << 30) as f64),
        None => format!("{}: not made yet (the first start makes it)", file.display()),
    };
    if as_json {
        println!(
            "{}",
            dumps(&[
                ("uuid", json!(pt)),
                ("device", json!(device)),
                ("attached", json!(device.is_some())),
                ("error", json!(error)),
                ("file", json!(file.display().to_string())),
                ("file_bytes", json!(file_bytes))
            ])
        );
    } else if pt.is_empty() && env.get("BERINGIA_ACCOUNT_MODE") == Some("own") {
        println!("{file_line}");
    } else if pt.is_empty() {
        println!("no system disk configured (disk.uuid)");
    } else {
        println!("{pt}: {}", device.or(error).unwrap_or_else(|| "not attached".into()));
    }
    0
}

pub fn cmd_init(env: &beringia_core::Env, device: &str, size: u64) -> i32 {
    let fail = |code: i32, msg: String| {
        eprintln!("{msg}");
        code
    };
    if super::euid() != 0 {
        return fail(2, "disk init writes a disk: run as root".into());
    }
    let golden = env.get("BERINGIA_GOLDEN").unwrap_or("").to_string();
    let gsize = std::fs::metadata(&golden).ok().filter(|m| m.is_file()).map(|m| m.len());
    let Some(gsize) = gsize.filter(|_| std::path::Path::new(&format!("{golden}.provenance")).is_file()) else {
        return fail(2, format!("no warm golden image at '{golden}' (beringia image warm)"));
    };
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let disks = match lsblk() {
        Ok(d) => d,
        Err(e) => return fail(2, e),
    };
    if let Some(why) = init_refusal(device, size, &disks, &read("/proc/mounts"), &read("/proc/swaps"), gsize) {
        return fail(2, format!("refused: {why}"));
    }
    // sparse: the zero blocks of the image are not written, so a sparse VHDX stays small
    let ok = Command::new("dd")
        .args([
            format!("if={golden}"),
            format!("of={device}"),
            "bs=16M".into(),
            "conv=sparse,fsync".into(),
            "oflag=direct".into(),
            "status=none".into(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return fail(1, format!("writing the golden image onto {device} failed"));
    }
    let _ = Command::new("blockdev").args(["--rereadpt", device]).output();
    let probe = Command::new("blkid")
        .args(["-p", "-o", "export", device])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let field = |k: &str| {
        probe
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or("")
            .to_string()
    };
    let pt = if field("TYPE") == "apfs" {
        field("UUID").to_lowercase()
    } else {
        String::new()
    };
    if pt.is_empty() {
        return fail(1, format!("{device} holds no APFS container after the copy"));
    }
    let path = beringia_core::env::config_path();
    for (k, v) in init_config(&pt, size, gsize) {
        if let Err(e) = set_config(&path, k, &v) {
            return fail(1, e);
        }
    }
    println!(
        "{}",
        dumps(&[
            ("device", json!(device)),
            ("uuid", json!(pt)),
            ("golden", json!(golden))
        ])
    );
    0
}

/// macOS's side of a larger disk: the container of / takes all of its physical store
pub const GROW_SCRIPT: &str = r#"c=$(diskutil info -plist / | plutil -extract APFSContainerReference raw -) && diskutil apfs resizeContainer "$c" 0"#;

/// When disk.grow_pending says so, macOS's container takes the disk's new space; the flag goes only when that worked
/// (else the next start tries again). run_exec(script) -> (status, output) runs a shell script as root in macOS (the
/// console channel answers some time after the desktop: a few tries).
pub fn grow(
    run_exec: &mut dyn FnMut(&str) -> (i32, String),
    config: &std::path::Path,
    tries: u32,
    wait: std::time::Duration,
) -> Vec<(&'static str, Value)> {
    if !grow_pending(config) {
        return vec![("grown", json!(false)), ("pending", json!(false))];
    }
    let mut out = String::new();
    for i in 0..tries {
        let (rc, o) = run_exec(GROW_SCRIPT);
        out = o;
        if rc == 0 {
            if let Err(e) = set_config(config, "disk.grow_pending", "false") {
                return vec![("grown", json!(true)), ("line", json!(e))];
            }
            let line = out
                .lines()
                .rfind(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            return vec![("grown", json!(true)), ("line", json!(line))];
        }
        if i + 1 < tries {
            std::thread::sleep(wait);
        }
    }
    let t = out.trim();
    let start = t.char_indices().rev().nth(299).map_or(0, |(i, _)| i);
    vec![
        ("grown", json!(false)),
        ("pending", json!(true)),
        ("error", json!(&t[start..])),
    ]
}

pub fn cmd_grow() -> i32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let mut run_exec = |script: &str| -> (i32, String) {
        let o = Command::new("timeout")
            .arg("600")
            .arg(&exe)
            .args(["exec", "-u", "root", "-n", "--", "/bin/sh", "-c", script])
            .output();
        match o {
            Ok(o) if o.status.code() == Some(124) => (1, "the console channel did not answer in 600 s".into()),
            Ok(o) => (
                o.status.code().unwrap_or(1),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                ),
            ),
            Err(e) => (1, e.to_string()),
        }
    };
    let out = grow(
        &mut run_exec,
        &beringia_core::env::config_path(),
        10,
        std::time::Duration::from_secs(30),
    );
    println!("{}", dumps(&out));
    let get = |k: &str| {
        out.iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v == &json!(true))
            .unwrap_or(false)
    };
    i32::from(!(get("grown") || !get("pending")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;
    const UUID: &str = "67601f5d-ef84-430b-b2e4-2e3c1ac334e5";

    /// lsblk -J -b -d -o NAME,TYPE,SIZE,MODEL,FSTYPE,UUID on WSL with one VHDX attached (sde) and a run's snapshot
    fn disks() -> Vec<Disk> {
        let v = json!({"blockdevices": [
            {"name": "sda", "type": "disk", "size": 389u64 << 20, "model": "Virtual Disk", "fstype": "ext4", "uuid": "1b0c5e9e-1111-4b1d-9c1e-2a3b4c5d6e7f"},
            {"name": "sdb", "type": "disk", "size": 8 * GIB, "model": "Virtual Disk", "fstype": "swap", "uuid": null},
            {"name": "sdc", "type": "disk", "size": 1024 * GIB, "model": "Virtual Disk", "fstype": "ext4", "uuid": null},
            {"name": "sde", "type": "disk", "size": 128 * GIB, "model": "Virtual Disk", "fstype": "apfs", "uuid": UUID.to_uppercase()},
            {"name": "loop0", "type": "loop", "size": 40 * GIB, "model": null, "fstype": "apfs", "uuid": UUID},
            {"name": "dm-0", "type": "dm", "size": 40 * GIB, "model": null, "fstype": "apfs", "uuid": UUID},
        ]});
        parse_lsblk(&v.to_string()).unwrap()
    }

    #[test]
    fn the_attached_disk_by_its_container() {
        let d = disks();
        assert_eq!(
            find(UUID, &d).unwrap().as_deref(),
            Some("/dev/sde"),
            "a disk, not the golden's loop or a snapshot"
        );
        assert_eq!(find("00000000-0000-0000-0000-000000000000", &d).unwrap(), None);
        let mut two = d.clone();
        two.push(Disk {
            name: "sdf".into(),
            ..d[3].clone()
        });
        assert!(find(UUID, &two).is_err());
        let mut other = d.clone();
        other[0].uuid = UUID.into(); // another kind of file system with that UUID is not the system disk
        assert_eq!(find(UUID, &other).unwrap().as_deref(), Some("/dev/sde"));
    }

    fn check(dev: &str, size: u64, mounts: &str, swaps: &str, golden: u64) -> Option<String> {
        init_refusal(dev, size, &disks(), mounts, swaps, golden)
    }

    #[test]
    fn only_the_disk_just_attached_of_the_size_asked_is_written() {
        assert_eq!(check("/dev/sde", 128 * GIB, "", "", 40 * GIB), None);
        assert!(check("/dev/sde", 64 * GIB, "", "", 40 * GIB).unwrap().contains("size"));
        assert!(check("/dev/sdc", 1024 * GIB, "/dev/sdc / ext4 rw 0 0\n", "", 40 * GIB)
            .unwrap()
            .contains("mounted"));
        assert!(
            check("/dev/sdb", 8 * GIB, "", "/dev/sdb partition 8388604 0 -2\n", 40 * GIB)
                .unwrap()
                .contains("swap")
        );
        assert!(
            check("/dev/sde", 128 * GIB, "/dev/sde2 /mnt/x apfs ro 0 0\n", "", 40 * GIB)
                .unwrap()
                .contains("mounted")
        );
        assert!(check("/dev/sde", 128 * GIB, "", "", 200 * GIB)
            .unwrap()
            .contains("smaller"));
        assert!(check("/dev/dm-0", 40 * GIB, "", "", 40 * GIB).is_some());
        assert!(check("/dev/nope", 40 * GIB, "", "", 40 * GIB).is_some());
    }

    fn cfg(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-udisk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("config.toml")
    }

    #[test]
    fn init_records_the_container_and_whether_it_grows() {
        assert_eq!(
            init_config("abc", 64 * GIB, 40 * GIB),
            [("disk.uuid", "abc".into()), ("disk.grow_pending", "true".into())]
        );
        assert_eq!(init_config("abc", 40 * GIB, 40 * GIB)[1].1, "false");
        let path = cfg("init");
        for (k, v) in init_config("03c24244-fcb6-4a31-8ad6-c028226167c4", 64 * GIB, 40 * GIB) {
            set_config(&path, k, &v).unwrap();
        }
        let c = beringia_core::config::load(&path, 8).unwrap();
        assert_eq!(
            c.get("disk.uuid").unwrap().to_string(),
            "03c24244-fcb6-4a31-8ad6-c028226167c4"
        );
        assert!(grow_pending(&path));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn run_grow(
        tag: &str,
        pending: bool,
        answers: Vec<(i32, &str)>,
    ) -> (Vec<(&'static str, Value)>, bool, Vec<String>) {
        let path = cfg(tag);
        set_config(&path, "disk.grow_pending", &pending.to_string()).unwrap();
        let mut it = answers.into_iter();
        let mut calls = Vec::new();
        let out = grow(
            &mut |s| {
                calls.push(s.to_string());
                let (rc, o) = it.next().unwrap();
                (rc, o.to_string())
            },
            &path,
            3,
            std::time::Duration::ZERO,
        );
        let p = grow_pending(&path);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        (out, p, calls)
    }

    #[test]
    fn grow_takes_the_space_once_and_keeps_the_flag_until_it_worked() {
        let (out, pending, calls) = run_grow("none", false, vec![]);
        assert_eq!(
            (dumps(&out), pending, calls.len()),
            (r#"{"grown": false, "pending": false}"#.to_string(), false, 0)
        );
        let (out, pending, calls) = run_grow("ok", true, vec![(0, "Finished APFS operation\n")]);
        assert_eq!(
            (dumps(&out), pending),
            (
                r#"{"grown": true, "line": "Finished APFS operation"}"#.to_string(),
                false
            )
        );
        assert!(calls[0].contains("resizeContainer"));
        let (_, pending, calls) = run_grow(
            "again",
            true,
            vec![(1, "did not answer"), (0, "Finished APFS operation")],
        );
        assert_eq!((pending, calls.len()), (false, 2));
        let (out, pending, calls) = run_grow("never", true, vec![(1, "no"); 3]);
        assert_eq!((pending, calls.len()), (true, 3));
        assert!(dumps(&out).contains(r#""error": "no""#));
    }
}
