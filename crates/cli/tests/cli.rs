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

/// `disk reclaim` on an image file of a made-up container: a dry run changes nothing; a real one zeroes the free
/// blocks (holes) and only them, and the container still reads.
#[cfg(target_os = "linux")]
#[test]
fn reclaim_gives_back_the_free_blocks_and_only_them() {
    use beringia_testdata::apfs::{container, BLOCK, BLOCKS, FREE, RUNS};
    use std::io::{Read, Seek, SeekFrom, Write};
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("reclaim.img");
    let mut f = std::fs::File::create(&path).unwrap();
    f.set_len(BLOCKS * BLOCK as u64).unwrap();
    let write = |f: &mut std::fs::File, b: u64, bytes: &[u8]| {
        f.seek(SeekFrom::Start(b * BLOCK as u64)).unwrap();
        f.write_all(bytes).unwrap();
    };
    for (b, bytes) in container(FREE) {
        write(&mut f, b, &bytes);
    }
    // what macOS deleted (free blocks with old data) and what it keeps (used blocks)
    for b in [500u64, 5000, 35000] {
        write(&mut f, b, &[0xcd; BLOCK]);
    }
    for b in 1000..1010u64 {
        write(&mut f, b, &[0xab; BLOCK]);
    }
    drop(f);
    let read = |b: u64| {
        let mut f = std::fs::File::open(&path).unwrap();
        f.seek(SeekFrom::Start(b * BLOCK as u64)).unwrap();
        let mut v = vec![0u8; BLOCK];
        f.read_exact(&mut v).unwrap();
        v
    };
    let free_bytes = RUNS.iter().map(|r| r.1).sum::<u64>() * BLOCK as u64;

    let out = beringia(&["disk", "reclaim", "--dry-run", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(j["bytes"], free_bytes);
    assert_eq!(j["dry_run"], true);
    assert_eq!(read(5000), vec![0xcd; BLOCK], "a dry run writes nothing");

    let out = beringia(&["disk", "reclaim", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((j["bytes"].as_u64(), j["runs"].as_u64()), (Some(free_bytes), Some(2)));
    for b in [500u64, 5000, 35000] {
        assert_eq!(read(b), vec![0u8; BLOCK], "free block {b} given back");
    }
    for b in 1000..1010u64 {
        assert_eq!(read(b), vec![0xab; BLOCK], "used block {b} kept");
    }
    for (b, bytes) in container(FREE) {
        assert_eq!(read(b), bytes, "the container's own block {b} kept");
    }
    // a second reclaim reads the same container
    assert_eq!(
        beringia(&["disk", "reclaim", "--dry-run", path.to_str().unwrap()])
            .status
            .code(),
        Some(0)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn reclaim_refuses_what_is_not_a_container() {
    let path = scratch("not-apfs.img", &[0u8; 8192]);
    let out = beringia(&["disk", "reclaim", "--dry-run", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("NXSB"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
