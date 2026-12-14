// SPDX-License-Identifier: GPL-2.0-only
//! The command line's contract: what scripts and the launcher rely on.
#![cfg(unix)]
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

#[cfg(unix)]
#[test]
fn audit_exits_with_0_1_or_2_and_says_what_it_found() {
    let text = b". type=dir inode=2\n/set type=file\nusr type=dir inode=3\nbin type=dir inode=4\nls inode=5\n..\n..\n\
        etc type=link inode=6\n..\n";
    let manifest = scratch("audit.mtree", &beringia_testdata::manifest(text));
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("audit-root");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::write(root.join("usr/bin/ls"), "").unwrap();
    std::os::unix::fs::symlink("private/etc", root.join("etc")).unwrap();
    let audit = |more: &[&str]| {
        let mut args = vec!["image", "audit", "--manifest", manifest.to_str().unwrap()];
        args.extend_from_slice(more);
        let out = beringia(&args);
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let here = root.to_str().unwrap();

    let (code, stdout, stderr) = audit(&[here]);
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(0),
            "manifest entries: 5; here: 5\nmissing: 0\nextra: 0\ndiffering: 0\n"
        ),
        "{stderr}"
    );

    std::fs::remove_file(root.join("usr/bin/ls")).unwrap();
    std::fs::create_dir(root.join("usr/local")).unwrap();
    std::fs::write(root.join("usr/local/stray"), "").unwrap();
    let json = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("audit.json");
    let (code, stdout, stderr) = audit(&["--json", json.to_str().unwrap(), here]);
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(1),
            "manifest entries: 5; here: 4\nmissing: 1 (file 1)\nextra: 1 (dir 1)\ndiffering: 0\n\
             missing, by top directories:\n        1  usr/bin/ls\nextra, by top directories:\n        1  usr/local\n"
        ),
        "{stderr}"
    );
    let findings = std::fs::read_to_string(&json).unwrap();
    assert!(
        findings.contains("\"path\": \"usr/bin/ls\"") && findings.contains("\"found\": \"dir with 1 below\""),
        "{findings}"
    );

    let (code, stdout, _) = audit(&["--ignore", "/usr/", here]);
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(0),
            "manifest entries: 2; here: 2\nmissing: 0\nextra: 0\ndiffering: 0\n"
        )
    );

    // what could not be done is neither "the same" nor "different"
    let nowhere = root.join("no-such-directory");
    let (code, stdout, stderr) = audit(&[nowhere.to_str().unwrap()]);
    assert_eq!((code, stdout.as_str()), (Some(2), ""));
    assert!(
        stderr.starts_with("beringia: ") && stderr.contains("no-such-directory"),
        "{stderr}"
    );
    let garbage = scratch("audit-garbage.mtree", b"not a manifest");
    let out = beringia(&["image", "audit", "--manifest", garbage.to_str().unwrap(), here]);
    assert_eq!(out.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn image_extract_writes_the_payload_and_the_flags() {
    use beringia_testdata::{Aar, Field};
    use std::os::unix::fs::MetadataExt;
    let mut a = Aar::new();
    a.dir("");
    a.entry(&[
        Field::Int("TYP", 1, u64::from(b'D')),
        Field::Text("PAT", b"System".to_vec()),
        Field::Int("MOD", 2, 0o755),
        Field::Int("FLG", 4, 0x80000),
    ]);
    a.file("System/one", b"1", &[]);
    let archive = a.finish();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("extract-cli");
    let _ = std::fs::remove_dir_all(&dir);
    let (payload, root) = (dir.join("payloadv2"), dir.join("root"));
    std::fs::create_dir_all(&payload).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let mut chunk = b"pbzx".to_vec();
    chunk.extend((1u64 << 24).to_be_bytes());
    chunk.extend((archive.len() as u64).to_be_bytes());
    chunk.extend((archive.len() as u64).to_be_bytes());
    chunk.extend(&archive);
    std::fs::write(payload.join("payload.000"), chunk).unwrap();
    std::fs::write(payload.join("links.txt"), b"=System/one\n+System/two\n").unwrap();
    let flags = dir.join("flags.txt");
    let out = beringia(&[
        "image",
        "extract",
        "--xattr-prefix",
        "user.",
        "--flags",
        flags.to_str().unwrap(),
        payload.to_str().unwrap(),
        root.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("2 directories, 1 files, 0 symlinks, 1 links"), "{text:?}");
    assert_eq!(std::fs::metadata(root.join("System/two")).unwrap().nlink(), 2);
    let ino = std::fs::metadata(root.join("System")).unwrap().ino();
    assert_eq!(std::fs::read_to_string(&flags).unwrap(), format!("{ino} 0x00080000\n"));
    // a payload directory without chunks
    let out = beringia(&["image", "extract", root.to_str().unwrap(), root.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn image_extract_takes_a_single_archive_too() {
    // the update's firmlinks_payload: an Apple Archive of directories, written over a tree that already has them
    use beringia_testdata::{Aar, Field};
    let mut a = Aar::new();
    a.entry(&[
        Field::Int("TYP", 1, u64::from(b'D')),
        Field::Text("PAT", b"Applications".to_vec()),
        Field::Int("MOD", 2, 0o775),
        Field::Int("FLG", 4, 0x900000),
    ]);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("extract-file");
    let _ = std::fs::remove_dir_all(&dir);
    let root = dir.join("root");
    std::fs::create_dir_all(root.join("Applications")).unwrap();
    let file = dir.join("firmlinks_payload");
    std::fs::write(&file, a.finish()).unwrap();
    let flags = dir.join("flags.txt");
    let out = beringia(&[
        "image",
        "extract",
        "--xattr-prefix",
        "user.",
        "--flags",
        flags.to_str().unwrap(),
        file.to_str().unwrap(),
        root.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("1 directories, 0 files"));
    assert!(std::fs::read_to_string(&flags).unwrap().ends_with(" 0x00900000\n"));
}
