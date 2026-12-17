// SPDX-License-Identifier: GPL-2.0-only
//! beringia-core's rules against scripts/lib/env.sh's, which they replaced (migration step 5): for each recorded set
//! of inputs (fixtures/env/NAME: caller.env, machine, local.env, config.toml), every variable env.sh left, with its
//! value and whether it was exported, is what [`Env::resolve`] gives, and nothing more is assigned. The fixtures were
//! recorded by running env.sh at commit 03e8407 with the machine's facts faked; `@ROOT@` is the repository's root.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use beringia_core::config::{self, Config};
use beringia_core::env::caller_home;
use beringia_core::rules::Inputs;
use beringia_core::Env;

const ROOT: &str = "/fixture/root";

fn machine(dir: &Path) -> BTreeMap<String, String> {
    let mut m: BTreeMap<String, String> = [
        ("nproc_all", "20"),
        ("nproc", "20"),
        ("uname", "6.6.87.2-microsoft-standard-WSL2"),
        ("uid", "1000"),
        ("sudo_home", ""),
        ("cmdline", ""),
        ("wsl", "0"),
        ("kernel_dir", "0"),
        ("home", "/home/u"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    if let Ok(t) = fs::read_to_string(dir.join("machine")) {
        for l in t.lines().filter(|l| !l.is_empty()) {
            let (k, v) = l.split_once('=').expect("KEY=VALUE");
            m.insert(k.into(), v.into());
        }
    }
    m
}

fn resolve(dir: &Path) -> Result<Env, String> {
    let m = machine(dir);
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    if let Ok(t) = fs::read_to_string(dir.join("caller.env")) {
        for l in t.lines().filter(|l| !l.is_empty()) {
            let (k, v) = l.split_once('=').expect("KEY=VALUE");
            vars.insert(k.into(), v.into());
        }
    }
    vars.insert("HOME".into(), m["home"].clone());
    vars.insert("BERINGIA_ROOT".into(), ROOT.into());
    let uid: u32 = m["uid"].parse().unwrap();
    let sudo_home = m["sudo_home"].clone();
    let home = caller_home(uid, &vars, |_| Some(sudo_home.clone()).filter(|h| !h.is_empty()));
    let kernel_dir = format!("{ROOT}/kernel/{}/build", m["uname"]);
    let has_kernel = m["kernel_dir"] == "1";
    let is_dir = move |p: &str| has_kernel && p == kernel_dir;
    // the fixtures are of an install that has a warmed image
    let is_file = |p: &str| p.ends_with("/system.warm.img") || p.ends_with("/system.warm.img.provenance");
    let inputs = Inputs {
        exported: vars.keys().cloned().collect(),
        vars,
        root: ROOT.into(),
        local_env: fs::read_to_string(dir.join("local.env")).ok(),
        home,
        config: fs::read_to_string(dir.join("config.toml")).ok(),
        nproc_all: m["nproc_all"].parse().unwrap(),
        nproc: m["nproc"].parse().unwrap(),
        kernel_release: m["uname"].clone(),
        cmdline: m["cmdline"].clone(),
        wsl_shared_tmpfs: m["wsl"] == "1",
        is_dir: &is_dir,
        is_file: &is_file,
    };
    Env::resolve(&inputs).map_err(|e| e.to_string())
}

#[test]
fn env_matches_envsh() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/env");
    let mut seen = 0;
    let mut wrong = Vec::new();
    for d in fs::read_dir(&dir).unwrap() {
        let d = d.unwrap().path();
        let name = d.file_name().unwrap().to_string_lossy().into_owned();
        let want: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(d.join("expected.json")).unwrap()).unwrap();
        seen += 1;
        let got = resolve(&d);
        if let Some(err) = want.get("error") {
            let err = err.as_str().unwrap().trim_start_matches("error: ");
            match got {
                Err(e) if e == err => {}
                other => wrong.push(format!(
                    "{name}: want error {err:?}, got {:?}",
                    other.map(|_| "a result")
                )),
            }
            continue;
        }
        let env = match got {
            Ok(env) => env,
            Err(e) => {
                wrong.push(format!("{name}: {e}"));
                continue;
            }
        };
        let vars = want["vars"].as_object().unwrap();
        for (n, w) in vars {
            let value = w["value"].as_str().unwrap().replace("@ROOT@", ROOT);
            let exported = w["exported"].as_bool().unwrap();
            match env.get(n) {
                Some(v) if v == value && env.exported(n) == exported => {}
                v => wrong.push(format!(
                    "{name}: {n}: want {value:?} (exported {exported}), got {v:?} (exported {})",
                    env.exported(n)
                )),
            }
        }
        let extra: BTreeSet<&str> = env.assigned().filter(|n| !vars.contains_key(*n)).collect();
        if !extra.is_empty() {
            wrong.push(format!("{name}: assigned beyond env.sh: {extra:?}"));
        }
    }
    assert!(seen >= 20, "{seen} fixtures in {}", dir.display());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn under_sudo_the_callers_config_is_read() {
    let vars = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    };
    let alice = |u: &str| (u == "alice").then(|| "/home/alice".to_string());
    let sudo = vars(&[("SUDO_USER", "alice"), ("HOME", "/root")]);
    assert_eq!(caller_home(0, &sudo, alice), "/home/alice");
    assert_eq!(
        config::path(None, &caller_home(0, &sudo, alice)),
        Path::new("/home/alice/.config/beringia/config.toml")
    );
    // not root (sudo -u someone), root's own sudo, an unknown user: HOME
    assert_eq!(caller_home(1000, &sudo, alice), "/root");
    assert_eq!(
        caller_home(0, &vars(&[("SUDO_USER", "root"), ("HOME", "/root")]), alice),
        "/root"
    );
    assert_eq!(
        caller_home(0, &vars(&[("SUDO_USER", "ghost"), ("HOME", "/root")]), alice),
        "/root"
    );
    // BERINGIA_CONFIG says where, whoever runs
    assert_eq!(config::path(Some("/c.toml"), "/home/alice"), Path::new("/c.toml"));
    assert_eq!(
        config::path(Some(""), "/home/alice"),
        Path::new("/home/alice/.config/beringia/config.toml")
    );
}

#[test]
fn shell_lines_keep_the_values_and_the_exports() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/env/localenv");
    let env = resolve(&dir).unwrap();
    let sh = env.shell();
    assert!(sh.contains("export BERINGIA_WORK='/home/u/bw'\n"), "{sh}");
    assert!(
        sh.contains("\nBERINGIA_CARVE='0x20000000:0xc0000000,0x200000000:0x140000000'\n"),
        "{sh}"
    );
    assert!(
        sh.contains("BERINGIA_BOOT_ARGS='-v debug=0x8 serial=3 keepsyms=1'\n"),
        "{sh}"
    );
    let _ = Config::defaults(8);
}

#[test]
fn a_shell_variable_the_rules_export_is_exported() {
    // a script's own BERINGIA_INSTANCE=1 (not exported) before it sources env.sh: env.sh exported it
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/env/plain");
    let mut vars: BTreeMap<String, String> = [
        ("HOME", "/home/u"),
        ("BERINGIA_ROOT", ROOT),
        ("BERINGIA_INSTANCE", "1"),
        ("BERINGIA_KERNEL", "/k"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into();
    vars.insert("X".into(), "y".into());
    let is_dir = |_: &str| false;
    let is_file = |_: &str| false;
    let inputs = Inputs {
        exported: ["HOME".to_string()].into(),
        vars,
        root: ROOT.into(),
        local_env: None,
        home: "/home/u".into(),
        config: fs::read_to_string(dir.join("config.toml")).ok(),
        nproc_all: 8,
        nproc: 8,
        kernel_release: "k".into(),
        cmdline: String::new(),
        wsl_shared_tmpfs: false,
        is_dir: &is_dir,
        is_file: &is_file,
    };
    let env = Env::resolve(&inputs).unwrap();
    let sh = env.shell();
    assert!(sh.contains("export BERINGIA_INSTANCE='1'\n"), "{sh}");
    assert!(
        !sh.contains("BERINGIA_KERNEL"),
        "a shell variable the rules leave alone stays as it is: {sh}"
    );
}

/// The golden image follows the account mode: a new install's is the one the user sets up; an install that has a
/// warmed image keeps it; what is configured wins over both.
#[test]
fn the_golden_image_follows_the_account_mode() {
    let resolve = |mode: Option<&str>, config: Option<&str>, warmed: bool| {
        let mut vars: BTreeMap<String, String> = [("HOME", "/home/u")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        if let Some(m) = mode {
            vars.insert("BERINGIA_ACCOUNT_MODE".into(), m.into());
        }
        let is_dir = |_: &str| false;
        let is_file =
            move |p: &str| warmed && (p.ends_with("/system.warm.img") || p.ends_with("/system.warm.img.provenance"));
        let inputs = Inputs {
            exported: vars.keys().cloned().collect(),
            vars,
            root: ROOT.into(),
            local_env: None,
            home: "/home/u".into(),
            config: config.map(|c| format!("[setup]\naccount = \"{c}\"\n")),
            nproc_all: 8,
            nproc: 8,
            kernel_release: "k".into(),
            cmdline: String::new(),
            wsl_shared_tmpfs: false,
            is_dir: &is_dir,
            is_file: &is_file,
        };
        let env = Env::resolve(&inputs).unwrap();
        let golden = env
            .get("BERINGIA_GOLDEN")
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_string();
        (env.get("BERINGIA_ACCOUNT_MODE").unwrap().to_string(), golden)
    };
    let own = ("own".to_string(), "system.own.img".to_string());
    let ready = ("ready".to_string(), "system.warm.img".to_string());
    assert_eq!(resolve(None, None, false), own);
    assert_eq!(resolve(None, None, true), ready);
    assert_eq!(resolve(None, Some("own"), true), own);
    assert_eq!(resolve(None, Some("ready"), false), ready);
    assert_eq!(
        resolve(Some("own"), Some("ready"), true),
        own,
        "the caller's variable over the configuration"
    );
    assert_eq!(resolve(Some(""), None, true), ready, "set and empty is nothing said");
}
