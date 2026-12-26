// SPDX-License-Identifier: GPL-2.0-only
//! Apple built-in Software Update (OTA) handoff, persistent NVRAM inspection, and major-version KPI ABI rollback gate
//! (`v1.1.0`).
//!
//! - Parses the persistent 4 KiB `nv3_store` bank (`nvram.bin`) written by XNU's `BeringiaNVRAMController` via
//!   `BERINGIA_CALL_NVRAM_WRITE` to detect pending Apple OTA boot variables (`efi-boot-next`, `msu-*`, `ota-*`).
//! - Detects Preboot Update Ramdisk (`BaseSystem.dmg` / `UpdateRamdisk.dmg`) for one-shot OTA ramdisk boot handoff.
//! - Tracks the active Sealed System Volume (`ar-root-hash`) and `ProductBuildVersion` in `ota-state.json`.
//! - When a minor macOS OTA changes `ProductBuildVersion`, triggers KDK-free `beringia kc full --from-system` with
//!   static KPI ABI verification (`beringia_kc::extract::verify_kpi_abi`); if a major-version OTA introduces an
//!   incompatible KPI (`ABI_MISMATCH`), automatically rolls back to the previous known-good Sealed Snapshot and records
//!   a rollback alert surfaced in the Control Panel UI.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const NV3_MAGIC: u32 = 0x4e56_5633; // "NVV3"
const NV3_HEADER_SIZE: usize = 24;
const NV3_VAR_SIZE: usize = 36;
const NV3_START_ID: u16 = 0x55aa;
const NV3_STATE_VALID: u8 = 0x7f;

/// Persisted SSV / SIP / OTA state stored alongside macOS assets (`<assets>/ota-state.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtaState {
    #[serde(default = "default_true")]
    pub sealed_root: bool,
    #[serde(default = "default_true")]
    pub sip_enabled: bool,
    #[serde(default = "default_true")]
    pub amfi_enforced: bool,
    #[serde(default)]
    pub active_build: String,
    #[serde(default)]
    pub previous_build: Option<String>,
    #[serde(default)]
    pub active_root_hash: Option<String>,
    #[serde(default)]
    pub previous_root_hash: Option<String>,
    /// `"ok"`, `"updating"`, `"relinked"`, or `"rolled_back"`
    #[serde(default = "default_ok")]
    pub status: String,
    #[serde(default)]
    pub rollback_notice: Option<String>,
    /// Armed to `true` after a post-OTA KC relink until the new build reaches WindowServer cleanly within 90s.
    #[serde(default)]
    pub pending_first_boot: bool,
    /// Path to the backed-up previous known-good `prelinkedkernel` for instant rollback.
    #[serde(default)]
    pub previous_kc: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_ok() -> String {
    "ok".to_string()
}

impl Default for OtaState {
    fn default() -> Self {
        Self {
            sealed_root: true,
            sip_enabled: true,
            amfi_enforced: true,
            active_build: String::new(),
            previous_build: None,
            active_root_hash: None,
            previous_root_hash: None,
            status: "ok".to_string(),
            rollback_notice: None,
            pending_first_boot: false,
            previous_kc: None,
        }
    }
}

/// One decoded variable from the 4 KiB `nv3_store` NVRAM bank.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvramVar {
    pub name: String,
    pub data: Vec<u8>,
}

/// Parse all active (`state == 0x7f`) variables from a 4 KiB `nv3_store` NVRAM bank.
pub fn parse_nv3_bank(bank: &[u8]) -> Vec<NvramVar> {
    if bank.len() < NV3_HEADER_SIZE {
        return Vec::new();
    }
    let magic = u32::from_le_bytes([bank[0], bank[1], bank[2], bank[3]]);
    let bank_size = u32::from_le_bytes([bank[4], bank[5], bank[6], bank[7]]) as usize;
    if magic != NV3_MAGIC || bank_size == 0 || bank_size > bank.len() {
        return Vec::new();
    }
    let mut vars = Vec::new();
    let mut off = NV3_HEADER_SIZE;
    while off + NV3_VAR_SIZE <= bank_size {
        let start_id = u16::from_le_bytes([bank[off], bank[off + 1]]);
        if start_id != NV3_START_ID {
            break;
        }
        let state = bank[off + 2];
        let name_size = u32::from_le_bytes([bank[off + 8], bank[off + 9], bank[off + 10], bank[off + 11]]) as usize;
        let data_size = u32::from_le_bytes([bank[off + 12], bank[off + 13], bank[off + 14], bank[off + 15]]) as usize;
        let total = NV3_VAR_SIZE.saturating_add(name_size).saturating_add(data_size);
        if name_size == 0 || off + total > bank_size {
            break;
        }
        if state == NV3_STATE_VALID {
            let nstart = off + NV3_VAR_SIZE;
            let nend = nstart + name_size;
            let raw_name = &bank[nstart..nend];
            let trimmed = raw_name.strip_suffix(&[0]).unwrap_or(raw_name);
            if let Ok(name) = std::str::from_utf8(trimmed) {
                let dstart = nend;
                let dend = dstart + data_size;
                vars.push(NvramVar {
                    name: name.to_string(),
                    data: bank[dstart..dend].to_vec(),
                });
            }
        }
        off += total;
    }
    vars
}

/// Whether the NVRAM bank contains an active EFI boot-into-Update-Ramdisk request (strictly excluding post-OTA
/// telemetry variables like `ota-uuid`, `ota-outcome`, `ota-result`, or `msu-*` which persist after `ramrod` finishes
/// and resets `efi-boot-device` back to `\System\Library\CoreServices\boot.efi`).
pub fn nvram_requests_ota_ramdisk(bank: &[u8]) -> Option<String> {
    for v in parse_nv3_bank(bank) {
        if (v.name == "efi-boot-next" || v.name == "boot-image") && !v.data.is_empty() {
            return Some(v.name);
        }
        if v.name == "efi-boot-device" {
            let s = String::from_utf8_lossy(&v.data);
            if s.contains("com.apple.installer") {
                return Some("efi-boot-device(com.apple.installer)".to_string());
            }
        }
        if v.name == "boot-args" {
            let s = String::from_utf8_lossy(&v.data);
            if s.contains("-rootdmg-ramdisk") || s.contains("auth-root-dmg=") {
                return Some("boot-args(-rootdmg-ramdisk)".to_string());
            }
        }
    }
    None
}

/// Whether the NVRAM bank contains an active Apple Software Update / OTA boot marker or OTA telemetry variable.
pub fn nvram_has_pending_ota(bank: &[u8]) -> Option<String> {
    if let Some(boot) = nvram_requests_ota_ramdisk(bank) {
        return Some(boot);
    }
    for v in parse_nv3_bank(bank) {
        if (v.name == "ota-uuid" || v.name.starts_with("msu-") || v.name.starts_with("ota-")) && !v.data.is_empty() {
            return Some(v.name);
        }
    }
    None
}

/// Parse `ProductBuildVersion` from a macOS `SystemVersion.plist` XML file (e.g. `"25F80"` or `"25G450"`).
pub fn parse_system_version_build(xml: &str) -> Option<String> {
    let key = "<key>ProductBuildVersion</key>";
    let rest = xml.split_once(key)?.1;
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    let val = rest[start..start + end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

/// Read `ProductBuildVersion` from `<system_root>/System/Library/CoreServices/SystemVersion.plist`.
pub fn read_system_build(system_root: &Path) -> Option<String> {
    let plist = system_root.join("System/Library/CoreServices/SystemVersion.plist");
    let raw = fs::read_to_string(plist).ok()?;
    parse_system_version_build(&raw)
}

/// Boot-time OTA action decided before starting XNU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OtaAction {
    NormalBoot,
    BootUpdateRamdisk { ramdisk: PathBuf, marker: String },
}

/// Inspect `<assets>/nvram.bin` and staged Update Ramdisk paths before boot to determine whether macOS requested a
/// one-shot Apple Update Ramdisk boot (`x86_64SURamDisk.dmg` / `BaseSystem.dmg`).
pub fn detect_pending_ota(assets_dir: &Path, nvram_path: &Path) -> OtaAction {
    let Ok(bank) = fs::read(nvram_path) else {
        return OtaAction::NormalBoot;
    };
    let Some(marker) = nvram_has_pending_ota(&bank) else {
        return OtaAction::NormalBoot;
    };
    for rel in [
        "ota-ramdisk/x86_64SURamDisk.dmg",
        "ota-ramdisk/BaseSystem.dmg",
        "ota-ramdisk/UpdateRamdisk.dmg",
        "preboot/BaseSystem.dmg",
        "ota/AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg",
    ] {
        let cand = assets_dir.join(rel);
        if cand.is_file() {
            return OtaAction::BootUpdateRamdisk { ramdisk: cand, marker };
        }
    }
    OtaAction::NormalBoot
}

/// Load `ota-state.json` from `assets_dir`, returning defaults if not yet written.
pub fn load_state(assets_dir: &Path) -> OtaState {
    let path = assets_dir.join("ota-state.json");
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Persist `ota-state.json` into `assets_dir`.
pub fn save_state(assets_dir: &Path, state: &OtaState) -> Result<(), String> {
    let path = assets_dir.join("ota-state.json");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(state).map_err(|e| format!("serialize ota-state: {e}"))?;
    fs::write(&path, body).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Reconcile a detected macOS `ProductBuildVersion` change after Apple Software Update:
/// - `relink_result = Ok(())`: minor OTA passed KPI ABI gate → promote `new_build` & `new_root_hash`.
/// - `relink_result = Err(err)` with `ABI_MISMATCH`: major-version OTA incompatible with current XNU KPI →
///   keep previous known-good Sealed Snapshot (`active_build` / `active_root_hash`) and persist a rollback notice for
///   the Control Panel UI.
pub fn reconcile_post_ota(
    assets_dir: &Path,
    new_build: &str,
    new_root_hash: Option<&str>,
    relink_result: Result<(), String>,
) -> Result<OtaState, String> {
    let mut state = load_state(assets_dir);
    if state.active_build.is_empty() {
        state.active_build = new_build.to_string();
        state.active_root_hash = new_root_hash.map(str::to_string);
        state.status = "ok".to_string();
        state.rollback_notice = None;
        save_state(assets_dir, &state)?;
        return Ok(state);
    }
    if state.active_build == new_build {
        return Ok(state);
    }
    match relink_result {
        Ok(()) => {
            state.previous_build = Some(state.active_build.clone());
            state.previous_root_hash = state.active_root_hash.clone();
            state.active_build = new_build.to_string();
            if let Some(h) = new_root_hash {
                state.active_root_hash = Some(h.to_string());
            }
            state.status = "relinked".to_string();
            state.pending_first_boot = true;
            state.rollback_notice = None;
            save_state(assets_dir, &state)?;
            Ok(state)
        }
        Err(err) => {
            let prev = state.active_build.clone();
            state.status = "rolled_back".to_string();
            state.pending_first_boot = false;
            state.rollback_notice = Some(format!(
                "macOS {new_build} is incompatible with the current Beringia XNU KPI ({err}); automatically rolled back to {prev}. Update Beringia before upgrading."
            ));
            save_state(assets_dir, &state)?;
            Ok(state)
        }
    }
}

/// Back up the current known-good `prelinkedkernel` before relinking a post-OTA KC so first-boot watchdog rollback
/// can restore it instantaneously.
pub fn backup_known_good_kc(assets_dir: &Path, kc_path: &Path) -> Result<Option<PathBuf>, String> {
    if !kc_path.is_file() {
        return Ok(None);
    }
    let backup = kc_path.with_extension("prev");
    fs::copy(kc_path, &backup).map_err(|e| format!("backup {} -> {}: {e}", kc_path.display(), backup.display()))?;
    let mut state = load_state(assets_dir);
    state.previous_kc = Some(backup.display().to_string());
    save_state(assets_dir, &state)?;
    Ok(Some(backup))
}

/// Confirm the post-OTA first boot reached WindowServer cleanly within the 90s watchdog window, clearing
/// `pending_first_boot` and promoting status to `"ok"`.
pub fn confirm_first_boot_healthy(assets_dir: &Path) -> Result<OtaState, String> {
    let mut state = load_state(assets_dir);
    if state.pending_first_boot || state.status == "relinked" {
        state.pending_first_boot = false;
        state.status = "ok".to_string();
        state.rollback_notice = None;
        save_state(assets_dir, &state)?;
    }
    Ok(state)
}

/// Second-layer runtime rollback: when a newly relinked post-OTA build panics or fails to reach WindowServer within
/// 90s on its first boot, restore the previous known-good KC and Sealed Snapshot metadata in `ota-state.json`.
pub fn rollback_failed_first_boot(assets_dir: &Path, kc_path: &Path, reason: &str) -> Result<OtaState, String> {
    let mut state = load_state(assets_dir);
    if !state.pending_first_boot {
        return Ok(state);
    }
    let failed_build = state.active_build.clone();
    if let Some(prev_kc) = state.previous_kc.as_deref() {
        let src = Path::new(prev_kc);
        if src.is_file() {
            fs::copy(src, kc_path)
                .map_err(|e| format!("restore KC {} -> {}: {e}", src.display(), kc_path.display()))?;
        }
    }
    if let Some(prev) = state.previous_build.clone() {
        state.active_build = prev;
    }
    if let Some(prev_rh) = state.previous_root_hash.clone() {
        state.active_root_hash = Some(prev_rh);
    }
    state.pending_first_boot = false;
    state.status = "rolled_back".to_string();
    state.rollback_notice = Some(format!(
        "macOS {failed_build} failed first-boot health check ({reason}); automatically rolled back to {}.",
        state.active_build
    ));
    save_state(assets_dir, &state)?;
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_nv3_bank(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut bank = vec![0u8; 4096];
        bank[0..4].copy_from_slice(&NV3_MAGIC.to_le_bytes());
        bank[4..8].copy_from_slice(&4096u32.to_le_bytes());
        bank[8..12].copy_from_slice(&1u32.to_le_bytes());
        bank[14] = 1;
        bank[20..24].copy_from_slice(&4096u32.to_le_bytes());
        let mut off = NV3_HEADER_SIZE;
        for (name, val) in entries {
            let nlen = name.len() + 1;
            let vlen = val.len();
            bank[off..off + 2].copy_from_slice(&NV3_START_ID.to_le_bytes());
            bank[off + 2] = NV3_STATE_VALID;
            bank[off + 8..off + 12].copy_from_slice(&(nlen as u32).to_le_bytes());
            bank[off + 12..off + 16].copy_from_slice(&(vlen as u32).to_le_bytes());
            let nstart = off + NV3_VAR_SIZE;
            bank[nstart..nstart + name.len()].copy_from_slice(name.as_bytes());
            bank[nstart + name.len()] = 0;
            let dstart = nstart + nlen;
            bank[dstart..dstart + vlen].copy_from_slice(val);
            off = dstart + vlen;
        }
        bank
    }

    #[test]
    fn parses_nv3_bank_and_detects_ota_update_ramdisk_handoff() {
        let d = std::env::temp_dir().join(format!("beringia-ota-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("ota-ramdisk")).unwrap();
        let ramdisk = d.join("ota-ramdisk/BaseSystem.dmg");
        fs::write(&ramdisk, b"fake-basesystem").unwrap();
        let nvram = d.join("nvram.bin");

        let clean = make_nv3_bank(&[("lca_has_keyboard", b"1")]);
        fs::write(&nvram, &clean).unwrap();
        assert_eq!(detect_pending_ota(&d, &nvram), OtaAction::NormalBoot);

        let ota = make_nv3_bank(&[("lca_has_keyboard", b"1"), ("efi-boot-next", b"<xml/>")]);
        fs::write(&nvram, &ota).unwrap();
        assert_eq!(
            detect_pending_ota(&d, &nvram),
            OtaAction::BootUpdateRamdisk {
                ramdisk,
                marker: "efi-boot-next".into(),
            }
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn reconcile_promotes_minor_ota_and_rolls_back_major_abi_break() {
        let d = std::env::temp_dir().join(format!("beringia-ota-rb-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();

        let s0 = reconcile_post_ota(&d, "25F80", Some(&"aa".repeat(32)), Ok(())).unwrap();
        assert_eq!(s0.active_build, "25F80");
        assert_eq!(s0.status, "ok");

        // Minor OTA 25F80 -> 25G12 passes KPI ABI check
        let s1 = reconcile_post_ota(&d, "25G12", Some(&"bb".repeat(32)), Ok(())).unwrap();
        assert_eq!(s1.active_build, "25G12");
        assert_eq!(s1.previous_build.as_deref(), Some("25F80"));
        assert_eq!(s1.status, "relinked");
        assert!(s1.rollback_notice.is_none());

        // Major OTA 25G12 -> 26A100 fails KPI ABI check -> automatic rollback to 25G12!
        let s2 = reconcile_post_ota(
            &d,
            "26A100",
            Some(&"cc".repeat(32)),
            Err("ABI_MISMATCH: com.apple.driver.APFS:_new_kpi_26".into()),
        )
        .unwrap();
        assert_eq!(s2.active_build, "25G12");
        assert_eq!(s2.active_root_hash.as_deref(), Some("bb".repeat(32).as_str()));
        assert_eq!(s2.status, "rolled_back");
        let notice = s2.rollback_notice.as_deref().unwrap();
        assert!(notice.contains("26A100") && notice.contains("25G12"), "{notice}");

        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn parses_system_version_build_and_boot_args_ramdisk_marker() {
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>ProductBuildVersion</key>
  <string>25G450</string>
  <key>ProductVersion</key>
  <string>26.7.5</string>
</dict></plist>"#;
        assert_eq!(parse_system_version_build(plist).as_deref(), Some("25G450"));

        let d = std::env::temp_dir().join(format!("beringia-ota-surd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let surd = d.join("ota/AssetData/usr/standalone/update/ramdisk/x86_64SURamDisk.dmg");
        fs::create_dir_all(surd.parent().unwrap()).unwrap();
        fs::write(&surd, b"surd").unwrap();
        let nvram = d.join("nvram.bin");
        let bank = make_nv3_bank(&[(
            "boot-args",
            b"-no_panic_dialog -restore -rootdmg-ramdisk auth-root-dmg=file:///x86_64SURamDisk.dmg",
        )]);
        fs::write(&nvram, &bank).unwrap();
        assert_eq!(
            detect_pending_ota(&d, &nvram),
            OtaAction::BootUpdateRamdisk {
                ramdisk: surd,
                marker: "boot-args(-rootdmg-ramdisk)".into(),
            }
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn first_boot_watchdog_confirms_or_rolls_back_kc_and_snapshot() {
        let d = std::env::temp_dir().join(format!("beringia-ota-wd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let kc = d.join("prelinkedkernel");
        fs::write(&kc, b"old-kc-25F80").unwrap();

        reconcile_post_ota(&d, "25F80", Some(&"11".repeat(32)), Ok(())).unwrap();
        backup_known_good_kc(&d, &kc).unwrap();
        fs::write(&kc, b"new-kc-25G450").unwrap();
        let relinked = reconcile_post_ota(&d, "25G450", Some(&"22".repeat(32)), Ok(())).unwrap();
        assert!(relinked.pending_first_boot);
        assert_eq!(relinked.status, "relinked");

        // Failure on first boot restores old KC and old build/root_hash automatically.
        let rolled = rollback_failed_first_boot(&d, &kc, "kernel panic").unwrap();
        assert!(!rolled.pending_first_boot);
        assert_eq!(rolled.active_build, "25F80");
        assert_eq!(rolled.active_root_hash.as_deref(), Some("11".repeat(32).as_str()));
        assert_eq!(rolled.status, "rolled_back");
        assert_eq!(fs::read(&kc).unwrap(), b"old-kc-25F80");

        // Healthy first boot clears pending_first_boot and promotes status to ok.
        let _ = reconcile_post_ota(&d, "25G450", Some(&"22".repeat(32)), Ok(())).unwrap();
        let ok = confirm_first_boot_healthy(&d).unwrap();
        assert!(!ok.pending_first_boot);
        assert_eq!(ok.status, "ok");
        assert_eq!(ok.active_build, "25G450");

        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn detects_efi_boot_device_installer_marker_in_16k_bank() {
        let mut bank = vec![0u8; 16384];
        bank[0..4].copy_from_slice(&NV3_MAGIC.to_le_bytes());
        bank[4..8].copy_from_slice(&16384u32.to_le_bytes());
        bank[8..12].copy_from_slice(&3u32.to_le_bytes());
        bank[14] = 1;
        bank[20..24].copy_from_slice(&16384u32.to_le_bytes());
        let name = b"efi-boot-device\0";
        let val =
            b"<array><dict><key>Path</key><string>\\F7412AA3\\com.apple.installer\\boot.efi</string></dict></array>";
        let off = NV3_HEADER_SIZE;
        bank[off..off + 2].copy_from_slice(&NV3_START_ID.to_le_bytes());
        bank[off + 2] = NV3_STATE_VALID;
        bank[off + 8..off + 12].copy_from_slice(&(name.len() as u32).to_le_bytes());
        bank[off + 12..off + 16].copy_from_slice(&(val.len() as u32).to_le_bytes());
        bank[off + NV3_VAR_SIZE..off + NV3_VAR_SIZE + name.len()].copy_from_slice(name);
        bank[off + NV3_VAR_SIZE + name.len()..off + NV3_VAR_SIZE + name.len() + val.len()].copy_from_slice(val);
        assert_eq!(
            nvram_has_pending_ota(&bank).as_deref(),
            Some("efi-boot-device(com.apple.installer)")
        );
        assert_eq!(
            nvram_requests_ota_ramdisk(&bank).as_deref(),
            Some("efi-boot-device(com.apple.installer)")
        );

        // Post-ramrod NVRAM: telemetry vars remain, boot-image is deleted, efi-boot-device points back to boot.efi.
        let post_ramrod = make_nv3_bank(&[
            ("ota-uuid", b"C6BE07A9-48F8-5D23-BA5E-84209C2F4595"),
            ("ota-os-version", b"25G450"),
            ("ota-outcome", b"success"),
            ("IASCurrentInstallPhase", b"Boot 2"),
            (
                "efi-boot-device",
                b"<array><dict><key>Path</key><string>\\F7412AA3\\System\\Library\\CoreServices\\boot.efi</string></dict></array>",
            ),
        ]);
        assert_eq!(nvram_requests_ota_ramdisk(&post_ramrod), None);
    }
}
