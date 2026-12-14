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

/// G3.3: a chain of snapshots on real files — taken, the middle one deleted (merged, the leaf re-linked), restored, the
/// newest deleted; every file left opens, and the leaf is still the disk's size.
#[test]
fn a_snapshot_chain() {
    use beringia_app::snapshots::{run, Chain};
    let d = tmp("chain");
    std::fs::create_dir_all(&d).unwrap();
    let base = d.join("我的 Mac.vhdx");
    vhdx::create(&base, 128 * MIB, Kind::Dynamic, &mut |_, _| {}).unwrap();
    let mut ch = Chain::new(&base.to_string_lossy());
    for (id, kind) in [
        ("20261214-090000", "daily"),
        ("20261214-100000", "manual"),
        ("20261214-110000", "update"),
    ] {
        run(&ch.take(id, kind)).unwrap();
    }
    let opens = |ch: &Chain| {
        for f in &ch.files {
            let i = vhdx::info(std::path::Path::new(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(i.virtual_size, 128 * MIB);
        }
        assert_eq!(
            vhdx::info(std::path::Path::new(ch.top())).unwrap().kind,
            if ch.files.len() > 1 {
                Kind::Differencing
            } else {
                Kind::Dynamic
            }
        );
    };
    opens(&ch);
    // the middle snapshot: F2 merged into F1 from the leaf; the leaf F3 now hangs from F1
    run(&ch.delete(1)).unwrap();
    assert_eq!(ch.files.len(), 3);
    opens(&ch);
    // back to the first snapshot
    run(&ch.restore(0, "20261214-120000")).unwrap();
    assert_eq!(ch.files.len(), 2);
    opens(&ch);
    // the newest (and only) snapshot deleted: the leaf merged into F0, which macOS writes again
    run(&ch.delete(0)).unwrap();
    assert_eq!(ch.files, vec![base.to_string_lossy().to_string()]);
    opens(&ch);
    let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left.len(), 1, "only the user's disk is left: {left:?}");
    std::fs::remove_dir_all(&d).unwrap();
}

/// G3.3: the disk and its snapshots moved to another folder, renamed (one volume) or copied (another volume, here
/// forced): the leaf still finds its parents.
#[test]
fn a_chain_moves() {
    use beringia_app::snapshots::{run, Chain};
    for copy in [false, true] {
        let a = tmp(if copy { "move-a-copy" } else { "move-a" });
        let b = tmp(if copy { "move-b-copy" } else { "move-b" });
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let base = a.join("我的 Mac.vhdx");
        vhdx::create(&base, 64 * MIB, Kind::Dynamic, &mut |_, _| {}).unwrap();
        let mut ch = Chain::new(&base.to_string_lossy());
        run(&ch.take("20261214-090000", "daily")).unwrap();
        run(&ch.take("20261214-100000", "manual")).unwrap();
        let files: Vec<PathBuf> = ch.files.iter().map(PathBuf::from).collect();
        let mut seen = 0u64;
        if copy {
            let dest: Vec<PathBuf> = files.iter().map(|f| b.join(f.file_name().unwrap())).collect();
            beringia_app::disk::copy_then_remove(&files, &dest, &mut |d, _| seen = seen.max(d)).unwrap();
            assert!(seen > 0, "progress");
        } else {
            beringia_app::disk::move_files(&files, &b, &mut |_, _| {}).unwrap();
        }
        let m = ch.moved_to(&b.to_string_lossy());
        for f in &m.files {
            assert_eq!(
                vhdx::info(std::path::Path::new(f)).unwrap().virtual_size,
                64 * MIB,
                "{f}"
            );
        }
        assert_eq!(std::fs::read_dir(&a).unwrap().count(), 0, "nothing left behind");
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }
}
