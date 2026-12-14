// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image volumes` as a program (was tools/disk/apfs-volumes.py's command line): the listing, --json,
//! --require, --at and --boot-group on a container made here.
#![cfg(unix)]
use std::process::Command;

fn beringia(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_beringia"))
        .args(args)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn image_volumes_answers_for_a_container() {
    let p = std::env::temp_dir().join(format!("beringia-volumes-{}", std::process::id()));
    std::fs::write(&p, beringia_testdata::apfs_golden()).unwrap();
    let img = p.to_str().unwrap();
    let (code, out, err) = beringia(&["image", "volumes", img]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.starts_with("container: xid 2, block size 4096, 4 volume(s)\n"),
        "{out}"
    );
    let (code, out, _) = beringia(&["image", "volumes", "--json", img]);
    assert_eq!(code, Some(0));
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["volumes"][1]["role_name"], "data");
    assert_eq!(j["volumes"][1]["group"], "7299f3a4-0ad5-40ee-acc2-aa47cb3affeb");
    assert_eq!(
        beringia(&["image", "volumes", "--require", "preboot,vm", img]),
        (Some(0), String::new(), String::new())
    );
    let (code, out, err) = beringia(&["image", "volumes", "--require", "preboot,recovery", img]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(
        err.contains("no recovery volume (its volumes: 'BeringiaSystem' system, "),
        "{err}"
    );
    assert_eq!(
        beringia(&["image", "volumes", "--at", "system,data,preboot", img]).0,
        Some(0)
    );
    let (code, _, err) = beringia(&["image", "volumes", "--at", "data", img]);
    assert_eq!(code, Some(1));
    assert!(
        err.contains("slot 0 holds 'BeringiaSystem' (system), not a data volume"),
        "{err}"
    );
    let (code, out, _) = beringia(&["image", "volumes", "--boot-group", img]);
    assert_eq!(
        (code, out.as_str()),
        (Some(0), "7299f3a4-0ad5-40ee-acc2-aa47cb3affeb\n")
    );
    std::fs::write(&p, b"not a container").unwrap();
    let (code, _, err) = beringia(&["image", "volumes", "--boot-group", img]);
    assert_eq!(code, Some(1));
    assert!(err.contains("not an APFS container"), "{err}");
    let _ = std::fs::remove_file(&p);
}
