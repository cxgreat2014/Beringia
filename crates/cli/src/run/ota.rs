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

/// Whether the NVRAM bank contains an active Apple Software Update / OTA boot marker.
pub fn nvram_has_pending_ota(bank: &[u8]) -> Option<String> {
    for v in parse_nv3_bank(bank) {
        if (v.name == "efi-boot-next"
            || v.name == "boot-image"
            || v.name.starts_with("msu-")
            || v.name.starts_with("ota-"))
            && !v.data.is_empty()
        {
            return Some(v.name);
        }
    }
    None
}

/// Boot-time OTA action decided before starting XNU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OtaAction {
    NormalBoot,
    BootUpdateRamdisk { ramdisk: PathBuf, marker: String },
}

/// Inspect `<assets>/nvram.bin` and `<assets>/ota-ramdisk/` before boot to determine whether macOS requested a
/// one-shot Apple Update Ramdisk boot.
pub fn detect_pending_ota(assets_dir: &Path, nvram_path: &Path) -> OtaAction {
    let Ok(bank) = fs::read(nvram_path) else {
        return OtaAction::NormalBoot;
    };
    let Some(marker) = nvram_has_pending_ota(&bank) else {
        return OtaAction::NormalBoot;
    };
    for rel in [
        "ota-ramdisk/BaseSystem.dmg",
        "ota-ramdisk/UpdateRamdisk.dmg",
        "preboot/BaseSystem.dmg",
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
            state.rollback_notice = None;
            save_state(assets_dir, &state)?;
            Ok(state)
        }
        Err(err) => {
            let prev = state.active_build.clone();
            state.status = "rolled_back".to_string();
            state.rollback_notice = Some(format!(
                "macOS {new_build} is incompatible with the current Beringia XNU KPI ({err}); automatically rolled back to {prev}. Update Beringia before upgrading."
            ));
            save_state(assets_dir, &state)?;
            Ok(state)
        }
    }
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
}
