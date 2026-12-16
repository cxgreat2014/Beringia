// SPDX-License-Identifier: GPL-2.0-only
//! The read-whole readback A/B (`beringia check readback-ab --off DIR --on DIR`; was tools/debug/readback_ab.py,
//! with the same arguments, output and exit status): two display acceptance evidence directories side by side.
//!
//! Each directory is one run's evidence: probe2.log (the phase-B SUMMARY; probe1.log when it has none), xcm-perf.log
//! (WindowServer's XCM PERF lines), gpud.log (the BUDGET lines) and summary.txt (read_whole=0 or 1). It prints the
//! probe rate, the display get_bytes mean (weighted by n over the XCM records), the plain readback budget mean and the
//! switch's state of each side, and a warning when both sides have the same state. A missing file leaves its value
//! n/a; the exit status is 0, or 1 with `readback-ab: <message>` where the Python stopped with a traceback (a number
//! that is no number, a file that cannot be read).
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use beringia_perf::rates::{parse_gpud, parse_probe, Value};
use regex::Regex;

use crate::display_check::dir_arg;
use crate::py::{self, Cli, Opt};

// ... WindowServer: (XnuCpuMetal) XCM PERF get_bytes n=9159 mean=10.310 ms p50<private> ...
static GET_BYTES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"XCM PERF get_bytes n=(\d+) mean=([\d.]+) ms").unwrap());
static READ_WHOLE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^read_whole=([01])").unwrap());

const CLI: Cli = Cli {
    usage: "usage: beringia check readback-ab [-h] --off OFF --on ON\n",
    help: "usage: beringia check readback-ab [-h] --off OFF --on ON

compare the read-whole readback A/B evidence

options:
  -h, --help  show this help message and exit
  --off OFF   evidence with the switch off
  --on ON     evidence with /var/tmp/xm2v-read-whole
",
    prog: "beringia check readback-ab",
    options: &[
        Opt {
            long: "--off",
            takes_value: true,
        },
        Opt {
            long: "--on",
            takes_value: true,
        },
    ],
    positional: "",
    many: false,
    required: &["--off", "--on"],
    floats: &[],
    ints: &[],
};

/// One side of the comparison.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Side {
    pub rate: Option<f64>,
    pub get_bytes_ms: Option<f64>,
    pub readback_ms: Option<f64>,
    pub read_whole: Option<u8>,
}

/// `path.is_file()`: a regular file, through a symbolic link.
fn is_file(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file())
}

/// `path.read_text(errors="replace")` of a file that is there; Python's error where it cannot be read.
fn text(path: &Path) -> Result<String, String> {
    py::read_text(path).map_err(|e| py::os_error(&e, &path.to_string_lossy()))
}

fn int(s: &str) -> Result<i128, String> {
    match py::parse_int(s, false) {
        py::Int::Ok(v) => Ok(v),
        py::Int::TooBig => Err(format!("integer too large: {}", py::repr_str(s))),
        py::Int::Invalid => Err(format!("invalid literal for int() with base 10: {}", py::repr_str(s))),
    }
}

/// Frames with a surface per second from the phase-B SUMMARY (probe1.log's as a fallback).
fn probe_rate(dir: &Path) -> Result<Option<f64>, String> {
    for name in ["probe2.log", "probe1.log"] {
        let path = dir.join(name);
        if !is_file(&path) {
            continue;
        }
        let Some(s) = parse_probe(&text(&path)?)?.summary else {
            continue;
        };
        let frames = match s.get("frames") {
            Value::Int(i) => i,
            Value::Float(f) => f as i128,
        };
        let idle = match s.get("idle") {
            Value::Int(i) => i,
            Value::Float(f) => f as i128,
        };
        let avg = s.get("avg_fps").as_f64();
        if frames > 0 && avg > 0.0 {
            let elapsed = frames as f64 / avg;
            if elapsed == 0.0 {
                return Err("float division by zero".into());
            }
            return Ok(Some((frames - idle) as f64 / elapsed));
        }
    }
    Ok(None)
}

/// The n-weighted mean of the display get_bytes records, or None.
fn get_bytes(dir: &Path) -> Result<Option<f64>, String> {
    let path = dir.join("xcm-perf.log");
    if !is_file(&path) {
        return Ok(None);
    }
    let t = text(&path)?;
    let mut pairs = Vec::new();
    for c in GET_BYTES_RE.captures_iter(&t) {
        let mean = py::parse_float(&c[2])
            .ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(&c[2])))?;
        pairs.push((int(&c[1])?, mean));
    }
    let total: i128 = pairs.iter().map(|p| p.0).sum();
    if total == 0 {
        return Ok(None);
    }
    Ok(py::fsum(pairs.iter().map(|&(n, m)| n as f64 * m)).map(|s| s / total as f64))
}

/// One evidence directory's side.
pub fn side(dir: &Path) -> Result<Side, String> {
    let gpud = dir.join("gpud.log");
    let readback_ms = if is_file(&gpud) {
        parse_gpud(&text(&gpud)?)?.readback_ms
    } else {
        None
    };
    let summary = dir.join("summary.txt");
    let summary = if is_file(&summary) {
        text(&summary)?
    } else {
        String::new()
    };
    let read_whole = READ_WHOLE_RE
        .captures(&summary)
        .map(|c| if &c[1] == "1" { 1 } else { 0 });
    Ok(Side {
        rate: probe_rate(dir)?,
        get_bytes_ms: get_bytes(dir)?,
        readback_ms,
        read_whole,
    })
}

/// `beringia check readback-ab --off DIR --on DIR`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let sides =
        side(dir_arg(args.get("--off").unwrap())).and_then(|off| Ok((off, side(dir_arg(args.get("--on").unwrap()))?)));
    let (off, on) = match sides {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(err, "readback-ab: {e}");
            return 1;
        }
    };
    let fmt = |v: Option<f64>| v.map_or("n/a".to_string(), |v| py::fixed(v, 2));
    let state = |v: Option<u8>| v.map_or("n/a".to_string(), |v| v.to_string());
    let _ = writeln!(out, "probe rate: off {} -> on {} (fps)", fmt(off.rate), fmt(on.rate));
    let _ = writeln!(
        out,
        "get_bytes:  off {} -> on {} (ms)",
        fmt(off.get_bytes_ms),
        fmt(on.get_bytes_ms)
    );
    let _ = writeln!(
        out,
        "readback:   off {} -> on {} (ms)",
        fmt(off.readback_ms),
        fmt(on.readback_ms)
    );
    let _ = writeln!(
        out,
        "read_whole: off {} -> on {}",
        state(off.read_whole),
        state(on.read_whole)
    );
    if off.read_whole.is_some() && off.read_whole == on.read_whole {
        let _ = writeln!(out, "warning: both sides have the same read_whole state");
    }
    0
}
