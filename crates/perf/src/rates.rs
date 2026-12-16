// SPDX-License-Identifier: GPL-2.0-only
//! The rates one display acceptance run's evidence directory records (`beringia perf rates EVIDENCE_DIR [--json]`;
//! was tools/debug/rates.py, with the same arguments, output and exit status).
//!
//! It reads, when they are there and readable (invalid UTF-8 replaced): probe1.log (capture-probe's phase A),
//! probe2.log (phase B), gpud's log (the first readable of gpud-*.log by name, as `beringia display` names it, then
//! gpud.log, its name before 2026-12-13) and the desktop window's log (windows-*.log, then the WSLg viewer's
//! viewer.log of older runs). A missing file leaves its fields None (null) and the command still exits 0.
//!
//! - A probe log gives the header's `seconds=`, the SUMMARY line's counters, a start error (`shareable content ...`
//!   or `startCapture ...`) and the fps of each reporting interval.
//! - gpud's log gives the last display-ring `sent` count (the guest's presents), the last `display_process` budget
//!   mean, and the readback mean of the serving process with the most readback samples: budget lines are per pid and
//!   restart every window, so the last line alone may come from any process. That mean is weighted by each
//!   window's n.
//! - The window's log gives its last `N frames in S s: F fps` line.
//!
//! Derived: each probe's rate is (frames - idle) per second of its elapsed time, frames / avg_fps; the seed-change
//! rate is phase B's, or phase A's when B has no SUMMARY; the presents rate is the presents over the window's
//! seconds, else over phase B's elapsed time, then phase A's, with the basis it used.
//!
//! It prints one line each for probe A, probe B, the seed changes, the guest presents, gpud's display_process and
//! the window; `--json` prints the whole dict instead (`json.dumps(indent=2, sort_keys=True)`). Exit status 0; 2 for
//! a usage error; 1, with `rates: <message>`, where Python stopped with a traceback: a rate such as `1.2.3` that is
//! no number, or an integer of more than 127 bits.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::py::{self, Cli, Int, Json, Opt};

// capture-probe: pid=... seconds=60 fps=120
static HEADER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"seconds=(\d+) fps=(\d+)").unwrap());
// capture-probe: t=1755000001s fps=13.4 frames=807 ... (one line per reporting interval)
static SERIES_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"capture-probe: t=[\d.]+s fps=([\d.]+)").unwrap());
// capture-probe: startCapture timed out / shareable content failed: ...
static START_ERROR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"capture-probe: (shareable content .*|startCapture .*)").unwrap());
/// The SUMMARY line's keys, in the order capture-probe.m prints them.
pub const SUMMARY_KEYS: [&str; 14] = [
    "frames",
    "complete",
    "idle",
    "blank",
    "started",
    "stopped",
    "other",
    "seed_changes",
    "no_surface",
    "lock_failed",
    "avg_fps",
    "best_fps",
    "last_dirty",
    "stoppedWithError",
];
static SUMMARY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"capture-probe: SUMMARY frames=(\d+) complete=(\d+) idle=(\d+) blank=(\d+) ",
        r"started=(\d+) stopped=(\d+) other=(\d+) seed_changes=(\d+) ",
        r"no_surface=(\d+) lock_failed=(\d+) avg_fps=([\d.]+) best_fps=([\d.]+) ",
        r"last_dirty=(-?\d+) stoppedWithError=(\d+)"
    ))
    .unwrap()
});
// [683467] ring 1 (display): 5523 sent, ...
static GPUD_RING_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"ring 1 \(display\): (\d+) sent").unwrap());
// [683467] BUDGET display_process n=11 mean=1.275 ms ...
static GPUD_BUDGET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"BUDGET display_process n=\d+ mean=([\d.]+) ms").unwrap());
// [683467] BUDGET readback n=120 mean=8.734 ms ... (pid and n pick the serving process)
static GPUD_READBACK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\[(\d+)\] )?BUDGET readback n=(\d+) mean=([\d.]+) ms").unwrap());
// beringia-windows: 2531 frames in 66.0 s: 38.3 fps (crates/windows/src/fps.rs); the WSLg viewer's before it:
// beringia-viewer: 6492 frames in 1009.2 s: 6.4 fps; ...
static WINDOW_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+) frames in ([\d.]+) s: ([\d.]+) fps").unwrap());

const CLI: Cli = Cli {
    usage: "usage: beringia perf rates [-h] [--json] evidence_dir\n",
    help: "usage: beringia perf rates [-h] [--json] evidence_dir

Print the rates a display acceptance run's evidence records.

positional arguments:
  evidence_dir  run evidence directory

options:
  -h, --help    show this help message and exit
  --json        print the whole dict as JSON
",
    prog: "beringia perf rates",
    options: &[Opt {
        long: "--json",
        takes_value: false,
    }],
    positional: "evidence_dir",
    many: false,
    required: &[],
    floats: &[],
    ints: &[],
};

/// A number of the SUMMARY line: avg_fps and best_fps are floats, the rest integers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Int(i128),
    Float(f64),
}

impl Value {
    pub fn as_f64(self) -> f64 {
        match self {
            Value::Int(i) => i as f64,
            Value::Float(f) => f,
        }
    }
}

/// capture-probe's SUMMARY line: (key, value) in SUMMARY_KEYS order.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeSummary(pub Vec<(&'static str, Value)>);

impl ProbeSummary {
    pub fn get(&self, key: &str) -> Value {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap()
    }

    fn int(&self, key: &str) -> i128 {
        match self.get(key) {
            Value::Int(i) => i,
            Value::Float(f) => f as i128,
        }
    }

    /// Seconds the probe ran for, from its own frames and average rate (None unless both give a positive time).
    pub fn elapsed(&self) -> Option<f64> {
        let avg = self.get("avg_fps").as_f64();
        if avg <= 0.0 {
            return None;
        }
        let elapsed = self.int("frames") as f64 / avg;
        (elapsed > 0.0).then_some(elapsed)
    }
}

/// A capture-probe log.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub seconds: Option<i128>,
    pub summary: Option<ProbeSummary>,
    pub start_error: Option<String>,
    pub fps_series: Vec<f64>,
}

/// What gpud's log says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Gpud {
    pub display_presents: Option<i128>,
    pub display_process_ms: Option<f64>,
    pub readback_ms: Option<f64>,
}

/// The window's last frame-count line.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub frames: i128,
    pub seconds: f64,
    pub fps: f64,
}

/// The rates derived from the logs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Derived {
    pub probe_a_rate: Option<f64>,
    pub probe_b_rate: Option<f64>,
    pub seed_changes_per_s: Option<f64>,
    pub display_presents_per_s: Option<f64>,
    /// "window", "probe_b" or "probe_a".
    pub presents_basis: Option<&'static str>,
}

/// An evidence directory's rates.
#[derive(Debug, Clone, PartialEq)]
pub struct Rates {
    pub probe_a: Option<Probe>,
    pub probe_b: Option<Probe>,
    pub gpud: Gpud,
    pub window: Option<Window>,
    pub derived: Derived,
}

fn int(s: &str) -> Result<i128, String> {
    match py::parse_int(s, false) {
        Int::Ok(v) => Ok(v),
        Int::TooBig => Err(format!("integer too large: {}", py::repr_str(s))),
        Int::Invalid => Err(format!("invalid literal for int() with base 10: {}", py::repr_str(s))),
    }
}

fn float(s: &str) -> Result<f64, String> {
    py::parse_float(s).ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(s)))
}

/// A capture-probe log: header seconds, SUMMARY, start error and the per-interval fps series.
pub fn parse_probe(text: &str) -> Result<Probe, String> {
    let summary = match SUMMARY_RE.captures(text) {
        Some(c) => {
            let mut values = Vec::new();
            for (i, key) in SUMMARY_KEYS.iter().enumerate() {
                let s = &c[i + 1];
                let v = if matches!(*key, "avg_fps" | "best_fps") {
                    Value::Float(float(s)?)
                } else {
                    Value::Int(int(s)?)
                };
                values.push((*key, v));
            }
            Some(ProbeSummary(values))
        }
        None => None,
    };
    let seconds = match HEADER_RE.captures(text) {
        Some(c) => Some(int(&c[1])?),
        None => None,
    };
    let start_error = START_ERROR_RE.captures(text).map(|c| py::strip(&c[1]).to_string());
    let fps_series = SERIES_RE
        .captures_iter(text)
        .map(|c| float(&c[1]))
        .collect::<Result<_, _>>()?;
    Ok(Probe {
        seconds,
        summary,
        start_error,
        fps_series,
    })
}

/// gpud's log: the last display-ring sent count, the last display_process mean and the readback mean of the
/// serving process with the most readback samples.
pub fn parse_gpud(text: &str) -> Result<Gpud, String> {
    let presents: Vec<&str> = GPUD_RING_RE
        .captures_iter(text)
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    let means: Vec<&str> = GPUD_BUDGET_RE
        .captures_iter(text)
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    // Per pid ("" for a line without one), in order of first appearance: each window's (n, mean).
    let mut by_pid: Vec<(&str, Vec<(i128, f64)>)> = Vec::new();
    for c in GPUD_READBACK_RE.captures_iter(text) {
        let pid = c.get(1).map_or("", |m| m.as_str());
        let window = (int(&c[2])?, float(&c[3])?);
        match by_pid.iter_mut().find(|(p, _)| *p == pid) {
            Some((_, w)) => w.push(window),
            None => by_pid.push((pid, vec![window])),
        }
    }
    let mut readback = None;
    // max(): the first pid with the largest total n.
    let total = |w: &[(i128, f64)]| w.iter().map(|(n, _)| n).sum::<i128>();
    let mut best: Option<&Vec<(i128, f64)>> = None;
    for (_, w) in &by_pid {
        if best.is_none_or(|b| total(w) > total(b)) {
            best = Some(w);
        }
    }
    if let Some(windows) = best {
        let n = total(windows);
        if n != 0 {
            readback = py::fsum(windows.iter().map(|&(n, mean)| n as f64 * mean)).map(|s| s / n as f64);
        }
    }
    Ok(Gpud {
        display_presents: presents.last().map(|s| int(s)).transpose()?,
        display_process_ms: means.last().map(|s| float(s)).transpose()?,
        readback_ms: readback,
    })
}

/// The window's log: its last frames / seconds / fps line, or None when it never printed one.
pub fn parse_window(text: &str) -> Result<Option<Window>, String> {
    match WINDOW_RE.captures_iter(text).last() {
        None => Ok(None),
        Some(c) => Ok(Some(Window {
            frames: int(&c[1])?,
            seconds: float(&c[2])?,
            fps: float(&c[3])?,
        })),
    }
}

/// Frames that made progress (frames - idle) per second, or None without a SUMMARY.
fn probe_rate(probe: Option<&Probe>) -> Option<f64> {
    let s = probe?.summary.as_ref()?;
    let elapsed = s.elapsed()?;
    Some((s.int("frames") - s.int("idle")) as f64 / elapsed)
}

/// Captured seed changes per second, or None without a SUMMARY.
fn seed_rate(summary: Option<&ProbeSummary>) -> Option<f64> {
    let s = summary?;
    Some(s.int("seed_changes") as f64 / s.elapsed()?)
}

/// Guest display presents per second and the basis it was measured over: the window's own seconds, else phase B's
/// measured elapsed time, then phase A's.
fn presents_rate(
    presents: Option<i128>,
    window: Option<&Window>,
    probe_a: Option<&Probe>,
    probe_b: Option<&Probe>,
) -> (Option<f64>, Option<&'static str>) {
    let Some(presents) = presents else {
        return (None, None);
    };
    if let Some(w) = window {
        if w.seconds > 0.0 {
            return (Some(presents as f64 / w.seconds), Some("window"));
        }
    }
    for (basis, probe) in [("probe_b", probe_b), ("probe_a", probe_a)] {
        if let Some(elapsed) = probe.and_then(|p| p.summary.as_ref()).and_then(|s| s.elapsed()) {
            return (Some(presents as f64 / elapsed), Some(basis));
        }
    }
    (None, None)
}

/// The text of the first of the files `names` (each a name, or a glob with one `*`) in the directory that can be
/// read; a glob's files by name.
pub fn log(dir: &Path, names: &[&str]) -> Option<String> {
    for name in names {
        let paths: Vec<PathBuf> = match name.split_once('*') {
            None => vec![dir.join(name)],
            Some((head, tail)) => {
                let mut found: Vec<std::ffi::OsString> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.file_name())
                    .filter(|n| {
                        let n = n.as_encoded_bytes();
                        n.len() >= head.len() + tail.len()
                            && n.starts_with(head.as_bytes())
                            && n.ends_with(tail.as_bytes())
                    })
                    .collect();
                found.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
                found.into_iter().map(|n| dir.join(n)).collect()
            }
        };
        for p in paths {
            if let Ok(text) = py::read_text(&p) {
                return Some(text);
            }
        }
    }
    None
}

/// Read an evidence directory. A missing probe or window log is None; gpud's fields are None without its log.
pub fn rates(evidence_dir: &Path) -> Result<Rates, String> {
    // pathlib.Path("") is the current directory.
    let dir = if evidence_dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        evidence_dir
    };
    let probe = |name: &str| -> Result<Option<Probe>, String> {
        match py::read_text(&dir.join(name)) {
            Ok(text) => parse_probe(&text).map(Some),
            Err(_) => Ok(None),
        }
    };
    let probe_a = probe("probe1.log")?;
    let probe_b = probe("probe2.log")?;
    let gpud_text = log(dir, &["gpud-*.log", "gpud.log"]);
    let window_text = log(dir, &["windows-*.log", "viewer.log"]);
    let gpud = parse_gpud(gpud_text.as_deref().unwrap_or(""))?;
    let window = match &window_text {
        Some(t) => parse_window(t)?,
        None => None,
    };
    let (presents_per_s, presents_basis) = presents_rate(
        gpud.display_presents,
        window.as_ref(),
        probe_a.as_ref(),
        probe_b.as_ref(),
    );
    // One seed-change rate for the run: phase B's, or phase A's when B produced no SUMMARY.
    let seed_probe = if probe_b.as_ref().is_some_and(|p| p.summary.is_some()) {
        &probe_b
    } else {
        &probe_a
    };
    let derived = Derived {
        probe_a_rate: probe_rate(probe_a.as_ref()),
        probe_b_rate: probe_rate(probe_b.as_ref()),
        seed_changes_per_s: seed_probe.as_ref().and_then(|p| seed_rate(p.summary.as_ref())),
        display_presents_per_s: presents_per_s,
        presents_basis,
    };
    Ok(Rates {
        probe_a,
        probe_b,
        gpud,
        window,
        derived,
    })
}

fn opt_f(v: Option<f64>) -> Json {
    Json::opt(v, Json::Float)
}

fn probe_json(p: &Probe) -> Json {
    let summary = Json::opt(p.summary.as_ref(), |s| {
        Json::Dict(
            s.0.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::Int(i) => Json::Int(*i),
                        Value::Float(f) => Json::Float(*f),
                    };
                    (k.to_string(), v)
                })
                .collect(),
        )
    });
    Json::dict([
        ("seconds", Json::opt(p.seconds, Json::Int)),
        ("summary", summary),
        ("start_error", Json::opt(p.start_error.clone(), Json::Str)),
        (
            "fps_series",
            Json::List(p.fps_series.iter().map(|&f| Json::Float(f)).collect()),
        ),
    ])
}

impl Rates {
    /// The dict rates.py printed with --json.
    pub fn to_json(&self) -> Json {
        let d = &self.derived;
        Json::dict([
            ("probe_a", Json::opt(self.probe_a.as_ref(), probe_json)),
            ("probe_b", Json::opt(self.probe_b.as_ref(), probe_json)),
            (
                "gpud",
                Json::dict([
                    ("display_presents", Json::opt(self.gpud.display_presents, Json::Int)),
                    ("display_process_ms", opt_f(self.gpud.display_process_ms)),
                    ("readback_ms", opt_f(self.gpud.readback_ms)),
                ]),
            ),
            (
                "window",
                Json::opt(self.window.as_ref(), |w| {
                    Json::dict([
                        ("frames", Json::Int(w.frames)),
                        ("seconds", Json::Float(w.seconds)),
                        ("fps", Json::Float(w.fps)),
                    ])
                }),
            ),
            (
                "derived",
                Json::dict([
                    ("probe_a_rate", opt_f(d.probe_a_rate)),
                    ("probe_b_rate", opt_f(d.probe_b_rate)),
                    ("seed_changes_per_s", opt_f(d.seed_changes_per_s)),
                    ("display_presents_per_s", opt_f(d.display_presents_per_s)),
                    ("presents_basis", Json::opt(d.presents_basis, |b| Json::Str(b.into()))),
                ]),
            ),
        ])
    }
}

fn probe_line(label: &str, probe: Option<&Probe>, rate: Option<f64>) -> String {
    let Some(probe) = probe else {
        return format!("{label}: missing");
    };
    let (Some(rate), Some(s)) = (rate, probe.summary.as_ref()) else {
        return format!("{label}: {}", probe.start_error.as_deref().unwrap_or("no SUMMARY"));
    };
    format!(
        "{label}: {}/s frames={} idle={} avg_fps={} seed_changes={} seconds={}",
        py::fixed(rate, 1),
        s.int("frames"),
        s.int("idle"),
        py::fixed(s.get("avg_fps").as_f64(), 1),
        s.int("seed_changes"),
        probe.seconds.map_or("missing".into(), |v| v.to_string())
    )
}

/// `beringia perf rates EVIDENCE_DIR [--json]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let r = match rates(Path::new(&args.positional[0])) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(err, "rates: {e}");
            return 1;
        }
    };
    if args.get("--json").is_some() {
        let _ = writeln!(out, "{}", py::dumps(&r.to_json(), 2, true));
        return 0;
    }
    let d = &r.derived;
    let mut lines = vec![
        probe_line("probe A", r.probe_a.as_ref(), d.probe_a_rate),
        probe_line("probe B", r.probe_b.as_ref(), d.probe_b_rate),
        format!(
            "seed_changes: {}",
            d.seed_changes_per_s
                .map_or("missing".into(), |s| format!("{}/s", py::fixed(s, 1)))
        ),
    ];
    let presents = r.gpud.display_presents;
    lines.push(match (presents, d.display_presents_per_s) {
        (Some(p), Some(rate)) => {
            format!(
                "guest presents: {p} ({}/s over {})",
                py::fixed(rate, 1),
                d.presents_basis.unwrap_or("")
            )
        }
        _ => format!(
            "guest presents: {}",
            presents.map_or("missing".into(), |p| p.to_string())
        ),
    });
    lines.push(format!(
        "gpud display_process: {}",
        r.gpud
            .display_process_ms
            .map_or("missing".into(), |ms| format!("{} ms", py::fixed(ms, 3)))
    ));
    lines.push(format!(
        "window: {}",
        r.window.as_ref().map_or("missing".into(), |w| format!(
            "{} fps ({} frames in {} s)",
            py::fixed(w.fps, 1),
            w.frames,
            py::fixed(w.seconds, 1)
        ))
    ));
    for l in lines {
        let _ = writeln!(out, "{l}");
    }
    0
}
