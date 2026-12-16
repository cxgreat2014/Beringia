// SPDX-License-Identifier: GPL-2.0-only
//! The console (console.log, console-run.log or trace.txt): the run's own lines, their clock, the phases it shows,
//! launchd's calendar lines and the loader's statistics.
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use super::py::{self, V};
use super::{event, missing, rx, R};

/// A console line: its index among the run's lines, its printk seconds (None in a trace.txt), its message without
/// the "beringia: " prefix.
#[derive(Clone, Debug)]
pub struct Line {
    pub n: usize,
    pub t: Option<f64>,
    pub msg: String,
}

/// How the console's lines map to g.
#[derive(Clone, Debug)]
pub struct Clock {
    /// "system-event", "vstart", "trace" or "none".
    pub method: &'static str,
    /// The printk seconds at g 0.
    pub t0: Option<f64>,
    pub n: usize,
    pub latency_median: Option<f64>,
}

impl Clock {
    pub fn to_v(&self) -> V {
        let mut d = V::Dict(vec![
            ("method".into(), V::str(self.method)),
            ("t0".into(), V::opt(self.t0)),
            ("n".into(), V::Int(self.n as i128)),
        ]);
        if let Some(l) = self.latency_median {
            d.set("latency_median", V::Float(l));
        }
        d
    }
}

pub struct Rx {
    printk: Regex,
    begins: Regex,
    pub vstart: Regex,
    pub sysev: Regex,
    stats: Regex,
    /// (key, pattern, what the missing phase's reason names).
    pub events: Vec<(&'static str, Regex, &'static str)>,
    pub launchd_console: Regex,
    launchd_wall: Regex,
    sysev_task: Regex,
}

pub fn rxs() -> &'static Rx {
    static RX: OnceLock<Rx> = OnceLock::new();
    RX.get_or_init(|| Rx {
        printk: rx(r"^\[\s*(\d+\.\d+)\]\s(.*)$"),
        begins: rx(r"beringia: run (\S+) begins"),
        vstart: rx(r"^xnu: entering vstart"),
        sysev: rx(r"\[System Event\] \[(\d+)\]"),
        stats: rx(r"^xnu: cpu (\d+): ([\d.]+) s, idle ([\d.]+)% \((\d+)/s\), timer (\d+)/s \((?:later|same) \d+/s\), ipi (\d+)/s, irq (\d+)/s, yield (\d+)/s, other (\d+)/s"),
        events: vec![
            ("kernel", rx(r"^xnu: entering vstart"), "xnu: entering vstart"),
            ("bsd_root", rx(r"^xnu\d*: BSD root: "), "BSD root:"),
            (
                "launchd",
                rx(r"load_init_program: attempting to load /sbin/launchd"),
                "load_init_program /sbin/launchd",
            ),
            ("windowserver", rx(r"\bWindowServer\b"), "the first line naming WindowServer"),
            ("loginwindow", rx(r"\bloginwindow\b"), "the first line naming loginwindow"),
        ],
        launchd_console: rx(r"com\.apple\.xpc\.launchd\|\S+ \S+ (?:\(([^)]*)\) )?<\w+>: (.*)$"),
        launchd_wall: rx(
            r"com\.apple\.xpc\.launchd\|(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d+)?) (?:\(([^)]*)\) )?<\w+>: (.*)$",
        ),
        sysev_task: rx(r"\[System Event\] \[(\d+)\] \[\w+\] \[Subsystem: launchd\] \[Event: ([^\]]+)\] (.*)$"),
    })
}

/// An int's digits as a float (`int(s) / 1e9` divides the int's nearest float).
pub fn digits_f64(s: &str) -> f64 {
    s.parse().unwrap()
}

/// The run's own lines (from its "beringia: run ID begins" to the next run's, if the file names runs).
pub fn read_console(lines: &[String], run_id: &str) -> Vec<Line> {
    let r = rxs();
    let (mut before, mut mine, mut state) = (Vec::new(), Vec::new(), 0);
    for raw in lines {
        let raw = raw.trim_end_matches('\n').trim_end_matches('\r');
        let (t, msg) = match r.printk.captures(raw) {
            Some(m) => (Some(py::float(&m[1]).unwrap()), m.get(2).unwrap().as_str()),
            None => (None, raw),
        };
        let msg = msg
            .strip_prefix("beringia: ")
            .unwrap_or(msg)
            .trim_end_matches('\r')
            .to_string();
        if let Some(b) = r.begins.captures(raw) {
            if !run_id.is_empty() && &b[1] == run_id {
                state = 1;
                mine.clear();
                continue;
            }
            if state == 1 {
                break;
            }
        }
        if state == 1 { &mut mine } else { &mut before }.push((t, msg));
    }
    let rows = if state == 1 { mine } else { before };
    rows.into_iter()
        .enumerate()
        .map(|(n, (t, msg))| Line { n, t, msg })
        .collect()
}

pub fn console_clock(lines: &[Line]) -> Clock {
    let r = rxs();
    let timed: Vec<&Line> = lines.iter().filter(|l| l.t.is_some()).collect();
    if timed.is_empty() {
        let method = if lines.is_empty() { "none" } else { "trace" };
        return Clock {
            method,
            t0: None,
            n: 0,
            latency_median: None,
        };
    }
    let mut c = Vec::new();
    for l in &timed {
        if let Some(m) = r.sysev.captures(&l.msg) {
            c.push(l.t.unwrap() - digits_f64(&m[1]) / 1e9);
        }
    }
    if !c.is_empty() {
        let min = c
            .iter()
            .copied()
            .fold(f64::NAN, |a, b| if a.is_nan() || b < a { b } else { a });
        return Clock {
            method: "system-event",
            t0: Some(min),
            n: c.len(),
            latency_median: Some(py::median(&c) - min),
        };
    }
    match timed.iter().find(|l| r.vstart.is_match(&l.msg)) {
        Some(l) => Clock {
            method: "vstart",
            t0: l.t,
            n: 0,
            latency_median: None,
        },
        None => Clock {
            method: "none",
            t0: None,
            n: 0,
            latency_median: None,
        },
    }
}

/// A CPU number's digits for comparing by value: no leading zeros.
fn cpu_key(s: &str) -> (usize, String) {
    let d = s.trim_start_matches('0');
    let d = if d.is_empty() { "0" } else { d };
    (d.len(), d.to_string())
}

/// One interval of the loader's statistics: its first line's index, its seconds, each CPU's (idle %, world switches
/// a second) by CPU number.
pub struct Block {
    pub line: usize,
    pub secs: f64,
    pub cpus: Vec<((usize, String), f64, i128)>,
}

fn int(s: &str) -> R<i128> {
    s.parse()
        .map_err(|_| format!("OverflowError: the number {s} is too large"))
}

fn float(s: &str) -> R<f64> {
    py::float(s).ok_or_else(|| format!("ValueError: could not convert string to float: {}", py::repr_str(s)))
}

/// The loader's statistics, a block per interval (a CPU number not above the one before starts a block).
pub fn stats_blocks(lines: &[Line]) -> R<Vec<Block>> {
    let r = rxs();
    let mut blocks: Vec<Block> = Vec::new();
    let mut prev: Option<(usize, String)> = None;
    for l in lines {
        let Some(m) = r.stats.captures(&l.msg) else { continue };
        let cpu = cpu_key(&m[1]);
        if prev.as_ref().is_none_or(|p| cpu <= *p) {
            blocks.push(Block {
                line: l.n,
                secs: float(&m[2])?,
                cpus: Vec::new(),
            });
        }
        prev = Some(cpu.clone());
        let idle = float(&m[3])?;
        let mut switches = 0i128;
        for i in 4..10 {
            switches += int(&m[i])?;
        }
        let b = blocks.last_mut().unwrap();
        match b.cpus.iter_mut().find(|c| c.0 == cpu) {
            Some(c) => (c.1, c.2) = (idle, switches),
            None => b.cpus.push((cpu, idle, switches)),
        }
    }
    Ok(blocks)
}

/// (line index, g) of the lines whose g a trace.txt shows: vstart, System Event lines, statistics blocks.
pub fn anchors(lines: &[Line]) -> R<Vec<(usize, f64)>> {
    let r = rxs();
    let mut a: Vec<(usize, f64)> = lines
        .iter()
        .filter(|l| r.vstart.is_match(&l.msg))
        .take(1)
        .map(|l| (l.n, 0.0))
        .collect();
    for l in lines {
        if let Some(m) = r.sysev.captures(&l.msg) {
            a.push((l.n, digits_f64(&m[1]) / 1e9));
        }
    }
    let mut g = 0.0;
    for b in stats_blocks(lines)? {
        g += b.secs;
        a.push((b.line, g));
    }
    a.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.partial_cmp(&y.1).unwrap_or(Ordering::Equal)));
    Ok(a)
}

/// (g, lo, hi) of a console line; hi is None after the last anchor.
pub fn line_g(line: &Line, clock: &Clock, anchors: &[(usize, f64)]) -> (f64, f64, Option<f64>) {
    if let (Some(t0), Some(t)) = (clock.t0, line.t) {
        let g = t - t0;
        return (g, g, Some(g));
    }
    // max() and min() keep the first of equal values
    let mut lo: Option<f64> = None;
    let mut hi: Option<f64> = None;
    for &(n, g) in anchors {
        if n <= line.n && lo.is_none_or(|x| g > x) {
            lo = Some(g);
        }
        if n >= line.n && hi.is_none_or(|x| g < x) {
            hi = Some(g);
        }
    }
    let lo = lo.unwrap_or(0.0);
    match hi {
        None => (lo, lo, None),
        Some(hi) => ((lo + hi) / 2.0, lo, Some(hi)),
    }
}

/// The console's phases, in CONSOLE_EVENTS' order; in a trace.txt, lo and hi are the anchors around the line.
pub fn console_events(lines: &[Line], clock: &Clock) -> R<V> {
    let r = rxs();
    let anchors = if clock.method == "trace" {
        anchors(lines)?
    } else {
        Vec::new()
    };
    let mut ev = V::Dict(Vec::new());
    for (key, pattern, what) in &r.events {
        let Some(hit) = lines.iter().find(|l| pattern.is_match(&l.msg)) else {
            ev.set(key, missing(&format!("console 里没有“{what}”")));
            continue;
        };
        if clock.method == "trace" && *key == "kernel" {
            ev.set(
                key,
                event(0.0, "trace", &hit.msg, None, None, "trace.txt 没有主机时间：按定义取 0"),
            );
            continue;
        }
        let (g, lo, hi) = line_g(hit, clock, &anchors);
        let e = match hi {
            None => event(
                lo,
                clock.method,
                &hit.msg,
                Some(lo),
                Some(lo),
                "在最后一个锚点之后，只有下界",
            ),
            Some(hi) => {
                let source = if clock.method != "trace" { "console" } else { "trace" };
                event(g, source, &hit.msg, Some(lo), Some(hi), "")
            }
        };
        ev.set(key, e);
    }
    Ok(ev)
}

/// `_naive`: launchd's "YYYY-MM-DD HH:MM:SS[.frac]" as seconds, the calendar taken as UTC.
fn naive(s: &str) -> R<f64> {
    let (headpart, frac) = s.split_once('.').unwrap_or((s, ""));
    let secs = py::timegm_space(headpart)?;
    let frac = if frac.is_empty() {
        0.0
    } else {
        py::int_over_pow10(frac).unwrap()
    };
    Ok(secs as f64 + frac)
}

/// launchd's console lines carry its own calendar time, which a backlogged console does not delay; a boot task's line
/// and its "[System Event] [mach ns] ... [Event: label] msg" twin give the calendar's offset from g (in whole
/// half-hours apart where launchd switched from UTC to the local zone). (key, event) of the lines WALL_EVENTS names;
/// none without such pairs.
pub fn launchd_wall_events(lines: &[Line], clock: &Clock) -> R<Vec<(&'static str, V)>> {
    let r = rxs();
    let mut sysev: HashMap<(String, String), f64> = HashMap::new();
    for l in lines {
        if let Some(m) = r.sysev_task.captures(&l.msg) {
            let key = (m[2].to_string(), m[3].trim_end_matches(py::is_space).to_string());
            sysev.entry(key).or_insert(digits_f64(&m[1]) / 1e9);
        }
    }
    let mut walls: Vec<(f64, String, &Line)> = Vec::new();
    let mut offs = Vec::new();
    for l in lines {
        let Some(m) = r.launchd_wall.captures(&l.msg) else {
            continue;
        };
        let w = naive(&m[1])?;
        let msg = m[3].trim_end_matches(py::is_space).to_string();
        // a line without "(label)" pairs with a twin whose label is None: there is none
        if let Some(label) = m.get(2) {
            let key = (label.as_str().to_string(), msg.clone());
            if let Some(g) = sysev.get(&key) {
                offs.push(w - g);
            }
        }
        walls.push((w, msg, l));
    }
    if offs.is_empty() {
        return Ok(Vec::new());
    }
    let base = offs[0];
    let folded: Vec<f64> = offs
        .iter()
        .map(|o| o - py::round0((o - base) / 1800.0) * 1800.0)
        .collect();
    let off = py::median(&folded);
    let anchors = if clock.method == "trace" {
        anchors(lines)?
    } else {
        Vec::new()
    };
    let mut ev = Vec::new();
    if let Some((w, _, l)) = walls.iter().find(|(_, msg, _)| msg.starts_with("Got first unlock")) {
        let reference = line_g(l, clock, &anchors).0;
        let mut g = w - off;
        g -= py::round0((g - reference) / 1800.0) * 1800.0;
        let n = offs.len();
        ev.push((
            "first_unlock",
            event(
                g,
                "launchd calendar",
                &format!("launchd: Got first unlock ({n} pairs)"),
                None,
                None,
                &format!("launchd 自己的日历时间，经 {n} 对 boot task 换到 g；timed 的日历回拨未校正"),
            ),
        ));
    }
    Ok(ev)
}

/// The hosted CPUs' busy share per statistics interval.
#[derive(Clone, Debug)]
pub struct Cpu {
    pub g0: f64,
    pub g1: f64,
    pub busy: f64,
    pub per_cpu: Vec<f64>,
    /// An int when the mean is whole (statistics.mean of ints), else a float.
    pub switches: V,
}

impl Cpu {
    pub fn to_v(&self) -> V {
        V::Dict(vec![
            ("g0".into(), V::Float(self.g0)),
            ("g1".into(), V::Float(self.g1)),
            ("busy".into(), V::Float(self.busy)),
            (
                "per_cpu".into(),
                V::List(self.per_cpu.iter().map(|x| V::Float(*x)).collect()),
            ),
            ("switches".into(), self.switches.clone()),
        ])
    }
}

pub fn cpu_intervals(lines: &[Line], clock: &Clock) -> R<Vec<Cpu>> {
    let mut out = Vec::new();
    let mut g = 0.0;
    for b in stats_blocks(lines)? {
        let line = &lines[b.line];
        let g1 = match (clock.t0, line.t) {
            (Some(t0), Some(t)) => t - t0,
            _ => g + b.secs,
        };
        g = g1;
        let mut order: Vec<&((usize, String), f64, i128)> = b.cpus.iter().collect();
        order.sort_by(|a, b| a.0.cmp(&b.0));
        let per: Vec<f64> = order.iter().map(|c| py::round(100.0 - c.1, 2)).collect();
        let switches = match py::mean_ints(&order.iter().map(|c| c.2).collect::<Vec<_>>()) {
            V::Float(f) => V::Float(py::round(f, 1)),
            whole => whole,
        };
        out.push(Cpu {
            g0: py::round(g1 - b.secs, 3),
            g1: py::round(g1, 3),
            busy: py::round(py::mean_floats(&per), 2),
            per_cpu: per,
            switches,
        });
    }
    Ok(out)
}

/// (time-weighted busy share, the share of [a, b] the intervals cover) of the hosted CPUs between g a and b.
pub fn busy_between(cpu: &[Cpu], a: f64, b: f64) -> (Option<f64>, f64) {
    if cpu.is_empty() || b <= a {
        return (None, 0.0);
    }
    let (mut tot, mut cov) = (0.0, 0.0);
    for c in cpu {
        let o = b.min(c.g1) - a.max(c.g0);
        if o > 0.0 {
            tot += o * c.busy;
            cov += o;
        }
    }
    if cov <= 0.0 {
        return (None, 0.0);
    }
    (Some(py::round(tot / cov, 4)), py::round(cov / (b - a), 3))
}
