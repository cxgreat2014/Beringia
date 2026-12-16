// SPDX-License-Identifier: GPL-2.0-only
//! The zero-copy direct-write (Z1) experiment's gate (`beringia check display-write-check --evidence DIR
//! [--min-fps 11.1] [--injected]`; was tests/gpu/display_write_check.py, with the same arguments, output and exit
//! status).
//!
//! The normal gate: the display ring shows no unknown surfaces, drops or seq gaps, a nonzero pending_shown (the ACK
//! path was exercised), a window rate at least 1.5 times the measured 7.4 fps baseline, and no recorded noise or stale
//! marker (the operator records a visual failure by creating noise.txt or stale.txt in the evidence directory).
//! --injected is for the 50 and 500 ms delay runs: they must drop frames (dropped or pending_dropped above zero) and
//! must not record noise or stale; the window-rate and pending_shown rules do not apply, a stalled pipeline being the
//! point of the run.
//!
//! gpud's log is the first readable of gpud-*.log (by name) and gpud.log, the window's of windows-*.log and viewer.log.
//! The pending counters are cumulative and printed from the first present on, so each is taken from its last match. A
//! missing or unreadable file is a PENDING reason naming it. Exit 0 on PASS, 2 on PENDING; 1, with
//! `display-write-check: <message>`, where the Python stopped with a traceback (a rate that is no number).
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use beringia_perf::rates::log;
use regex::Regex;

use crate::display_check::dir_arg;
use crate::py::{self, Cli, Opt};

// [1] ring 1 (display): 2105 sent, 2105 answers, 2105 shown, 0 unknown, 0 dropped, 0 bad, 0 seq_gaps, ...
static RING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"ring \d+ \(display\): (\d+) sent, (\d+) answers, (\d+) shown, (\d+) unknown, ",
        r"(\d+) dropped, (\d+) bad, (\d+) seq_gaps"
    ))
    .unwrap()
});
// pending_shown 3216 (the ring line) or pending_shown=3216 (FRAME lines and the T5/T6 records); \s as Python's
static PENDING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"pending_shown[\s\x1c-\x1f]*=?[\s\x1c-\x1f]*(\d+)").unwrap());
static PENDING_DROPPED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"pending_dropped[\s\x1c-\x1f]*=?[\s\x1c-\x1f]*(\d+)").unwrap());
// the window's last line (crates/windows/src/fps.rs): beringia-windows: 2531 frames in 66.0 s: 38.3 fps; an older
// run's WSLg viewer: beringia-viewer: 2375 frames in 322.9 s: 12.0 fps; ...
static WINDOW_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"frames in [\d.]+ s: ([\d.]+) fps").unwrap());
/// 1.5 times the measured 7.4 fps baseline (docs/research/2026-12-06-zero-copy-protocol.md).
pub const MIN_FPS: f64 = 11.1;
const MARKERS: [&str; 2] = ["noise.txt", "stale.txt"];

const CLI: Cli = Cli {
    usage: "usage: beringia check display-write-check [-h] --evidence EVIDENCE
                                          [--min-fps MIN_FPS] [--injected]
",
    help: "usage: beringia check display-write-check [-h] --evidence EVIDENCE
                                          [--min-fps MIN_FPS] [--injected]

check a Z1 direct-write run's evidence

options:
  -h, --help           show this help message and exit
  --evidence EVIDENCE
  --min-fps MIN_FPS
  --injected           judge a 50/500 ms delay run (drops required; no fps
                       rule)
",
    prog: "beringia check display-write-check",
    options: &[
        Opt {
            long: "--evidence",
            takes_value: true,
        },
        Opt {
            long: "--min-fps",
            takes_value: true,
        },
        Opt {
            long: "--injected",
            takes_value: false,
        },
    ],
    positional: "",
    many: false,
    required: &["--evidence"],
    floats: &["--min-fps"],
    ints: &[],
};

/// A run of digits a pattern matched, as `int()` makes it: a count of more than 127 bits is taken as the largest.
fn count(s: &str) -> i128 {
    match py::parse_int(s, false) {
        py::Int::Ok(v) => v,
        _ => i128::MAX,
    }
}

/// The last integer a pattern matches in the text, or 0 when it matches none (`_last_int(...) or 0`).
fn last_int(re: &Regex, text: &str) -> i128 {
    re.captures_iter(text).last().map_or(0, |c| count(&c[1]))
}

/// An evidence directory's verdict: ("PASS", []) or ("PENDING", reasons).
pub fn check(dir: &Path, min_fps: f64, injected: bool) -> Result<(&'static str, Vec<String>), String> {
    let mut reasons = Vec::new();
    let gpud = log(dir, &["gpud-*.log", "gpud.log"]).unwrap_or_default();
    let ring = py::splitlines(&gpud)
        .into_iter()
        .rev()
        .find_map(|line| RING_RE.captures(line));
    match ring {
        None => reasons.push("gpud's log: no display ring line".into()),
        Some(r) => {
            let (unknown, dropped, gaps) = (count(&r[4]), count(&r[5]), count(&r[7]));
            if unknown != 0 {
                reasons.push(format!("ring: unknown={unknown}"));
            }
            if gaps != 0 {
                reasons.push(format!("ring: seq_gaps={gaps}"));
            }
            if injected {
                if dropped <= 0 && last_int(&PENDING_DROPPED_RE, &gpud) <= 0 {
                    reasons.push("injected run: no dropped frame (the delay path was not exercised)".into());
                }
            } else {
                if dropped != 0 {
                    reasons.push(format!("ring: dropped={dropped}"));
                }
                if last_int(&PENDING_RE, &gpud) == 0 {
                    reasons.push("pending_shown is 0 (the ACK path was not exercised)".into());
                }
            }
        }
    }
    if !injected {
        let window = log(dir, &["windows-*.log", "viewer.log"]).unwrap_or_default();
        match WINDOW_RE.captures_iter(&window).last() {
            None => reasons.push("the window's log: no frame-count line".into()),
            Some(c) => {
                let fps = py::parse_float(&c[1])
                    .ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(&c[1])))?;
                if fps < min_fps {
                    reasons.push(format!(
                        "window {} fps below {}",
                        py::fixed(fps, 1),
                        py::fixed(min_fps, 1)
                    ));
                }
            }
        }
    }
    for name in MARKERS {
        if dir.join(name).exists() {
            reasons.push(format!("{name} recorded"));
        }
    }
    Ok((if reasons.is_empty() { "PASS" } else { "PENDING" }, reasons))
}

/// `beringia check display-write-check --evidence DIR [--min-fps FPS] [--injected]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let min_fps = args.get("--min-fps").map_or(MIN_FPS, |v| py::parse_float(v).unwrap());
    let injected = args.get("--injected").is_some();
    let (verdict, reasons) = match check(dir_arg(args.get("--evidence").unwrap()), min_fps, injected) {
        Ok(v) => v,
        Err(e) => {
            let _ = writeln!(err, "display-write-check: {e}");
            return 1;
        }
    };
    let _ = writeln!(out, "{verdict}");
    for r in &reasons {
        let _ = writeln!(out, "{r}");
    }
    if verdict == "PASS" {
        0
    } else {
        2
    }
}
