// SPDX-License-Identifier: GPL-2.0-only
//! `beringia disk find|status|create|init|grow|migrate-vhdx|reset`: the user's system disk is always a Windows VHDX
//! (dynamic sparse by default, or fixed; created via `virtdisk.dll` through `beringia-ui.exe` or `beringia.exe
//! win-disk`) attached to WSL with `wsl --mount --vhd PATH --bare`. WSL exposes it as `/dev/sdX` ("Virtual Disk"),
//! so it is identified by its bare APFS container UUID (`disk.uuid`, exported as `BERINGIA_SYSTEM_UUID`), never by
//! Linux device name.
//!
//!     find UUID                     the attached disk's device (exit 1: not attached)
//!     status [--json]               the configured VHDX disk: path, UUID, device, whether attached
//!     create [--dir D] [--size G]   (root) create a new Windows .vhdx, attach to WSL, initialize from golden image
//!     init DEVICE --size BYTES      (root) write the golden image onto an attached VHDX device and record disk.uuid
//!     grow                          when disk.grow_pending: macOS grows its APFS container to the VHDX's size
//!     migrate-vhdx [--dir D] ...    (root) losslessly migrate legacy $BERINGIA_WORK/system/macos.img to Windows .vhdx
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

use crate::desktop::runner::dumps;
use crate::run::common::var;
use crate::run::machine;
use crate::run::sys::Sys;

pub const DEFAULT_VHDX_GIB: u64 = 256;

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

/// Like [`lsblk`], but for any attached whole disk whose `fstype`/`uuid` was not populated by udev (common on minimal
/// WSL2 distros right after `wsl --mount --vhd --bare`), directly reads block 0's APFS container superblock (`NXSB`)
/// via `beringia_image::apfs::container_uuid` so `find()` never depends on udev or `blkid`.
pub fn lsblk_with_apfs_probe() -> Result<Vec<Disk>, String> {
    let mut disks = lsblk()?;
    for d in &mut disks {
        if d.kind == "disk" && (d.fstype.is_empty() || d.uuid.is_empty()) {
            let dev = format!("/dev/{}", d.name);
            if let Ok(u) = beringia_image::apfs::container_uuid(Path::new(&dev)) {
                d.fstype = "apfs".into();
                d.uuid = u.to_lowercase();
            }
        }
    }
    Ok(disks)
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

/// The one newly attached whole disk of `size` bytes present in `after` that was absent in `before`.
pub fn new_device_from_disks(before: &[Disk], after: &[Disk], size: u64) -> Result<String, String> {
    let new: Vec<&Disk> = after
        .iter()
        .filter(|d| d.kind == "disk" && d.size == size && !before.iter().any(|o| o.name == d.name))
        .collect();
    match new.as_slice() {
        [d] => Ok(format!("/dev/{}", d.name)),
        [] => Err(format!("no new disk of {size} bytes appeared in WSL")),
        _ => Err(format!("{} new disks of {size} bytes appeared in WSL", new.len())),
    }
}

/// Locate the Windows host `beringia.exe` binary reachable from WSL interop.
pub fn find_win_cli(repo_root: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BERINGIA_WIN_CLI").filter(|v| !v.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    for cand in [
        PathBuf::from("/mnt/c/Program Files/Beringia/beringia.exe"),
        repo_root.join("prebuilt/build/windows/beringia.exe"),
        PathBuf::from("/opt/beringia/prebuilt/build/windows/beringia.exe"),
    ] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("beringia.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Invoke `beringia.exe win-disk <ARGS...>` on the Windows host via WSL interop.
pub fn run_win_disk(repo_root: &Path, args: &[&str]) -> Result<String, String> {
    let exe = find_win_cli(repo_root).ok_or_else(|| {
        "cannot locate Windows beringia.exe (expected at C:\\Program Files\\Beringia\\beringia.exe or BERINGIA_WIN_CLI)"
            .to_string()
    })?;
    let o = Command::new(&exe)
        .arg("win-disk")
        .args(args)
        .output()
        .map_err(|e| format!("failed to run {} win-disk {}: {e}", exe.display(), args.join(" ")))?;
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if o.status.success() {
        Ok(out)
    } else {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        let detail = if !err.is_empty() { err } else { out };
        Err(format!("beringia.exe win-disk {}: {detail}", args.join(" ")))
    }
}

/// Read `disk.vhdx` from the caller's configuration file.
pub fn configured_vhdx(config: &Path) -> String {
    beringia_core::config::load(config, beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("disk.vhdx").ok().map(|v| v.to_string()))
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Read `disk.uuid` from `BERINGIA_SYSTEM_UUID` or `config.toml`.
pub fn configured_uuid(env: &beringia_core::Env, config: &Path) -> String {
    let from_env = env.get("BERINGIA_SYSTEM_UUID").unwrap_or("").trim();
    if !from_env.is_empty() {
        return from_env.to_lowercase();
    }
    beringia_core::config::load(config, beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("disk.uuid").ok().map(|v| v.to_string()))
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

/// Join a Windows folder path (`C:\Users\me\AppData\Local\Beringia`) and filename (`macos.vhdx`).
pub fn join_win_path(dir: &str, filename: &str) -> String {
    let clean = dir.trim().trim_end_matches(['\\', '/']);
    format!("{clean}\\{filename}")
}

/// Actionable error message when no `.vhdx` system disk is configured yet.
pub fn missing_vhdx_error(env: &beringia_core::Env) -> String {
    let legacy = crate::run::disk::legacy_system_path(env);
    if legacy.is_file() {
        format!(
            "legacy .img system disk found at {}, but runtime .img disks are no longer supported; migrate it losslessly to Windows .vhdx with: beringia disk migrate-vhdx",
            legacy.display()
        )
    } else {
        "no Windows .vhdx system disk configured (disk.vhdx / disk.uuid); create one with: beringia disk create"
            .to_string()
    }
}

/// Ensure the configured Windows `.vhdx` system disk is attached to WSL and return its `/dev/sdX` block device.
/// If not already attached and `disk.vhdx` is configured, automatically attaches it via `beringia.exe win-disk attach`.
pub fn ensure_attached(env: &beringia_core::Env) -> Result<String, String> {
    let cfg = beringia_core::env::config_path();
    let uuid = configured_uuid(env, &cfg);
    if uuid.is_empty() {
        return Err(missing_vhdx_error(env));
    }
    if let Some(dev) = find(&uuid, &lsblk_with_apfs_probe()?)? {
        return Ok(dev);
    }
    let vhdx = configured_vhdx(&cfg);
    if vhdx.is_empty() {
        return Err(format!(
            "the system disk (APFS container {uuid}) is not attached and disk.vhdx is not set in {}",
            cfg.display()
        ));
    }
    run_win_disk(env.root(), &["attach", &vhdx])?;
    for i in 0..15 {
        if let Some(dev) = find(&uuid, &lsblk_with_apfs_probe()?)? {
            return Ok(dev);
        }
        if i + 1 < 15 {
            std::thread::sleep(Duration::from_millis(400));
        }
    }
    Err(format!(
        "attached {vhdx} to WSL, but APFS container {uuid} did not appear in lsblk"
    ))
}

/// Whether a /proc/mounts or /proc/swaps source is the device or one of its partitions.
fn is_on(src: &str, device: &str) -> bool {
    src == device
        || src.strip_prefix(device).is_some_and(|r| {
            let r = r.trim_start_matches('p');
            !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Why the image must not be written onto `device`, or None. Only the disk just attached: a whole disk of
/// exactly `size` bytes (the VHDX size asked for), at least as big as the source image, nothing of it mounted or
/// swapped on (WSL's own disks are mounted or swap).
pub fn init_refusal(
    device: &str,
    size: u64,
    disks: &[Disk],
    mounts: &str,
    swaps: &str,
    source_size: u64,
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
    if size < source_size {
        return Some(format!(
            "{device} ({size} bytes) is smaller than the source image ({source_size} bytes)"
        ));
    }
    None
}

/// The configuration keys disk init sets: the container's UUID, and whether macOS grows its container at its next
/// start (the image's container has the image's size; the disk may be larger).
pub fn init_config(uuid: &str, size: u64, source_size: u64) -> [(&'static str, String); 2] {
    [
        ("disk.uuid", uuid.to_string()),
        ("disk.grow_pending", (size > source_size).to_string()),
    ]
}

fn set_config(path: &Path, key: &str, text: &str) -> Result<(), String> {
    let cpus = beringia_core::env::linux_cpus();
    let mut c = beringia_core::config::load(path, cpus).map_err(|e| e.to_string())?;
    c.set_text(key, text).map_err(|e| e.to_string())?;
    beringia_core::config::save(&c, path).map_err(|e| e.to_string())
}

fn grow_pending(path: &Path) -> bool {
    beringia_core::config::load(path, beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("disk.grow_pending").ok().map(|v| v.to_string() == "true"))
        .unwrap_or(false)
}

/// Probe the APFS container UUID of `device` via direct `NXSB` read with `blkid -p` fallback.
fn probe_device_apfs_uuid(device: &str) -> Result<String, String> {
    if let Ok(u) = beringia_image::apfs::container_uuid(Path::new(device)) {
        if !u.is_empty() {
            return Ok(u.to_lowercase());
        }
    }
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
    if field("TYPE") == "apfs" && !field("UUID").is_empty() {
        Ok(field("UUID").to_lowercase())
    } else {
        Err(format!("{device} holds no APFS container after the copy"))
    }
}

/// Sparsely write APFS container `source` onto attached VHDX block device `device` (`size` bytes) and return the
/// verified APFS container UUID.
fn write_source_to_device(
    source: &Path,
    device: &str,
    size: u64,
    expected_uuid: Option<&str>,
    show_progress: bool,
) -> Result<(String, u64), String> {
    let src_size = fs::metadata(source)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .ok_or_else(|| format!("source image not found: {}", source.display()))?;
    let read = |p: &str| fs::read_to_string(p).unwrap_or_default();
    let disks = lsblk()?;
    if let Some(why) = init_refusal(
        device,
        size,
        &disks,
        &read("/proc/mounts"),
        &read("/proc/swaps"),
        src_size,
    ) {
        return Err(format!("refused: {why}"));
    }
    // sparse: zero blocks of the image are skipped so a dynamic VHDX stays compact
    let status_arg = if show_progress {
        "status=progress"
    } else {
        "status=none"
    };
    let ok = Command::new("dd")
        .args([
            format!("if={}", source.display()),
            format!("of={device}"),
            "bs=16M".into(),
            "conv=sparse,fsync".into(),
            "oflag=direct".into(),
            status_arg.into(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err(format!("writing {} onto {device} failed", source.display()));
    }
    let _ = Command::new("blockdev").args(["--rereadpt", device]).output();
    let uuid = probe_device_apfs_uuid(device)?;
    if let Some(want) = expected_uuid {
        if !uuid.eq_ignore_ascii_case(want) {
            return Err(format!(
                "APFS container UUID mismatch after copy onto {device}: expected {want}, got {uuid}"
            ));
        }
    }
    Ok((uuid, src_size))
}

/// Attach a freshly created VHDX of `size_bytes` and wait up to 6 s for its `/dev/sdX` node to appear in `lsblk`.
fn attach_and_wait_new_device(
    repo_root: &Path,
    vhdx_path: &str,
    before: &[Disk],
    size_bytes: u64,
) -> Result<String, String> {
    run_win_disk(repo_root, &["attach", vhdx_path])?;
    for i in 0..15 {
        if let Ok(after) = lsblk() {
            if let Ok(dev) = new_device_from_disks(before, &after, size_bytes) {
                return Ok(dev);
            }
        }
        if i + 1 < 15 {
            std::thread::sleep(Duration::from_millis(400));
        }
    }
    let after = lsblk()?;
    new_device_from_disks(before, &after, size_bytes)
}

pub fn cmd_find(uuid: &str) -> i32 {
    match lsblk_with_apfs_probe().and_then(|d| find(uuid, &d)) {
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
    let cfg = beringia_core::env::config_path();
    let pt = configured_uuid(env, &cfg);
    let vhdx = configured_vhdx(&cfg);
    let (mut device, mut error) = (None, None);
    if !pt.is_empty() {
        match lsblk_with_apfs_probe().and_then(|d| find(&pt, &d)) {
            Ok(d) => device = d,
            Err(e) => error = Some(e),
        }
    }
    let legacy = crate::run::disk::legacy_system_path(env);
    let legacy_bytes = fs::metadata(&legacy)
        .ok()
        .map(|m| std::os::unix::fs::MetadataExt::blocks(&m) * 512);
    if as_json {
        println!(
            "{}",
            dumps(&[
                ("vhdx", json!(vhdx)),
                ("uuid", json!(pt)),
                ("device", json!(device)),
                ("attached", json!(device.is_some())),
                ("error", json!(error)),
                ("legacy_img", json!(legacy_bytes.map(|_| legacy.display().to_string()))),
                ("legacy_img_bytes", json!(legacy_bytes))
            ])
        );
    } else if !pt.is_empty() {
        let loc = if vhdx.is_empty() {
            String::new()
        } else {
            format!(" ({vhdx})")
        };
        println!(
            "{pt}{loc}: {}",
            device.or(error).unwrap_or_else(|| "not attached".into())
        );
    } else if let Some(b) = legacy_bytes {
        println!(
            "legacy .img disk at {} ({:.1} GiB used) — run `beringia disk migrate-vhdx` to migrate to Windows .vhdx",
            legacy.display(),
            b as f64 / (1u64 << 30) as f64
        );
    } else {
        println!("no system disk configured (disk.vhdx / disk.uuid) — run `beringia disk create`");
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
    let golden_path = Path::new(&golden);
    if !golden_path.is_file() || !Path::new(&format!("{golden}.provenance")).is_file() {
        return fail(2, format!("no sealed golden image at '{golden}' (beringia setup)"));
    }
    let (pt, gsize) = match write_source_to_device(golden_path, device, size, None, false) {
        Ok(v) => v,
        Err(e) => {
            let code = if e.starts_with("refused:") { 2 } else { 1 };
            return fail(code, e);
        }
    };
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

/// Create a new Windows `.vhdx` system disk from the sealed golden image (`beringia disk create`), attach it to WSL,
/// write the golden APFS container sparsely onto it, and record `disk.vhdx`, `disk.uuid`, and `disk.grow_pending`.
pub fn create_vhdx_from_golden(
    env: &beringia_core::Env,
    dir: Option<&str>,
    size_gib: u64,
    fixed: bool,
    filename: &str,
) -> Result<Value, String> {
    if super::euid() != 0 {
        return Err("disk create writes a disk: run as root".into());
    }
    if !(64..=4096).contains(&size_gib) {
        return Err(format!("--size must be between 64 and 4096 GiB (got {size_gib})"));
    }
    let golden = env.get("BERINGIA_GOLDEN").unwrap_or("").to_string();
    let golden_path = Path::new(&golden);
    let gmeta = fs::metadata(golden_path)
        .ok()
        .filter(|m| m.is_file())
        .filter(|_| Path::new(&format!("{golden}.provenance")).is_file())
        .ok_or_else(|| format!("no sealed golden image at '{golden}' (run `beringia setup` first)"))?;
    let gused = std::os::unix::fs::MetadataExt::blocks(&gmeta) * 512;
    let size_bytes = size_gib << 30;
    if size_bytes < gmeta.len() {
        return Err(format!(
            "requested size ({size_gib} GiB) is smaller than the golden image ({:.1} GiB)",
            gmeta.len() as f64 / (1u64 << 30) as f64
        ));
    }

    let win_dir = match dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => d.to_string(),
        None => run_win_disk(env.root(), &["default-dir"])?,
    };
    let vhdx_path = join_win_path(&win_dir, filename);
    let size_s = size_gib.to_string();
    let gused_s = gused.max(1 << 30).to_string();
    let mut create_args = vec![
        "create",
        vhdx_path.as_str(),
        "--size-gib",
        size_s.as_str(),
        "--golden-bytes",
        gused_s.as_str(),
    ];
    if fixed {
        create_args.push("--fixed");
    }
    run_win_disk(env.root(), &create_args)?;

    let before = lsblk()?;
    let result = (|| -> Result<(String, String, u64), String> {
        let dev = attach_and_wait_new_device(env.root(), &vhdx_path, &before, size_bytes)?;
        let (uuid, src_size) = write_source_to_device(golden_path, &dev, size_bytes, None, true)?;
        Ok((dev, uuid, src_size))
    })();
    let (dev, uuid, src_size) = match result {
        Ok(v) => v,
        Err(e) => {
            let _ = run_win_disk(env.root(), &["remove", &vhdx_path]);
            return Err(e);
        }
    };

    let cfg = beringia_core::env::config_path();
    set_config(&cfg, "disk.vhdx", &vhdx_path)?;
    for (k, v) in init_config(&uuid, size_bytes, src_size) {
        set_config(&cfg, k, &v)?;
    }
    Ok(json!({
        "vhdx": vhdx_path,
        "device": dev,
        "uuid": uuid,
        "size_gib": size_gib,
        "sparse": !fixed,
        "grow_pending": size_bytes > src_size,
    }))
}

pub fn cmd_create(
    env: &beringia_core::Env,
    dir: Option<&str>,
    size_gib: u64,
    fixed: bool,
    name: &str,
    as_json: bool,
) -> i32 {
    match create_vhdx_from_golden(env, dir, size_gib, fixed, name) {
        Ok(v) => {
            if as_json {
                println!("{v}");
            } else {
                println!(
                    "created Windows VHDX {} -> {} (APFS UUID {}, {} GiB)",
                    v["vhdx"].as_str().unwrap_or(""),
                    v["device"].as_str().unwrap_or(""),
                    v["uuid"].as_str().unwrap_or(""),
                    size_gib
                );
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// Losslessly migrate an existing legacy `$BERINGIA_WORK/system/macos.img` into a Windows NTFS `.vhdx`, preserving
/// all user data, APFS container UUID, and Sealed:Yes SSV snapshot metadata. Never deletes `macos.img` until the
/// target `.vhdx` passes APFS container & UUID verification.
pub fn migrate_legacy_img(
    env: &beringia_core::Env,
    sys: &Sys,
    dir: Option<&str>,
    size_gib: Option<u64>,
    fixed: bool,
    keep_img: bool,
    filename: &str,
) -> Result<Value, String> {
    if super::euid() != 0 {
        return Err("disk migrate-vhdx writes a disk: run as root".into());
    }
    if !machine::loaded(sys).is_empty() {
        return Err("macOS is currently running: shut it down first with `beringia stop`".into());
    }
    let state = var(env, "BERINGIA_STATE");
    let _lock = match crate::run::lock::Flock::take(&sys.path(format!("{state}/experiment.lock")), 0) {
        Ok(None) => return Err("a start is under way: wait for it or run `beringia stop`".into()),
        Ok(Some(l)) => Some(l),
        Err(_) => None,
    };

    let legacy = crate::run::disk::legacy_system_path(env);
    let meta = fs::metadata(&legacy)
        .ok()
        .filter(|m| m.is_file())
        .ok_or_else(|| format!("no legacy .img disk found at {}", legacy.display()))?;
    let src_size = meta.len();
    let src_used = std::os::unix::fs::MetadataExt::blocks(&meta) * 512;
    let src_container = beringia_image::apfs::read(&legacy)
        .map_err(|e| format!("{}: invalid APFS container ({e})", legacy.display()))?;
    let missing = beringia_image::apfs::missing_roles(&src_container.volumes, &["system", "data", "preboot"]);
    if !missing.is_empty() {
        return Err(format!(
            "{} is missing required APFS volumes: {}",
            legacy.display(),
            missing.join(", ")
        ));
    }
    let src_uuid = beringia_image::apfs::container_uuid(&legacy)?;
    let min_gib = src_size.div_ceil(1u64 << 30).max(64);
    let target_gib = match size_gib {
        Some(g) if g < min_gib => {
            return Err(format!(
                "requested --size {g} GiB is smaller than legacy disk virtual size ({min_gib} GiB)"
            ))
        }
        Some(g) if g > 4096 => return Err(format!("--size must be <= 4096 GiB (got {g})")),
        Some(g) => g,
        None => DEFAULT_VHDX_GIB.max(min_gib),
    };
    let target_bytes = target_gib << 30;

    let win_dir = match dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => d.to_string(),
        None => run_win_disk(env.root(), &["default-dir"])?,
    };
    let vhdx_path = join_win_path(&win_dir, filename);
    let size_s = target_gib.to_string();
    let used_s = src_used.max(1 << 30).to_string();
    eprintln!(
        "==> migrate-vhdx: creating {vhdx_path} ({target_gib} GiB {}, source {:.1} GiB used / {:.1} GiB virtual)",
        if fixed { "fixed" } else { "dynamic sparse" },
        src_used as f64 / (1u64 << 30) as f64,
        src_size as f64 / (1u64 << 30) as f64
    );
    let mut create_args = vec![
        "create",
        vhdx_path.as_str(),
        "--size-gib",
        size_s.as_str(),
        "--golden-bytes",
        used_s.as_str(),
    ];
    if fixed {
        create_args.push("--fixed");
    }
    run_win_disk(env.root(), &create_args)?;

    let before = lsblk()?;
    let copy_res = (|| -> Result<String, String> {
        eprintln!("==> migrate-vhdx: attaching {vhdx_path} to WSL");
        let dev = attach_and_wait_new_device(env.root(), &vhdx_path, &before, target_bytes)?;
        eprintln!("==> migrate-vhdx: sparse-copying {} -> {dev}", legacy.display());
        let (_uuid, _) = write_source_to_device(&legacy, &dev, target_bytes, Some(&src_uuid), true)?;
        let dst_container = beringia_image::apfs::read(Path::new(&dev))
            .map_err(|e| format!("post-copy APFS verification failed on {dev}: {e}"))?;
        let dst_missing = beringia_image::apfs::missing_roles(&dst_container.volumes, &["system", "data", "preboot"]);
        if !dst_missing.is_empty() || dst_container.volumes.len() != src_container.volumes.len() {
            return Err(format!(
                "post-copy APFS volume verification failed on {dev}: expected {} volumes, got {}",
                src_container.volumes.len(),
                dst_container.volumes.len()
            ));
        }
        Ok(dev)
    })();
    let dev = match copy_res {
        Ok(dev) => dev,
        Err(e) => {
            eprintln!("==> migrate-vhdx: copy failed, rolling back {vhdx_path} (legacy macos.img preserved)");
            let _ = run_win_disk(env.root(), &["remove", &vhdx_path]);
            return Err(e);
        }
    };

    let cfg = beringia_core::env::config_path();
    set_config(&cfg, "disk.vhdx", &vhdx_path)?;
    for (k, v) in init_config(&src_uuid, target_bytes, src_size) {
        set_config(&cfg, k, &v)?;
    }

    let mut legacy_removed = false;
    if !keep_img {
        eprintln!(
            "==> migrate-vhdx: removing legacy {} and trimming WSL ext4",
            legacy.display()
        );
        for f in [
            legacy.clone(),
            legacy.with_extension("img.tmp"),
            legacy.with_file_name(crate::run::disk::SET_UP_MARK),
        ] {
            let _ = fs::remove_file(&f);
        }
        legacy_removed = !legacy.exists();
        let work = var(env, "BERINGIA_WORK");
        if !work.is_empty() {
            sys.quiet("sync", ["-f", work]);
            if let Some(target) = sys
                .text("df", ["--output=target", work])
                .and_then(|t| t.lines().last().map(str::to_string))
            {
                sys.quiet("fstrim", [&target]);
            }
        }
    }

    Ok(json!({
        "vhdx": vhdx_path,
        "device": dev,
        "uuid": src_uuid,
        "volumes": src_container.volumes.len(),
        "size_gib": target_gib,
        "grow_pending": target_bytes > src_size,
        "legacy_removed": legacy_removed,
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_migrate_vhdx(
    env: &beringia_core::Env,
    sys: &Sys,
    dir: Option<&str>,
    size_gib: Option<u64>,
    fixed: bool,
    keep_img: bool,
    name: &str,
    as_json: bool,
) -> i32 {
    match migrate_legacy_img(env, sys, dir, size_gib, fixed, keep_img, name) {
        Ok(v) => {
            if as_json {
                println!("{v}");
            } else {
                println!(
                    "migrated to Windows VHDX {} -> {} (APFS UUID {}, {} volumes, {} GiB, grow_pending={}, legacy_removed={})",
                    v["vhdx"].as_str().unwrap_or(""),
                    v["device"].as_str().unwrap_or(""),
                    v["uuid"].as_str().unwrap_or(""),
                    v["volumes"].as_u64().unwrap_or(0),
                    v["size_gib"].as_u64().unwrap_or(0),
                    v["grow_pending"].as_bool().unwrap_or(false),
                    v["legacy_removed"].as_bool().unwrap_or(false),
                );
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// macOS's side of a larger disk: the container of / takes all of its physical store (treating an already-full
/// container where `diskutil apfs resizeContainer` returns -69519/-69743 as already grown).
pub const GROW_SCRIPT: &str = r#"c=$(/usr/sbin/diskutil info -plist / | /usr/bin/plutil -extract APFSContainerReference raw -) || exit 1
out=$(/usr/sbin/diskutil apfs resizeContainer "$c" 0 2>&1)
rc=$?
printf '%s\n' "$out"
[ "$rc" -eq 0 ] && exit 0
csz=$(/usr/sbin/diskutil info -plist "$c" | /usr/bin/plutil -extract TotalSize raw - 2>/dev/null || echo 0)
psz=$(/usr/sbin/diskutil info -plist disk0 | /usr/bin/plutil -extract TotalSize raw - 2>/dev/null || echo 0)
if [ "$csz" -gt 0 ] && [ "$psz" -gt 0 ] && [ "$csz" -ge "$psz" ]; then
  echo "APFS container $c already matches disk0 ($csz bytes)"
  exit 0
fi
exit "$rc""#;

/// When disk.grow_pending says so, macOS's container takes the disk's new space; the flag goes only when that worked
/// (else the next start tries again). run_exec(script) -> (status, output) runs a shell script as root in macOS (the
/// console channel answers some time after the desktop: a few tries).
pub fn grow(
    run_exec: &mut dyn FnMut(&str) -> (i32, String),
    config: &Path,
    tries: u32,
    wait: Duration,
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
        Duration::from_secs(30),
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

    #[test]
    fn join_win_path_handles_trailing_separators() {
        assert_eq!(
            join_win_path(r"C:\Users\solar\AppData\Local\Beringia\", "macos.vhdx"),
            r"C:\Users\solar\AppData\Local\Beringia\macos.vhdx"
        );
        assert_eq!(join_win_path(r"E:\Beringia", "macos.vhdx"), r"E:\Beringia\macos.vhdx");
    }

    #[test]
    fn new_device_from_disks_picks_the_one_new_disk_of_expected_size() {
        let before = disks();
        let mut after = before.clone();
        after.push(Disk {
            name: "sdf".into(),
            kind: "disk".into(),
            size: 256 * GIB,
            model: "Virtual Disk".into(),
            fstype: String::new(),
            uuid: String::new(),
        });
        assert_eq!(new_device_from_disks(&before, &after, 256 * GIB).unwrap(), "/dev/sdf");
        assert!(new_device_from_disks(&before, &after, 128 * GIB).is_err());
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

    fn cfg(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-udisk-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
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
        let _ = fs::remove_dir_all(path.parent().unwrap());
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
            Duration::ZERO,
        );
        let p = grow_pending(&path);
        let _ = fs::remove_dir_all(path.parent().unwrap());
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
