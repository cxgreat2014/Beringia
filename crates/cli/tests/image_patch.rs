// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image patch` as a program: it parses its words and says what is wrong before it touches the image (the
//! changes themselves are crates/image/tests/patch.rs's; as a program they write root:wheel, which a test user cannot).
#![cfg(unix)]
use std::process::Command;

fn beringia(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_beringia"))
        .args(args)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn image_patch_runs_as_a_command_and_says_what_is_wrong() {
    let (code, err) = beringia(&[
        "image",
        "patch",
        "copy-into",
        "/etc/hostname",
        "relative",
        "/nonexistent",
    ]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("DEST must be an absolute path without .."), "{err}");
    let (code, err) = beringia(&["image", "patch", "copy-into", "/etc/hostname", "/x", "/nonexistent"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("does not look like a mounted system volume"), "{err}");
    let (code, err) = beringia(&["image", "patch", "chan-daemon", "--user", "a b", "/x", "/y"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("bad user name"), "{err}");
}

#[test]
fn the_moved_patches_take_their_old_words() {
    // probe-daemon's options come before its label and its program's own options after it
    let (code, err) = beringia(&[
        "image",
        "patch",
        "probe-daemon",
        "--aqua",
        "org.beringia.redwindow",
        "/nonexistent/redwindow",
        "--level",
        "0",
        "/nonexistent",
    ]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no program /nonexistent/redwindow"), "{err}");
    let (code, err) = beringia(&["image", "patch", "probe-daemon", "--aqua", "com.apple.x", "/p", "/m"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("bad label"), "{err}");
    let (code, err) = beringia(&["image", "patch", "gui-user", "a", "b", "/m"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("usage: beringia image patch gui-user"), "{err}");
    let (code, err) = beringia(&[
        "image",
        "patch",
        "launchd-disabled",
        "--undo",
        "com.apple.x",
        "/nonexistent",
    ]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("is not the root of a macOS system volume"), "{err}");
    let (code, err) = beringia(&[
        "image",
        "patch",
        "tcc-grant",
        "--user",
        "kTCCServiceX",
        "/c",
        "/nonexistent",
    ]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no account beringia"), "{err}");
    let (code, err) = beringia(&["image", "patch", "fs-mount", "/p", "Work", "/nonexistent"]);
    assert_eq!(code, Some(1), "{err}");
    // the folders are the image's account's, and this image has none
    assert!(err.contains("no account in the image yet"), "{err}");
    let (code, err) = beringia(&[
        "image",
        "patch",
        "fs-mount",
        "--user",
        "ada",
        "/p",
        "Work",
        "/nonexistent",
    ]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no program /p"), "{err}");
}
