// SPDX-License-Identifier: GPL-2.0-only
//! The command line's contract: what scripts and the launcher rely on.
use std::process::{Command, Output};

fn beringia(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_beringia"))
        .args(args)
        .output()
        .expect("the built beringia runs")
}

#[test]
fn version_names_the_program() {
    let out = beringia(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("beringia "), "{text:?}");
    // beringia <version> (<commit>)
    let commit = text.trim_end().rsplit(' ').next().unwrap();
    assert!(
        commit.starts_with('(') && commit.ends_with(')') && commit.len() > 2,
        "{text:?}"
    );
}

#[test]
fn unknown_command_is_usage_error() {
    let out = beringia(&["no-such-command"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let text = String::from_utf8(out.stderr).unwrap().to_lowercase();
    assert!(text.contains("usage"), "{text:?}");
}

#[test]
fn no_command_is_usage_error() {
    let out = beringia(&[]);
    assert_eq!(out.status.code(), Some(2));
    let text = String::from_utf8(out.stderr).unwrap().to_lowercase();
    assert!(text.contains("usage") && text.contains("image"), "{text:?}");
}
