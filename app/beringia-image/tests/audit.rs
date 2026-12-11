// SPDX-License-Identifier: GPL-2.0-only
//! `audit::compare` on small trees the tests make, each with one thing wrong.
#![cfg(unix)]
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use beringia_formats::mtree;
use beringia_image::audit::{compare, AuditError, Finding, Options, Report, What};

const MANIFEST: &str = "\
. type=dir inode=2 nxattr=0
/set type=file
    .file inode=10 nxattr=0
    bin type=dir inode=11 nxattr=0
        cat inode=12 nxattr=0
        ls inode=13 nxattr=0
    ..
    etc type=link inode=14 nxattr=0
    lib type=dir inode=15 nxattr=0
        a inode=20 nxattr=0
        b inode=20 nxattr=0
        c inode=20 nxattr=0
        sp\\040ace inode=21 nxattr=0
    ..
..
";

/// A tree that is what `MANIFEST` says, in a directory of this test's own.
fn tree(test: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("audit-{test}"));
    let _ = fs::remove_dir_all(&root);
    for dir in ["bin", "lib"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in [".file", "bin/cat", "bin/ls", "lib/a", "lib/sp ace"] {
        fs::write(root.join(file), file).unwrap();
    }
    fs::hard_link(root.join("lib/a"), root.join("lib/b")).unwrap();
    fs::hard_link(root.join("lib/a"), root.join("lib/c")).unwrap();
    symlink("private/etc", root.join("etc")).unwrap();
    root
}

fn audit_with(root: &Path, options: &Options) -> Report {
    compare(mtree::records(MANIFEST.as_bytes()), root, options).unwrap()
}

fn audit(root: &Path) -> Report {
    audit_with(root, &Options::default())
}

fn finding(path: &str, what: What, expected: &str, found: &str) -> Finding {
    Finding {
        path: path.as_bytes().to_vec(),
        what,
        expected: expected.to_string(),
        found: found.to_string(),
    }
}

#[test]
fn a_tree_that_is_what_the_manifest_says() {
    let report = audit(&tree("same"));
    assert!(report.is_clean(), "{report:?}");
    assert_eq!((report.entries, report.present), (11, 11));
}

#[test]
fn a_missing_file_and_a_missing_directory() {
    let root = tree("missing");
    fs::remove_file(root.join(".file")).unwrap();
    fs::remove_dir_all(root.join("bin")).unwrap();
    let report = audit(&root);
    assert_eq!(
        report.missing,
        [
            finding(".file", What::Missing, "file", ""),
            finding("bin", What::Missing, "dir", ""),
            finding("bin/cat", What::Missing, "file", ""),
            finding("bin/ls", What::Missing, "file", ""),
        ]
    );
    assert!(report.extra.is_empty() && report.differing.is_empty(), "{report:?}");
    assert_eq!((report.entries, report.present), (11, 7));
}

#[test]
fn what_the_manifest_does_not_have() {
    let root = tree("extra");
    fs::write(root.join("lib/libSystem.B.dylib"), "a stray").unwrap();
    fs::create_dir_all(root.join("opt/local/bin")).unwrap();
    fs::write(root.join("opt/local/bin/tool"), "").unwrap();
    symlink("nowhere", root.join("bin/link")).unwrap();
    fs::write(root.join(OsStr::from_bytes(b"not\xff\xfeutf8")), "").unwrap();
    let report = audit(&root);
    assert_eq!(
        report.extra,
        [
            finding("bin/link", What::Extra, "", "link"),
            finding("lib/libSystem.B.dylib", What::Extra, "", "file"),
            Finding {
                path: b"not\xff\xfeutf8".to_vec(),
                what: What::Extra,
                expected: String::new(),
                found: "file".to_string()
            },
            // a directory stands for all that is in it
            finding("opt", What::Extra, "", "dir with 3 below"),
        ]
    );
    assert!(report.missing.is_empty() && report.differing.is_empty(), "{report:?}");
}

#[test]
fn another_type_at_a_path() {
    let root = tree("type");
    fs::remove_file(root.join("etc")).unwrap();
    fs::write(root.join("etc"), "a file where a link belongs").unwrap();
    fs::remove_file(root.join("bin/ls")).unwrap();
    fs::create_dir(root.join("bin/ls")).unwrap();
    fs::remove_dir_all(root.join("lib")).unwrap();
    fs::write(root.join("lib"), "a file where a directory belongs").unwrap();
    let report = audit(&root);
    assert_eq!(
        report.differing,
        [
            finding("bin/ls", What::Type, "file", "dir"),
            finding("etc", What::Type, "link", "file"),
            finding("lib", What::Type, "dir", "file"),
        ]
    );
    // what the manifest has below the directory that is a file here is missing, not unreadable
    let missing: Vec<&[u8]> = report.missing.iter().map(|f| &f.path[..]).collect();
    assert_eq!(missing, [&b"lib/a"[..], b"lib/b", b"lib/c", b"lib/sp ace"]);
    assert!(report.extra.is_empty(), "{report:?}");
}

#[test]
fn names_of_one_file_that_are_several_files() {
    let root = tree("split");
    fs::remove_file(root.join("lib/b")).unwrap();
    fs::write(root.join("lib/b"), "lib/a").unwrap();
    let report = audit(&root);
    assert_eq!(
        report.differing,
        [finding(
            "lib/a",
            What::Links,
            "3 names of one file",
            "2 files behind the 3 names that are here"
        )]
    );
    // a name that is missing is said once, as missing
    fs::remove_file(root.join("lib/b")).unwrap();
    let report = audit(&root);
    assert_eq!(report.missing, [finding("lib/b", What::Missing, "file", "")]);
    assert!(report.differing.is_empty(), "{report:?}");
}

#[test]
fn files_of_their_own_that_are_one_file() {
    let root = tree("merged");
    fs::remove_file(root.join("bin/ls")).unwrap();
    fs::hard_link(root.join("bin/cat"), root.join("bin/ls")).unwrap();
    let report = audit(&root);
    assert_eq!(
        report.differing,
        [finding(
            "bin/ls",
            What::Links,
            "a file of its own",
            "a hard link to bin/cat"
        )]
    );
}

#[test]
fn ignored_paths_are_left_out_in_both_directions() {
    let root = tree("ignore");
    fs::remove_file(root.join("lib/a")).unwrap();
    fs::write(root.join("lib/new"), "").unwrap();
    fs::write(root.join("library"), "its name only starts the same").unwrap();
    let options = Options {
        ignore: vec![b"lib".to_vec()],
        ..Options::default()
    };
    let report = audit_with(&root, &options);
    assert_eq!(report.extra, [finding("library", What::Extra, "", "file")]);
    assert!(report.missing.is_empty() && report.differing.is_empty(), "{report:?}");
    assert_eq!((report.entries, report.present), (6, 6));
}

#[test]
fn extended_attributes_are_counted_when_asked() {
    let root = tree("xattrs");
    if let Err(e) = xattr::set(root.join(".file"), "user.com.example.note", b"x") {
        eprintln!("skipped: no user extended attributes on this file system ({e})");
        return;
    }
    assert!(audit(&root).is_clean());
    let options = Options {
        xattrs: true,
        ..Options::default()
    };
    assert_eq!(
        audit_with(&root, &options).differing,
        [finding(".file", What::Xattrs, "0", "1 com.example.note")]
    );
    // what macOS keeps to itself is not counted: a compressed file's header
    xattr::remove(root.join(".file"), "user.com.example.note").unwrap();
    xattr::set(root.join(".file"), "user.com.apple.decmpfs", b"fpmc").unwrap();
    assert!(audit_with(&root, &options).is_clean());
    // and one the manifest expects
    let manifest = MANIFEST.replace("cat inode=12 nxattr=0", "cat inode=12 nxattr=2");
    let records = || mtree::records(manifest.as_bytes());
    assert_eq!(
        compare(records(), &root, &options).unwrap().differing,
        [finding("bin/cat", What::Xattrs, "2", "0")]
    );
    xattr::set(root.join("bin/cat"), "user.com.apple.rootless", b"").unwrap();
    xattr::set(root.join("bin/cat"), "user.com.apple.provenance", b"\x01").unwrap();
    assert!(compare(records(), &root, &options).unwrap().is_clean());
}

#[test]
fn a_manifest_that_breaks_off_and_a_root_that_is_not_there() {
    let root = tree("errors");
    let broken = format!("{MANIFEST}x inode=not-a-number\n");
    assert!(matches!(
        compare(mtree::records(broken.as_bytes()), &root, &Options::default()),
        Err(AuditError::Manifest(_))
    ));
    let nowhere = root.join("no-such-directory");
    match compare(mtree::records(MANIFEST.as_bytes()), &nowhere, &Options::default()) {
        Err(AuditError::Root(path, _)) => assert_eq!(path, nowhere),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_report_as_json() {
    let root = tree("json");
    fs::remove_file(root.join("lib/sp ace")).unwrap();
    fs::write(root.join(OsStr::from_bytes(b"\xffname")), "").unwrap();
    let json = serde_json::to_value(audit(&root)).unwrap();
    assert_eq!(json["entries"], 11);
    assert_eq!(
        json["missing"][0],
        serde_json::json!({"path": "lib/sp ace", "what": "missing", "expected": "file", "found": ""})
    );
    assert_eq!(json["extra"][0]["path"], "\u{fffd}name");
    assert_eq!(json["extra"][0]["what"], "extra");
}
