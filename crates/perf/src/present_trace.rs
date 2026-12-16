// SPDX-License-Identifier: GPL-2.0-only
//! Trace the guest display pipe's present rate and the display ring's frame timing (`beringia perf present-trace
//! FILE [--json]`; was tools/debug/present_trace.py, with the same arguments, output and exit status).
//!
//! FILE is a kernel console log (the kext's `BeringiaDisplayPipe: ...` lines, one every ten seconds or so) or any
//! text that holds them; gpud's `FRAME` lines may be in the same file or in a gpud log. The file is read a line at a
//! time (invalid UTF-8 replaced), so a console of several gigabytes never has to fit in memory. A line that is a kext
//! window is not also read as a frame.
//!
//! It prints one line with the kext windows' median and highest present rate and the frames' median guest interval
//! and host latency (`n/a` for none), then, if there were frames, the surfaces (`sid N n=COUNT`, by sid) and one line
//! per change of surface. `--json` prints the whole summary instead (`json.dumps(indent=1, sort_keys=True)`).
//!
//! A percentile is the value at `round(q * (n - 1))` of the sorted values (round half to even); the median rate is
//! the middle one, or the mean of the two middle ones. Exit status 0; 1 if the file cannot be read (Python's
//! traceback is now `present-trace: <message>`), or for a rate or a number that Python could not have read (a rate
//! such as `1.2.3`, an integer of more than 127 bits); 2 for a usage error.
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;

use crate::py::{self, Cli, Int, Json, Opt};

static KEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"BeringiaDisplayPipe: (\d+) ms: (\d+) presents \(([\d.]+)/s\), (\d+) copied, ",
        r"(\d+) sent, (\d+) surface changes; (\d+) in all; display ring open: (\d+) sent, ",
        r"(\d+) not sent \(full\), (\d+) answers: (\d+) shown, (\d+) unknown surfaces, (\d+) dropped"
    ))
    .unwrap()
});
// `\S` of a Python `str` pattern: not whitespace, nor the separators \x1c-\x1f.
static FRAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\[(\d+)\] FRAME ring=(\d+) seq=(\d+) sid=(\d+) seed=[^\s\x1c-\x1f]+ ",
        r"guest_ns=(\d+) recv_ns=(\d+) done_ns=(\d+)"
    ))
    .unwrap()
});

const CLI: Cli = Cli {
    usage: "usage: beringia perf present-trace [-h] [--json] file\n",
    help: "usage: beringia perf present-trace [-h] [--json] file

trace the guest pipe's present rate

positional arguments:
  file

options:
  -h, --help  show this help message and exit
  --json
",
    prog: "beringia perf present-trace",
    options: &[Opt {
        long: "--json",
        takes_value: false,
    }],
    positional: "file",
    many: false,
    required: &[],
    floats: &[],
    ints: &[],
};

/// One kext window: its length, presents and rate, and the display ring's counters.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub ms: i128,
    pub presents: i128,
    pub rate: f64,
    pub copied: i128,
    pub sent: i128,
    pub switches: i128,
    pub total: i128,
    pub ring_sent: i128,
    pub ring_full: i128,
    pub answers: i128,
    pub shown: i128,
    pub unknown: i128,
    pub dropped: i128,
}

/// One gpud FRAME line.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub ring: i128,
    pub seq: i128,
    pub sid: i128,
    pub guest_ns: i128,
    pub recv_ns: i128,
    pub done_ns: i128,
}

/// The kext windows and their rates.
#[derive(Debug, Clone, PartialEq)]
pub struct Kext {
    pub windows: Vec<Window>,
    pub rates: Vec<f64>,
    pub median_rate: Option<f64>,
    pub max_rate: Option<f64>,
}

/// A percentile summary: p50, p95 and the largest value (None without values).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Percentiles {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub max: Option<f64>,
}

/// One surface: how many frames showed it, and the first and last of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    pub n: i128,
    pub first_guest_ns: i128,
    pub last_guest_ns: i128,
    pub first_recv_ns: i128,
    pub last_recv_ns: i128,
}

/// A change of surface: the frame where a new sid starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub sid: i128,
    pub guest_ns: i128,
    pub recv_ns: i128,
}

/// The frames, their surfaces (keyed by the sid's text, in order of first appearance), the changes of surface and
/// the timing.
#[derive(Debug, Clone, PartialEq)]
pub struct Frames {
    pub frames: Vec<Frame>,
    pub surfaces: Vec<(String, Surface)>,
    pub transitions: Vec<Transition>,
    pub guest_interval_ms: Percentiles,
    pub host_latency_ms: Percentiles,
}

/// What the file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub kext: Kext,
    pub frames: Frames,
}

/// `int()` of a `\d+` group.
fn int(s: &str) -> Result<i128, String> {
    match py::parse_int(s, false) {
        Int::Ok(v) => Ok(v),
        Int::TooBig => Err(format!("integer too large: {}", py::repr_str(s))),
        Int::Invalid => Err(format!("invalid literal for int() with base 10: {}", py::repr_str(s))),
    }
}

fn window(c: &regex::Captures) -> Result<Window, String> {
    // The integers first, then the rate, as Python read them.
    let v = [1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13].map(|n| int(&c[n]));
    let v: Vec<i128> = v.into_iter().collect::<Result<_, _>>()?;
    let rate =
        py::parse_float(&c[3]).ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(&c[3])))?;
    Ok(Window {
        ms: v[0],
        presents: v[1],
        rate,
        copied: v[2],
        sent: v[3],
        switches: v[4],
        total: v[5],
        ring_sent: v[6],
        ring_full: v[7],
        answers: v[8],
        shown: v[9],
        unknown: v[10],
        dropped: v[11],
    })
}

fn frame(c: &regex::Captures) -> Result<Frame, String> {
    let i = |n: usize| int(&c[n]);
    Ok(Frame {
        ring: i(2)?,
        seq: i(3)?,
        sid: i(4)?,
        guest_ns: i(5)?,
        recv_ns: i(6)?,
        done_ns: i(7)?,
    })
}

fn kext_result(windows: Vec<Window>) -> Kext {
    let rates: Vec<f64> = windows.iter().map(|w| w.rate).collect();
    // statistics.median: the middle of the sorted rates, or the mean of the middle two.
    let median_rate = if rates.is_empty() {
        None
    } else {
        let sorted = py::sorted_f(rates.clone());
        let n = sorted.len();
        Some(if n % 2 == 1 {
            sorted[n / 2]
        } else {
            (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
        })
    };
    let max_rate = py::max_f(rates.iter().copied());
    Kext {
        windows,
        rates,
        median_rate,
        max_rate,
    }
}

fn percentiles(values: &[i128], scale: f64) -> Percentiles {
    if values.is_empty() {
        return Percentiles {
            p50: None,
            p95: None,
            max: None,
        };
    }
    let ordered = py::sorted_f(values.iter().map(|&v| v as f64 / scale).collect());
    let n = ordered.len();
    let at = |q: f64| ordered[((q * (n - 1) as f64).round_ties_even() as usize).min(n - 1)];
    Percentiles {
        p50: Some(at(0.50)),
        p95: Some(at(0.95)),
        max: ordered.last().copied(),
    }
}

fn frames_result(frames: Vec<Frame>) -> Frames {
    let intervals: Vec<i128> = frames.windows(2).map(|w| w[1].guest_ns - w[0].guest_ns).collect();
    let latencies: Vec<i128> = frames.iter().map(|f| f.done_ns - f.recv_ns).collect();
    let mut surfaces: Vec<(String, Surface)> = Vec::new();
    let mut transitions: Vec<Transition> = Vec::new();
    for f in &frames {
        let key = f.sid.to_string();
        match surfaces.iter_mut().find(|(k, _)| *k == key) {
            None => surfaces.push((
                key,
                Surface {
                    n: 1,
                    first_guest_ns: f.guest_ns,
                    last_guest_ns: f.guest_ns,
                    first_recv_ns: f.recv_ns,
                    last_recv_ns: f.recv_ns,
                },
            )),
            Some((_, s)) => {
                s.n += 1;
                s.last_guest_ns = f.guest_ns;
                s.last_recv_ns = f.recv_ns;
            }
        }
        if transitions.last().is_none_or(|t| t.sid != f.sid) {
            transitions.push(Transition {
                sid: f.sid,
                guest_ns: f.guest_ns,
                recv_ns: f.recv_ns,
            });
        }
    }
    Frames {
        guest_interval_ms: percentiles(&intervals, 1e6),
        host_latency_ms: percentiles(&latencies, 1e6),
        frames,
        surfaces,
        transitions,
    }
}

/// The kext windows of a text, one per line (`str.splitlines`).
pub fn parse_kext(text: &str) -> Result<Kext, String> {
    let windows = py::splitlines(text)
        .into_iter()
        .filter_map(|l| KEXT_RE.captures(l))
        .map(|c| window(&c))
        .collect::<Result<_, _>>()?;
    Ok(kext_result(windows))
}

/// The FRAME lines of a text, one per line.
pub fn parse_frames(text: &str) -> Result<Frames, String> {
    let frames = py::splitlines(text)
        .into_iter()
        .filter_map(|l| FRAME_RE.captures(l))
        .map(|c| frame(&c))
        .collect::<Result<_, _>>()?;
    Ok(frames_result(frames))
}

/// Read a file a line at a time: each line a kext window, else perhaps a frame.
pub fn summary(path: &str) -> Result<Summary, String> {
    let mut lines = py::open_lines(path, false)?;
    let (mut windows, mut frames) = (Vec::new(), Vec::new());
    while let Some(line) = lines.next_line().map_err(|e| py::os_error(&e, path))? {
        if let Some(c) = KEXT_RE.captures(&line) {
            windows.push(window(&c)?);
        } else if let Some(c) = FRAME_RE.captures(&line) {
            frames.push(frame(&c)?);
        }
    }
    Ok(Summary {
        kext: kext_result(windows),
        frames: frames_result(frames),
    })
}

fn opt_f(v: Option<f64>) -> Json {
    Json::opt(v, Json::Float)
}

fn percentiles_json(p: &Percentiles) -> Json {
    Json::dict([("p50", opt_f(p.p50)), ("p95", opt_f(p.p95)), ("max", opt_f(p.max))])
}

impl Summary {
    /// The summary as present_trace.py's dict.
    pub fn to_json(&self) -> Json {
        let k = &self.kext;
        let windows = k
            .windows
            .iter()
            .map(|w| {
                Json::dict([
                    ("ms", Json::Int(w.ms)),
                    ("presents", Json::Int(w.presents)),
                    ("rate", Json::Float(w.rate)),
                    ("copied", Json::Int(w.copied)),
                    ("sent", Json::Int(w.sent)),
                    ("switches", Json::Int(w.switches)),
                    ("total", Json::Int(w.total)),
                    ("ring_sent", Json::Int(w.ring_sent)),
                    ("ring_full", Json::Int(w.ring_full)),
                    ("answers", Json::Int(w.answers)),
                    ("shown", Json::Int(w.shown)),
                    ("unknown", Json::Int(w.unknown)),
                    ("dropped", Json::Int(w.dropped)),
                ])
            })
            .collect();
        let kext = Json::dict([
            ("windows", Json::List(windows)),
            ("rates", Json::List(k.rates.iter().map(|&r| Json::Float(r)).collect())),
            ("median_rate", opt_f(k.median_rate)),
            ("max_rate", opt_f(k.max_rate)),
        ]);
        let f = &self.frames;
        let frames = f
            .frames
            .iter()
            .map(|f| {
                Json::dict([
                    ("ring", Json::Int(f.ring)),
                    ("seq", Json::Int(f.seq)),
                    ("sid", Json::Int(f.sid)),
                    ("guest_ns", Json::Int(f.guest_ns)),
                    ("recv_ns", Json::Int(f.recv_ns)),
                    ("done_ns", Json::Int(f.done_ns)),
                ])
            })
            .collect();
        let surfaces = f
            .surfaces
            .iter()
            .map(|(key, s)| {
                (
                    key.clone(),
                    Json::dict([
                        ("n", Json::Int(s.n)),
                        ("first_guest_ns", Json::Int(s.first_guest_ns)),
                        ("last_guest_ns", Json::Int(s.last_guest_ns)),
                        ("first_recv_ns", Json::Int(s.first_recv_ns)),
                        ("last_recv_ns", Json::Int(s.last_recv_ns)),
                    ]),
                )
            })
            .collect();
        let transitions = f
            .transitions
            .iter()
            .map(|t| {
                Json::dict([
                    ("sid", Json::Int(t.sid)),
                    ("guest_ns", Json::Int(t.guest_ns)),
                    ("recv_ns", Json::Int(t.recv_ns)),
                ])
            })
            .collect();
        Json::dict([
            ("kext", kext),
            (
                "frames",
                Json::dict([
                    ("frames", Json::List(frames)),
                    ("surfaces", Json::Dict(surfaces)),
                    ("transitions", Json::List(transitions)),
                    ("guest_interval_ms", percentiles_json(&f.guest_interval_ms)),
                    ("host_latency_ms", percentiles_json(&f.host_latency_ms)),
                ]),
            ),
        ])
    }
}

fn one_place(v: Option<f64>) -> String {
    v.map(|v| py::fixed(v, 1)).unwrap_or_else(|| "n/a".into())
}

/// `beringia perf present-trace FILE [--json]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let result = match summary(&args.positional[0]) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(err, "present-trace: {e}");
            return 1;
        }
    };
    if args.get("--json").is_some() {
        let _ = writeln!(out, "{}", py::dumps(&result.to_json(), 1, true));
        return 0;
    }
    let (kext, frames) = (&result.kext, &result.frames);
    let _ = writeln!(
        out,
        "kext presents: median {}/s max {}/s ({} windows); frames: guest interval p50 {} ms, host latency p50 {} ms",
        one_place(kext.median_rate),
        one_place(kext.max_rate),
        kext.windows.len(),
        one_place(frames.guest_interval_ms.p50),
        one_place(frames.host_latency_ms.p50),
    );
    if !frames.surfaces.is_empty() {
        // sorted(surf, key=int): the keys are the sids' own text, so by sid; equal sids cannot be two keys.
        let mut keys: Vec<&(String, Surface)> = frames.surfaces.iter().collect();
        keys.sort_by_key(|(k, _)| k.parse::<i128>().unwrap_or(0));
        let parts: Vec<String> = keys.iter().map(|(k, s)| format!("sid {k} n={}", s.n)).collect();
        let _ = writeln!(out, "surfaces: {}", parts.join(", "));
    }
    for t in &frames.transitions {
        let _ = writeln!(
            out,
            "transition sid {} at guest {} s (recv {} s)",
            t.sid,
            py::fixed(t.guest_ns as f64 / 1e9, 1),
            py::fixed(t.recv_ns as f64 / 1e9, 1)
        );
    }
    0
}
