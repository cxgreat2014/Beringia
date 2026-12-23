// SPDX-License-Identifier: GPL-2.0-only
//! End-to-end verification of `v1.1.0` Control Panel SSV/SIP/AMFI status, OTA rollback alerting, and zh/en rendering.

use beringia_app::backend::wsl::parse_system_integrity;
use beringia_app::backend::Event;
use beringia_app::i18n::{t, Lang};
use beringia_app::model::machine::SystemIntegrity;
use beringia_app::model::Model;

#[test]
fn parses_v110_system_integrity_and_ota_rollback_notice() {
    let raw = r#"{"state":"running","run_id":"r1","instance":0,"sealed_root":true,"sip_enabled":true,"amfi_enforced":true,"ota_status":"rolled_back","ota_notice":"macOS 26A100 incompatible; rolled back to 25F80"}"#;
    let ev = parse_system_integrity(raw).expect("parses integrity event");
    let mut m = Model::default();
    m.apply(ev);
    assert!(m.machine.integrity.sealed_root);
    assert!(m.machine.integrity.sip_enabled);
    assert!(m.machine.integrity.amfi_enforced);
    assert_eq!(m.machine.integrity.ota_status, "rolled_back");
    assert_eq!(
        m.machine.integrity.ota_notice.as_deref(),
        Some("macOS 26A100 incompatible; rolled back to 25F80")
    );
}

#[test]
fn legacy_status_json_without_integrity_fields_returns_none() {
    let raw = r#"{"state":"stopped","run_id":"","instance":0}"#;
    assert!(parse_system_integrity(raw).is_none());
}

#[test]
fn i18n_contains_v110_ssv_and_ota_rollback_strings_in_zh_and_en() {
    let zh = t(Lang::Zh);
    let en = t(Lang::En);
    assert!(zh.ssv_sip_active.contains("SSV") && zh.ssv_sip_active.contains("SIP"));
    assert!(en.ssv_sip_active.contains("SSV") && en.ssv_sip_active.contains("SIP"));
    assert!(!zh.ota_rollback_title.is_empty());
    assert!(!en.ota_rollback_title.is_empty());

    // Confirm Model::apply updates integrity cleanly
    let mut m = Model::default();
    m.apply(Event::SystemIntegrity(SystemIntegrity {
        sealed_root: true,
        sip_enabled: true,
        amfi_enforced: true,
        ota_status: "relinked".into(),
        ota_notice: None,
    }));
    assert_eq!(m.machine.integrity.ota_status, "relinked");
}
