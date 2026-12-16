// SPDX-License-Identifier: GPL-2.0-or-later
//! `beringia debug shots-to-png` (was tools/archive/shots_to_png.py and tests/tools/test_shots_to_png.py): BMP series
//! become deduplicated lossless PNGs, a BMP deleted only once its PNG reads back the same; a raw dump is deleted only
//! when its PNG holds its pixels losslessly.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use beringia_shots::legacy::png_write_rgba;
use beringia_shots::migrate::{
    bmp_main, migrate_bmp_dir, migrate_bmp_tree, migrate_raw_dir, migrate_raw_tree, raw_main, verify_bmp_manifest,
    verify_main,
};
use beringia_shots::{png_read, read_frames};

type Px = (u8, u8, u8, u8);

const A: [[Px; 2]; 2] = [
    [(10, 20, 30, 0), (40, 50, 60, 255)],
    [(70, 80, 90, 128), (1, 2, 3, 255)],
];
const B: [[Px; 2]; 2] = [[(5, 6, 7, 255), (8, 9, 10, 0)], [(11, 12, 13, 64), (14, 15, 16, 255)]];

fn rm(p: &Path) -> io::Result<()> {
    fs::remove_file(p)
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("beringia-shots-migrate-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A 32-bpp BI_RGB BMP of `rows` (top-down), bottom-up unless `top_down`.
fn write_bmp(path: &Path, rows: &[[Px; 2]], top_down: bool) {
    let (h, w) = (rows.len() as i32, rows[0].len() as i32);
    let mut body = Vec::new();
    let order: Vec<&[Px; 2]> = if top_down {
        rows.iter().collect()
    } else {
        rows.iter().rev().collect()
    };
    for row in order {
        for &(r, g, b, a) in row {
            body.extend_from_slice(&[b, g, r, a]);
        }
    }
    let mut out = b"BM".to_vec();
    out.extend_from_slice(&(54 + body.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(if top_down { -h } else { h }).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend(body);
    fs::write(path, out).unwrap();
}

fn rgba(rows: &[[Px; 2]]) -> Vec<u8> {
    rows.iter().flatten().flat_map(|&(r, g, b, a)| [r, g, b, a]).collect()
}

/// NAME.raw of B, G, R, A rows and its NAME.geom.
fn write_raw(path: &Path, rows: &[[Px; 2]]) {
    let (h, w) = (rows.len(), rows[0].len());
    fs::write(path.with_extension("geom"), format!("{w} {h} {}\n", w * 4)).unwrap();
    let body: Vec<u8> = rows.iter().flatten().flat_map(|&(r, g, b, a)| [b, g, r, a]).collect();
    fs::write(path, body).unwrap();
}

fn write_png(path: &Path, rows: &[[Px; 2]]) {
    png_write_rgba(path, 2, 2, &rgba(rows)).unwrap();
}

/// An 8-bit RGB PNG (colour type 2), as old fbshot.py wrote.
fn write_rgb_png(path: &Path, rows: &[[Px; 2]]) {
    let mut raw = Vec::new();
    for row in rows {
        for &(r, g, b, _) in row {
            raw.extend_from_slice(&[r, g, b]);
        }
    }
    fs::write(path, beringia_shots::png_raw(2, 2, 2, &raw).unwrap()).unwrap();
}

fn pngs(d: &Path) -> Vec<String> {
    let mut n: Vec<String> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".png"))
        .collect();
    n.sort();
    n
}

#[test]
fn bmp_is_lossless_png_and_bmp_deleted() {
    let t = Tmp::new("lossless");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    let sum = migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!((sum.files, sum.distinct), (1, 1));
    assert!(!t.p("cap-1000.bmp").exists());
    assert_eq!(png_read(&t.p("cap-1000.png")).unwrap(), (2, 2, rgba(&A)));
    let tsv = fs::read_to_string(t.p("frames.tsv")).unwrap();
    assert_eq!(tsv.lines().next().unwrap(), "epoch_ms\tfile\tsha256\twidth\theight");
    assert_eq!(sum.deleted_bytes, 54 + 16);
    assert_eq!(sum.png_bytes, fs::metadata(t.p("cap-1000.png")).unwrap().len());
}

#[test]
fn a_top_down_bmp_reads_the_same() {
    let t = Tmp::new("topdown");
    write_bmp(&t.p("cap-1000.bmp"), &A, true);
    migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(png_read(&t.p("cap-1000.png")).unwrap(), (2, 2, rgba(&A)));
}

#[test]
fn dry_run_writes_nothing() {
    let t = Tmp::new("dry");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    let sum = migrate_bmp_dir(&t.0, false, None, &rm).unwrap();
    assert!(t.p("cap-1000.bmp").exists());
    assert!(!t.p("frames.tsv").exists());
    assert!(!t.p("cap-1000.png").exists());
    assert_eq!(sum.distinct, 1);
    assert!(sum.png_estimate_bytes > 0);
}

#[test]
fn dry_run_duplicate_does_not_require_a_planned_png() {
    let t = Tmp::new("dry-dup");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_bmp(&t.p("cap-1001.bmp"), &A, false);
    let sum = migrate_bmp_dir(&t.0, false, None, &rm).unwrap();
    assert_eq!(sum.failures, Vec::<String>::new());
    assert_eq!(sum.distinct, 1);
}

#[test]
fn adjacent_duplicate_is_prev() {
    let t = Tmp::new("prev");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_bmp(&t.p("cap-1001.bmp"), &A, false);
    migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    let (clock, rows) = read_frames(&t.0).unwrap();
    assert_eq!(clock, "epoch_ms");
    assert_eq!(rows.len(), 2);
    assert!(rows[1].repeat);
    assert_eq!(rows[1].file, "cap-1000.png");
    assert_eq!(pngs(&t.0), ["cap-1000.png"]);
}

#[test]
fn non_adjacent_duplicate_names_the_first_file() {
    let t = Tmp::new("first");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_bmp(&t.p("cap-1001.bmp"), &B, false);
    write_bmp(&t.p("cap-1002.bmp"), &A, false);
    migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    let (_, rows) = read_frames(&t.0).unwrap();
    assert_eq!(rows[2].file, "cap-1000.png");
    assert!(!rows[2].repeat);
    assert_eq!(pngs(&t.0), ["cap-1000.png", "cap-1001.png"]);
}

#[test]
fn existing_frames_tsv_is_resumed() {
    let t = Tmp::new("resume");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    write_bmp(&t.p("cap-1001.bmp"), &B, false);
    migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    let (_, rows) = read_frames(&t.0).unwrap();
    assert_eq!(rows.iter().map(|r| r.time).collect::<Vec<_>>(), [1000, 1001]);
    assert_eq!(rows[1].file, "cap-1001.png");
}

#[test]
fn empty_or_half_frames_tsv_recovered() {
    for (name, text) in [
        ("empty", b"".as_slice()),
        (
            "half",
            b"epoch_ms\tfile\tsha256\twidth\theight\n1000\tcap-1000.png\tdead".as_slice(),
        ),
        ("only-half", b"epoch_ms\tfile".as_slice()),
    ] {
        let t = Tmp::new(name);
        write_bmp(&t.p("cap-1000.bmp"), &A, false);
        fs::write(t.p("frames.tsv"), text).unwrap();
        // a dry run reads the list as it will be, and leaves it as it is
        let sum = migrate_bmp_dir(&t.0, false, None, &rm).unwrap();
        assert_eq!((sum.files, sum.failures.len()), (1, 0), "{name}");
        assert_eq!(fs::read(t.p("frames.tsv")).unwrap(), text, "{name}");
        migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
        assert_eq!(read_frames(&t.0).unwrap().1.len(), 1, "{name}");
    }
}

#[test]
fn bad_bmp_is_kept_and_reported() {
    let t = Tmp::new("bad");
    fs::write(t.p("cap-1000.bmp"), b"nope").unwrap();
    let sum = migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.failures.len(), 1);
    assert!(
        sum.failures[0].ends_with("cap-1000.bmp: not a BMP"),
        "{:?}",
        sum.failures
    );
    assert!(t.p("cap-1000.bmp").exists());
}

#[test]
fn existing_png_with_other_pixels_keeps_the_bmp() {
    let t = Tmp::new("other");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_png(&t.p("cap-1000.png"), &B);
    let sum = migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.failures.len(), 1);
    assert!(
        sum.failures[0].contains("exists with other pixels"),
        "{:?}",
        sum.failures
    );
    assert!(t.p("cap-1000.bmp").exists());
    assert_eq!(png_read(&t.p("cap-1000.png")).unwrap().2, rgba(&B));
}

#[test]
fn mixed_clocks_refused() {
    let t = Tmp::new("clocks");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_bmp(&t.p("present-g2000-x.bmp"), &B, false);
    let e = migrate_bmp_dir(&t.0, true, None, &rm).unwrap_err();
    assert!(e.ends_with(": BMPs on different clocks: epoch_ms, guest_ms"), "{e}");
    assert!(t.p("cap-1000.bmp").exists());
    assert!(t.p("present-g2000-x.bmp").exists());
}

#[test]
fn a_bmp_that_is_not_a_screenshot_name_is_a_failure() {
    let t = Tmp::new("names");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_bmp(&t.p("shot.bmp"), &A, false);
    let sum = migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.failures.len(), 1);
    assert!(
        sum.failures[0].ends_with("shot.bmp: not a screenshot name"),
        "{:?}",
        sum.failures
    );
    assert!(t.p("shot.bmp").exists());
    assert!(!t.p("cap-1000.bmp").exists());
}

#[test]
fn tree_walks_nested_directories() {
    let t = Tmp::new("tree");
    let viewer = t.p("viewer");
    fs::create_dir(&viewer).unwrap();
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    write_bmp(&viewer.join("cap-2000.bmp"), &B, false);
    let sum = migrate_bmp_tree(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.files, 2);
    for p in ["frames.tsv", "viewer/frames.tsv", "cap-1000.png", "viewer/cap-2000.png"] {
        assert!(t.p(p).exists(), "{p}");
    }
}

#[test]
fn frames_tsv_is_lf_only() {
    let t = Tmp::new("lf");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    migrate_bmp_dir(&t.0, true, None, &rm).unwrap();
    assert!(!fs::read(t.p("frames.tsv")).unwrap().contains(&b'\r'));
}

#[test]
fn manifest_round_trip() {
    let t = Tmp::new("manifest");
    write_bmp(&t.p("cap-1000.bmp"), &A, false);
    let manifest = t.p("manifest.tsv");
    migrate_bmp_tree(&t.0, true, Some(&manifest), &rm).unwrap();
    let m = fs::read_to_string(&manifest).unwrap();
    assert!(m.starts_with("cap-1000.bmp\t") && m.ends_with("\t2\t2\n"), "{m:?}");
    assert_eq!(verify_bmp_manifest(&t.0, &manifest).unwrap(), Vec::<String>::new());
    write_png(&t.p("cap-1000.png"), &B);
    let failures = verify_bmp_manifest(&t.0, &manifest).unwrap();
    assert_eq!(failures, ["cap-1000.bmp: cap-1000.png differs"]);
}

#[test]
fn raw_matching_rgba_png_deletes_raw() {
    let t = Tmp::new("raw-match");
    write_raw(&t.p("desktop.raw"), &A);
    write_png(&t.p("desktop.png"), &A);
    let sum = migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!((sum.files, sum.rewritten), (1, 0));
    assert!(!t.p("desktop.raw").exists());
    assert_eq!(png_read(&t.p("desktop.png")).unwrap().2, rgba(&A));
}

#[test]
fn raw_opaque_rewrites_png_with_wrong_alpha() {
    let t = Tmp::new("raw-alpha");
    let rows = [[(1, 2, 3, 255), (4, 5, 6, 255)], [(7, 8, 9, 255), (10, 11, 12, 255)]];
    let bad = [[(1, 2, 3, 7), (4, 5, 6, 7)], [(7, 8, 9, 7), (10, 11, 12, 7)]];
    write_raw(&t.p("desktop.raw"), &rows);
    write_png(&t.p("desktop.png"), &bad);
    let sum = migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.rewritten, 1);
    assert!(!t.p("desktop.raw").exists());
    assert_eq!(png_read(&t.p("desktop.png")).unwrap().2, rgba(&rows));
}

#[test]
fn raw_alpha_not_255_rewrites_rgba_png() {
    let t = Tmp::new("raw-alpha7");
    let rows = [[(1, 2, 3, 7), (4, 5, 6, 7)], [(7, 8, 9, 7), (10, 11, 12, 7)]];
    let opaque = [[(1, 2, 3, 255), (4, 5, 6, 255)], [(7, 8, 9, 255), (10, 11, 12, 255)]];
    write_raw(&t.p("desktop.raw"), &rows);
    write_png(&t.p("desktop.png"), &opaque);
    migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert!(!t.p("desktop.raw").exists());
    assert_eq!(png_read(&t.p("desktop.png")).unwrap().2, rgba(&rows));
}

#[test]
fn raw_without_png_writes_png() {
    let t = Tmp::new("raw-none");
    write_raw(&t.p("desktop.raw"), &A);
    migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert!(!t.p("desktop.raw").exists());
    assert_eq!(png_read(&t.p("desktop.png")).unwrap().2, rgba(&A));
}

#[test]
fn raw_png_rgb_mismatch_keeps_raw() {
    let t = Tmp::new("raw-mismatch");
    write_raw(&t.p("desktop.raw"), &A);
    write_png(&t.p("desktop.png"), &B);
    let sum = migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.failures.len(), 1);
    assert!(
        sum.failures[0].ends_with("desktop.png has different RGB pixels"),
        "{:?}",
        sum.failures
    );
    assert!(t.p("desktop.raw").exists());
}

#[test]
fn bad_geom_keeps_raw() {
    let t = Tmp::new("raw-geom");
    write_raw(&t.p("desktop.raw"), &A);
    fs::write(t.p("desktop.geom"), "2 2 4\n").unwrap();
    let sum = migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.failures.len(), 1);
    assert!(
        sum.failures[0].ends_with("desktop.raw: raw is 16 bytes, geometry wants 8"),
        "{:?}",
        sum.failures
    );
    assert!(t.p("desktop.raw").exists());
    fs::write(t.p("texture.raw"), b"no geom").unwrap();
    let sum = migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.failures.len(), 1);
    assert!(t.p("texture.raw").exists());
    // a geometry that is not three numbers
    fs::write(t.p("desktop.geom"), "2 2\n").unwrap();
    let sum = migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert!(
        sum.failures[0].ends_with("not enough values to unpack (expected 3, got 2)"),
        "{:?}",
        sum.failures
    );
}

#[test]
fn raw_dry_run_writes_nothing() {
    let t = Tmp::new("raw-dry");
    write_raw(&t.p("desktop.raw"), &A);
    write_png(&t.p("desktop.png"), &A);
    let sum = migrate_raw_dir(&t.0, false, None, &rm).unwrap();
    assert!(t.p("desktop.raw").exists());
    assert!(sum.png_bytes > 0);
}

#[test]
fn stop_after_two_io_errors() {
    let t = Tmp::new("raw-io");
    for i in 0..3 {
        write_raw(&t.p(&format!("shot{i}.raw")), &A);
        write_png(&t.p(&format!("shot{i}.png")), &A);
    }
    let failing = |_: &Path| Err(io::Error::other("io"));
    let sum = migrate_raw_dir(&t.0, true, Some(2), &failing).unwrap();
    assert_eq!(sum.files, 2);
    assert_eq!((sum.failures.len(), sum.io_errors), (2, 2));
    assert!(sum.failures[0].ends_with("shot0.raw: io"), "{:?}", sum.failures);
    assert!(t.p("shot2.raw").exists());
}

#[test]
fn tree_walks_nested_raw() {
    let t = Tmp::new("raw-tree");
    let d = t.p("runs/id/e2e");
    fs::create_dir_all(&d).unwrap();
    write_raw(&d.join("desktop.raw"), &A);
    let sum = migrate_raw_tree(&t.0, true, None, &rm).unwrap();
    assert_eq!(sum.files, 1);
    assert!(d.join("desktop.png").exists());
    assert!(!d.join("desktop.raw").exists());
}

#[test]
fn rgb_png_branch_is_exercised() {
    let t = Tmp::new("raw-rgb");
    write_raw(&t.p("desktop.raw"), &A);
    write_rgb_png(&t.p("desktop.png"), &A);
    migrate_raw_dir(&t.0, true, None, &rm).unwrap();
    assert!(!t.p("desktop.raw").exists());
    assert_eq!(png_read(&t.p("desktop.png")).unwrap().2, rgba(&A));
}

#[test]
fn the_commands_print_a_summary_and_exit_1_on_a_failure() {
    let t = Tmp::new("main");
    fs::create_dir_all(t.p("a")).unwrap();
    write_bmp(&t.p("a/cap-1000.bmp"), &A, false);
    fs::write(t.p("a/cap-2000.bmp"), b"nope").unwrap();
    let root = t.p("a").to_string_lossy().into_owned();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        bmp_main(std::slice::from_ref(&root), false, None, &mut out, &mut err),
        1
    );
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.starts_with(&format!(
            "{root}: files=2 bmp_bytes=74 distinct=1 png_bytes=0 png_estimate="
        )),
        "{out}"
    );
    assert!(out.ends_with(" deleted=0 failures=1\n"), "{out}");
    assert_eq!(
        String::from_utf8(err).unwrap(),
        format!("  FAIL {root}/cap-2000.bmp: not a BMP\n")
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        raw_main(std::slice::from_ref(&root), false, None, &mut out, &mut err),
        0
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("{root}: files=0 raw_bytes=0 png_bytes=0 rewritten=0 deleted=0 io_errors=0 failures=0\n")
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(verify_main(&root, "none", &mut out, &mut err), 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "shots-to-png: [Errno 2] No such file or directory: 'none'\n"
    );
}
