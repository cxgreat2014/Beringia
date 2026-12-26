// SPDX-License-Identifier: GPL-2.0-only
//! Unit tests for Beringia v1.2.0 Control Panel & Config invariants (mutually exclusive IME Option A).

use beringia_app::i18n::{t, Lang};
use beringia_app::model::settings::Config;

#[test]
fn i18n_contains_v120_mutually_exclusive_ime_strings_in_zh_and_en() {
    for lang in [Lang::Zh, Lang::En] {
        let s = t(lang);
        assert!(!s.ime_mode.is_empty());
        assert!(!s.ime_mode_hint.is_empty());
        assert!(!s.ime_mode_macos.is_empty());
        assert!(!s.ime_mode_windows.is_empty());
        assert_ne!(s.ime_mode_macos, s.ime_mode_windows);
    }
}

#[test]
fn settings_config_parses_ime_mode_and_emits_hot_update_change() {
    let raw = r#"{
        "cpus": 8,
        "memory": { "low_gib": 3, "high_gib": 5 },
        "display": { "width": 1280, "height": 800, "scale": "default", "refresh": 60, "mode": "desktop" },
        "sound": { "mic_on_demand": true },
        "input": { "win_as_cmd": true, "natural_scroll": true, "scroll_speed": "medium", "ime_mode": "macos" },
        "startup": { "autostart": false, "on_close": "keep" },
        "share": { "drives": true, "clipboard": true, "clipboard_files": true },
        "network": { "host_dns": true },
        "guest": { "trim": true, "sync_timezone": true }
    }"#;
    let cfg = Config::from_cli(raw, None, 32).expect("parses config json");
    assert_eq!(cfg.ime_mode, "macos");
    let mut updated = cfg.clone();
    updated.ime_mode = "windows".into();
    let changes = cfg.changes(&updated);
    assert_eq!(changes, vec![("input.ime_mode".to_string(), "windows".to_string())]);
}
