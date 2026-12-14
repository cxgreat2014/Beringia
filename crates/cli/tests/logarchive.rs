// SPDX-License-Identifier: GPL-2.0-only
//! beringia debug logarchive store and assemble from the command line (harvest's use; the behaviours are the unit
//! tests of crates/cli/src/run/logarchive.rs, moved from tests/tools/test_logarchive_cas.py).
#![cfg(unix)]
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-la-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("la/dsc")).unwrap();
    fs::write(d.join("la/dsc/a"), "a").unwrap();
    d
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_beringia"))
        .args(["debug", "logarchive"])
        .args(args)
        .output()
        .unwrap()
}

fn s(p: &std::path::Path) -> String {
    p.display().to_string()
}

#[test]
fn store_then_assemble_as_harvest_does() {
    let d = dir("both");
    let (la, st, out) = (d.join("la"), d.join("store"), d.join("out"));
    let o = run(&["store", &s(&la), "--store", &s(&st)]);
    assert!(o.status.success());
    assert!(!st.exists(), "without --apply nothing is written");
    let o = run(&["store", &s(&la), "--store", &s(&st), "--apply"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "files=1 total=1 stored_new=1 deleted=1 io_errors=0 failures=0\n"
    );
    assert!(!la.join("dsc/a").exists());
    let o = run(&["assemble", &s(&la), &s(&out), "--store", &s(&st)]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "assembled 1 files\n");
    assert_eq!(fs::read_to_string(out.join("dsc/a")).unwrap(), "a");
    let o = run(&["assemble", &s(&la), &s(&d.join("out2")), "--store", &s(&d.join("none"))]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("missing from the store"));
    fs::remove_dir_all(&d).unwrap();
}
