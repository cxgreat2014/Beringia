// SPDX-License-Identifier: GPL-2.0-only
//! The system disk's file operations (virtdisk.dll, no administrator): create sparse or fixed, information, grow,
//! a differencing child (a snapshot), merge it back, compact. Run on Windows on temporary files.
#![cfg(windows)]
use std::path::PathBuf;

use beringia_app::vhdx::{self, Kind};

const MIB: u64 = 1 << 20;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-vhdx-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn len(p: &PathBuf) -> u64 {
    std::fs::metadata(p).unwrap().len()
}

#[test]
fn a_sparse_disk_is_small_and_grows() {
    let p = tmp("sparse.vhdx");
    vhdx::create(&p, 256 * MIB, Kind::Dynamic, &mut |_, _| {}).unwrap();
    let i = vhdx::info(&p).unwrap();
    assert_eq!((i.kind, i.virtual_size), (Kind::Dynamic, 256 * MIB));
    assert!(len(&p) < 16 * MIB, "sparse: {} bytes", len(&p));
    vhdx::resize(&p, 512 * MIB).unwrap();
    assert_eq!(vhdx::info(&p).unwrap().virtual_size, 512 * MIB);
    std::fs::remove_file(&p).unwrap();
}

#[test]
fn a_fixed_disk_takes_its_size_with_progress() {
    let p = tmp("fixed.vhdx");
    let mut seen = Vec::new();
    vhdx::create(&p, 64 * MIB, Kind::Fixed, &mut |done, total| seen.push((done, total))).unwrap();
    assert_eq!(vhdx::info(&p).unwrap().kind, Kind::Fixed);
    assert!(len(&p) >= 64 * MIB, "fixed: {} bytes", len(&p));
    if let Some(&(done, total)) = seen.last() {
        assert!(done <= total);
    }
    std::fs::remove_file(&p).unwrap();
}

#[test]
fn a_snapshot_child_merges_back_and_the_parent_compacts() {
    let (parent, child) = (tmp("parent.vhdx"), tmp("child.vhdx"));
    vhdx::create(&parent, 128 * MIB, Kind::Dynamic, &mut |_, _| {}).unwrap();
    vhdx::create_child(&child, &parent).unwrap();
    let i = vhdx::info(&child).unwrap();
    assert_eq!((i.kind, i.virtual_size), (Kind::Differencing, 128 * MIB));
    vhdx::merge_into_parent(&child).unwrap();
    vhdx::compact(&parent, &mut |_, _| {}).unwrap();
    std::fs::remove_file(&child).unwrap();
    std::fs::remove_file(&parent).unwrap();
}

#[test]
fn errors_name_the_file() {
    let p = tmp("missing.vhdx");
    let e = vhdx::info(&p).unwrap_err();
    assert!(e.contains("missing.vhdx"), "{e}");
}
