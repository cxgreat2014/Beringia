// SPDX-License-Identifier: GPL-2.0-only
//! Env reads what scripts/lib/env.sh makes of the environment, local.env and the user's configuration.
use beringia_core::Env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A clean environment: no machine settings (no user configuration, the given local.env or none).
fn vars(home: &Path, local_env: &str, extra: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    let mut v: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), std::env::var_os("PATH").unwrap()),
        ("HOME".into(), home.into()),
        ("BERINGIA_CONFIG".into(), home.join("no-config.toml").into()),
        ("BERINGIA_LOCAL_ENV".into(), local_env.into()),
    ];
    v.extend(extra.iter().map(|(k, val)| (k.into(), val.into())));
    v
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-core-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn local_env_sets_the_build_root() {
    let d = tmp("local");
    let f = d.join("local.env");
    std::fs::write(
        &f,
        "# a comment\nBERINGIA_WORK=/w\nBERINGIA_BUILD=$BERINGIA_WORK/b\n: \"${LINUX_KDIR:=/k}\"\t# trailing\n",
    )
    .unwrap();
    let e = Env::load_with(&root(), vars(&d, f.to_str().unwrap(), &[])).unwrap();
    assert_eq!(e.build().unwrap(), PathBuf::from("/w/b"));
    assert_eq!(e.get("LINUX_KDIR"), Some("/k"));
    assert_eq!(e.root(), root());
}

#[test]
fn defaults_without_a_local_env() {
    let d = tmp("defaults");
    let e = Env::load_with(&root(), vars(&d, "", &[])).unwrap();
    assert_eq!(e.get("BERINGIA_WORK"), Some(d.join("beringia-work").to_str().unwrap()));
    assert_eq!(e.build().unwrap(), d.join("beringia-work/build"));
    assert_eq!(e.get("XNU_TAG"), Some("xnu-12377.121.6"));
}

#[test]
fn environment_wins_over_a_default_in_local_env() {
    let d = tmp("wins");
    let f = d.join("local.env");
    std::fs::write(&f, ": \"${BERINGIA_BUILD:=/x}\"\n").unwrap();
    let e = Env::load_with(&root(), vars(&d, f.to_str().unwrap(), &[("BERINGIA_BUILD", "/e")])).unwrap();
    assert_eq!(e.build().unwrap(), PathBuf::from("/e"));
}

#[test]
fn a_bad_instance_is_an_error() {
    let d = tmp("instance");
    let err = Env::load_with(&root(), vars(&d, "", &[("BERINGIA_INSTANCE", "7")]))
        .err()
        .unwrap();
    assert!(err.to_string().contains("want 0 or 1"), "{err}");
}
