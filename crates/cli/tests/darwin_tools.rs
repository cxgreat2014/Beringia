// SPDX-License-Identifier: GPL-2.0-only
//! `beringia` started through the toolchain's links (TOOLCHAIN/binx86/NAME): the tool the link names, with the
//! configuration beside the link, whatever argv[0] the caller passes; under its own name the command as usual.
#![cfg(target_os = "linux")]
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

/// TMP/binx86 with the six links and a configuration whose compiler is a script that prints its argv.
fn toolchain(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    let bin = dir.join("binx86");
    fs::create_dir_all(&bin).unwrap();
    for t in [
        "xcrun",
        "target-clang",
        "target-clang++",
        "target-iig",
        "plutil",
        "ditto",
    ] {
        symlink(env!("CARGO_BIN_EXE_beringia"), bin.join(t)).unwrap();
    }
    let cc = dir.join("cc");
    fs::write(&cc, "#!/bin/sh\nprintf '%s\\n' \"$0\" \"$@\"\n").unwrap();
    fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).unwrap();
    let config = serde_json::json!({
        "sdk": "/sdk", "sdk_version": "26.5", "clang": cc, "clangxx": cc, "ld": "/ld",
        "tools": {"nm": cc}, "drop_args": [], "extra_args": ["-x1"]
    });
    fs::write(bin.join("linux-toolchain.json"), config.to_string()).unwrap();
    dir
}

fn lines(out: &std::process::Output) -> Vec<String> {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_link_is_the_tool_it_names() {
    let dir = toolchain("darwin-link");
    let out = Command::new(dir.join("binx86/target-clang"))
        .args(["-c", "a.c"])
        .env_remove("GUNYAH_APPLE_TARGET")
        .output()
        .unwrap();
    let cc = dir.join("cc").display().to_string();
    assert_eq!(
        lines(&out),
        [
            &cc,
            "-x1",
            "-target",
            "arm64-apple-ios16.0",
            "-c",
            "a.c",
            "-Wno-error=unknown-warning-option"
        ]
    );
    let out = Command::new(dir.join("binx86/xcrun"))
        .arg("--show-sdk-path")
        .output()
        .unwrap();
    assert_eq!(lines(&out), ["/sdk"]);
}

#[test]
fn the_path_started_counts_not_argv0() {
    let dir = toolchain("darwin-argv0");
    // found on PATH under a bare name, and with an argv[0] that names nothing
    let out = Command::new("xcrun")
        .arg0("cc")
        .arg("-find")
        .arg("nm")
        .env("PATH", dir.join("binx86"))
        .output()
        .unwrap();
    assert_eq!(lines(&out), [dir.join("cc").display().to_string()]);
    // a relative path, against the working directory
    let out = Command::new("binx86/xcrun")
        .current_dir(&dir)
        .arg("-show-sdk-version")
        .output()
        .unwrap();
    assert_eq!(lines(&out), ["26.5"]);
}

#[test]
fn failures_say_so_and_exit_1() {
    let dir = toolchain("darwin-fail");
    for (tool, args) in [
        ("target-iig", &["x.iig"][..]),
        ("xcrun", &["lipo"]),
        ("plutil", &["-p", "x"]),
        ("ditto", &[]),
    ] {
        let out = Command::new(dir.join("binx86").join(tool)).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{tool}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.starts_with("Darwin tool adapter: "), "{tool}: {err}");
    }
    // no configuration beside the link
    fs::remove_file(dir.join("binx86/linux-toolchain.json")).unwrap();
    let out = Command::new(dir.join("binx86/xcrun"))
        .arg("--show-sdk-path")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn under_its_own_name_it_is_the_command() {
    let dir = toolchain("darwin-own");
    let me = dir.join("beringia");
    symlink(env!("CARGO_BIN_EXE_beringia"), &me).unwrap();
    let out = Command::new(&me).arg("--version").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("beringia "), "{out:?}");
}
