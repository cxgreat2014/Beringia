// SPDX-License-Identifier: GPL-2.0-only
//! `beringia env` and `beringia config` as programs (moved with tests/tools/test_beringia_config.py's command-line
//! checks, migration step 5).
#![cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-cli-settings-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn beringia(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"));
    c.args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", dir)
        .env("BERINGIA_CONFIG", dir.join("config.toml"))
        .env("BERINGIA_LOCAL_ENV", "")
        .env("BERINGIA_ROOT", dir);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn config_set_get_and_show() {
    let d = tmp("roundtrip");
    let o = beringia(&d, &["config", "set", "cpus", "6"], &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&beringia(&d, &["config", "get", "cpus"], &[]).stdout), "6\n");
    assert_eq!(
        text(&beringia(&d, &["config", "get", "network.enabled", "--json"], &[]).stdout),
        "{\"key\": \"network.enabled\", \"value\": true}\n"
    );
    let o = beringia(&d, &["config", "show", "--json"], &[]);
    let v: serde_json::Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    assert_eq!(v["cpus"], 6);
    assert_eq!(v["display"]["width"], 1280);
    let o = beringia(&d, &["config", "set", "display.refresh", "144", "--json"], &[]);
    assert_eq!(text(&o.stdout), "{\"key\": \"display.refresh\", \"value\": 144}\n");
    let toml = text(&beringia(&d, &["config", "show"], &[]).stdout);
    assert!(
        toml.contains("\n[display]\n") && toml.contains("refresh = 144\n"),
        "{toml}"
    );
    // --config names another file
    let other = d.join("other.toml");
    let o = beringia(
        &d,
        &["config", "--config", other.to_str().unwrap(), "set", "instance", "1"],
        &[],
    );
    assert!(o.status.success() && other.exists(), "{}", text(&o.stderr));
}

#[test]
fn config_refuses_with_exit_2_and_a_message() {
    let d = tmp("refuse");
    for args in [
        &["config", "set", "cpus", "99"][..],
        &["config", "set", "no.such.key", "1"],
        &["config", "get", "no.such.key"],
        &["config", "set", "display.width", "1281"],
    ] {
        let o = beringia(&d, args, &[]);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(
            text(&o.stderr).starts_with("beringia config: "),
            "{args:?}: {}",
            text(&o.stderr)
        );
    }
    assert!(!d.join("config.toml").exists());
}

#[test]
fn env_shell_is_the_rules_answer() {
    let d = tmp("env");
    let o = beringia(
        &d,
        &["env", "--shell"],
        &[("BERINGIA_WORK", "/w"), ("BERINGIA_CARVE", "")],
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    let sh = text(&o.stdout);
    assert!(sh.contains("export BERINGIA_BUILD='/w/build'\n"), "{sh}");
    assert!(sh.contains("\nBERINGIA_STATE='/run/beringia/0'\n"), "{sh}");
    let o = beringia(&d, &["env", "--shell"], &[("BERINGIA_INSTANCE", "64")]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        text(&o.stderr),
        "error: BERINGIA_INSTANCE=64: want 0..63 (docs/adr/0019-dynamic-multi-instance.md)\n"
    );
    std::fs::write(d.join("local.env"), "export X=1\n").unwrap();
    let o = beringia(
        &d,
        &["env", "--shell"],
        &[("BERINGIA_LOCAL_ENV", d.join("local.env").to_str().unwrap())],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o.stderr).starts_with("error: local.env line 1: "),
        "{}",
        text(&o.stderr)
    );
}
