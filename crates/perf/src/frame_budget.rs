// SPDX-License-Identifier: GPL-2.0-only
//! Summarize Beringia's G0 frame-budget and bench logs (`beringia perf frame-budget LOG... [--csv FRAMES.csv]
//! [--json REPORT.json]`; was tools/perf/frame-budget.py, with the same arguments, output and exit status but for
//! the run-together lines below).
//!
//! A LOG (gzip-compressed if its name ends in .gz) may be beringia-gpud's log, a bench.c log, or a mixture; lines are
//! read in text mode (invalid UTF-8 replaced). It reads:
//!
//! - **FRAME** lines (`[pid] FRAME ring=1 seq=... recv_ns=... done_ns=... sent=... shown=...`): sampled clock anchors,
//!   about one a second, not a per-frame trace. Every `key=value` of the line is kept, the value as `int(v, 0)`,
//!   else `float(v)`, else the text.
//! - **BUDGET** lines (`[pid] BUDGET <name> n=<n> mean=<ms> ms p50<=<ms> ms ... max=<ms> ms bins=<b0>,...`, or
//!   `BUDGET <name> n=0`; crates/gpud/src/budget.rs) and the guest's `XCM PERF <name> ...` lines, also as the
//!   `message` of a JSON line: per-window operation budgets.
//! - **display counter** lines (`ring N (display): S sent, A answers, ...`) and **bench.c** lines
//!   (`bench: NAME n N median X us p95 Y us p99 Z us`).
//!
//! It prints a Markdown report: per display ring, the anchors' sampled seconds, display seq messages a second (they
//! count messages, not changed pixels), the counters' growth and the processing percentiles; per budget metric the
//! windows, samples, mean, percentiles and max; the bench.c lines. Budgets with `bins=` in every window are
//! aggregated exactly at bin resolution (the percentile is the upper edge of its bin); older logs without bins give
//! only their worst window's percentile, never a whole-run one. recv_ns - guest_ns is clock offset plus transport
//! delay, so it is reported raw, never as a one-way latency. `--csv` writes every FRAME anchor (a column per key,
//! sorted, after `source`); `--json` the parsed measurements and summaries (infinities as the text "inf").
//!
//! **Lines run together** (the one change from the Python, docs/current-issues.md "tools/perf/frame-budget.py stops
//! on a gpud log"). gpud's processes write to one log, and each of its lines starts with `[pid] `. In the logs of
//! display acceptance runs 20261213-121958 (the C daemon) and 20261213-141835 (the Rust one), a line ended without
//! its newline and the next process's line followed on the same line: `[1635225] BUDGET readback n=0[1635226] ...`.
//! frame-budget.py took `0[1635226]` for n's value and stopped with `ValueError: invalid literal for int()`.
//! Whether gpud writes a line in more than one write, so that another process's line can land between its text and
//! its newline, was not checked; the reader does not depend on it. The rules here:
//!
//! 1. Where `[digits] ` comes right after a character that is not whitespace, another process's line starts there:
//!    the line is split, and each part is read as a line of its own. A `[digits] ` after whitespace, or at the
//!    start, is left alone, and so is an XCM PERF JSON line. `n=0[1635226] beringia-gpud: ...` gives n=0 to the
//!    first line, and the rest is the second line. A log without such lines reads as it did.
//! 2. A BUDGET or XCM PERF record is not understood, and is skipped, when a field the summary reads is not what its
//!    writer prints: an `n=` that is no number, a p50/p95/p99 value that is no number, or, when n is not 0, an n that
//!    is not finite, a mean or max that is missing or no number, or bins that are not a comma list of integers;
//!    every place a line gives such a field counts, not only the last, which Python kept. These are the records the
//!    Python stopped on, and the ones where a second line run on without a pid between (`n=0BUDGET commit n=4 ...`)
//!    gave its fields to the first (Python, which kept the last value of a key, read n=4 for the first metric).
//!
//! At the end it prints on stderr how many lines were split (`frame-budget: N lines had another line run into them;
//! read apart`) and how many records were skipped (`frame-budget: N lines not understood (skipped)`), each only if
//! there were any. Its `-h` names `beringia perf frame-budget` where the Python's named its own path.
//!
//! Exit status: 0; 1 if there was no FRAME, BUDGET or bench record (`no FRAME, BUDGET or bench records found` on
//! stderr), or, with `frame-budget: <message>` where Python stopped with a traceback: a LOG or an output that cannot
//! be read or written, a metric whose bins do not add up (`bad budget bins for NAME in LOG`, the Python's own
//! check), FRAME values that cannot be subtracted or compared (text), a bench number such as `1.2.3`, or an integer
//! of more than 127 bits; 2 for a usage error.
use std::fs;
use std::io::Write;
use std::sync::LazyLock;

use regex::Regex;

use crate::py::{self, Cli, Int, Json, Opt};

/// gpud's bin edges in ms (crates/gpud/src/budget.rs), the last bin open.
pub const EDGES_MS: [f64; 17] = [
    0.050,
    0.100,
    0.200,
    0.350,
    0.500,
    0.750,
    1.0,
    1.5,
    2.0,
    3.0,
    4.0,
    6.944,
    10.0,
    20.0,
    50.0,
    100.0,
    f64::INFINITY,
];
/// The guest XCM PERF lines' bin edges in ms.
pub const XCM_EDGES_MS: [f64; 16] = [
    0.010,
    0.025,
    0.050,
    0.100,
    0.250,
    0.500,
    1.0,
    2.0,
    4.0,
    6.940,
    10.0,
    16.670,
    33.333,
    50.0,
    100.0,
    f64::INFINITY,
];

/// The counters of a FRAME line whose growth is summed per interval.
const COUNTERS: [&str; 10] = [
    "sent",
    "answers",
    "shown",
    "unknown",
    "dropped",
    "bad",
    "seq_gaps",
    "seq_gap_events",
    "seq_repeats",
    "seq_out_of_order",
];

// `\s` and `\S` of a Python `str` pattern take \x1c-\x1f as whitespace too.
static KV: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([a-z_]+)=([^\s\x1c-\x1f]+)").unwrap());
static BENCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"bench:[\s\x1c-\x1f]+([^\s\x1c-\x1f]+)[\s\x1c-\x1f]+n[\s\x1c-\x1f]+(\d+)[\s\x1c-\x1f]+median[\s\x1c-\x1f]+",
        r"([\d.]+) us[\s\x1c-\x1f]+p95[\s\x1c-\x1f]+([\d.]+) us[\s\x1c-\x1f]+p99[\s\x1c-\x1f]+([\d.]+) us"
    ))
    .unwrap()
});
static GPUD_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" BUDGET ([a-z_]+) ").unwrap());
static XCM_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"XCM PERF ([a-z_]+) ").unwrap());
static PCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bp(50|95|99)(<=|>)([0-9.]+)(?:[\s\x1c-\x1f]+ms|[\s\x1c-\x1f])").unwrap());
static DISPLAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"ring (\d+) \(display\): (.*)").unwrap());
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());
/// gpud's line prefix, `[pid] `.
static PID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[0-9]+\] ").unwrap());

const CLI: Cli = Cli {
    usage: "usage: beringia perf frame-budget [-h] [--csv CSV] [--json JSON]
                                  logs [logs ...]
",
    help: "usage: beringia perf frame-budget [-h] [--csv CSV] [--json JSON]
                                  logs [logs ...]

Summarize Beringia's G0 frame-budget and bench logs. beringia perf frame-
budget LOG... [--csv FRAMES.csv] [--json REPORT.json] LOG may be a gpud log
(FRAME, BUDGET and display counter lines), a bench.c log, or a mixture. FRAME
lines are sampled clock anchors, not a per-frame trace. BUDGET lines with
bins= can be aggregated exactly at bin resolution; older logs without bins
report only their worst per-window percentile, never a fabricated whole-run
percentile. recv_ns-guest_ns includes both clock offset and transport delay,
so it is reported raw and never presented as absolute one-way latency.

positional arguments:
  logs

options:
  -h, --help   show this help message and exit
  --csv CSV    write all sampled FRAME clock anchors
  --json JSON  write the parsed, replayable measurements and summaries
",
    prog: "beringia perf frame-budget",
    options: &[
        Opt {
            long: "--csv",
            takes_value: true,
        },
        Opt {
            long: "--json",
            takes_value: true,
        },
    ],
    positional: "logs",
    many: true,
    required: &[],
    floats: &[],
    ints: &[],
};

/// A value of a `key=value` field, as Python's `number()` made it.
#[derive(Debug, Clone, PartialEq)]
pub enum V {
    Int(i128),
    Float(f64),
    Str(String),
}

impl V {
    fn type_name(&self) -> &'static str {
        match self {
            V::Int(_) => "int",
            V::Float(_) => "float",
            V::Str(_) => "str",
        }
    }

    /// `bool(v)`.
    pub fn truthy(&self) -> bool {
        match self {
            V::Int(i) => *i != 0,
            V::Float(f) => *f != 0.0,
            V::Str(s) => !s.is_empty(),
        }
    }

    /// `float(v)` of a number.
    fn f64(&self) -> f64 {
        match self {
            V::Int(i) => *i as f64,
            V::Float(f) => *f,
            V::Str(_) => f64::NAN,
        }
    }

    fn is_number(&self) -> bool {
        !matches!(self, V::Str(_))
    }

    /// `str(v)`.
    pub fn text(&self) -> String {
        match self {
            V::Int(i) => i.to_string(),
            V::Float(f) => py::float_repr(*f),
            V::Str(s) => s.clone(),
        }
    }

    fn json(&self) -> Json {
        match self {
            V::Int(i) => Json::Int(*i),
            V::Float(f) => Json::Float(*f),
            V::Str(s) => Json::Str(s.clone()),
        }
    }

    /// `a - b`.
    fn sub(&self, b: &V) -> Result<V, String> {
        match (self, b) {
            (V::Int(x), V::Int(y)) => x
                .checked_sub(*y)
                .map(V::Int)
                .ok_or_else(|| "integer too large".to_string()),
            (V::Str(_), _) | (_, V::Str(_)) => Err(format!(
                "unsupported operand type(s) for -: '{}' and '{}'",
                self.type_name(),
                b.type_name()
            )),
            _ => Ok(V::Float(self.f64() - b.f64())),
        }
    }

    /// `a + b`.
    fn add(&self, b: &V) -> Result<V, String> {
        match (self, b) {
            (V::Int(x), V::Int(y)) => x
                .checked_add(*y)
                .map(V::Int)
                .ok_or_else(|| "integer too large".to_string()),
            (V::Str(x), V::Str(y)) => Ok(V::Str(format!("{x}{y}"))),
            (V::Str(_), _) | (_, V::Str(_)) => Err(format!(
                "unsupported operand type(s) for +: '{}' and '{}'",
                self.type_name(),
                b.type_name()
            )),
            _ => Ok(V::Float(self.f64() + b.f64())),
        }
    }

    /// `a == b`: an int and a float compare exactly; text equals only text.
    fn eq(&self, b: &V) -> bool {
        match (self, b) {
            (V::Str(x), V::Str(y)) => x == y,
            (V::Str(_), _) | (_, V::Str(_)) => false,
            _ => cmp_num(self, b) == Some(std::cmp::Ordering::Equal),
        }
    }

    /// `a < b`; text and a number cannot be compared.
    fn lt(&self, b: &V) -> Result<bool, String> {
        match (self, b) {
            (V::Str(x), V::Str(y)) => Ok(x < y),
            (V::Str(_), _) | (_, V::Str(_)) => Err(format!(
                "'<' not supported between instances of '{}' and '{}'",
                self.type_name(),
                b.type_name()
            )),
            _ => Ok(cmp_num(self, b) == Some(std::cmp::Ordering::Less)),
        }
    }
}

/// Python's exact comparison of two numbers (an int is not rounded to a float first); None with NaN.
fn cmp_num(a: &V, b: &V) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let int_float = |i: i128, f: f64| -> Option<Ordering> {
        if f.is_nan() {
            return None;
        }
        if f >= 2f64.powi(127) {
            return Some(Ordering::Less);
        }
        if f < -(2f64.powi(127)) {
            return Some(Ordering::Greater);
        }
        let t = f.trunc();
        Some(i.cmp(&(t as i128)).then(if f > t {
            Ordering::Less
        } else if f < t {
            Ordering::Greater
        } else {
            Ordering::Equal
        }))
    };
    match (a, b) {
        (V::Int(x), V::Int(y)) => Some(x.cmp(y)),
        (V::Float(x), V::Float(y)) => x.partial_cmp(y),
        (V::Int(x), V::Float(y)) => int_float(*x, *y),
        (V::Float(x), V::Int(y)) => int_float(*y, *x).map(Ordering::reverse),
        _ => None,
    }
}

/// `sum(values)` as CPython 3.12+ adds: integers exactly while they fit a C long, then floats with Neumaier's
/// compensation (an int that fits a long is added to the float uncompensated), and past either, plain `+`.
pub fn sum(values: impl IntoIterator<Item = V>) -> Result<V, String> {
    enum Mode {
        Int(i128),
        Float(f64, f64),
        Plain(V),
    }
    let long = |i: i128| i64::try_from(i).is_ok();
    let mut mode = Mode::Int(0);
    for v in values {
        mode = match (mode, v) {
            (Mode::Int(acc), V::Int(i)) => match acc.checked_add(i) {
                Some(s) if long(s) => Mode::Int(s),
                _ => Mode::Plain(V::Int(acc).add(&V::Int(i))?),
            },
            (Mode::Int(acc), V::Float(f)) => Mode::Float(acc as f64 + f, 0.0),
            (Mode::Int(acc), v) => Mode::Plain(V::Int(acc).add(&v)?),
            (Mode::Float(total, c), V::Float(x)) => {
                let t = total + x;
                let c = if total.abs() >= x.abs() {
                    c + ((total - t) + x)
                } else {
                    c + ((x - t) + total)
                };
                Mode::Float(t, c)
            }
            (Mode::Float(total, c), V::Int(i)) if long(i) => Mode::Float(total + i as f64, c),
            (Mode::Float(total, _), v) => Mode::Plain(V::Float(total).add(&v)?),
            (Mode::Plain(acc), v) => Mode::Plain(acc.add(&v)?),
        };
    }
    Ok(match mode {
        Mode::Int(i) => V::Int(i),
        Mode::Float(total, c) => V::Float(if c != 0.0 && c.is_finite() { total + c } else { total }),
        Mode::Plain(v) => v,
    })
}

/// `number(value)`: `int(value, 0)`, else `float(value)`, else the text.
pub fn number(value: &str) -> Result<V, String> {
    match py::parse_int(value, true) {
        Int::Ok(i) => Ok(V::Int(i)),
        Int::TooBig => Err(format!("integer too large: {}", py::repr_str(value))),
        Int::Invalid => Ok(py::parse_float(value).map_or_else(|| V::Str(value.to_string()), V::Float)),
    }
}

/// A line's fields in order of first appearance (a later value of a key replaces the earlier one in its place).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row(pub Vec<(String, V)>);

impl Row {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn set(&mut self, key: &str, v: V) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some((_, old)) => *old = v,
            None => self.0.push((key.to_string(), v)),
        }
    }

    fn fields(line: &str) -> Result<Row, String> {
        let mut row = Row::default();
        for c in KV.captures_iter(line) {
            row.set(&c[1], number(&c[2])?);
        }
        Ok(row)
    }

    fn json(&self) -> Json {
        Json::Dict(self.0.iter().map(|(k, v)| (k.clone(), v.json())).collect())
    }
}

/// One BUDGET or XCM PERF window.
#[derive(Debug, Clone, PartialEq)]
pub struct Budget {
    /// `guest_<name>` for an XCM PERF line.
    pub name: String,
    pub guest: bool,
    pub source: String,
    pub fields: Row,
    /// p50, p95, p99 as the line gave them (an open bound `>x` is infinity).
    pub pct: [Option<f64>; 3],
}

/// One bench.c line.
#[derive(Debug, Clone, PartialEq)]
pub struct Bench {
    pub source: String,
    pub name: String,
    pub n: i128,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
}

/// What the logs hold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    /// The FRAME anchors' fields, each with its `source`.
    pub frames: Vec<Row>,
    pub budgets: Vec<Budget>,
    /// The display counter lines: ring, source, then the counters.
    pub display: Vec<Row>,
    pub benches: Vec<Bench>,
    /// Lines that held another process's line and were split (rule 1).
    pub split: usize,
    /// BUDGET and XCM PERF records skipped (rule 2).
    pub not_understood: usize,
}

const WANTED: [&str; 5] = [" FRAME ", " BUDGET ", "(display):", "bench:", "XCM PERF "];

/// The parts of a line, each a line of its own: split where `[pid] ` follows a character that is not whitespace.
pub fn split_run_together(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0;
    for m in PID.find_iter(line) {
        if m.start() > start && line[..m.start()].chars().next_back().is_some_and(|c| !py::is_space(c)) {
            parts.push(format!("{}\n", &line[start..m.start()]));
            start = m.start();
        }
    }
    parts.push(line[start..].to_string());
    parts
}

/// Whether a budget record's fields can be read as the summary reads them (rule 2): every `n=` of the line a
/// number, and, when n is not 0, a mean and a max that are numbers and bins that are integers, in every place the
/// line gives them (a later `n=4` of a line run on must not hide an `n=0BUDGET` before it).
fn understood(line: &str, fields: &Row) -> Result<bool, String> {
    let mut all: Vec<(String, V)> = Vec::new();
    for c in KV.captures_iter(line) {
        all.push((c[1].to_string(), number(&c[2])?));
    }
    let each = |key: &str, ok: &dyn Fn(&V) -> bool| all.iter().filter(|(k, _)| k == key).all(|(_, v)| ok(v));
    let Some(n) = fields.get("n") else { return Ok(true) };
    if !each("n", &V::is_number) {
        return Ok(false);
    }
    if !n.truthy() {
        return Ok(true);
    }
    let n_ok = match n {
        V::Float(f) => f.is_finite(),
        _ => true,
    };
    let bins = |v: &V| match v {
        V::Str(b) => b.split(',').all(|v| matches!(py::parse_int(v, false), Int::Ok(_))),
        _ => true,
    };
    let present = fields.get("mean").is_some() && fields.get("max").is_some();
    Ok(n_ok && present && each("mean", &V::is_number) && each("max", &V::is_number) && each("bins", &bins))
}

impl Parsed {
    /// Read one line (a part of one, after rule 1).
    fn line(&mut self, raw: &str, path: &str) -> Result<(), String> {
        if !WANTED.iter().any(|t| raw.contains(t)) {
            return Ok(());
        }
        let message;
        let mut line = raw;
        if line.contains("XCM PERF ") && line.trim_start_matches(py::is_space).starts_with('{') {
            match serde_json::from_str::<serde_json::Value>(line) {
                Ok(serde_json::Value::Object(o)) => {
                    message = o.get("message").map_or(String::new(), py_str);
                    line = &message;
                }
                _ => return Ok(()),
            }
        }
        if line.contains(" FRAME ") {
            let mut row = Row::fields(line)?;
            row.set("source", V::Str(path.into()));
            self.frames.push(row);
        } else if line.contains(" BUDGET ") || line.contains("XCM PERF ") {
            let guest = line.contains("XCM PERF ");
            let fields = Row::fields(line)?;
            let name = if guest {
                XCM_NAME.captures(line)
            } else {
                GPUD_NAME.captures(line)
            };
            if let Some(name) = name {
                let mut pct = [None; 3];
                let mut ok = true;
                for c in PCT.captures_iter(line) {
                    let Some(parsed) = py::parse_float(&c[3]) else {
                        ok = false;
                        continue;
                    };
                    let i = ["50", "95", "99"].iter().position(|p| *p == &c[1]).unwrap();
                    pct[i] = Some(if &c[2] == ">" || (guest && parsed > 1e12) {
                        f64::INFINITY
                    } else {
                        parsed
                    });
                }
                if ok && understood(line, &fields)? {
                    self.budgets.push(Budget {
                        name: format!("{}{}", if guest { "guest_" } else { "" }, &name[1]),
                        guest,
                        source: path.into(),
                        fields,
                        pct,
                    });
                } else {
                    self.not_understood += 1;
                }
            }
        } else if line.contains("(display):") {
            if let Some(c) = DISPLAY.captures(line) {
                let mut row = Row(vec![
                    ("ring".into(), V::Int(int(&c[1])?)),
                    ("source".into(), V::Str(path.into())),
                ]);
                for (name, m) in COUNTERS.iter().zip(DIGITS.find_iter(&c[2])) {
                    row.set(name, V::Int(int(m.as_str())?));
                }
                self.display.push(row);
            }
        }
        if let Some(c) = BENCH.captures(line) {
            let float = |s: &str| {
                py::parse_float(s).ok_or_else(|| format!("could not convert string to float: {}", py::repr_str(s)))
            };
            let n = int(&c[2])?;
            self.benches.push(Bench {
                source: path.into(),
                name: c[1].to_string(),
                n,
                median_ms: float(&c[3])? / 1000.0,
                p95_ms: float(&c[4])? / 1000.0,
                p99_ms: float(&c[5])? / 1000.0,
            });
        }
        Ok(())
    }
}

/// `int()` of a `\d+` match.
fn int(s: &str) -> Result<i128, String> {
    match py::parse_int(s, false) {
        Int::Ok(v) => Ok(v),
        Int::TooBig => Err(format!("integer too large: {}", py::repr_str(s))),
        Int::Invalid => Err(format!("invalid literal for int() with base 10: {}", py::repr_str(s))),
    }
}

/// `str(value)` of a parsed JSON value, as Python prints it.
fn py_str(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        v => py_repr(v),
    }
}

fn py_repr(v: &serde_json::Value) -> String {
    use serde_json::Value as J;
    match v {
        J::Null => "None".into(),
        J::Bool(b) => (if *b { "True" } else { "False" }).into(),
        J::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.to_string(),
            (_, Some(u), _) => u.to_string(),
            (_, _, Some(f)) => py::float_repr(f),
            _ => n.to_string(),
        },
        J::String(s) => py::repr_str(s),
        J::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        J::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", py::repr_str(k), py_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Read the logs, in order.
pub fn parse(paths: &[String]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    for path in paths {
        let mut lines = py::open_lines(path, true)?;
        while let Some(line) = lines.next_line().map_err(|e| read_error(&e, path))? {
            let json = line.contains("XCM PERF ") && line.trim_start_matches(py::is_space).starts_with('{');
            let parts = if json { vec![line] } else { split_run_together(&line) };
            if parts.len() > 1 {
                parsed.split += 1;
            }
            for part in parts {
                parsed.line(&part, path)?;
            }
        }
    }
    Ok(parsed)
}

fn read_error(e: &std::io::Error, path: &str) -> String {
    if e.raw_os_error().is_some() {
        py::os_error(e, path)
    } else {
        format!("{path}: {e}")
    }
}

/// One display ring's anchors.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSummary {
    pub ring: V,
    pub anchors: usize,
    /// The sum of the intervals' seconds: the integer 0 without intervals, as Python's `sum` gave it.
    pub sampled_seconds: V,
    pub sent: V,
    pub display_seq_per_s: Option<f64>,
    pub process_ms: [Option<f64>; 3],
    pub clock_offset_min_ms: Option<f64>,
    pub clock_offset_median_ms: Option<f64>,
    pub clock_offset_max_ms: Option<f64>,
    pub clock_offset_drift_ms: Option<f64>,
    /// shown, unknown, dropped, bad, seq_gaps, seq_gap_events, seq_repeats, seq_out_of_order.
    pub counters: Vec<(&'static str, V)>,
}

/// The value at `int(len * pct)` of the sorted values (the last one at most).
fn percentile(values: &[f64], pct: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let sorted = py::sorted_f(values.to_vec());
    Some(sorted[((sorted.len() as f64 * pct) as usize).min(sorted.len() - 1)])
}

/// Each display ring's anchors (by ring), in order of recv_ns.
pub fn frame_summary(frames: &[Row]) -> Result<Vec<FrameSummary>, String> {
    let ring_of = |f: &Row| f.get("ring").cloned().unwrap_or(V::Int(-1));
    // The set of rings: equal values once (1 and 1.0 are one ring, the first seen), NaN never equal.
    let mut rings: Vec<V> = Vec::new();
    for f in frames {
        let r = ring_of(f);
        if !rings.iter().any(|x| x.eq(&r)) {
            rings.push(r);
        }
    }
    let rings = py::try_sort(rings, &mut |a: &V, b: &V| a.lt(b))?;
    let mut summaries = Vec::new();
    for ring in rings {
        let rows: Vec<&Row> = frames.iter().filter(|f| ring_of(f).eq(&ring)).collect();
        let key = |f: &&Row| f.get("recv_ns").cloned().unwrap_or(V::Int(0));
        let rows = py::try_sort(rows, &mut |a: &&Row, b: &&Row| key(a).lt(&key(b)))?;
        let mut process = Vec::new();
        let mut offsets = Vec::new();
        for f in &rows {
            if let (Some(done), Some(recv)) = (f.get("done_ns"), f.get("recv_ns")) {
                process.push(done.sub(recv)?.f64() / 1e6);
            }
        }
        for f in &rows {
            if let (Some(recv), Some(guest)) = (f.get("recv_ns"), f.get("guest_ns")) {
                offsets.push(recv.sub(guest)?.f64() / 1e6);
            }
        }
        let mut intervals: Vec<(f64, Row)> = Vec::new();
        for pair in rows.windows(2) {
            let (previous, current) = (pair[0], pair[1]);
            let dt = key(&current).sub(&key(&previous))?.f64() / 1e9;
            if dt <= 0.0 {
                continue;
            }
            let mut item = Row::default();
            for k in COUNTERS {
                if let (Some(p), Some(c)) = (previous.get(k), current.get(k)) {
                    item.set(k, c.sub(p)?);
                }
            }
            if item.get("sent").is_none() {
                if let (Some(shown), Some(unknown)) = (item.get("shown"), item.get("unknown")) {
                    let sent = shown.add(unknown)?;
                    item.set("sent", sent);
                }
            }
            intervals.push((dt, item));
        }
        let duration = sum(intervals.iter().map(|(dt, _)| V::Float(*dt)))?;
        let counter = |k: &str| sum(intervals.iter().map(|(_, i)| i.get(k).cloned().unwrap_or(V::Int(0))));
        let sent = counter("sent")?;
        let mut counters = Vec::new();
        for k in &COUNTERS[2..] {
            counters.push((*k, counter(k)?));
        }
        summaries.push(FrameSummary {
            ring,
            anchors: rows.len(),
            display_seq_per_s: duration.truthy().then(|| sent.f64() / duration.f64()),
            sampled_seconds: duration,
            sent,
            process_ms: [
                percentile(&process, 0.50),
                percentile(&process, 0.95),
                percentile(&process, 0.99),
            ],
            clock_offset_min_ms: py::min_f(offsets.iter().copied()),
            clock_offset_median_ms: percentile(&offsets, 0.50),
            clock_offset_max_ms: py::max_f(offsets.iter().copied()),
            clock_offset_drift_ms: (offsets.len() > 1).then(|| offsets[offsets.len() - 1] - offsets[0]),
            counters,
        });
    }
    Ok(summaries)
}

/// One budget metric over all its windows.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetSummary {
    pub name: String,
    /// Windows with samples (n not 0).
    pub windows: usize,
    pub n: i128,
    pub mean_ms: Option<f64>,
    pub max_ms: Option<f64>,
    /// With bins in every window.
    pub binned: Option<Binned>,
    /// Without: the worst window's p50, p95, p99.
    pub worst: [Option<f64>; 3],
}

impl BudgetSummary {
    pub fn percentiles(&self) -> &'static str {
        if self.binned.is_some() {
            "whole-run bin upper bounds"
        } else {
            "worst reported window; no whole-run percentile without bins"
        }
    }
}

/// A metric's windows' bins summed: the counts, the bins' edges, and p50, p95, p99 as bin upper edges.
#[derive(Debug, Clone, PartialEq)]
pub struct Binned {
    pub bins: Vec<i128>,
    pub edges: &'static [f64],
    pub p: [Option<f64>; 3],
}

/// The upper edge of the bin that holds the pct-th percentile (None without samples).
pub fn binned_percentile(bins: &[i128], pct: i128, edges: &[f64]) -> Option<f64> {
    let total: i128 = bins.iter().sum();
    if total == 0 {
        return None;
    }
    let want = (total * pct + 99).div_euclid(100);
    let mut seen = 0;
    for (count, edge) in bins.iter().zip(edges) {
        seen += count;
        if seen >= want {
            return Some(*edge);
        }
    }
    None
}

/// `int(n)` of an understood record's n.
fn n_of(b: &Budget) -> i128 {
    match b.fields.get("n") {
        Some(V::Int(i)) => *i,
        Some(V::Float(f)) => f.trunc() as i128,
        _ => 0,
    }
}

/// Each budget metric (by name).
pub fn budget_summary(budgets: &[Budget]) -> Result<Vec<BudgetSummary>, String> {
    let mut names: Vec<&str> = budgets.iter().map(|b| b.name.as_str()).collect();
    names.sort();
    names.dedup();
    let mut result = Vec::new();
    for name in names {
        let rows: Vec<&Budget> = budgets
            .iter()
            .filter(|b| b.name == name && b.fields.get("n").is_some_and(V::truthy))
            .collect();
        let n: i128 = rows.iter().map(|b| n_of(b)).sum();
        let field = |b: &Budget, k: &str| b.fields.get(k).map_or(f64::NAN, V::f64);
        let mean_ms = if n != 0 {
            py::fsum(rows.iter().map(|b| field(b, "mean") * n_of(b) as f64)).map(|s| s / n as f64)
        } else {
            None
        };
        let max_ms = py::max_f(rows.iter().map(|b| field(b, "max")));
        let binned: Vec<&&Budget> = rows
            .iter()
            .filter(|b| matches!(b.fields.get("bins"), Some(V::Str(_))))
            .collect();
        let mut item = BudgetSummary {
            name: name.into(),
            windows: rows.len(),
            n,
            mean_ms,
            max_ms,
            binned: None,
            worst: [None; 3],
        };
        if !binned.is_empty() && binned.iter().map(|b| n_of(b)).sum::<i128>() == n {
            let edges: &'static [f64] = if rows[0].guest { &XCM_EDGES_MS } else { &EDGES_MS };
            let mut bins = vec![0i128; edges.len()];
            for row in binned {
                let Some(V::Str(text)) = row.fields.get("bins") else {
                    unreachable!()
                };
                let values: Vec<i128> = text
                    .split(',')
                    .map(|v| match py::parse_int(v, false) {
                        Int::Ok(i) => i,
                        _ => unreachable!("an understood record's bins are integers"),
                    })
                    .collect();
                if values.len() != bins.len() || values.iter().sum::<i128>() != n_of(row) {
                    return Err(format!("bad budget bins for {name} in {}", row.source));
                }
                for (a, b) in bins.iter_mut().zip(values) {
                    *a += b;
                }
            }
            let p = [50, 95, 99].map(|pct| binned_percentile(&bins, pct, edges));
            item.binned = Some(Binned { bins, edges, p });
        } else {
            for i in 0..3 {
                item.worst[i] = py::max_f(rows.iter().filter_map(|b| b.pct[i]));
            }
        }
        result.push(item);
    }
    Ok(result)
}

/// A time or a rate in the report: `n/a`, `>100.000` for the open bin, else three places (`<=` before a bin bound).
fn fmt_ms(value: Option<f64>, bound: bool) -> String {
    match value {
        None => "n/a".into(),
        Some(v) if v.is_infinite() => ">100.000".into(),
        Some(v) => format!("{}{}", if bound { "<=" } else { "" }, py::fixed(v, 3)),
    }
}

fn edges_text(edges: &[f64]) -> String {
    edges
        .iter()
        .map(|&e| if e.is_infinite() { "inf".to_string() } else { py::g(e) })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The Markdown report.
pub fn render(frames: &[FrameSummary], budgets: &[BudgetSummary], benches: &[Bench]) -> String {
    let mut lines: Vec<String> = vec![
        "# Beringia frame-budget report".into(),
        "".into(),
        "## Display clock anchors".into(),
        "".into(),
        "Rates cover intervals between sampled anchors. They count display seq messages, not proof of changed pixels. \
         `recv-guest` is clock offset plus transport delay, not absolute latency."
            .into(),
        "".into(),
        "| ring | anchors | sampled s | display seq/s | shown | unknown | dropped | bad | seq gaps | repeats | \
         out-of-order | process p50 ms | p95 ms | p99 ms |"
            .into(),
        "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|".into(),
    ];
    for s in frames {
        let c = |k: &str| s.counters.iter().find(|(n, _)| *n == k).unwrap().1.text();
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            s.ring.text(),
            s.anchors,
            py::fixed(s.sampled_seconds.f64(), 3),
            fmt_ms(s.display_seq_per_s, false),
            c("shown"),
            c("unknown"),
            c("dropped"),
            c("bad"),
            c("seq_gaps"),
            c("seq_repeats"),
            c("seq_out_of_order"),
            fmt_ms(s.process_ms[0], false),
            fmt_ms(s.process_ms[1], false),
            fmt_ms(s.process_ms[2], false),
        ));
    }
    if frames.is_empty() {
        lines.push("| n/a | 0 | 0 | n/a | 0 | 0 | 0 | 0 | 0 | 0 | 0 | n/a | n/a | n/a |".into());
    }
    lines.extend([
        "".into(),
        "## Operation budgets".into(),
        "".into(),
        format!("gpud bin edges (ms): {}.", edges_text(&EDGES_MS)),
        format!("guest XCM bin edges (ms): {}.", edges_text(&XCM_EDGES_MS)),
        "".into(),
        "| metric | windows | n | mean ms | p50 ms | p95 ms | p99 ms | max ms | percentile basis |".into(),
        "|---|---:|---:|---:|---:|---:|---:|---:|---|".into(),
    ]);
    for b in budgets {
        let p = match &b.binned {
            Some(b) => b.p,
            None => b.worst,
        };
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            b.name,
            b.windows,
            b.n,
            fmt_ms(b.mean_ms, false),
            fmt_ms(p[0], true),
            fmt_ms(p[1], true),
            fmt_ms(p[2], true),
            fmt_ms(b.max_ms, false),
            b.percentiles()
        ));
    }
    if !benches.is_empty() {
        lines.extend([
            "".into(),
            "## bench.c measurements".into(),
            "".into(),
            "| source | metric | n | median ms | p95 ms | p99 ms |".into(),
            "|---|---|---:|---:|---:|---:|".into(),
        ]);
        for b in benches {
            lines.push(format!(
                "| {} | {} | {} | {} | {} | {} |",
                b.source,
                b.name,
                b.n,
                py::fixed(b.median_ms, 3),
                py::fixed(b.p95_ms, 3),
                py::fixed(b.p99_ms, 3)
            ));
        }
    }
    lines.join("\n") + "\n"
}

/// `json_safe`: an infinity becomes the text "inf" or "-inf" (and NaN "-inf", as `value > 0` was false for it).
fn json_safe(v: Json) -> Json {
    match v {
        Json::Float(f) if !f.is_finite() => Json::Str(if f > 0.0 { "inf" } else { "-inf" }.into()),
        Json::List(items) => Json::List(items.into_iter().map(json_safe).collect()),
        Json::Dict(items) => Json::Dict(items.into_iter().map(|(k, v)| (k, json_safe(v))).collect()),
        v => v,
    }
}

fn opt_f(v: Option<f64>) -> Json {
    Json::opt(v, Json::Float)
}

/// The --json report: the frame summaries (without their rows and intervals), the budgets, the display counters,
/// the bench lines and every FRAME anchor.
pub fn report_json(parsed: &Parsed, frames: &[FrameSummary], budgets: &[BudgetSummary]) -> Json {
    let frames = frames
        .iter()
        .map(|s| {
            let mut items: Vec<(String, Json)> = vec![
                ("ring".into(), s.ring.json()),
                ("anchors".into(), Json::Int(s.anchors as i128)),
                ("sampled_seconds".into(), s.sampled_seconds.json()),
                ("sent".into(), s.sent.json()),
                ("display_seq_per_s".into(), opt_f(s.display_seq_per_s)),
                ("process_p50_ms".into(), opt_f(s.process_ms[0])),
                ("process_p95_ms".into(), opt_f(s.process_ms[1])),
                ("process_p99_ms".into(), opt_f(s.process_ms[2])),
                ("clock_offset_min_ms".into(), opt_f(s.clock_offset_min_ms)),
                ("clock_offset_median_ms".into(), opt_f(s.clock_offset_median_ms)),
                ("clock_offset_max_ms".into(), opt_f(s.clock_offset_max_ms)),
                ("clock_offset_drift_ms".into(), opt_f(s.clock_offset_drift_ms)),
            ];
            items.extend(s.counters.iter().map(|(k, v)| (k.to_string(), v.json())));
            Json::Dict(items)
        })
        .collect();
    let budgets = budgets
        .iter()
        .map(|b| {
            let mut items: Vec<(String, Json)> = vec![
                ("name".into(), Json::Str(b.name.clone())),
                ("windows".into(), Json::Int(b.windows as i128)),
                ("n".into(), Json::Int(b.n)),
                ("mean_ms".into(), opt_f(b.mean_ms)),
                ("max_ms".into(), opt_f(b.max_ms)),
            ];
            match &b.binned {
                Some(Binned { bins, edges, p }) => {
                    items.push(("bins".into(), Json::List(bins.iter().map(|&b| Json::Int(b)).collect())));
                    items.push((
                        "bin_edges_ms".into(),
                        Json::List(edges.iter().map(|&e| Json::Float(e)).collect()),
                    ));
                    for (pct, v) in ["p50_ms", "p95_ms", "p99_ms"].iter().zip(p) {
                        items.push((pct.to_string(), opt_f(*v)));
                    }
                }
                None => {
                    for (pct, v) in ["p50", "p95", "p99"].iter().zip(&b.worst) {
                        items.push((format!("{pct}_worst_window_ms"), opt_f(*v)));
                    }
                }
            }
            items.push(("percentiles".into(), Json::Str(b.percentiles().into())));
            Json::Dict(items)
        })
        .collect();
    let bench = parsed
        .benches
        .iter()
        .map(|b| {
            Json::dict([
                ("source", Json::Str(b.source.clone())),
                ("name", Json::Str(b.name.clone())),
                ("n", Json::Int(b.n)),
                ("median_ms", Json::Float(b.median_ms)),
                ("p95_ms", Json::Float(b.p95_ms)),
                ("p99_ms", Json::Float(b.p99_ms)),
            ])
        })
        .collect();
    json_safe(Json::dict([
        ("frames", Json::List(frames)),
        ("budgets", Json::List(budgets)),
        (
            "display_counters",
            Json::List(parsed.display.iter().map(Row::json).collect()),
        ),
        ("bench", Json::List(bench)),
        (
            "frame_anchors",
            Json::List(parsed.frames.iter().map(Row::json).collect()),
        ),
    ]))
}

/// A field as csv's QUOTE_MINIMAL writes it.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The --csv file: `source`, then every other key of the anchors (sorted); a row per anchor, "" where it has no
/// such key; \r\n line ends.
pub fn anchors_csv(frames: &[Row]) -> String {
    let mut keys: Vec<&str> = frames
        .iter()
        .flat_map(|f| f.0.iter().map(|(k, _)| k.as_str()))
        .filter(|k| *k != "source")
        .collect();
    keys.sort();
    keys.dedup();
    let mut header = vec!["source"];
    header.extend(&keys);
    let mut out = header.iter().map(|k| csv_field(k)).collect::<Vec<_>>().join(",") + "\r\n";
    for f in frames {
        let row: Vec<String> = header
            .iter()
            .map(|k| csv_field(&f.get(k).map(V::text).unwrap_or_default()))
            .collect();
        out += &(row.join(",") + "\r\n");
    }
    out
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        "line"
    } else {
        "lines"
    }
}

/// `beringia perf frame-budget LOG... [--csv FRAMES.csv] [--json REPORT.json]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let fail = |err: &mut dyn Write, e: String| {
        let _ = writeln!(err, "frame-budget: {e}");
        1
    };
    let parsed = match parse(&args.positional) {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    let summaries = frame_summary(&parsed.frames).and_then(|f| Ok((f, budget_summary(&parsed.budgets)?)));
    let (frames, budgets) = match summaries {
        Ok(s) => s,
        Err(e) => return fail(err, e),
    };
    let _ = out.write_all(render(&frames, &budgets, &parsed.benches).as_bytes());
    let _ = out.flush();
    if let Some(path) = args.get("--csv").filter(|p| !p.is_empty()) {
        if let Err(e) = fs::write(path, anchors_csv(&parsed.frames)) {
            return fail(err, py::os_error(&e, path));
        }
    }
    if let Some(path) = args.get("--json").filter(|p| !p.is_empty()) {
        let text = py::dumps(&report_json(&parsed, &frames, &budgets), 2, false) + "\n";
        if let Err(e) = fs::write(path, text) {
            return fail(err, py::os_error(&e, path));
        }
    }
    if parsed.split > 0 {
        let _ = writeln!(
            err,
            "frame-budget: {} {} had another line run into them; read apart",
            parsed.split,
            plural(parsed.split)
        );
    }
    if parsed.not_understood > 0 {
        let _ = writeln!(
            err,
            "frame-budget: {} {} not understood (skipped)",
            parsed.not_understood,
            plural(parsed.not_understood)
        );
    }
    if parsed.frames.is_empty() && parsed.budgets.is_empty() && parsed.benches.is_empty() {
        let _ = writeln!(err, "no FRAME, BUDGET or bench records found");
        return 1;
    }
    0
}
