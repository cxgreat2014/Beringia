// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image reseal [--disk PATH] [--assets DIR] [--no-backup] [--json]` (`v1.2.0`):
//!
//! Converts an unsealed (`Sealed: No`) macOS APFS container image into an Apple-native **`Sealed: Yes`**
//! Sealed System Volume (SSV) with a `Recovery` volume and >= 80 GiB sparse virtual capacity, while preserving
//! **100% of the user's `Data` volume** (accounts, applications, files, preferences), so macOS's built-in
//! **System Settings → Software Update** and `softwareupdate -i` work natively inside the guest.
//!
//! Zero Apple proprietary binaries are bundled in Beringia (ADR 0014): `apfs_sealvolume` is extracted at
//! runtime on the user's machine from Apple's `x86_64SURamDisk.dmg` (inside the macOS update package), run
//! inside a disposable `dm-snapshot` macOS boot over `BeringiaFS` against the unmounted target container,
//! and deleted immediately afterward.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use beringia_core::Env;
use beringia_image::apfs;
use serde::{Deserialize, Serialize};

use super::warm::in_own_mounts;
use super::Event;
use crate::run::common::{num, owner, var};
use crate::run::machine;
use crate::run::ota;
use crate::run::sys::Sys;

/// Minimum sparse virtual capacity (128 GiB) required for Apple built-in macOS OTA downloads, staging & apply.
pub const MIN_OTA_DISK_BYTES: u64 = 128 * 1024 * 1024 * 1024;

/// Summary returned by [`reseal_disk`] and serialized for `--json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResealReport {
    pub disk: String,
    pub backup: Option<String>,
    pub build: String,
    pub root_hash: String,
    pub sealed: bool,
    pub has_recovery: bool,
    pub already_sealed: bool,
}

/// Extract the 64-hex SHA-256 root hash from an Apple IM4P `*.root_hash` (`xsys`) payload if present.
/// Supports both raw 32-byte payloads and Apple's 208-byte APFS integrity header
/// (`[version: u32, flags: u32, hash_type: u32, hash_len: u32 (=32), digest: [u8; 32], ...]`).
pub fn extract_root_hash_from_im4p(raw: &[u8]) -> Option<String> {
    let payload = beringia_kc::extract::unwrap_im4p(raw);
    let digest = if payload.len() == 32 {
        payload
    } else if payload.len() >= 48 && u32::from_le_bytes(payload[12..16].try_into().ok()?) == 32 {
        &payload[16..48]
    } else {
        return None;
    };
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Find an Apple `*.root_hash` IM4P file in `<assets>/ota/AssetData/boot/Firmware/` (or `<assets>/<build>/...`)
/// and return its 64-hex hash.
pub fn find_expected_root_hash(assets: &Path, build: &str) -> Option<String> {
    for fw in [
        assets.join("ota/AssetData/boot/Firmware"),
        assets.join(build).join("ota/AssetData/boot/Firmware"),
    ] {
        let Ok(rd) = fs::read_dir(&fw) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.ends_with(".root_hash") && name.contains("x86") {
                    if let Ok(raw) = fs::read(&p) {
                        if let Some(h) = extract_root_hash_from_im4p(&raw) {
                            return Some(h);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Locate `x86_64SURamDisk.dmg` in `<assets>` or extract it from a cached macOS update `.zip` under `<assets>` / `<work>`.
pub fn find_or_extract_ramdisk(assets: &Path, work: &Path) -> Result<PathBuf, String> {
    for cand in [
        assets.join("ota/AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg"),
        assets.join("ota-ramdisk/x86_64SURamDisk.dmg"),
    ] {
        if cand.is_file() && fs::metadata(&cand).is_ok_and(|m| m.len() >= 100 * 1024 * 1024) {
            return Ok(cand);
        }
    }
    // Search sibling asset directories (e.g. another build under <work>/assets/*/) for an already-extracted ramdisk.
    if let Ok(rd) = fs::read_dir(work.join("assets")) {
        for e in rd.flatten() {
            for rel in [
                "ota/AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg",
                "ota-ramdisk/x86_64SURamDisk.dmg",
            ] {
                let cand = e.path().join(rel);
                if cand.is_file() && fs::metadata(&cand).is_ok_and(|m| m.len() >= 100 * 1024 * 1024) {
                    return Ok(cand);
                }
            }
        }
    }
    // Search for a downloaded macOS update .zip containing AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg.
    let dst = assets.join("ota-ramdisk/x86_64SURamDisk.dmg");
    for dir in [assets.to_path_buf(), work.join("downloads"), work.join("assets")] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "zip")
                && p.is_file()
                && extract_member_from_zip(&p, "AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg", &dst)
                    .is_ok()
            {
                return Ok(dst);
            }
        }
    }
    // Fallback for legacy installs that no longer keep the full update .zip locally:
    // query Apple's public Pallas MacSoftwareUpdate catalog and range-fetch only `x86_64SURamDisk.dmg` (~260 MiB).
    if fetch_ramdisk_from_apple_cdn(&dst).is_ok() {
        return Ok(dst);
    }
    Err(format!(
        "x86_64SURamDisk.dmg not found under {} or {}, and remote range-fetch failed; place x86_64SURamDisk.dmg at {}",
        assets.display(),
        work.display(),
        dst.display()
    ))
}

/// Base64url-decode the JWT payload returned by Apple's Pallas v2 API (`header.payload.sig`).
fn decode_pallas_jwt_payload(jwt: &str) -> Option<Vec<u8>> {
    let part = jwt.trim().split('.').nth(1)?;
    let mut out = Vec::with_capacity(part.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for b in part.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = (acc << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// Parse the newest macOS 26.x (`25*` build) OTA ZIP URL from an Apple Pallas JSON payload.
pub fn parse_pallas_ota_zip_url(payload_json: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(payload_json).ok()?;
    let assets = v.get("Assets")?.as_array()?;
    let mut best: Option<(String, String)> = None;
    for a in assets {
        let build = a.get("Build").and_then(|x| x.as_str()).unwrap_or("");
        let base = a.get("__BaseURL").and_then(|x| x.as_str()).unwrap_or("");
        let rel = a.get("__RelativePath").and_then(|x| x.as_str()).unwrap_or("");
        if base.is_empty() || rel.is_empty() || !rel.ends_with(".zip") {
            continue;
        }
        let url = format!("{base}{rel}");
        // Prefer macOS 26.x (`25*`) delta/full OTA packages; fall back to any highest build.
        let key = format!("{}_{}", if build.starts_with("25") { "1" } else { "0" }, build);
        if best.as_ref().is_none_or(|(bk, _)| key >= *bk) {
            best = Some((key, url));
        }
    }
    best.map(|(_, u)| u)
}

fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
fn u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

/// Parse ZIP/ZIP64 EOCD in `tail` (last bytes of a remote `.zip`) returning `(cd_offset, cd_size)`.
pub fn parse_zip_cd_bounds(tail: &[u8]) -> Option<(u64, u64)> {
    // Search backwards for ZIP64 EOCD record (0x06064b50) first, then standard EOCD (0x06054b50).
    for i in (0..=tail.len().saturating_sub(56)).rev() {
        if &tail[i..i + 4] == b"PK\x06\x06" {
            let cd_size = u64_le(tail, i + 40);
            let cd_off = u64_le(tail, i + 48);
            return Some((cd_off, cd_size));
        }
    }
    for i in (0..=tail.len().saturating_sub(22)).rev() {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            let cd_size = u32_le(tail, i + 12) as u64;
            let cd_off = u32_le(tail, i + 16) as u64;
            if cd_size != 0xffff_ffff && cd_off != 0xffff_ffff {
                return Some((cd_off, cd_size));
            }
        }
    }
    None
}

/// Locate a member inside a raw ZIP/ZIP64 central directory buffer, returning
/// `(compression_method, compressed_size, uncompressed_size, local_header_offset)`.
pub fn find_zip_cd_member(cd: &[u8], target: &str) -> Option<(u16, u64, u64, u64)> {
    let mut off = 0usize;
    while off + 46 <= cd.len() {
        if &cd[off..off + 4] != b"PK\x01\x02" {
            break;
        }
        let method = u16_le(cd, off + 10);
        let mut comp_sz = u32_le(cd, off + 20) as u64;
        let mut uncomp_sz = u32_le(cd, off + 24) as u64;
        let name_len = u16_le(cd, off + 28) as usize;
        let extra_len = u16_le(cd, off + 30) as usize;
        let comment_len = u16_le(cd, off + 32) as usize;
        let mut lfh_off = u32_le(cd, off + 42) as u64;
        let next = off + 46 + name_len + extra_len + comment_len;
        if next > cd.len() {
            break;
        }
        let name = std::str::from_utf8(&cd[off + 46..off + 46 + name_len]).unwrap_or("");
        if name == target {
            // Decode ZIP64 extended information extra field (header id 0x0001) if any field is 0xFFFFFFFF.
            let extra = &cd[off + 46 + name_len..off + 46 + name_len + extra_len];
            let mut eo = 0usize;
            while eo + 4 <= extra.len() {
                let id = u16_le(extra, eo);
                let sz = u16_le(extra, eo + 2) as usize;
                if id == 0x0001 && eo + 4 + sz <= extra.len() {
                    let mut p = eo + 4;
                    if uncomp_sz == 0xffff_ffff && p + 8 <= eo + 4 + sz {
                        uncomp_sz = u64_le(extra, p);
                        p += 8;
                    }
                    if comp_sz == 0xffff_ffff && p + 8 <= eo + 4 + sz {
                        comp_sz = u64_le(extra, p);
                        p += 8;
                    }
                    if lfh_off == 0xffff_ffff && p + 8 <= eo + 4 + sz {
                        lfh_off = u64_le(extra, p);
                    }
                    break;
                }
                eo += 4 + sz;
            }
            return Some((method, comp_sz, uncomp_sz, lfh_off));
        }
        off = next;
    }
    None
}

/// Range-fetch only `AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg` (~260 MiB) from Apple's official
/// public `MacSoftwareUpdate` OTA ZIP discovered via Pallas, avoiding a full 18 GiB download on legacy installs.
fn fetch_ramdisk_from_apple_cdn(out_path: &Path) -> Result<(), String> {
    let body = r#"{"ClientVersion":2,"AssetType":"com.apple.MobileAsset.MacSoftwareUpdate","AssetAudience":"60b55e25-a8ed-4f45-826c-c1495a4ccc65","DeviceName":"Mac","ProductType":"MacPro7,1","HWModelStr":"VMM-x86_64","ProductVersion":"26.5.1","BuildVersion":"25F80","CompatibilityVersion":20}"#;
    let pallas = Command::new("curl")
        .args([
            "-ksSf",
            "--max-time",
            "30",
            "-X",
            "POST",
            "https://gdmf.apple.com/v2/assets",
            "-H",
            "Content-Type: application/json",
            "-d",
            body,
        ])
        .output()
        .map_err(|e| format!("curl pallas: {e}"))?;
    if !pallas.status.success() {
        return Err("Apple Pallas query failed".into());
    }
    let jwt = String::from_utf8_lossy(&pallas.stdout);
    let payload = decode_pallas_jwt_payload(&jwt).ok_or("invalid Apple Pallas JWT")?;
    let url = parse_pallas_ota_zip_url(&payload).ok_or("no macOS OTA ZIP URL in Pallas response")?;

    let head = Command::new("curl")
        .args(["-sSfI", "--max-time", "30", &url])
        .output()
        .map_err(|e| format!("curl HEAD: {e}"))?;
    if !head.status.success() {
        return Err(format!("HEAD {url} failed"));
    }
    let total_len: u64 = String::from_utf8_lossy(&head.stdout)
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<u64>().ok())?
        })
        .ok_or("missing Content-Length on Apple OTA ZIP")?;

    let tail_start = total_len.saturating_sub(65536);
    let tail_out = Command::new("curl")
        .args([
            "-sSf",
            "--max-time",
            "30",
            "-r",
            &format!("{tail_start}-{}", total_len - 1),
            &url,
        ])
        .output()
        .map_err(|e| format!("curl EOCD: {e}"))?;
    if !tail_out.status.success() {
        return Err("failed to fetch ZIP EOCD".into());
    }
    let (cd_off, cd_size) = parse_zip_cd_bounds(&tail_out.stdout).ok_or("could not locate ZIP64 EOCD")?;
    let cd_out = Command::new("curl")
        .args([
            "-sSf",
            "--max-time",
            "60",
            "-r",
            &format!("{cd_off}-{}", cd_off + cd_size - 1),
            &url,
        ])
        .output()
        .map_err(|e| format!("curl central directory: {e}"))?;
    if !cd_out.status.success() {
        return Err("failed to fetch ZIP central directory".into());
    }
    let member = "AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg";
    let (method, comp_sz, _uncomp_sz, lfh_off) =
        find_zip_cd_member(&cd_out.stdout, member).ok_or("x86_64SURamDisk.dmg missing from OTA ZIP")?;
    let lfh_out = Command::new("curl")
        .args([
            "-sSf",
            "--max-time",
            "30",
            "-r",
            &format!("{lfh_off}-{}", lfh_off + 29),
            &url,
        ])
        .output()
        .map_err(|e| format!("curl LFH: {e}"))?;
    if !lfh_out.status.success() || lfh_out.stdout.len() < 30 {
        return Err("failed to fetch ZIP local header".into());
    }
    let lfh_name_len = u16_le(&lfh_out.stdout, 26) as u64;
    let lfh_extra_len = u16_le(&lfh_out.stdout, 28) as u64;
    let data_start = lfh_off + 30 + lfh_name_len + lfh_extra_len;
    let data_end = data_start + comp_sz - 1;

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let raw_part = PathBuf::from(format!("{}.raw.part", out_path.display()));
    let st = Command::new("curl")
        .args([
            "-sSf",
            "--max-time",
            "600",
            "-r",
            &format!("{data_start}-{data_end}"),
            "-o",
            &raw_part.display().to_string(),
            &url,
        ])
        .status()
        .map_err(|e| format!("curl ramdisk range: {e}"))?;
    if !st.success() {
        let _ = fs::remove_file(&raw_part);
        return Err("failed to range-download x86_64SURamDisk.dmg".into());
    }
    let part = PathBuf::from(format!("{}.part", out_path.display()));
    match method {
        0 => {
            fs::rename(&raw_part, &part).map_err(|e| format!("rename {}: {e}", part.display()))?;
        }
        8 => {
            let src = fs::File::open(&raw_part).map_err(|e| format!("open {}: {e}", raw_part.display()))?;
            let mut dec = flate2::read::DeflateDecoder::new(BufReader::new(src));
            let mut dst = fs::File::create(&part).map_err(|e| format!("create {}: {e}", part.display()))?;
            std::io::copy(&mut dec, &mut dst).map_err(|e| format!("inflate ramdisk: {e}"))?;
            let _ = fs::remove_file(&raw_part);
        }
        other => {
            let _ = fs::remove_file(&raw_part);
            return Err(format!(
                "unsupported ZIP compression method {other} for x86_64SURamDisk.dmg"
            ));
        }
    }
    fs::rename(&part, out_path).map_err(|e| format!("rename {}: {e}", out_path.display()))
}

fn extract_member_from_zip(zip_path: &Path, member: &str, out_path: &Path) -> Result<(), String> {
    let f = fs::File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let mut src = z.by_name(member).map_err(|e| format!("{member}: {e}"))?;
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let part = PathBuf::from(format!("{}.part", out_path.display()));
    let mut out = fs::File::create(&part).map_err(|e| format!("create {}: {e}", part.display()))?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = src.read(&mut buf).map_err(|e| format!("read {member}: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("write {}: {e}", part.display()))?;
    }
    fs::rename(&part, out_path).map_err(|e| format!("rename {}: {e}", out_path.display()))
}

/// Mount `x86_64SURamDisk.dmg` (raw 4096-byte-aligned APFS container) read-only via `linux-apfs-rw` in a private
/// mount namespace and copy `/System/Library/Filesystems/apfs.fs/Contents/Resources/apfs_sealvolume` into `stage_dir`.
pub fn extract_apfs_sealvolume(ramdisk: &Path, stage_dir: &Path, env: &Env, sys: &Sys) -> Result<PathBuf, String> {
    crate::run::mount::apfs_module(env, sys)?;
    fs::create_dir_all(stage_dir).map_err(|e| format!("create {}: {e}", stage_dir.display()))?;
    let dst = stage_dir.join("apfs_sealvolume");
    in_own_mounts(sys, || {
        let mnt = stage_dir.join("ramdisk-mnt");
        fs::create_dir_all(&mnt).map_err(|e| format!("create {}: {e}", mnt.display()))?;
        let dev = sys
            .text("losetup", ["-f", "--show", "-r", &ramdisk.display().to_string()])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("losetup failed for {}", ramdisk.display()))?;
        let mount_res = sys
            .tool("mount")
            .args(["-t", "apfs", "-o", "ro,vol=0", &dev, &mnt.display().to_string()])
            .output()
            .map_err(|e| format!("mount ramdisk: {e}"));
        let copy_res = match mount_res {
            Ok(o) if o.status.success() => {
                let src = mnt.join("System/Library/Filesystems/apfs.fs/Contents/Resources/apfs_sealvolume");
                let r = if src.is_file() {
                    fs::copy(&src, &dst)
                        .map_err(|e| format!("copy {}: {e}", src.display()))
                        .and_then(|_| {
                            fs::set_permissions(&dst, fs::Permissions::from_mode(0o755))
                                .map_err(|e| format!("chmod {}: {e}", dst.display()))
                        })
                } else {
                    Err(format!("apfs_sealvolume not found inside {}", ramdisk.display()))
                };
                let _ = sys.tool("umount").arg(&mnt).status();
                r
            }
            Ok(o) => Err(format!(
                "mount {} failed: {}",
                ramdisk.display(),
                String::from_utf8_lossy(&o.stderr).trim()
            )),
            Err(e) => Err(e),
        };
        let _ = sys.tool("losetup").args(["-d", &dev]).status();
        let _ = fs::remove_dir(&mnt);
        copy_res
    })?;
    Ok(dst)
}

/// Read `ProductBuildVersion` from `vol=0` of an unmounted APFS container (regular file or block device) via `linux-apfs-rw`.
pub fn read_image_build(img: &Path, env: &Env, sys: &Sys) -> Result<String, String> {
    crate::run::mount::apfs_module(env, sys)?;
    let out_file = std::env::temp_dir().join(format!("beringia-build-probe-out-{}", std::process::id()));
    let _ = fs::remove_file(&out_file);
    let is_file = fs::metadata(img).is_ok_and(|m| m.is_file());
    in_own_mounts(sys, || {
        let mnt = std::env::temp_dir().join(format!("beringia-build-probe-{}", std::process::id()));
        fs::create_dir_all(&mnt).map_err(|e| format!("create {}: {e}", mnt.display()))?;
        let dev = if is_file {
            sys.text("losetup", ["-f", "--show", "-r", &img.display().to_string()])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("losetup failed for {}", img.display()))?
        } else {
            img.display().to_string()
        };
        let ok = sys
            .tool("mount")
            .args(["-t", "apfs", "-o", "ro,vol=0", &dev, &mnt.display().to_string()])
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            if let Some(b) = ota::read_system_build(&mnt) {
                let _ = fs::write(&out_file, b.as_bytes());
            }
            let _ = sys.tool("umount").arg(&mnt).status();
        }
        if is_file {
            let _ = sys.tool("losetup").args(["-d", &dev]).status();
        }
        let _ = fs::remove_dir(&mnt);
        Ok(())
    })?;
    let found = fs::read_to_string(&out_file).unwrap_or_default().trim().to_string();
    let _ = fs::remove_file(&out_file);
    if found.is_empty() {
        Err(format!("could not read ProductBuildVersion from {}", img.display()))
    } else {
        Ok(found)
    }
}

/// Parse `BERINGIA_RESEAL_OK HASH=<64HEX> ALREADY=<0|1> RECOVERY=<0|1>` from guest script output.
pub fn parse_guest_result(output: &str) -> Option<(String, bool, bool)> {
    for line in output.lines().rev() {
        let Some(rest) = line.trim().strip_prefix("BERINGIA_RESEAL_OK ") else {
            continue;
        };
        let mut hash = None;
        let mut already = false;
        let mut recovery = false;
        for tok in rest.split_whitespace() {
            if let Some(h) = tok.strip_prefix("HASH=") {
                if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
                    hash = Some(h.to_ascii_lowercase());
                }
            } else if let Some(v) = tok.strip_prefix("ALREADY=") {
                already = v == "1";
            } else if let Some(v) = tok.strip_prefix("RECOVERY=") {
                recovery = v == "1";
            }
        }
        if let Some(h) = hash {
            return Some((h, already, recovery));
        }
    }
    None
}

/// Extract the 64-hex hash from a `com.apple.os.update-<64HEX>` snapshot name.
#[allow(dead_code)]
pub fn parse_os_update_hash(text: &str) -> Option<String> {
    let marker = "com.apple.os.update-";
    for line in text.lines() {
        if let Some(idx) = line.find(marker) {
            let tail = &line[idx + marker.len()..];
            let hex: String = tail.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            if hex.len() == 64 {
                return Some(hex.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Generate the POSIX `/bin/sh` script executed inside the disposable macOS guest over `BeringiaFS` to resize,
/// add `Recovery`, clean legacy `BTAudioHALPlugin.driver` sibling entries, seal the System volume via Apple's
/// `apfs_sealvolume`, and bless a companion root snapshot so `CSR=0x86f` boots cleanly without `Apple Internal`.
pub fn guest_reseal_script(img_name: &str, expected_hash: Option<&str>) -> String {
    let verify_hash = match expected_hash {
        Some(h) if h.len() == 64 => h,
        _ => "0000000000000000000000000000000000000000000000000000000000000000",
    };
    let verify_flags = format!("-V {verify_hash} -a");
    format!(
        r#"set -eu
IMG="/Volumes/RESEAL/{img_name}"
SEAL="/Volumes/RSTAGE/apfs_sealvolume"
if [ ! -f "$IMG" ]; then echo "ERROR: missing $IMG"; exit 2; fi
if [ ! -x "$SEAL" ]; then echo "ERROR: missing executable $SEAL"; exit 2; fi

echo "BERINGIA_RESEAL_STEP attach"
ATTACH_OUT=$(/usr/sbin/diskutil image attach --noMount "$IMG" 2>&1)
echo "$ATTACH_OUT"
PHYS=$(printf '%s\n' "$ATTACH_OUT" | awk '/^\/dev\/disk[0-9]+/{{print $1; exit}}')
CONT=$(printf '%s\n' "$ATTACH_OUT" | awk '/synthesized/{{print $1; exit}}')
if [ -z "$CONT" ]; then
    CONT=$(printf '%s\n' "$ATTACH_OUT" | awk '/Apple_APFS_Container/{{print $1; exit}}')
fi
if [ -z "$CONT" ]; then CONT="$PHYS"; fi
if [ -z "$PHYS" ] || [ -z "$CONT" ]; then
    echo "ERROR: failed to parse attached disk ($PHYS / $CONT)"
    exit 3
fi
cleanup() {{
    umount /tmp/rs_mnt 2>/dev/null || true
    /usr/sbin/diskutil eject "$PHYS" >/dev/null 2>&1 || true
}}
trap cleanup EXIT
sleep 1

echo "BERINGIA_RESEAL_STEP resize"
/usr/sbin/diskutil apfs resizeContainer "$CONT" 0 2>&1 || true

APFS_LIST=$(/usr/sbin/diskutil apfs list "$CONT" 2>&1)
if ! printf '%s\n' "$APFS_LIST" | grep -q "(Recovery)"; then
    echo "BERINGIA_RESEAL_STEP add_recovery"
    /usr/sbin/diskutil apfs addVolume "$CONT" APFS Recovery -role R 2>&1
    APFS_LIST=$(/usr/sbin/diskutil apfs list "$CONT" 2>&1)
fi
HAS_REC=0
if printf '%s\n' "$APFS_LIST" | grep -q "(Recovery)"; then HAS_REC=1; fi

SYS_DEV=$(printf '%s\n' "$APFS_LIST" | awk '/\(System\)/{{for(i=1;i<=NF;i++) if($i ~ /^disk[0-9]+s[0-9]+$/){{print "/dev/"$i; exit}}}}')
if [ -z "$SYS_DEV" ]; then SYS_DEV="${{CONT}}s1"; fi
echo "SYSTEM_VOL=$SYS_DEV"

SEALED_LINE=$(printf '%s\n' "$APFS_LIST" | awk -v dev="${{SYS_DEV#/dev/}}" '
    index($0, dev " (System)") {{in_sys=1}}
    in_sys && /Sealed:/ {{sub(/.*Sealed:[[:space:]]*/, ""); sub(/[[:space:]]*$/, ""); print; exit}}
')
ALREADY=0
if [ "$SEALED_LINE" = "Yes" ]; then
    echo "BERINGIA_RESEAL_STEP already_sealed"
    ALREADY=1
else
    echo "BERINGIA_RESEAL_STEP clean_system"
    mkdir -p /tmp/rs_mnt
    /sbin/mount -t apfs -o nobrowse "$SYS_DEV" /tmp/rs_mnt
    HAL="/tmp/rs_mnt/System/Library/Audio/Plug-Ins/HAL"
    DIS="/tmp/rs_mnt/System/Library/Audio/Plug-Ins/HAL.beringia-disabled"
    if [ -d "$DIS/BTAudioHALPlugin.driver" ]; then
        rm -rf "$HAL/BTAudioHALPlugin.driver"
        /usr/bin/ditto "$DIS/BTAudioHALPlugin.driver" "$HAL/BTAudioHALPlugin.driver"
        rm -rf "$DIS"
        echo "RESTORED_BTAUDIO_FROM_DISABLED"
    elif [ -d "$HAL/BTAudioHALPlugin.driver" ]; then
        rm -rf "$HAL/BTAudioHALPlugin.driver.clean"
        /usr/bin/ditto "$HAL/BTAudioHALPlugin.driver" "$HAL/BTAudioHALPlugin.driver.clean"
        rm -rf "$HAL/BTAudioHALPlugin.driver"
        mv "$HAL/BTAudioHALPlugin.driver.clean" "$HAL/BTAudioHALPlugin.driver"
        echo "REWRITTEN_BTAUDIO_CLEAN"
    fi
    /sbin/umount /tmp/rs_mnt
    /usr/sbin/diskutil unmountDisk force "$CONT" >/dev/null 2>&1 || true
    sleep 1

    echo "BERINGIA_RESEAL_STEP seal"
    "$SEAL" -v -y -H sha256 -T {verify_flags} -S -r "$SYS_DEV" 2>&1

    # Re-attach image so macOS apfs.kext reloads the newly sealed container superblock and snapshot metadata.
    /usr/sbin/diskutil eject "$PHYS" >/dev/null 2>&1 || true
    sleep 2
    ATTACH_OUT=$(/usr/sbin/diskutil image attach --noMount "$IMG" 2>&1)
    echo "$ATTACH_OUT"
    PHYS=$(printf '%s\n' "$ATTACH_OUT" | awk '/^\/dev\/disk[0-9]+/{{print $1; exit}}')
    CONT=$(printf '%s\n' "$ATTACH_OUT" | awk '/synthesized/{{print $1; exit}}')
    if [ -z "$CONT" ]; then
        CONT=$(printf '%s\n' "$ATTACH_OUT" | awk '/Apple_APFS_Container/{{print $1; exit}}')
    fi
    if [ -z "$CONT" ]; then CONT="$PHYS"; fi
    sleep 1
    APFS_RE=$(/usr/sbin/diskutil apfs list "$CONT" 2>&1)
    SYS_DEV=$(printf '%s\n' "$APFS_RE" | awk '/\(System\)/{{for(i=1;i<=NF;i++) if($i ~ /^disk[0-9]+s[0-9]+$/){{print "/dev/"$i; exit}}}}')
    if [ -z "$SYS_DEV" ]; then SYS_DEV="${{CONT}}s1"; fi
fi

APFS_AFTER=$(/usr/sbin/diskutil apfs list "$CONT" 2>&1)
echo "$APFS_AFTER"
SEALED_AFTER=$(printf '%s\n' "$APFS_AFTER" | awk -v dev="${{SYS_DEV#/dev/}}" '
    index($0, dev " (System)") {{in_sys=1}}
    in_sys && /Sealed:/ {{sub(/.*Sealed:[[:space:]]*/, ""); sub(/[[:space:]]*$/, ""); print; exit}}
')
if [ "$SEALED_AFTER" != "Yes" ]; then
    echo "ERROR: System volume $SYS_DEV is still not Sealed: Yes (got '$SEALED_AFTER')"
    exit 4
fi

mkdir -p /tmp/rs_mnt
MOUNTED_FOR_SNAP=0
# Mount WITHOUT rdonly first so `bless --create-snapshot` can create the `com.apple.bless.*` snapshot and set
# `apfs_root_to_xid` (required for `CSR=0x86f` to skip Apple T2 IM4M root-hash authentication on x86_64).
if /sbin/mount -t apfs -o nobrowse "$SYS_DEV" /tmp/rs_mnt 2>/dev/null || /sbin/mount -t apfs -o nobrowse,rdonly "$SYS_DEV" /tmp/rs_mnt 2>/dev/null; then
    MOUNTED_FOR_SNAP=1
fi
SNAPS=$(/usr/sbin/diskutil apfs listSnapshots "$SYS_DEV" 2>&1 || true)
if [ "$MOUNTED_FOR_SNAP" = "1" ] && ! printf '%s\n' "$SNAPS" | grep -q "com\.apple\.os\.update-"; then
    SNAPS=$(/usr/sbin/diskutil apfs listSnapshots /tmp/rs_mnt 2>&1 || true)
fi
echo "$SNAPS"
HASH=$(printf '%s\n' "$SNAPS" "$APFS_AFTER" | sed -n 's/.*com\.apple\.os\.update-\([0-9A-Fa-f]\{{64\}}\).*/\1/p' | head -n 1)
if [ -z "$HASH" ]; then
    echo "ERROR: no com.apple.os.update-<HASH> snapshot found on $SYS_DEV"
    exit 5
fi

if [ "$MOUNTED_FOR_SNAP" = "1" ]; then
    /sbin/umount /tmp/rs_mnt >/dev/null 2>&1 || true
fi

echo "BERINGIA_RESEAL_OK HASH=$HASH ALREADY=$ALREADY RECOVERY=$HAS_REC"
"#
    )
}

/// RAII guard that ensures the disposable macOS helper boot and `beringia-fsd` are always stopped cleanly.
struct DisposableGuard {
    root: PathBuf,
    fs_script: PathBuf,
    cli: PathBuf,
    bi: u32,
    fs_up: bool,
    booted: bool,
}

impl Drop for DisposableGuard {
    fn drop(&mut self) {
        if self.fs_up && self.fs_script.is_file() {
            let _ = Command::new(&self.fs_script)
                .arg("down")
                .current_dir(&self.root)
                .env("BERINGIA_ROOT", &self.root)
                .env("BERINGIA_INSTANCE", self.bi.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        if self.booted {
            let _ = Command::new(&self.cli)
                .current_dir(&self.root)
                .env("BERINGIA_ROOT", &self.root)
                .args(["-i", &self.bi.to_string(), "stop", "--run"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// Reseal an APFS macOS container image (legacy `Sealed: No` user disk or freshly built container) into a true
/// **`Sealed: Yes`** SSV with `Recovery` volume and >= 80 GiB sparse virtual capacity, preserving 100% of `Data`.
pub fn reseal_disk(
    disk: &Path,
    assets: &Path,
    no_backup: bool,
    emit: &mut dyn FnMut(Event),
    env: &Env,
    sys: &Sys,
) -> Result<ResealReport, String> {
    if !sys.is_root() {
        return Err("run as root (beringia goes through sudo)".into());
    }
    let bi: u32 = num(env, "bi", 0);
    if machine::active(sys, bi) {
        return Err("macOS is currently running; shut it down first (`beringia stop --run`)".into());
    }
    let disk = fs::canonicalize(disk).map_err(|_| format!("{}: no such disk image or device", disk.display()))?;
    let meta = fs::metadata(&disk).map_err(|e| format!("{}: {e}", disk.display()))?;
    let is_block = {
        use std::os::unix::fs::FileTypeExt;
        meta.file_type().is_block_device()
    };
    if is_block {
        return reseal_block_device(&disk, assets, emit, env, sys);
    }
    if !meta.is_file() {
        return Err(format!(
            "{}: expected an APFS container image file or attached VHDX block device",
            disk.display()
        ));
    }

    emit(Event::new(
        "validate",
        "running",
        0.05,
        format!("validating APFS container {}", disk.display()),
    ));
    let container = apfs::read(&disk).map_err(|e| format!("{}: {e}", disk.display()))?;
    let missing = apfs::missing_roles(&container.volumes, &["system", "data", "preboot"]);
    if !missing.is_empty() {
        return Err(format!(
            "{} is missing required APFS roles: {}",
            disk.display(),
            missing.join(", ")
        ));
    }
    let build = read_image_build(&disk, env, sys).unwrap_or_else(|_| var(env, "MACOS_BUILD").to_string());
    emit(Event::new(
        "validate",
        "done",
        0.10,
        format!("APFS container OK (macOS build {build})"),
    ));

    // Sparse safety backup before modifying the user's disk.
    let backup = if no_backup {
        None
    } else {
        let bak = PathBuf::from(format!("{}.pre-reseal.bak", disk.display()));
        if !bak.exists() {
            emit(Event::new(
                "backup",
                "running",
                0.15,
                format!("creating sparse safety backup {}", bak.display()),
            ));
            let ok = sys.quiet(
                "cp",
                [
                    "--sparse=always",
                    &disk.display().to_string(),
                    &bak.display().to_string(),
                ],
            );
            if !ok {
                let _ = fs::remove_file(&bak);
                return Err(format!("failed to create safety backup {}", bak.display()));
            }
        }
        emit(Event::new(
            "backup",
            "done",
            0.22,
            format!("safety backup ready at {}", bak.display()),
        ));
        Some(bak.display().to_string())
    };

    // Ensure disk is mutable and has >= 80 GiB virtual capacity (sparse, zero extra host blocks).
    let _ = sys.tool("chattr").args(["-i", &disk.display().to_string()]).status();
    if meta.len() < MIN_OTA_DISK_BYTES {
        emit(Event::new(
            "resize",
            "running",
            0.25,
            format!(
                "expanding sparse virtual size from {:.1} GiB to 128.0 GiB",
                meta.len() as f64 / (1u64 << 30) as f64
            ),
        ));
        if !sys.quiet(
            "truncate",
            ["-s", &MIN_OTA_DISK_BYTES.to_string(), &disk.display().to_string()],
        ) {
            return Err(format!("truncate -s 128G failed on {}", disk.display()));
        }
    }

    // Strip legacy erroneous XATTR_FILE_SYSTEM_OWNED (0x4) from com.apple.fs.firmlink on vol 0 BEFORE sealing.
    // Apple's apfs.kext _handle_firmlink_ctl(CLEAR) rejects 0x4 with EINVAL, which breaks Software Update's
    // eraseVolumeWithError: when preparing a full macOS OTA snapshot update.
    match beringia_image::apfs_write::clear_xattr_flags(&disk, 0, "com.apple.fs.firmlink", 0x4) {
        Ok(msg) => emit(Event::new("firmlinks", "done", 0.28, msg)),
        Err(e) => emit(Event::new(
            "firmlinks",
            "done",
            0.28,
            format!("firmlink xattr flag check skipped: {e}"),
        )),
    }
    // Normalize Linux mkapfs's private-dir (inode 3) mode 0o40755 -> Apple newfs_apfs's 0o40644 BEFORE sealing
    // so native macOS Software Update's apfs_sealvolume produces bit-exact Apple SSV root hashes.
    match beringia_image::apfs_write::fix_private_dir_mode(&disk, 0) {
        Ok(msg) => emit(Event::new("private-dir", "done", 0.29, msg)),
        Err(e) => emit(Event::new(
            "private-dir",
            "done",
            0.29,
            format!("private-dir mode check skipped: {e}"),
        )),
    }

    // Locate Apple's x86_64SURamDisk.dmg and extract apfs_sealvolume into a temporary staging dir.
    let work = PathBuf::from(var(env, "BERINGIA_WORK"));
    emit(Event::new(
        "stage",
        "running",
        0.30,
        "extracting Apple apfs_sealvolume from x86_64SURamDisk.dmg",
    ));
    let ramdisk = find_or_extract_ramdisk(assets, &work)?;
    let stage_dir = work.join(format!("reseal-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    let _seal_bin = extract_apfs_sealvolume(&ramdisk, &stage_dir, env, sys)?;
    let expected_hash = find_expected_root_hash(assets, &build);

    let cli = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let fs_script = env.root().join("tools/fs/beringia-fs.sh");
    if !fs_script.is_file() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!("missing {}", fs_script.display()));
    }

    let disk_dir = disk
        .parent()
        .ok_or_else(|| format!("{}: no parent directory", disk.display()))?;
    let img_name = disk
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{}: non-UTF-8 filename", disk.display()))?;

    let mut guard = DisposableGuard {
        root: env.root().to_path_buf(),
        fs_script: fs_script.clone(),
        cli: cli.clone(),
        bi,
        fs_up: false,
        booted: false,
    };

    emit(Event::new(
        "boot",
        "running",
        0.38,
        "booting disposable macOS snapshot for native APFS sealing",
    ));
    let build_dir = var(env, "BERINGIA_BUILD");
    let unified_agent = format!("{build_dir}/agent/beringia-agent");
    let chand = format!("{build_dir}/tools/beringia/beringia-chand");
    let fsmount = format!("{build_dir}/fs/beringia-mount");
    let patch_cmd = if Path::new(&unified_agent).is_file() {
        format!("\"$BERINGIA_CLI\" image patch guest-agent --user root --drives RESEAL,RSTAGE \"{unified_agent}\"")
    } else if Path::new(&chand).is_file() && Path::new(&fsmount).is_file() {
        format!(
            "\"$BERINGIA_CLI\" image patch chan-daemon \"{chand}\" \"$MNT\" && \"$BERINGIA_CLI\" image patch fs-mount \"{fsmount}\" RESEAL,RSTAGE"
        )
    } else {
        String::new()
    };
    let fs_spec = format!("RESEAL={};RSTAGE={}", disk_dir.display(), stage_dir.display());
    let mut exp = Command::new(&cli);
    exp.current_dir(env.root())
        .env("BERINGIA_ROOT", env.root())
        .args([
            "-i",
            &bi.to_string(),
            "experiment",
            "--note",
            "reseal",
            "--keep-running",
            "--shots",
            "",
        ])
        .env("BERINGIA_NO_BUILD", "1")
        .env("BERINGIA_DISK_MODE", "snapshot")
        .env("BERINGIA_FS_DRIVES", &fs_spec)
        .env(
            "BERINGIA_BOOT_ARGS",
            "-v serial=3 rd=disk0 beringia_pci=1 beringia_metal=0 beringia_present=0 amfi_get_out_of_my_way=1",
        )
        .args(["--do", &format!("3:\"{}\" up", fs_script.display())]);
    if !patch_cmd.is_empty() {
        exp.args(["--image-patch", &patch_cmd]);
    }
    let boot_out = exp.output().map_err(|e| format!("boot disposable helper: {e}"))?;
    if !boot_out.status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(format!(
            "disposable macOS boot failed: {} {}",
            String::from_utf8_lossy(&boot_out.stdout).trim(),
            String::from_utf8_lossy(&boot_out.stderr).trim()
        ));
    }
    guard.booted = true;
    guard.fs_up = true;

    // Build a `beringia exec` command that runs as the instance owner (e.g. `beringia`) when non-root so it
    // shares the owner's `/run/beringia/<i>/mux-<uid>` socket (avoiding EBUSY against `beringia-ui`'s stats loop).
    let (owner_uid, _, owner_name) = owner(env);
    let make_exec_cmd = || {
        let mut c = if owner_uid != 0 {
            let mut r = Command::new("runuser");
            r.args(["-u", &owner_name, "--"]).arg(&cli);
            r
        } else {
            Command::new(&cli)
        };
        c.current_dir(env.root()).env("BERINGIA_ROOT", env.root());
        c
    };

    // Wait for guest console channel + BeringiaFS mounts (/Volumes/RESEAL and /Volumes/RSTAGE).
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut ready = false;
    while Instant::now() < deadline {
        let probe = make_exec_cmd()
            .args([
                "-i",
                &bi.to_string(),
                "exec",
                "-u",
                "root",
                "--",
                "/bin/sh",
                "-c",
                &format!(
                    "test -f '/Volumes/RESEAL/{img_name}' && test -x '/Volumes/RSTAGE/apfs_sealvolume' && echo READY"
                ),
            ])
            .output();
        if let Ok(o) = probe {
            if o.status.success() && String::from_utf8_lossy(&o.stdout).contains("READY") {
                ready = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    if !ready {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("timed out waiting for disposable macOS guest and /Volumes/RESEAL mount".into());
    }

    emit(Event::new(
        "seal",
        "running",
        0.45,
        "sealing System volume with Apple apfs_sealvolume (this hashes ~20 GB and takes several minutes)",
    ));
    let script = guest_reseal_script(img_name, expected_hash.as_deref());
    let mut child = make_exec_cmd()
        .args(["-i", &bi.to_string(), "exec", "-u", "root", "--", "/bin/sh", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn guest reseal: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .map_err(|e| format!("write reseal script: {e}"))?;
    }
    let stdout = child.stdout.take().ok_or("missing guest stdout")?;
    let mut collected = String::new();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        collected.push_str(&line);
        collected.push('\n');
        let trimmed = line.trim();
        if trimmed.starts_with("BERINGIA_RESEAL_STEP ")
            || trimmed.starts_with("Sealing ")
            || trimmed.starts_with("Sealed ")
            || trimmed.starts_with("Making a snapshot")
            || trimmed.starts_with("Volume ")
            || trimmed.starts_with("RESTORED_")
            || trimmed.starts_with("REWRITTEN_")
            || trimmed.starts_with("ERROR:")
        {
            let prog = if trimmed.contains("attach") {
                0.48
            } else if trimmed.contains("resize") || trimmed.contains("add_recovery") {
                0.52
            } else if trimmed.contains("clean_system") {
                0.56
            } else if trimmed.contains("seal") {
                0.60
            } else if trimmed.starts_with("Making a snapshot") {
                0.85
            } else if trimmed.contains("bless_snapshot") {
                0.90
            } else {
                0.75
            };
            emit(Event::new("seal", "running", prog, trimmed));
        }
    }
    let st = child.wait().map_err(|e| format!("wait guest reseal: {e}"))?;
    let mut err_buf = String::new();
    if let Some(mut se) = child.stderr.take() {
        let _ = se.read_to_string(&mut err_buf);
    }

    // Stop helper boot and remove extracted Apple binary before returning.
    drop(guard);
    let _ = fs::remove_dir_all(&stage_dir);

    if !st.success() {
        let tail: Vec<&str> = collected.lines().rev().take(12).collect();
        return Err(format!(
            "guest reseal failed (exit {:?}): {}\n{}",
            st.code(),
            err_buf.trim(),
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        ));
    }

    let (root_hash, already_sealed, has_recovery) = parse_guest_result(&collected).ok_or_else(|| {
        format!(
            "guest reseal did not emit BERINGIA_RESEAL_OK marker:\n{}",
            collected
                .lines()
                .rev()
                .take(15)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        )
    })?;

    // Persist SSV root hash & active build into <assets>/ota-state.json so normal desktop boots mount the
    // Sealed:Yes snapshot with CSR=0x86f and public Apple Software Update discovery.
    let mut state = ota::load_state(assets);
    state.sealed_root = true;
    state.active_build = build.clone();
    state.active_root_hash = Some(root_hash.clone());
    state.status = "ok".to_string();
    state.rollback_notice = None;
    state.pending_first_boot = false;
    ota::save_state(assets, &state)?;

    emit(Event::new(
        "seal",
        "done",
        1.0,
        format!("Sealed: Yes (build {build}, snapshot hash {}...)", &root_hash[..12]),
    ));

    Ok(ResealReport {
        disk: disk.display().to_string(),
        backup,
        build,
        root_hash,
        sealed: true,
        has_recovery,
        already_sealed,
    })
}

/// Reseal an attached VHDX block device (`/dev/sdX`). Fast-paths immediately if already `Sealed: Yes` with a
/// `Recovery` volume; otherwise stages a temporary sparse image, seals it via [`reseal_disk`], verifies the APFS
/// container UUID, and sparsely writes it back to the VHDX device atomically.
fn reseal_block_device(
    dev: &Path,
    assets: &Path,
    emit: &mut dyn FnMut(Event),
    env: &Env,
    sys: &Sys,
) -> Result<ResealReport, String> {
    emit(Event::new(
        "validate",
        "running",
        0.05,
        format!("validating attached VHDX APFS container {}", dev.display()),
    ));
    let container = apfs::read(dev).map_err(|e| format!("{}: {e}", dev.display()))?;
    let missing = apfs::missing_roles(&container.volumes, &["system", "data", "preboot"]);
    if !missing.is_empty() {
        return Err(format!(
            "{} is missing required APFS roles: {}",
            dev.display(),
            missing.join(", ")
        ));
    }
    let mut state = ota::load_state(assets);
    let build = read_image_build(dev, env, sys).unwrap_or_else(|_| {
        if !state.active_build.is_empty() {
            state.active_build.clone()
        } else {
            var(env, "MACOS_BUILD").to_string()
        }
    });
    let has_recovery = container.volumes.iter().any(|v| v.role_name == "recovery");
    let sys_vol = container.volumes.iter().position(|v| v.role == 1).unwrap_or(0);
    if has_recovery {
        if let Ok(Some((_, root_hash, _))) = beringia_image::apfs_write::ensure_sealed_root_snapshot_xid(dev, sys_vol) {
            state.sealed_root = true;
            state.active_build = build.clone();
            state.active_root_hash = Some(root_hash.clone());
            state.status = "ok".to_string();
            state.rollback_notice = None;
            state.pending_first_boot = false;
            ota::save_state(assets, &state)?;
            emit(Event::new(
                "seal",
                "done",
                1.0,
                format!("already Sealed: Yes on {} (build {build})", dev.display()),
            ));
            return Ok(ResealReport {
                disk: dev.display().to_string(),
                backup: None,
                build,
                root_hash,
                sealed: true,
                has_recovery: true,
                already_sealed: true,
            });
        }
    }

    let src_uuid = apfs::container_uuid(dev)?;
    let work = PathBuf::from(var(env, "BERINGIA_WORK"));
    let tmp = work.join(format!("reseal-vhdx-{}.img", std::process::id()));
    let _ = fs::remove_file(&tmp);
    emit(Event::new(
        "stage",
        "running",
        0.12,
        format!("staging sparse working copy of {} at {}", dev.display(), tmp.display()),
    ));
    let staged_ok = Command::new("dd")
        .args([
            format!("if={}", dev.display()),
            format!("of={}", tmp.display()),
            "bs=16M".into(),
            "conv=sparse".into(),
            "status=none".into(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    if !staged_ok {
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to stage {} to {}", dev.display(), tmp.display()));
    }
    let report = match reseal_disk(&tmp, assets, true, emit, env, sys) {
        Ok(r) => r,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    emit(Event::new(
        "writeback",
        "running",
        0.95,
        format!("writing resealed APFS container sparsely back to {}", dev.display()),
    ));
    let write_ok = Command::new("dd")
        .args([
            format!("if={}", tmp.display()),
            format!("of={}", dev.display()),
            "bs=16M".into(),
            "conv=sparse,fsync".into(),
            "oflag=direct".into(),
            "status=none".into(),
        ])
        .status()
        .is_ok_and(|s| s.success());
    let _ = fs::remove_file(&tmp);
    if !write_ok {
        return Err(format!("failed to write resealed image back to {}", dev.display()));
    }
    let after_uuid = apfs::container_uuid(dev)?;
    if !after_uuid.eq_ignore_ascii_case(&src_uuid) {
        return Err(format!(
            "container UUID changed unexpectedly on {} ({src_uuid} -> {after_uuid})",
            dev.display()
        ));
    }
    Ok(ResealReport {
        disk: dev.display().to_string(),
        ..report
    })
}

/// CLI entry point for `beringia image reseal`.
pub fn cmd_reseal(
    disk: Option<PathBuf>,
    assets: Option<PathBuf>,
    no_backup: bool,
    as_json: bool,
    env: &Env,
    sys: &Sys,
) -> Result<ExitCode, String> {
    let target_disk = match disk {
        Some(p) => p,
        None => PathBuf::from(crate::install::user_disk::ensure_attached(env)?),
    };
    let target_assets = assets.unwrap_or_else(|| PathBuf::from(var(env, "BERINGIA_ASSETS")));
    let mut emit = |ev: Event| {
        if as_json {
            println!("{}", ev.json());
        } else {
            println!(
                "[{:<7}] {} ({:>3}%): {}",
                ev.state.to_uppercase(),
                ev.step,
                (ev.progress * 100.0) as i64,
                ev.message
            );
        }
    };
    let report = reseal_disk(&target_disk, &target_assets, no_backup, &mut emit, env, sys)?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|e| format!("serialize report: {e}"))?
        );
    } else {
        println!(
            "reseal complete: {} is now Sealed: Yes (build {}, root_hash={}, recovery={})",
            report.disk, report.build, report.root_hash, report.has_recovery
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_guest_reseal_result_marker() {
        let h = "e665088689556947adf621b0053b4ca1662aeb6729590b5a5d43c3166fc1ce8f";
        let out = format!(
            "BERINGIA_RESEAL_STEP seal\nMaking a snapshot [com.apple.os.update-{}]\nBERINGIA_RESEAL_OK HASH={} ALREADY=0 RECOVERY=1\n",
            h.to_uppercase(),
            h.to_uppercase()
        );
        let parsed = parse_guest_result(&out).unwrap();
        assert_eq!(parsed, (h.to_string(), false, true));
    }

    #[test]
    fn parses_os_update_snapshot_hash_from_diskutil_output() {
        let txt = "Name:        com.apple.os.update-17BF92071EACC28A7E9B97D82B89D28075DFBC78AD342658F0BE14B3CB078552\n";
        assert_eq!(
            parse_os_update_hash(txt).as_deref(),
            Some("17bf92071eacc28a7e9b97d82b89d28075dfbc78ad342658f0be14b3cb078552")
        );
    }

    #[test]
    fn extracts_32_byte_root_hash_from_im4p() {
        let digest = [0xab_u8; 32];
        let wrapped = beringia_testdata::im4p(b"xsys", "root_hash", &digest);
        assert_eq!(
            extract_root_hash_from_im4p(&wrapped).as_deref(),
            Some("abababababababababababababababababababababababababababababababab")
        );
        // Apple 208-byte APFS root_hash integrity header
        let mut apfs_hdr = vec![0u8; 208];
        apfs_hdr[0..4].copy_from_slice(&2u32.to_le_bytes());
        apfs_hdr[8..12].copy_from_slice(&1u32.to_le_bytes());
        apfs_hdr[12..16].copy_from_slice(&32u32.to_le_bytes());
        apfs_hdr[16..48].copy_from_slice(&digest);
        let wrapped_hdr = beringia_testdata::im4p(b"xsys", "0", &apfs_hdr);
        assert_eq!(
            extract_root_hash_from_im4p(&wrapped_hdr).as_deref(),
            Some("abababababababababababababababababababababababababababababababab")
        );
    }

    #[test]
    fn guest_script_includes_legacy_btaudio_fix_and_seal() {
        let s = guest_reseal_script(
            "macos.img",
            Some("e665088689556947adf621b0053b4ca1662aeb6729590b5a5d43c3166fc1ce8f"),
        );
        assert!(s.contains("HAL.beringia-disabled"));
        assert!(s.contains("BTAudioHALPlugin.driver"));
        assert!(s.contains("ditto"));
        assert!(s.contains("-V e665088689556947adf621b0053b4ca1662aeb6729590b5a5d43c3166fc1ce8f -a -S -r"));
        assert!(s.contains("BERINGIA_RESEAL_OK"));
    }

    #[test]
    fn parses_pallas_ota_zip_url_preferring_tahoe_25_builds() {
        let payload = br#"{"Assets":[
            {"Build":"24H350","__BaseURL":"https://updates.cdn-apple.com/a/","__RelativePath":"old.zip"},
            {"Build":"25G450","__BaseURL":"https://updates.cdn-apple.com/b/","__RelativePath":"tahoe.zip"}
        ]}"#;
        assert_eq!(
            parse_pallas_ota_zip_url(payload).as_deref(),
            Some("https://updates.cdn-apple.com/b/tahoe.zip")
        );
    }

    #[test]
    fn locates_member_in_zip_central_directory() {
        let mut buf = Vec::new();
        {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            z.start_file(
                "AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg",
                zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            z.write_all(b"NXSB_TEST_DATA").unwrap();
            z.finish().unwrap();
        }
        let (cd_off, cd_sz) = parse_zip_cd_bounds(&buf).unwrap();
        let cd = &buf[cd_off as usize..(cd_off + cd_sz) as usize];
        let (method, comp, uncomp, _lfh) =
            find_zip_cd_member(cd, "AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg").unwrap();
        assert_eq!(method, 0);
        assert_eq!(comp, 14);
        assert_eq!(uncomp, 14);
    }
}
