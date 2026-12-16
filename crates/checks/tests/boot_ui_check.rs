// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check boot-ui-check`: the cases of tests/tools/test_boot_ui_check.py, then the branches it left out.
//!
//! A capture directory is either today's (lossless PNGs and frames.tsv, a repeated frame a "=prev" line and no file)
//! or one from before them (cap-<epoch-ms>.bmp, 32 bpp, rows bottom-up), which must stay readable until it is
//! migrated. Each case runs on both, from the same pictures: the exit status, the printed timeline and the JSON
//! summary (the frame count included) must be the same.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use beringia_checks::boot_ui_check::main;
use beringia_shots::Shots;
use common::{dir, run};

type Rows = Vec<Vec<(u8, u8, u8)>>;
type Frames = Vec<(u64, Rows, usize, usize)>;

/// rows: top-down rows of (b, g, r); a BMP with rows bottom-up (32 bpp: alpha as the fourth byte).
fn write_bmp(path: &Path, w: usize, h: usize, rows: &Rows, alpha: u8, bpp: usize) {
    let row_bytes = w * bpp / 8;
    let pad = (4 - row_bytes % 4) % 4;
    let mut data = Vec::new();
    for y in (0..h).rev() {
        for &(b, g, r) in &rows[y] {
            data.extend_from_slice(&[b, g, r]);
            if bpp == 32 {
                data.push(alpha);
            }
        }
        data.extend(std::iter::repeat_n(0, pad));
    }
    let mut out = b"BM".to_vec();
    out.extend_from_slice(&((14 + 40 + data.len()) as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(bpp as u16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&data);
    fs::write(path, out).unwrap();
}

fn bgra(rows: &Rows, alpha: u8) -> Vec<u8> {
    rows.iter().flatten().flat_map(|&(b, g, r)| [b, g, r, alpha]).collect()
}

fn fill(w: usize, h: usize, c: (u8, u8, u8)) -> Rows {
    vec![vec![c; w]; h]
}

fn rect(rows: &mut Rows, x: (usize, usize), y: (usize, usize), c: (u8, u8, u8)) {
    for row in &mut rows[y.0..y.1] {
        for p in &mut row[x.0..x.1] {
            *p = c;
        }
    }
}

fn at(n: usize, f: f64) -> usize {
    (n as f64 * f) as usize
}

/// The light-grey Apple-logo boot screen with a progress bar.
fn gray_frame(w: usize, h: usize) -> Rows {
    let mut rows = fill(w, h, (212, 212, 212));
    rect(
        &mut rows,
        (at(w, 0.45), at(w, 0.55)),
        (at(h, 0.45), at(h, 0.55)),
        (90, 90, 90),
    );
    let y0 = at(h, 0.89);
    rect(&mut rows, (at(w, 0.2), at(w, 0.8)), (y0, y0 + 1), (190, 190, 190));
    rect(
        &mut rows,
        (at(w, 0.2), at(w, 0.2) + (w / 60).max(2)),
        (y0, y0 + 1),
        (60, 60, 60),
    );
    rows
}

/// Dark desktop with a red test window (content well above 3%).
fn desktop_frame(w: usize, h: usize) -> Rows {
    let mut rows = fill(w, h, (40, 40, 40));
    rect(
        &mut rows,
        (at(w, 0.3), at(w, 0.7)),
        (at(h, 0.25), at(h, 0.7)),
        (30, 30, 210),
    );
    rows
}

/// A dark-mode desktop (mean < 80) with a Dock: a bar-shaped dark run in the progress-bar band, plus a bright window
/// over the band's middle. Content is still above 3%, so it is a desktop, not the dark boot screen.
fn dock_desktop_frame(w: usize, h: usize) -> Rows {
    let mut rows = fill(w, h, (44, 44, 44));
    rect(
        &mut rows,
        (at(w, 0.06), at(w, 0.94)),
        (at(h, 0.88), at(h, 0.95)),
        (10, 10, 10),
    );
    rect(&mut rows, (at(w, 0.44), at(w, 0.56)), (at(h, 0.60), h), (210, 210, 210));
    rows
}

/// The early dark progress screen: mean < 80, no bright content, a thin bar (fill 2 px).
fn dark_boot_frame(w: usize, h: usize) -> Rows {
    let mut rows = fill(w, h, (48, 48, 48));
    let y0 = at(h, 0.88);
    rect(&mut rows, (at(w, 0.45), at(w, 0.45) + 2), (y0, y0 + 2), (16, 16, 16));
    rows
}

/// The grey Apple screen fading in: dark with a large light-grey region; boot UI, not a desktop.
fn partial_gray_frame(w: usize, h: usize) -> Rows {
    let mut rows = fill(w, h, (10, 10, 10));
    rect(
        &mut rows,
        (at(w, 0.3), at(w, 0.8)),
        (at(h, 0.3), at(h, 0.8)),
        (212, 212, 212),
    );
    rows
}

fn blank_frame(w: usize, h: usize) -> Rows {
    fill(w, h, (0, 0, 0))
}

const W: usize = 160;
const H: usize = 100;

fn series(n: usize, t0: u64, f: fn(usize, usize) -> Rows) -> Frames {
    (0..n).map(|i| (t0 + i as u64 * 1000, f(W, H), W, H)).collect()
}

fn bmp_dir_with(frames: &Frames, alpha: u8, bpp: usize) -> PathBuf {
    let d = dir("bootui-bmp");
    for (ms, rows, w, h) in frames {
        write_bmp(&d.join(format!("cap-{ms}.bmp")), *w, *h, rows, alpha, bpp);
    }
    d
}

fn bmp_dir(frames: &Frames) -> PathBuf {
    bmp_dir_with(frames, 0, 32)
}

/// The frames as boot-visual and the window write them now: cap-<ms>.png and frames.tsv, a frame equal to the one
/// before a =prev line.
fn png_dir_into(d: &Path, frames: &[(u64, Rows, usize, usize)], alpha: u8) {
    let mut s = Shots::open(d, "epoch_ms").unwrap();
    for (ms, rows, w, h) in frames {
        s.frame(
            *ms,
            &format!("cap-{ms}.png"),
            &bgra(rows, alpha),
            *w as u32,
            *h as u32,
            *w as u32 * 4,
        )
        .unwrap();
    }
}

fn png_dir_with(frames: &Frames, alpha: u8) -> PathBuf {
    let d = dir("bootui-png");
    png_dir_into(&d, frames, alpha);
    d
}

fn png_dir(frames: &Frames) -> PathBuf {
    png_dir_with(frames, 255)
}

type Result3 = (i32, String, String);

/// (result, the JSON summary without its dir)
fn run_json(d: &Path, extra: &[&str]) -> (Result3, Option<serde_json::Value>) {
    let out = dir("bootui-json").join("s.json");
    let mut args = vec![d.to_str().unwrap(), "--json", out.to_str().unwrap()];
    args.extend_from_slice(extra);
    let r = run(main, &args);
    let summary = fs::read_to_string(&out).ok().map(|t| {
        let mut v: serde_json::Value = serde_json::from_str(&t).unwrap();
        v.as_object_mut().unwrap().remove("dir");
        v
    });
    (r, summary)
}

/// The checker on two directories with the same pictures: the same exit status, timeline and summary. The result on
/// the second.
fn same(da: &Path, db: &Path, extra: &[&str]) -> (Result3, Option<serde_json::Value>) {
    let (ra, sa) = run_json(da, extra);
    let (rb, sb) = run_json(db, extra);
    assert_eq!((ra.0, &ra.1, &sa), (rb.0, &rb.1, &sb), "{da:?}: {ra:?}\n{db:?}: {rb:?}");
    (rb, sb)
}

/// The checker on frames as an old BMP directory and as PNGs with frames.tsv.
fn check(frames: &Frames, extra: &[&str]) -> Result3 {
    same(&bmp_dir(frames), &png_dir(frames), extra).0
}

fn cat(parts: Vec<Frames>) -> Frames {
    parts.into_iter().flatten().collect()
}

#[test]
fn dark_desktop_with_dock_is_desktop() {
    let r = check(
        &cat(vec![series(2, 1000, gray_frame), series(5, 3000, dock_desktop_frame)]),
        &[],
    );
    assert_eq!(r.0, 0, "{r:?}");
    assert!(r.1.contains("PASS"));
}

#[test]
fn dark_progress_screen_is_boot() {
    let r = check(
        &cat(vec![series(3, 1000, dark_boot_frame), series(5, 4000, desktop_frame)]),
        &[],
    );
    assert_eq!(r.0, 0, "{r:?}");
    assert!(r.1.contains("PASS"));
}

#[test]
fn pass_boot_then_desktop() {
    let r = check(
        &cat(vec![series(3, 1000, gray_frame), series(10, 4000, desktop_frame)]),
        &[],
    );
    assert_eq!(r.0, 0, "{r:?}");
    assert_eq!(
        r.1,
        "T    +0.0 s boot     (mean 210.4 bootgray 0.99 content 0.987 fill   0)
T    +3.0 s desktop  (mean  47.7 bootgray 0.00 content 0.180 fill   0)
PASS: boot UI from T+0.0 s, desktop at T+3.0 s, longest blank 0.0 s
"
    );
}

#[test]
fn fail_black_gap() {
    let r = check(
        &cat(vec![
            series(3, 1000, gray_frame),
            series(20, 4000, blank_frame),
            series(5, 24000, desktop_frame),
        ]),
        &[],
    );
    assert_eq!(r.0, 1, "{r:?}");
    assert!(r.1.to_lowercase().contains("blank"));
    assert!(
        r.1.ends_with("FAIL: a blank run of 20.0 s ends at T+22.0 s (max 5.0 s): the viewer showed nothing\n"),
        "{}",
        r.1
    );
}

#[test]
fn pass_short_gap() {
    let r = check(
        &cat(vec![
            series(3, 1000, gray_frame),
            series(3, 4000, blank_frame),
            series(5, 7000, desktop_frame),
        ]),
        &[],
    );
    assert_eq!(r.0, 0, "{r:?}");
}

#[test]
fn fail_six_second_gap() {
    let r = check(
        &cat(vec![
            series(3, 1000, gray_frame),
            series(6, 4000, blank_frame),
            series(5, 10000, desktop_frame),
        ]),
        &[],
    );
    assert_eq!(r.0, 1, "{r:?}");
}

#[test]
fn missing_desktop() {
    let r = check(
        &cat(vec![series(3, 1000, gray_frame), series(30, 4000, blank_frame)]),
        &[],
    );
    assert_eq!(r.0, 1, "{r:?}");
    assert!(r.1.to_lowercase().contains("desktop"));
}

#[test]
fn another_geometry() {
    let mut frames: Frames = (0..2)
        .map(|i| (1000 + i * 1000, gray_frame(800, 600), 800, 600))
        .collect();
    frames.extend((0..5).map(|i| (3000 + i * 1000, desktop_frame(800, 600), 800, 600)));
    assert_eq!(check(&frames, &[]).0, 0);
}

#[test]
fn no_boot_frame() {
    let r = check(&series(5, 1000, desktop_frame), &[]);
    assert_eq!(r.0, 2, "{r:?}");
}

#[test]
fn boot_window_pass() {
    let r = check(&series(31, 1000, gray_frame), &["--boot-window", "30"]);
    assert_eq!(r.0, 0, "{r:?}");
    assert!(r
        .1
        .ends_with("PASS: no blank frame from T+0.0 s through T30.0 s (window 30.0 s)\n"));
}

#[test]
fn boot_window_tolerates_the_grey_fading_in() {
    let frames = cat(vec![
        series(5, 1000, gray_frame),
        series(1, 6000, partial_gray_frame),
        series(25, 7000, gray_frame),
    ]);
    assert_eq!(check(&frames, &["--boot-window", "30"]).0, 0);
}

#[test]
fn boot_window_fails_when_the_ui_goes_blank() {
    let r = check(
        &cat(vec![series(10, 1000, gray_frame), series(21, 11000, blank_frame)]),
        &["--boot-window", "30"],
    );
    assert_eq!(r.0, 1, "{r:?}");
    assert!(r.1.contains("boot window"));
    assert!(r.1.contains(
        "FAIL: a blank frame at T+10.0 s inside the 30.0 s boot window (mean   0.0 bootgray 0.00 content 0.000 fill   0)"
    ), "{}", r.1);
}

#[test]
fn boot_window_needs_the_capture_to_reach_it() {
    let r = check(&series(10, 1000, gray_frame), &["--boot-window", "30"]);
    assert_eq!(r.0, 1, "{r:?}");
    assert!(r
        .1
        .ends_with("FAIL: the capture ends at T+9.0 s, before the 30.0 s boot window ends\n"));
}

#[test]
fn png_directory_counts_repeats_as_frames() {
    // 3 grey frames and 10 desktop frames are 2 files and 11 =prev lines; the oracle still sees 13 frames
    let d = png_dir(&cat(vec![series(3, 1000, gray_frame), series(10, 4000, desktop_frame)]));
    let mut pngs: Vec<String> = fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".png"))
        .collect();
    pngs.sort();
    assert_eq!(pngs, ["cap-1000.png", "cap-4000.png"]);
    let (r, summary) = run_json(&d, &[]);
    assert_eq!(r.0, 0, "{r:?}");
    let s = summary.unwrap();
    assert_eq!(
        (s["frames"].as_i64(), s["first_desktop_ms"].as_i64()),
        (Some(13), Some(4000)),
        "{s}"
    );
}

#[test]
fn a_line_may_name_an_earlier_png() {
    // ruling AD-3: a migrated directory keeps each picture once, and a line names whichever earlier PNG has it
    let (g, k, dk) = (gray_frame(W, H), blank_frame(W, H), desktop_frame(W, H));
    let seq: Vec<(u64, &Rows)> = vec![
        (1000, &g),
        (2000, &k),
        (3000, &g),
        (4000, &k),
        (5000, &k),
        (6000, &dk),
        (7000, &g),
        (8000, &dk),
    ];
    let frames: Frames = seq.iter().map(|(ms, r)| (*ms, (*r).clone(), W, H)).collect();
    let d = dir("bootui-ad3");
    let mut first: Vec<(String, String)> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for (ms, rows) in &seq {
        let px = bgra(rows, 255);
        let sha: String = beringia_shots::pixel_sha256(&px, W as u32, H as u32, W as u32 * 4)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let named = first.iter().find(|(s, _)| *s == sha).map(|(_, n)| n.clone());
        match named {
            None => {
                let name = format!("cap-{ms}.png");
                beringia_shots::png_write(&d.join(&name), &px, W as u32, H as u32, W as u32 * 4).unwrap();
                lines.push(format!("{ms}\t{name}\t{sha}\t{W}\t{H}"));
                first.push((sha, name));
            }
            Some(name) if lines.last().unwrap().split('\t').nth(2) == Some(sha.as_str()) => {
                let _ = name;
                lines.push(format!("{ms}\t=prev\t{sha}\t{W}\t{H}"));
            }
            Some(name) => lines.push(format!("{ms}\t{name}\t{sha}\t{W}\t{H}")),
        }
    }
    fs::write(
        d.join("frames.tsv"),
        format!("epoch_ms\tfile\tsha256\twidth\theight\n{}\n", lines.join("\n")),
    )
    .unwrap();
    assert_eq!(
        fs::read_dir(&d)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "png"))
            .count(),
        3
    );
    let (r, _) = same(&bmp_dir(&frames), &d, &[]);
    assert_eq!(r.0, 0, "{r:?}");
}

#[test]
fn a_migration_not_finished_reads_as_the_whole() {
    // frames.tsv for the frames converted so far, BMPs for the rest (and one converted but not yet deleted): the same
    // as the BMP directory
    let frames = cat(vec![
        series(3, 1000, gray_frame),
        series(6, 4000, blank_frame),
        series(5, 10000, desktop_frame),
    ]);
    let d = png_dir(&frames[..7].to_vec());
    for (ms, rows, w, h) in &frames[6..] {
        write_bmp(&d.join(format!("cap-{ms}.bmp")), *w, *h, rows, 0, 32);
    }
    let (r, _) = same(&bmp_dir(&frames), &d, &[]);
    assert_eq!(r.0, 1, "{r:?}");
}

#[test]
fn alpha_is_not_looked_at() {
    // the viewer's dump wrote alpha 0, gpud 255, GDI+ anything at the scaled edges; the classes depend on colour alone
    let frames = cat(vec![
        series(3, 1000, gray_frame),
        series(3, 4000, blank_frame),
        series(5, 7000, desktop_frame),
    ]);
    let (r, _) = same(&bmp_dir_with(&frames, 0, 32), &png_dir_with(&frames, 0), &[]);
    assert_eq!(r.0, 0, "{r:?}");
    same(&bmp_dir_with(&frames, 200, 32), &png_dir_with(&frames, 255), &[]);
}

#[test]
fn bmp_directory_of_24_bpp_still_reads() {
    // 483 bytes a row: padded
    let mut frames: Frames = (0..3)
        .map(|i| (1000 + i * 1000, gray_frame(161, 100), 161, 100))
        .collect();
    frames.extend((0..5).map(|i| (4000 + i * 1000, desktop_frame(161, 100), 161, 100)));
    let (r, _) = same(&bmp_dir_with(&frames, 0, 24), &png_dir(&frames), &[]);
    assert_eq!(r.0, 0, "{r:?}");
}

#[test]
fn no_frames_or_a_broken_list_is_an_input_error() {
    let d = dir("bootui-empty");
    let r = run(main, &[d.to_str().unwrap()]);
    assert_eq!(r.0, 2, "{r:?}");
    assert_eq!(
        r.2,
        format!(
            "boot-ui-check: no frames in {} (frames.tsv, or cap-*.bmp from before the PNGs)\n",
            d.display()
        )
    );
    fs::write(
        d.join("frames.tsv"),
        format!(
            "epoch_ms\tfile\tsha256\twidth\theight\n1000\t=prev\t{}\t1\t1\n",
            "0".repeat(64)
        ),
    )
    .unwrap();
    let r = run(main, &[d.to_str().unwrap()]);
    assert!(r.0 == 2 && r.2.contains("frames.tsv"), "{r:?}");
    let d = png_dir(&vec![(1000, gray_frame(8, 8), 8, 8)]);
    fs::remove_file(d.join("cap-1000.png")).unwrap();
    let r = run(main, &[d.to_str().unwrap()]);
    assert!(r.0 == 2 && r.2.contains("cap-1000.png"), "{r:?}");
    let p = d.join("cap-1000.png");
    assert_eq!(
        r.2,
        format!(
            "boot-ui-check: {}: [Errno 2] No such file or directory: '{}'\n",
            p.display(),
            p.display()
        )
    );
}

// ---- the branches the Python test left out ----

#[test]
fn input_errors_in_pythons_words() {
    let nowhere = dir("bootui-gone").join("nowhere");
    let r = run(main, &[nowhere.to_str().unwrap()]);
    assert_eq!(
        r,
        (
            2,
            String::new(),
            format!(
                "boot-ui-check: {}: [Errno 2] No such file or directory: '{}'\n",
                nowhere.display(),
                nowhere.display()
            )
        )
    );
    let d = dir("bootui-bmp-bad");
    fs::write(d.join("cap-1000.bmp"), b"BMxxxxx").unwrap();
    let r = run(main, &[d.to_str().unwrap()]);
    assert_eq!(r.0, 2);
    assert!(r.2.ends_with(
        ": truncated BMP header: unpack_from requires a buffer of at least 14 bytes for unpacking 4 bytes at offset 10 \
         (actual buffer size is 7)\n"
    ), "{}", r.2);
    let r = run(main, &[d.to_str().unwrap(), "--gap-max", "x"]);
    assert_eq!(r.0, 2);
    assert!(
        r.2.ends_with("error: argument --gap-max: invalid float value: 'x'\n"),
        "{}",
        r.2
    );
}

#[test]
fn boot_window_edge_values() {
    let frames = cat(vec![series(3, 1000, gray_frame), series(3, 4000, desktop_frame)]);
    let d = png_dir(&frames);
    let ds = d.to_str().unwrap();
    // 0 is no window: the normal check
    assert!(run(main, &[ds, "--boot-window", "0"])
        .1
        .contains("PASS: boot UI from T+0.0 s"));
    // a window that is not a number of seconds stops after the timeline
    let r = run(main, &[ds, "--boot-window", "nan"]);
    assert_eq!(
        (r.0, r.2.as_str()),
        (1, "boot-ui-check: cannot convert float NaN to integer\n")
    );
    assert!(r.1.starts_with("T    +0.0 s boot"));
    let r = run(main, &[ds, "--boot-window", "inf"]);
    assert_eq!(
        (r.0, r.2.as_str()),
        (1, "boot-ui-check: cannot convert float infinity to integer\n")
    );
    // a negative window ends before the first boot frame: nothing in it
    assert_eq!(run(main, &[ds, "--boot-window", "-5"]).0, 0);
    // a negative gap limit with no blank frame: the Python's TypeError
    let r = run(main, &[ds, "--gap-max", "-1"]);
    assert_eq!(
        (r.0, r.2.as_str()),
        (
            1,
            "boot-ui-check: unsupported operand type(s) for -: 'NoneType' and 'int'\n"
        )
    );
}

#[test]
fn the_summary_file() {
    let frames = cat(vec![
        series(3, 1000, gray_frame),
        series(2, 4000, blank_frame),
        series(2, 6000, desktop_frame),
    ]);
    let d = png_dir(&frames);
    let out = dir("bootui-sum").join("s.json");
    let r = run(
        main,
        &[d.to_str().unwrap(), "--json", out.to_str().unwrap(), "--gap-max", "1.5"],
    );
    assert_eq!(r.0, 1, "{r:?}");
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        format!(
            "{{\n  \"dir\": \"{}\",\n  \"frames\": 7,\n  \"first_boot_ms\": 1000,\n  \"first_desktop_ms\": 6000,\n  \
             \"gap_max_s\": 1.5,\n  \"boot_window_s\": null,\n  \"longest_blank_s\": 2.0,\n  \"verdict\": \"fail\"\n}}",
            d.display()
        )
    );
    // an empty OUT writes nothing; OUT in a missing directory stops with Python's error
    assert_eq!(run(main, &[d.to_str().unwrap(), "--json", ""]).0, 0);
    let bad = d.join("no").join("s.json");
    let r = run(main, &[d.to_str().unwrap(), "--json", bad.to_str().unwrap()]);
    assert_eq!(r.0, 1);
    assert_eq!(
        r.2,
        format!(
            "boot-ui-check: [Errno 2] No such file or directory: '{}'\n",
            bad.display()
        )
    );
}

#[test]
fn frames_before_the_boot_and_other_frames() {
    let other = |w, h| fill(w, h, (100, 150, 170));
    let frames = cat(vec![
        series(2, 1000, blank_frame),
        series(2, 3000, gray_frame),
        series(1, 5000, other),
        series(2, 6000, blank_frame),
        series(2, 8000, desktop_frame),
    ]);
    let r = check(&frames, &[]);
    assert_eq!(r.0, 0, "{r:?}");
    assert_eq!(
        r.1.lines().map(|l| &l[..20]).collect::<Vec<_>>(),
        [
            "T    -2.0 s blank   ",
            "T    +0.0 s boot    ",
            "T    +2.0 s other   ",
            "T    +3.0 s blank   ",
            "T    +5.0 s desktop ",
            "PASS: boot UI from T"
        ]
    );
}

#[test]
fn a_blank_run_of_exactly_the_limit_passes() {
    let r = check(
        &cat(vec![
            series(3, 1000, gray_frame),
            series(5, 4000, blank_frame),
            series(3, 9000, desktop_frame),
        ]),
        &[],
    );
    assert_eq!(r.0, 0, "{r:?}");
    assert!(
        r.1.ends_with("PASS: boot UI from T+0.0 s, desktop at T+8.0 s, longest blank 5.0 s\n"),
        "{}",
        r.1
    );
}
