// SPDX-License-Identifier: GPL-2.0-only
//! The boot UI continuity oracle over a boot's window capture (`beringia check boot-ui-check DIR [--gap-max S]
//! [--boot-window S] [--json OUT]`; was tests/gpu/boot_ui_check.py, with the same arguments, output and exit status).
//!
//! DIR is a capture directory of beringia debug boot-visual: the desktop window's client area, one frame per second
//! (or another interval), as lossless PNGs and frames.tsv (crates/shots: a frame with the pixels of the one before is
//! its line alone, "=prev"; a line may name any earlier PNG). The window's own dump (DIR/window; DIR/viewer in a
//! capture of the WSLg viewer) and beringia-gpud's present dump are in the same format and read the same way. A
//! directory from before the PNGs (cap-<epoch-ms>.bmp) is read as it is, and so are the BMPs a migration has not
//! converted yet (tools/debug/shots.py's series(), here crates/perf's).
//!
//! Every frame is classified, and the check fails when the window shows blank content (the black screen with at most
//! a cursor) for longer than --gap-max seconds between the first boot-progress frame and the first desktop frame.
//! With --boot-window S the contract is narrower (the short verification runs): no blank frame from the first boot
//! frame through S seconds, the capture must reach that far, and no desktop is expected. The boot UI counts as visible
//! when the frame is the light-grey Apple screen or the dark progress screen with a progress bar; the desktop from the
//! moment the frame carries real content (at least 3% of pixels with a channel above 180: the menu bar, windows, an
//! alert) and is not one flat light grey. Only R, G and B count, not alpha.
//!
//! It prints the classes' timeline and the verdict; --json OUT also writes a summary. Exit 0 pass, 1 fail, 2 input
//! error; 1 too, with `boot-ui-check: <message>`, where the Python stopped with a traceback (a boot window that is
//! not a number of seconds, a summary that cannot be written, --gap-max below zero with no blank frame).
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use beringia_perf::boot_timeline::frames::{bmp_decode, series};

use crate::py::{self, Cli, Json, Opt};

/// The light Apple-logo screen is nearly all of one grey.
pub const BOOTGRAY_MIN: f64 = 0.40;
/// Pure black.
pub const BLANK_MEAN: f64 = 8.0;
/// The dark progress screen and the dark WindowServer root.
pub const DARK_MEAN: f64 = 80.0;
/// In a dark frame this little content is the cursor or the --fps badge: still black.
pub const DARK_CONTENT_MAX: f64 = 0.02;
/// The desktop's menu bar, windows and alert clear this.
pub const DESKTOP_CONTENT_MIN: f64 = 0.03;
/// A real desktop is not one flat light grey (the grey boot screen fading in is 0.2-0.4).
pub const DESKTOP_BOOTGRAY_MAX: f64 = 0.10;
pub const GAP_MAX_S: f64 = 5.0;
const SAMPLE_STEP: usize = 3;

const CLI: Cli = Cli {
    usage: "usage: beringia check boot-ui-check [-h] [--gap-max S] [--boot-window S]
                                    [--json OUT]
                                    dir
",
    help: "usage: beringia check boot-ui-check [-h] [--gap-max S] [--boot-window S]
                                    [--json OUT]
                                    dir

boot UI continuity over a viewer capture

positional arguments:
  dir

options:
  -h, --help       show this help message and exit
  --gap-max S
  --boot-window S  require the boot UI from the first boot frame through S
                   seconds (the short verification runs; no desktop expected)
  --json OUT
",
    prog: "beringia check boot-ui-check",
    options: &[
        Opt {
            long: "--gap-max",
            takes_value: true,
        },
        Opt {
            long: "--boot-window",
            takes_value: true,
        },
        Opt {
            long: "--json",
            takes_value: true,
        },
    ],
    positional: "dir",
    many: false,
    required: &[],
    floats: &["--gap-max", "--boot-window"],
    ints: &[],
};

/// What a frame's pixels measure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub mean: f64,
    pub bootgray: f64,
    pub content: f64,
    pub fill: usize,
}

fn luma(r: u8, g: u8, b: u8) -> u32 {
    (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000
}

/// The mean luma, the share of light-grey samples and the share of samples with a channel above 180, over every
/// third pixel of every third row. `px` is R, G, B, A bytes, rows top-down.
pub fn frame_metrics(w: usize, h: usize, px: &[u8]) -> (f64, f64, f64) {
    let (mut total, mut luma_sum, mut gray, mut content) = (0u64, 0u64, 0u64, 0u64);
    for y in (0..h).step_by(SAMPLE_STEP) {
        for x in (0..w).step_by(SAMPLE_STEP) {
            let o = (y * w + x) * 4;
            let (r, g, b) = (px[o], px[o + 1], px[o + 2]);
            let l = luma(r, g, b);
            total += 1;
            luma_sum += l as u64;
            if (185..=235).contains(&l) && r.abs_diff(g) <= 8 && g.abs_diff(b) <= 8 {
                gray += 1;
            }
            if r.max(g).max(b) > 180 {
                content += 1;
            }
        }
    }
    let n = total.max(1) as f64;
    (luma_sum as f64 / n, gray as f64 / n, content as f64 / n)
}

/// Python's `seq[a:b]` bounds for a sequence of `len` items.
fn slice(len: usize, a: isize, b: isize) -> (usize, usize) {
    let at = |i: isize| -> usize {
        if i < 0 {
            (len as isize + i).max(0) as usize
        } else {
            (i as usize).min(len)
        }
    };
    let (s, e) = (at(a), at(b));
    (s, e.max(s))
}

/// The longest dark run in the boot screen's progress-bar band, in pixels.
pub fn bar_fill(w: usize, h: usize, px: &[u8]) -> usize {
    let y0 = (h as f64 * 0.82) as usize;
    let y1 = h.min((h as f64 * 0.97) as usize);
    let mut best = 0;
    for y in (y0..y1).step_by(2) {
        let lum: Vec<u32> = px[y * w * 4..(y + 1) * w * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| luma(p[0], p[1], p[2]))
            .collect();
        let half = (lum.len() / 2) as isize;
        let (s, e) = slice(lum.len(), half - 20, half + 20);
        let bg = lum[s..e].iter().copied().max().unwrap_or(0) as i64;
        let mut run = 0;
        for &l in &lum {
            if l as i64 <= bg - 25 {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
    }
    best
}

/// A frame's class (boot, blank, desktop or other) and its measures.
pub fn classify(w: usize, h: usize, px: &[u8]) -> (&'static str, Stats) {
    let (mean, gray, content) = frame_metrics(w, h, px);
    let fill = bar_fill(w, h, px);
    let cls = if gray >= BOOTGRAY_MIN {
        "boot"
    } else if mean < BLANK_MEAN {
        "blank"
    } else if mean < DARK_MEAN && content < DARK_CONTENT_MAX {
        // The dark progress screen carries a bar and no real content; the dark WindowServer root (cursor only) is
        // blank. A dark desktop clears DARK_CONTENT_MAX and falls through: its Dock is a bar-shaped dark run too, so
        // content is the discriminator.
        if fill > 0 {
            "boot"
        } else {
            "blank"
        }
    } else if content >= DESKTOP_CONTENT_MIN && gray < DESKTOP_BOOTGRAY_MAX {
        "desktop"
    } else {
        "other"
    };
    (
        cls,
        Stats {
            mean,
            bootgray: gray,
            content,
            fill,
        },
    )
}

/// (width, height, rgba) of a screenshot file: a PNG (crates/shots) or an older BMP; Python's words for an error.
pub fn image_read(path: &Path) -> Result<(usize, usize, Vec<u8>), String> {
    let data = std::fs::read(path).map_err(|e| py::os_error(&e, &path.to_string_lossy()))?;
    let (w, h, px) = if data.starts_with(b"BM") {
        bmp_decode(&data)?
    } else {
        beringia_shots::png_decode(&data).map_err(|e| e.to_string())?
    };
    Ok((w as usize, h as usize, px))
}

/// The frames of a capture directory in time order: (time in ms, the file holding its picture).
pub fn load_frames(dir: &str) -> Result<Vec<(i128, PathBuf)>, String> {
    let (_, frames) = series(dir).map_err(|e| {
        // series() words a ValueError as Python's traceback would; the checker printed str(e)
        match e.split_once(": ") {
            Some((kind, rest)) if kind.ends_with("Error") && !kind.contains(' ') => rest.to_string(),
            _ => e,
        }
    })?;
    Ok(frames
        .into_iter()
        .map(|f| (f.time as i128, Path::new(dir).join(f.file)))
        .collect())
}

fn median_step(times: &[i128]) -> i128 {
    let mut diffs: Vec<i128> = times.windows(2).map(|w| w[1] - w[0]).collect();
    if diffs.is_empty() {
        return 1000;
    }
    diffs.sort();
    let mid = diffs[diffs.len() / 2];
    if mid > 0 {
        mid
    } else {
        1000
    }
}

/// `"%+.Nf"`, right-aligned in `width`.
fn signed(x: f64, prec: usize, width: usize) -> String {
    let s = py::fixed(x, prec);
    let s = if s.starts_with('-') { s } else { format!("+{s}") };
    format!("{s:>width$}")
}

fn stats(st: &Stats) -> String {
    format!(
        "mean {:>5} bootgray {} content {} fill {:>3}",
        py::fixed(st.mean, 1),
        py::fixed(st.bootgray, 2),
        py::fixed(st.content, 3),
        st.fill
    )
}

struct Summary {
    dir: String,
    frames: usize,
    first_boot_ms: i128,
    first_desktop_ms: Option<i128>,
    gap_max_s: f64,
    boot_window_s: Option<f64>,
    longest_blank_s: f64,
    verdict: &'static str,
}

impl Summary {
    fn json(&self) -> Json {
        Json::dict([
            ("dir", Json::Str(self.dir.clone())),
            ("frames", Json::Int(self.frames as i128)),
            ("first_boot_ms", Json::Int(self.first_boot_ms)),
            ("first_desktop_ms", Json::opt(self.first_desktop_ms, Json::Int)),
            ("gap_max_s", Json::Float(self.gap_max_s)),
            ("boot_window_s", Json::opt(self.boot_window_s, Json::Float)),
            ("longest_blank_s", Json::Float(self.longest_blank_s)),
            ("verdict", Json::Str(self.verdict.into())),
        ])
    }

    /// The summary to `--json OUT` (none for an empty OUT, as `if a.json:` skipped it).
    fn write(&self, json: Option<&str>) -> Result<(), String> {
        match json {
            Some(path) if !path.is_empty() => {
                std::fs::write(path, py::dumps(&self.json(), 2, false)).map_err(|e| py::os_error(&e, path))
            }
            _ => Ok(()),
        }
    }
}

/// The check on a parsed command line: the exit status, or a message where the Python stopped with a traceback.
fn run(
    dir: &str,
    gap_max: f64,
    boot_window: Option<f64>,
    json: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, String> {
    let frames = match load_frames(dir) {
        Ok(f) => f,
        Err(e) => {
            let _ = writeln!(err, "boot-ui-check: {dir}: {e}");
            return Ok(2);
        }
    };
    if frames.is_empty() {
        let _ = writeln!(
            err,
            "boot-ui-check: no frames in {dir} (frames.tsv, or cap-*.bmp from before the PNGs)"
        );
        return Ok(2);
    }
    // a picture several frames show is classified once
    let mut seen: HashMap<PathBuf, (&'static str, Stats)> = HashMap::new();
    let mut seq: Vec<(i128, &'static str, Stats)> = Vec::new();
    for (ms, f) in frames {
        let (cls, st) = match seen.get(&f) {
            Some(c) => *c,
            None => match image_read(&f) {
                Ok((w, h, px)) => {
                    let c = classify(w, h, &px);
                    seen.insert(f, c);
                    c
                }
                Err(e) => {
                    let _ = writeln!(err, "boot-ui-check: {}: {e}", f.display());
                    return Ok(2);
                }
            },
        };
        seq.push((ms, cls, st));
    }
    let Some(&(t_boot, ..)) = seq.iter().find(|x| x.1 == "boot") else {
        let _ = writeln!(err, "boot-ui-check: no boot frame in {dir}");
        return Ok(2);
    };
    let first_desk = seq.iter().find(|x| x.1 == "desktop" && x.0 > t_boot).map(|x| x.0);
    let t = |ms: i128| (ms - t_boot) as f64 / 1000.0;

    let mut last = None;
    for (ms, cls, st) in &seq {
        if last != Some(*cls) {
            let _ = writeln!(out, "T{} s {cls:<8} ({})", signed(t(*ms), 1, 8), stats(st));
            last = Some(*cls);
        }
    }

    let mut summary = Summary {
        dir: dir.to_string(),
        frames: seq.len(),
        first_boot_ms: t_boot,
        first_desktop_ms: first_desk,
        gap_max_s: gap_max,
        boot_window_s: boot_window,
        longest_blank_s: 0.0,
        verdict: "fail",
    };
    let times: Vec<i128> = seq.iter().map(|x| x.0).collect();
    // `if a.boot_window:`: 0 is no window
    if let Some(window) = boot_window.filter(|w| *w != 0.0) {
        // The short verification: no black screen may appear through the window, and the capture must reach its end
        // (a run stopped early must not pass on the frames it happened to keep). Other transitional frames (the grey
        // screen fading in) are part of the boot UI, not failures.
        let step = median_step(&times);
        let span = window * 1000.0;
        if span.is_nan() {
            return Err("cannot convert float NaN to integer".into());
        }
        if span.is_infinite() {
            return Err("cannot convert float infinity to integer".into());
        }
        let end = t_boot.saturating_add(span as i128);
        let last_ms = seq[seq.len() - 1].0;
        if last_ms + step < end {
            let _ = writeln!(
                out,
                "FAIL: the capture ends at T{} s, before the {} s boot window ends",
                signed(t(last_ms), 1, 0),
                py::fixed(window, 1)
            );
            summary.write(json)?;
            return Ok(1);
        }
        for (ms, cls, st) in &seq {
            if *ms < t_boot || *ms > end {
                continue;
            }
            if *cls == "blank" {
                let _ = writeln!(
                    out,
                    "FAIL: a blank frame at T{} s inside the {} s boot window ({})",
                    signed(t(*ms), 1, 0),
                    py::fixed(window, 1),
                    stats(st)
                );
                summary.write(json)?;
                return Ok(1);
            }
        }
        summary.verdict = "pass";
        let w = py::fixed(window, 1);
        let _ = writeln!(out, "PASS: no blank frame from T+0.0 s through T{w} s (window {w} s)");
        summary.write(json)?;
        return Ok(0);
    }
    let Some(desk) = first_desk else {
        let _ = writeln!(
            out,
            "FAIL: no desktop frame after the boot UI; the viewer never showed the desktop"
        );
        summary.write(json)?;
        return Ok(1);
    };

    let step = median_step(&times);
    let mut run_start: Option<i128> = None;
    let (mut worst, mut worst_end) = (0.0f64, None::<i128>);
    for (ms, cls, _) in &seq {
        if *ms < t_boot || *ms >= desk {
            continue;
        }
        if *cls == "blank" {
            let start = *run_start.get_or_insert(*ms);
            let dur = (ms - start + step) as f64 / 1000.0;
            if dur > worst {
                (worst, worst_end) = (dur, Some(*ms));
            }
        } else {
            run_start = None;
        }
    }
    summary.longest_blank_s = worst;
    if worst > gap_max {
        let Some(end) = worst_end else {
            return Err("unsupported operand type(s) for -: 'NoneType' and 'int'".into());
        };
        let _ = writeln!(
            out,
            "FAIL: a blank run of {} s ends at T{} s (max {} s): the viewer showed nothing",
            py::fixed(worst, 1),
            signed(t(end), 1, 0),
            py::fixed(gap_max, 1)
        );
        summary.write(json)?;
        return Ok(1);
    }
    summary.verdict = "pass";
    let _ = writeln!(
        out,
        "PASS: boot UI from T+0.0 s, desktop at T{} s, longest blank {} s",
        signed(t(desk), 1, 0),
        py::fixed(worst, 1)
    );
    summary.write(json)?;
    Ok(0)
}

/// `beringia check boot-ui-check DIR [--gap-max S] [--boot-window S] [--json OUT]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let float = |k: &str| args.get(k).map(|v| py::parse_float(v).unwrap());
    let gap_max = float("--gap-max").unwrap_or(GAP_MAX_S);
    match run(
        &args.positional[0],
        gap_max,
        float("--boot-window"),
        args.get("--json"),
        out,
        err,
    ) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(err, "boot-ui-check: {e}");
            1
        }
    }
}
