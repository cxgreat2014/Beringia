// SPDX-License-Identifier: GPL-2.0-only
//! Catalog fields written in an unmounted container (was tests/tools/test_apfs_inode_flags.py and
//! test_firmlinks_payload.py): on a container mkapfs makes, when tools/disk/build-apfsprogs.sh has built it.
#![cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::Command;

use beringia_image::apfs_write::{
    dirs_internal_flags, firmlink_paths, fix_private_dir_mode, inode_fields, inode_flags_from, inode_mode,
    parse_flag_list, xattr_flags,
};

/// Where tools/disk/build-apfsprogs.sh puts mkapfs and apfsck: BERINGIA_APFSPROGS as `beringia image build` reads it
/// (the environment, local.env, the configuration; else $BERINGIA_WORK/deps/apfsprogs).
fn apfsprogs() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    beringia_core::Env::load(&root)
        .expect("the configuration (local.env, ~/.config/beringia/config.toml)")
        .path("BERINGIA_APFSPROGS")
        .expect("BERINGIA_APFSPROGS")
}

/// A fresh container, or None without mkapfs: sparse, 2 GiB (APFS gives a container one volume per 512 MiB, and
/// apfsck refuses more: "bad maximum volume number").
fn container(name: &str, volumes: &[&str]) -> Option<PathBuf> {
    let mkapfs = apfsprogs().join("mkapfs/mkapfs");
    if !mkapfs.is_file() {
        eprintln!("skipped: no {} (tools/disk/build-apfsprogs.sh)", mkapfs.display());
        return None;
    }
    let p = std::env::temp_dir().join(format!("beringia-apfsw-{}-{name}", std::process::id()));
    std::fs::File::create(&p).unwrap().set_len(2 << 30).unwrap();
    let mut cmd = Command::new(&mkapfs);
    for v in volumes {
        cmd.args(["-V", v]);
    }
    let out = cmd.arg(&p).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(p)
}

fn apfsck_passes(p: &Path) {
    let apfsck = apfsprogs().join("apfsck/apfsck");
    if apfsck.is_file() {
        let o = Command::new(&apfsck).arg(p).output().unwrap();
        assert!(
            o.status.success(),
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    }
}

#[test]
fn each_inode_gets_its_own_flags_in_one_pass() {
    let Some(img) = container("from", &[]) else { return };
    let want = parse_flag_list("2 0x00080000\n3 0x00100000\n").unwrap();
    let said = inode_flags_from(&img, 0, &want).unwrap();
    assert!(said.starts_with("volume 0: bsd_flags set on 2 of 2 inodes"), "{said}");
    assert_eq!(inode_fields(&img, 0, 2).unwrap().unwrap().0, 0x80000);
    assert_eq!(inode_fields(&img, 0, 3).unwrap().unwrap().0, 0x100000);
    apfsck_passes(&img);
    let _ = std::fs::remove_file(&img);
}

#[test]
fn an_inode_not_in_the_volume_is_an_error_and_nothing_is_written() {
    let Some(img) = container("missing", &[]) else { return };
    let before = std::fs::read(&img).unwrap();
    let want = parse_flag_list("2 0x00080000\n999999 0x1\n").unwrap();
    let err = inode_flags_from(&img, 0, &want).unwrap_err();
    assert!(err.contains("999999") && err.contains("nothing written"), "{err}");
    assert!(std::fs::read(&img).unwrap() == before, "the image changed");
    let _ = std::fs::remove_file(&img);
}

#[test]
fn every_directory_gets_no_rsrc_fork_once() {
    let Some(img) = container(
        "dirs",
        &["S:system:group", "S - Data:data:group", "Preboot:preboot", "VM:vm"],
    ) else {
        return;
    };
    let said = dirs_internal_flags(&img, 0, 0x8000).unwrap();
    // mkapfs leaves it off the root and private directories
    assert!(said.starts_with("volume 0: internal_flags 0x8000 set on "), "{said}");
    assert!(!said.contains("set on 0 of"), "{said}");
    assert!(inode_fields(&img, 0, 2).unwrap().unwrap().1 & 0x8000 != 0);
    assert!(
        dirs_internal_flags(&img, 0, 0x8000).unwrap().contains("set on 0 of"),
        "a second pass finds nothing"
    );
    for v in 1..4 {
        dirs_internal_flags(&img, v, 0x8000).unwrap();
    }
    assert!(dirs_internal_flags(&img, 4, 0x8000)
        .unwrap_err()
        .contains("no volume 4"));
    assert_eq!(
        xattr_flags(&img, 0, "com.apple.fs.firmlink", 0x4).unwrap(),
        "volume 0: com.apple.fs.firmlink flags 0x4 set on 0 of 0 records"
    );
    assert_eq!(
        beringia_image::apfs_write::clear_xattr_flags(&img, 0, "com.apple.fs.firmlink", 0x4).unwrap(),
        "volume 0: com.apple.fs.firmlink flags 0x4 cleared on 0 of 0 records"
    );
    assert_eq!(inode_mode(&img, 0, 3).unwrap(), Some(0o40755));
    let fixed = fix_private_dir_mode(&img, 0).unwrap();
    assert!(fixed.contains("0o40755 -> 0o40644"), "{fixed}");
    assert_eq!(inode_mode(&img, 0, 3).unwrap(), Some(0o40644));
    assert!(
        fix_private_dir_mode(&img, 0).unwrap().contains("unchanged"),
        "second pass is idempotent"
    );
    // Unsealed volume returns Ok(None) without modifying superblock.
    assert_eq!(
        beringia_image::apfs_write::ensure_sealed_root_snapshot_xid(&img, 0).unwrap(),
        None
    );
    apfsck_passes(&img);
    let _ = std::fs::remove_file(&img);
}

#[test]
fn a_flag_list_is_inode_and_flags_decimal_or_hex() {
    let w = parse_flag_list("12 0x10\n12 0x80000\n0x20 7\n\n").unwrap();
    assert_eq!(w.get(&12), Some(&0x80010));
    assert_eq!(w.get(&0x20), Some(&7));
    assert!(parse_flag_list("12\n").is_err());
    assert!(parse_flag_list("12 0x100000000\n").is_err());
}

fn entry(path: &str) -> Vec<u8> {
    let mut e = b"YAA1\x20\x00TYP1D".to_vec();
    e.extend_from_slice(b"PATP");
    e.extend_from_slice(&(path.len() as u16).to_le_bytes());
    e.extend_from_slice(path.as_bytes());
    e.extend_from_slice(b"UID1\x00GID1\x00MOD2\xed\x01");
    e
}

#[test]
fn each_firmlink_entrys_path_with_a_leading_slash() {
    let data = [
        entry("Applications"),
        entry("System/Library/Caches"),
        entry("usr/share/snmp"),
    ]
    .concat();
    assert_eq!(
        firmlink_paths(&data),
        ["/Applications", "/System/Library/Caches", "/usr/share/snmp"]
    );
    assert!(firmlink_paths(b"YAA1 no paths here").is_empty());
    assert!(firmlink_paths(b"PATP\x10").is_empty(), "a cut entry is no path");
}
