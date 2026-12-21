// SPDX-License-Identifier: GPL-2.0-only
//! The user's configuration (moved with tests/tools/test_beringia_config.py's checks, migration step 5).
use std::fs;

use beringia_core::config::{self, Config, Value};

fn tmp() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "beringia-config-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.join("config.toml")
}

fn set(path: &std::path::Path, key: &str, text: &str) -> Result<Value, config::ConfigError> {
    let mut c = config::load(path, 20)?;
    let v = c.set_text(key, text)?;
    config::save(&c, path)?;
    Ok(v)
}

#[test]
fn a_missing_file_is_the_defaults() {
    let c = config::load(&tmp(), 20).unwrap();
    assert_eq!(c.get("cpus").unwrap(), &Value::Int(8));
    assert_eq!(config::load(&tmp(), 6).unwrap().get("cpus").unwrap(), &Value::Int(3));
    assert_eq!(config::load(&tmp(), 1).unwrap().get("cpus").unwrap(), &Value::Int(1));
    for (k, v) in [
        ("memory.low_gib", Value::Int(3)),
        ("memory.high_gib", Value::Int(4)),
        ("display.path", Value::Str("gpu".into())),
        ("display.width", Value::Int(1280)),
        ("display.height", Value::Int(800)),
        ("network.enabled", Value::Bool(true)),
        ("share.windows_dir", Value::Str(String::new())),
        ("boot.verbose", Value::Bool(false)),
        ("instance", Value::Int(0)),
        ("paths.osk_file", Value::Str(String::new())),
        ("display.scale", Value::Str("default".into())),
        ("display.refresh", Value::Int(60)),
        ("sound.mic_on_demand", Value::Bool(true)),
        ("input.win_as_cmd", Value::Bool(true)),
        ("input.scroll_speed", Value::Str("medium".into())),
        ("startup.autostart", Value::Bool(false)),
        ("startup.on_close", Value::Str("keep".into())),
        ("disk.auto_snapshots", Value::Bool(true)),
        ("display.mode", Value::Str("desktop".into())),
        ("display.menubar", Value::Str("shown".into())),
    ] {
        assert_eq!(c.get(k).unwrap(), &v, "{k}");
    }
}

#[test]
fn boundary_values_are_taken_and_read_back() {
    let p = tmp();
    for (k, t, v) in [
        ("cpus", "1", Value::Int(1)),
        ("cpus", "64", Value::Int(64)),
        ("memory.low_gib", "1", Value::Int(1)),
        ("memory.high_gib", "0", Value::Int(0)),
        ("memory.high_gib", "128", Value::Int(128)),
        ("display.path", "software", Value::Str("software".into())),
        ("display.width", "640", Value::Int(640)),
        ("display.width", "4096", Value::Int(4096)),
        ("display.height", "480", Value::Int(480)),
        ("network.enabled", "false", Value::Bool(false)),
        ("network.enabled", "on", Value::Bool(true)),
        ("boot.verbose", "1", Value::Bool(true)),
        ("instance", "1", Value::Int(1)),
        ("share.windows_dir", "", Value::Str(String::new())),
        (
            "paths.assets",
            "/home/u/beringia-work/assets/25F80",
            Value::Str("/home/u/beringia-work/assets/25F80".into()),
        ),
        ("display.refresh", "144", Value::Int(144)),
        (
            "sound.output",
            "扬声器 (Realtek)",
            Value::Str("扬声器 (Realtek)".into()),
        ),
        ("startup.on_close", "sleep", Value::Str("sleep".into())),
        (
            "disk.uuid",
            "6F1C2A7E-0000-4B1D-9C1E-2A3B4C5D6E7F",
            Value::Str("6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f".into()),
        ),
        (
            "disk.vhdx",
            "D:\\Beringia\\macOS.vhdx",
            Value::Str("D:\\Beringia\\macOS.vhdx".into()),
        ),
    ] {
        assert_eq!(set(&p, k, t).unwrap(), v, "{k}={t}");
        assert_eq!(config::load(&p, 20).unwrap().get(k).unwrap(), &v, "{k}");
    }
}

#[test]
fn invalid_values_are_refused_with_the_range() {
    let p = tmp();
    for (k, t, msg) in [
        ("cpus", "0", "cpus: value 0 out of range [1, 64]"),
        ("cpus", "65", "cpus: value 65 out of range [1, 64]"),
        ("cpus", "four", "cpus: expected integer in [1, 64], got 'four'"),
        ("memory.low_gib", "4", "memory.low_gib: value 4 out of range [1, 3]"),
        (
            "memory.high_gib",
            "-1",
            "memory.high_gib: value -1 out of range [0, 128]",
        ),
        (
            "display.path",
            "metal",
            "display.path: expected one of ['gpu', 'software'], got 'metal'",
        ),
        (
            "display.width",
            "1281",
            "display.width: value 1281 must be a multiple of 8",
        ),
        (
            "display.width",
            "4104",
            "display.width: value 4104 out of range [640, 4096]",
        ),
        (
            "display.height",
            "479",
            "display.height: value 479 out of range [480, 4096]",
        ),
        (
            "network.enabled",
            "maybe",
            "network.enabled: expected boolean (true/false), got 'maybe'",
        ),
        ("instance", "64", "instance: value 64 out of range [0, 63]"),
        (
            "display.refresh",
            "75",
            "display.refresh: expected one of [60, 120, 144], got 75",
        ),
        (
            "display.mode",
            "fullscreen",
            "display.mode: expected one of ['desktop', 'borderless', 'windows'], got 'fullscreen'",
        ),
        (
            "display.menubar",
            "half",
            "display.menubar: expected one of ['shown', 'hidden'], got 'half'",
        ),
        (
            "display.scale",
            "huge",
            "display.scale: expected one of ['default', 'larger', 'space'], got 'huge'",
        ),
        ("disk.uuid", "nope", "disk.uuid: expected a GUID, got 'nope'"),
        (
            "share.windows_dir",
            "a\nb",
            "share.windows_dir: string must not contain newlines or NUL bytes",
        ),
    ] {
        assert_eq!(set(&p, k, t).unwrap_err().to_string(), msg);
    }
    for k in ["unknown.key", "cpus.sub"] {
        let e = set(&p, k, "1").unwrap_err().to_string();
        assert!(
            e.starts_with(&format!("unknown config key: '{k}' (valid keys: boot.verbose, cpus, ")),
            "{e}"
        );
    }
    assert!(!p.exists(), "nothing written for a refused value");
}

#[test]
fn a_file_with_a_bad_value_or_key_is_refused() {
    let p = tmp();
    for (src, msg) in [
        ("cpus = 99\n", "cpus: value 99 out of range [1, 64]"),
        ("cpus = true\n", "cpus: expected integer in [1, 64], got True"),
        (
            "[display]\nwidth = \"wide\"\n",
            "display.width: expected integer in [640, 4096], got 'wide'",
        ),
        (
            "[network]\nenabled = 1\n",
            "network.enabled: expected boolean (true/false), got 1",
        ),
        ("[nope]\nx = 1\n", "unknown config section: 'nope'"),
        ("[display]\ndepth = 1\n", "unknown config key: 'display.depth'"),
        ("memory = 3\n", "unknown config key: 'memory'"),
    ] {
        fs::write(&p, src).unwrap();
        let e = config::load(&p, 20).unwrap_err().to_string();
        assert!(e.ends_with(msg), "{src:?}: {e}");
    }
}

#[test]
fn the_file_and_the_json_are_config_pys() {
    let mut c = Config::defaults(16);
    c.set_text("cpus", "6").unwrap();
    c.set_text("sound.output", "扬声器 \"A\"").unwrap();
    let toml = c.to_toml();
    assert!(toml.starts_with("# Beringia user configuration (managed by `beringia config`)\n\ncpus = 6\ninstance = 0\n\n[memory]\nlow_gib = 3\nhigh_gib = 4\n\n[display]\npath = \"gpu\"\n"), "{toml}");
    assert!(
        toml.contains("\n[sound]\noutput = \"扬声器 \\\"A\\\"\"\ninput = \"\"\nmic_on_demand = true\n"),
        "{toml}"
    );
    assert!(toml.ends_with("\n[dev]\nqueue = \"\"\n"), "{toml}");
    assert_eq!(Config::parse(&toml, 16).unwrap(), c, "it reads back");
    let json = c.to_json();
    assert!(json.starts_with("{\n  \"cpus\": 6,\n  \"instance\": 0,\n  \"memory\": {\n    \"low_gib\": 3,\n    \"high_gib\": 4\n  },\n  \"display\": {\n"), "{json}");
    assert!(json.ends_with("  \"dev\": {\n    \"queue\": \"\"\n  }\n}"), "{json}");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["sound"]["output"], "扬声器 \"A\"");
}

#[test]
fn what_a_run_takes_from_it() {
    let mut c = Config::defaults(20);
    assert_eq!(
        c.env_shell(),
        "[ -n \"${BERINGIA_NCPUS+x}\" ] || BERINGIA_NCPUS=8\n[ -n \"${BERINGIA_DISPLAY_PATH+x}\" ] || BERINGIA_DISPLAY_PATH=gpu\n[ -n \"${BERINGIA_FB+x}\" ] || BERINGIA_FB=1280x800\n[ -n \"${BERINGIA_NETWORK_ENABLED+x}\" ] || BERINGIA_NETWORK_ENABLED=1\n[ -n \"${BERINGIA_BOOT_VERBOSE+x}\" ] || BERINGIA_BOOT_VERBOSE=0\n"
    );
    c.set_text("setup.account", "own").unwrap();
    assert!(
        c.env_shell().contains("|| BERINGIA_ACCOUNT_MODE=own\n"),
        "{}",
        c.env_shell()
    );
    assert!(c.set_text("setup.account", "mine").is_err());
    c.set_text("disk.uuid", "6F1C2A7E-0000-4B1D-9C1E-2A3B4C5D6E7F").unwrap();
    c.set_text("share.windows_dir", "C:/Users/me/My Files").unwrap();
    c.set_text("instance", "1").unwrap();
    let sh = c.env_shell();
    assert!(
        sh.contains("|| BERINGIA_SYSTEM_UUID=6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f\n"),
        "{sh}"
    );
    assert!(
        sh.contains("|| BERINGIA_SHARE_WINDOWS_DIR='C:/Users/me/My Files'\n"),
        "{sh}"
    );
    assert!(sh.ends_with("|| BERINGIA_INSTANCE=1\n"), "{sh}");
    assert_eq!(config::shell_quote("it's"), "'it'\"'\"'s'");
}

#[test]
fn the_osk_files_contents_are_never_in_its_output() {
    let p = tmp();
    let osk = p.with_file_name("osk.txt");
    let secret = "SUPERSECRETOSKKEY_0123456789ABCDEF";
    fs::write(&osk, secret).unwrap();
    set(&p, "paths.osk_file", osk.to_str().unwrap()).unwrap();
    let c = config::load(&p, 20).unwrap();
    for out in [
        c.to_toml(),
        c.to_json(),
        c.env_shell(),
        c.get("paths.osk_file").unwrap().to_string(),
    ] {
        assert!(!out.contains(secret));
    }
}
