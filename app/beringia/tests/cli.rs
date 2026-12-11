// SPDX-License-Identifier: GPL-2.0-only
//! The command line's contract: what scripts and the launcher rely on.
use std::path::PathBuf;
use std::process::{Command, Output};

fn beringia(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_beringia"))
        .args(args)
        .output()
        .expect("the built beringia runs")
}

/// A file of the test's own under cargo's directory for them.
fn scratch(name: &str, bytes: &[u8]) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).unwrap();
    path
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
    for args in [
        &["no-such-command"][..],
        &["image", "no-such-command"],
        &["image", "manifest", "list"],
    ] {
        let out = beringia(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let text = String::from_utf8(out.stderr).unwrap().to_lowercase();
        assert!(text.contains("usage"), "{args:?}: {text:?}");
    }
}

#[test]
fn a_group_without_a_command_lists_its_commands() {
    for (args, command) in [
        (&[][..], "image"),
        (&["image"], "manifest"),
        (&["image", "manifest"], "list"),
    ] {
        let out = beringia(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let text = String::from_utf8(out.stderr).unwrap().to_lowercase();
        assert!(text.contains("usage") && text.contains(command), "{args:?}: {text:?}");
    }
}

#[test]
fn manifest_list_prints_type_inode_and_path() {
    let text = b"# a comment\n\
        /set type=file xattrsdigest=none.0\n\
        . type=dir inode=2 siblingid=0 nxattr=0\n\
        \x20   System type=dir inode=20 \\\n\
        \x20       siblingid=0 nxattr=0\n\
        \x20       a\\040name inode=31 siblingid=0 nxattr=0\n\
        \x20       no-inode nxattr=0\n\
        \x20   ..\n\
        \x20   etc type=link inode=40 siblingid=0 nxattr=0\n\
        ..\n";
    let file = scratch("list.mtree", &beringia_testdata::manifest(text));
    let out = beringia(&["image", "manifest", "list", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "dir 2 .\ndir 20 System\nfile 31 System/a name\nfile - System/no-inode\nlink 40 etc\n"
    );
}

#[test]
fn a_file_that_is_not_a_manifest_is_an_error_that_names_it() {
    let garbage = scratch("garbage.mtree", b"this is not an IM4P");
    let cut = {
        let whole = beringia_testdata::manifest(b". type=dir inode=2\n");
        scratch("cut.mtree", &whole[..whole.len() / 2])
    };
    let broken_line = scratch(
        "line.mtree",
        &beringia_testdata::manifest(b". type=dir inode=2\nf inode=x\n"),
    );
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("no-such-file");
    for file in [&garbage, &cut, &broken_line, &missing] {
        let out = beringia(&["image", "manifest", "list", file.to_str().unwrap()]);
        assert_eq!(out.status.code(), Some(1), "{file:?}");
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(
            text.starts_with("beringia: ") && text.contains(file.to_str().unwrap()),
            "{text:?}"
        );
    }
}
