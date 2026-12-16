// SPDX-License-Identifier: GPL-2.0-only
//! The unified log (unifiedlog.jsonl[.gz], from beringia debug harvest) and its clock: the timesync records, timed's
//! settimeofday lines, or launchd lines that the console shows too.
use std::collections::HashMap;
use std::io::BufRead;
use std::sync::OnceLock;

use regex::Regex;

use super::console::{self, Clock, Line};
use super::py::{self, V};
use super::{event, missing, rx, AMBIGUOUS, R};

pub const LW_STARTED: &str = "Login Window Application Started";
pub const DESKTOP_READY: &str = "DeskTopReady notification received";
const SETTIMEOFDAY: &str = "cmd,apply,src,settimeofday";

struct Rx {
    login_state: Regex,
    timed_apply: Regex,
}

fn rxs() -> &'static Rx {
    static RX: OnceLock<Rx> = OnceLock::new();
    RX.get_or_init(|| Rx {
        login_state: rx(r"login state: (\w+)"),
        timed_apply: rx(r"cmd,apply,src,settimeofday,.*?,mach,(\d+),adjust,(-?[\d.]+),success,1,after_m,(\d+)"),
    })
}

/// One boot's lines.
#[derive(Default)]
pub struct Boot {
    pub n: usize,
    /// Each process's first calendar time, in the order the processes first appear.
    pub first: Vec<(String, f64)>,
    first_at: HashMap<String, usize>,
    /// All calendar times of each process (by the last part of its path).
    pub times: Vec<(String, Vec<f64>)>,
    times_at: HashMap<String, usize>,
    /// loginwindow's milestones: (calendar time, message); `lw_other` when one of them was not a string, which
    /// ulog_events cannot search.
    pub lw: Vec<(f64, String)>,
    pub lw_other: bool,
    pub timed: Vec<(f64, String)>,
    /// One of timed's settimeofday lines was not a string, which timed_steps cannot search.
    pub timed_other: bool,
    pub launchd: HashMap<String, Vec<f64>>,
    pub wmin: Option<f64>,
    pub wmax: Option<f64>,
}

impl Boot {
    pub fn first_of(&self, p: &str) -> Option<f64> {
        self.first_at.get(p).map(|&i| self.first[i].1)
    }
}

/// The run's own boot (the one with the latest line) and how many lines the others had.
pub struct Ulog {
    pub u: Boot,
    /// The boot's boot_uuid as the log gives it (None for no boot at all, Null for a line without one).
    pub boot: Option<V>,
    pub other_boots: Vec<(V, usize)>,
    pub bad: usize,
    pub noproc: usize,
}

/// `_epoch`: seconds since the epoch of the decoder's "2026-12-07T17:18:18.690205696Z"; None where Python's raises.
fn epoch(ts: &str) -> Option<f64> {
    let chars: Vec<char> = ts.chars().collect();
    let head: String = chars.iter().take(19).collect();
    let s = py::timegm_t(&head)?;
    let frac: String = if chars.len() > 20 && chars[19] == '.' {
        chars[20..].iter().collect::<String>().trim_end_matches('Z').to_string()
    } else {
        String::new()
    };
    let f = if frac.is_empty() {
        0.0
    } else {
        py::int_over_pow10(&frac)?
    };
    Some(s as f64 + f)
}

/// `x in container` of a str x, for a list (its items) or a dict (its keys); None where Python raises TypeError.
fn contains(container: &V, x: &str) -> Option<bool> {
    match container {
        V::List(items) => Some(items.iter().any(|i| i.as_str() == Some(x))),
        V::Dict(items) => Some(items.iter().any(|(k, _)| k == x)),
        _ => None,
    }
}

fn type_error(what: &str, v: &V) -> String {
    format!("TypeError: {what} '{}'", v.type_name())
}

fn not_iterable(v: &V) -> String {
    format!("TypeError: argument of type '{}' is not iterable", v.type_name())
}

/// The unified log's lines (JSON, one a line) of the run's own boot: each process's first time and all its times,
/// loginwindow's milestones, timed's settimeofday lines and launchd's messages.
pub fn read_ulog(r: impl BufRead) -> R<Ulog> {
    let rl = rxs();
    let mut boots: Vec<(V, Boot)> = Vec::new();
    let (mut bad, mut noproc) = (0, 0);
    py::each_line(r, |line| {
        let Ok(o) = py::json_loads(line) else {
            bad += 1;
            return Ok(());
        };
        let w = match o.get("timestamp") {
            Some(V::Str(ts)) => epoch(ts),
            _ => None,
        };
        let Some(w) = w else {
            bad += 1;
            return Ok(());
        };
        let p = o.get("process").cloned().unwrap_or(V::Null);
        if !p.truthy() {
            noproc += 1;
            return Ok(());
        }
        let key = o.get("boot_uuid").cloned().unwrap_or(V::Null);
        if !key.hashable() {
            return Err(type_error("unhashable type:", &key));
        }
        let i = match boots.iter().position(|(k, _)| k.key_eq(&key)) {
            Some(i) => i,
            None => {
                boots.push((key, Boot::default()));
                boots.len() - 1
            }
        };
        let u = &mut boots[i].1;
        u.n += 1;
        if u.wmin.is_none_or(|m| w < m) {
            u.wmin = Some(w);
        }
        if u.wmax.is_none_or(|m| w > m) {
            u.wmax = Some(w);
        }
        let p = match p {
            V::Str(p) => p,
            V::List(_) | V::Dict(_) => return Err(type_error("unhashable type:", &p)),
            other => {
                return Err(format!(
                    "AttributeError: '{}' object has no attribute 'rsplit'",
                    other.type_name()
                ))
            }
        };
        match u.first_at.get(&p) {
            Some(&j) => {
                if w < u.first[j].1 {
                    u.first[j].1 = w;
                }
            }
            None => {
                u.first_at.insert(p.clone(), u.first.len());
                u.first.push((p.clone(), w));
            }
        }
        let base = p.rsplit('/').next().unwrap_or(&p).to_string();
        match u.times_at.get(&base) {
            Some(&j) => u.times[j].1.push(w),
            None => {
                u.times_at.insert(base.clone(), u.times.len());
                u.times.push((base, vec![w]));
            }
        }
        let msg = o.get("message").filter(|m| m.truthy()).cloned().unwrap_or(V::str(""));
        if p.ends_with("/loginwindow") {
            match &msg {
                V::Str(m) => {
                    if m.contains(LW_STARTED) || m.contains(DESKTOP_READY) || rl.login_state.is_match(m) {
                        u.lw.push((w, m.clone()));
                    }
                }
                other => match (contains(other, LW_STARTED), contains(other, DESKTOP_READY)) {
                    (Some(a), Some(b)) if a || b => {
                        u.lw.push((w, String::new()));
                        u.lw_other = true;
                    }
                    (Some(_), Some(_)) => return Err(type_error("expected string or bytes-like object, got", other)),
                    _ => return Err(not_iterable(other)),
                },
            }
        } else if p.ends_with("/timed") {
            match &msg {
                V::Str(m) => {
                    if m.contains(SETTIMEOFDAY) {
                        u.timed.push((w, m.clone()));
                    }
                }
                other => match contains(other, SETTIMEOFDAY) {
                    Some(false) => {}
                    Some(true) => u.timed_other = true,
                    None => return Err(not_iterable(other)),
                },
            }
        } else if p == "/sbin/launchd" {
            match &msg {
                V::Str(m) => u.launchd.entry(m.clone()).or_default().push(w),
                V::List(_) | V::Dict(_) => return Err(type_error("unhashable type:", &msg)),
                _ => {} // a key no message of the console's equals
            }
        }
        Ok(())
    })?;
    if boots.is_empty() {
        return Ok(Ulog {
            u: Boot::default(),
            boot: None,
            other_boots: Vec::new(),
            bad,
            noproc,
        });
    }
    // max() keeps the first of equal values
    let mut best = 0;
    for (i, (_, b)) in boots.iter().enumerate() {
        if b.wmax > boots[best].1.wmax {
            best = i;
        }
    }
    let (key, u) = boots.remove(best);
    let other_boots = boots.into_iter().map(|(k, b)| (k, b.n)).collect();
    Ok(Ulog {
        u,
        boot: Some(key),
        other_boots,
        bad,
        noproc,
    })
}

/// A sync record of a .timesync file: its boot (hex), the boot's continuous time and the calendar, in seconds.
#[derive(Clone, Debug)]
pub struct Sync {
    pub boot: Option<String>,
    pub kt: f64,
    pub wall: f64,
    pub flags: u32,
}

/// The sync records of a .timesync file (a 48-byte boot record, 0xbbb0, then 32-byte "Ts" records).
pub fn parse_timesync(data: &[u8]) -> Vec<Sync> {
    let u16_at = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let (mut out, mut i, mut boot) = (Vec::new(), 0usize, None);
    while i + 8 <= data.len() {
        if u16_at(i) == 0xbbb0 {
            let size = u16_at(i + 2) as usize;
            let end = (i + 24).min(data.len());
            boot = Some(data[(i + 8).min(end)..end].iter().map(|b| format!("{b:02x}")).collect());
            i += size.max(48);
        } else if u32_at(i) == 0x207354 && i + 32 <= data.len() {
            let flags = u32_at(i + 4);
            let kt = u64::from_le_bytes(data[i + 8..i + 16].try_into().unwrap());
            let wall = i64::from_le_bytes(data[i + 16..i + 24].try_into().unwrap());
            out.push(Sync {
                boot: boot.clone(),
                kt: kt as f64 / 1e9,
                wall: wall as f64 / 1e9,
                flags,
            });
            i += 32;
        } else {
            break;
        }
    }
    out
}

/// The files of a directory whose names match `*.SUFFIX` as glob matches them (not a name starting with a dot),
/// as joined paths in sorted order.
pub fn glob(dir: &str, suffix: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(suffix) && !n.starts_with('.'))
                .map(|n| py::join(dir, &n))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

pub fn read_timesync(dir: &str) -> R<Vec<Sync>> {
    let mut recs = Vec::new();
    for p in glob(dir, ".timesync") {
        let data = std::fs::read(&p).map_err(|e| py::os_error(&e, &p))?;
        recs.extend(parse_timesync(&data));
    }
    Ok(recs)
}

/// One of timed's calendar steps: g of the step, the step, calendar - g after it.
#[derive(Clone, Debug)]
pub struct Step {
    pub mach: f64,
    pub adjust: f64,
    pub post: f64,
}

pub fn timed_steps(u: &Boot) -> R<Vec<Step>> {
    if u.timed_other {
        return Err("TypeError: expected string or bytes-like object, got 'list'".into());
    }
    let mut steps = Vec::new();
    for (w, msg) in &u.timed {
        if let Some(m) = rxs().timed_apply.captures(msg) {
            let adjust = py::float(&m[2])
                .ok_or_else(|| format!("ValueError: could not convert string to float: {}", py::repr_str(&m[2])))?;
            steps.push(Step {
                mach: console::digits_f64(&m[1]) / 1e9,
                adjust,
                post: w - console::digits_f64(&m[3]) / 1e9,
            });
        }
    }
    steps.sort_by(|a, b| a.mach.partial_cmp(&b.mach).unwrap_or(std::cmp::Ordering::Equal));
    Ok(steps)
}

/// How the unified log's calendar times map to g.
#[derive(Clone, Debug)]
pub struct UClock {
    pub method: &'static str,
    /// [g where it starts (None: from the start), calendar - g].
    pub segments: Vec<(Option<f64>, f64)>,
    pub steps: Vec<Step>,
    pub note: String,
    pub crosscheck: Option<V>,
    pub coverage: Option<V>,
}

impl UClock {
    pub fn to_v(&self) -> V {
        let segs = self
            .segments
            .iter()
            .map(|(s, o)| V::List(vec![V::opt(*s), V::Float(*o)]))
            .collect();
        let steps = self
            .steps
            .iter()
            .map(|s| {
                V::Dict(vec![
                    ("mach".into(), V::Float(s.mach)),
                    ("adjust".into(), V::Float(s.adjust)),
                    ("post".into(), V::Float(s.post)),
                ])
            })
            .collect();
        let mut d = V::Dict(vec![
            ("method".into(), V::str(self.method)),
            ("segments".into(), V::List(segs)),
            ("steps".into(), V::List(steps)),
            ("note".into(), V::str(&self.note)),
        ]);
        if let Some(c) = &self.crosscheck {
            d.set("crosscheck", c.clone());
        }
        if let Some(c) = &self.coverage {
            d.set("coverage", c.clone());
        }
        d
    }
}

/// The segments from the timesync records, else timed's settimeofday lines, else (g, calendar) anchors; None without
/// any.
pub fn ulog_clock(ul: &Ulog, timesync: &[Sync], anchors: &[(f64, f64)]) -> R<Option<UClock>> {
    let steps = timed_steps(&ul.u)?;
    let mut note = String::new();
    let (method, segments) = if !timesync.is_empty() {
        let same = |r: &Sync, boot: Option<&V>| match (&r.boot, boot) {
            (None, Some(V::Null)) => true,
            (Some(a), Some(V::Str(b))) => a == b,
            _ => false,
        };
        let mut recs: Vec<&Sync> = timesync.iter().filter(|r| same(r, ul.boot.as_ref())).collect();
        if recs.is_empty() {
            let last = &timesync[timesync.len() - 1].boot;
            recs = timesync.iter().filter(|r| r.boot == *last).collect();
        }
        recs.sort_by(|a, b| a.kt.partial_cmp(&b.kt).unwrap_or(std::cmp::Ordering::Equal));
        let mut segs: Vec<(Option<f64>, f64)> = Vec::new();
        for r in recs {
            let off = r.wall - r.kt;
            if let Some(last) = segs.last() {
                if (off - last.1).abs() < AMBIGUOUS {
                    continue;
                }
            }
            segs.push((if segs.is_empty() { None } else { Some(r.kt) }, off));
        }
        ("timesync", segs)
    } else if !steps.is_empty() {
        let mut segs = vec![(None, steps[0].post - steps[0].adjust)];
        segs.extend(steps.iter().map(|s| (Some(s.mach), s.post)));
        ("timed", segs)
    } else if !anchors.is_empty() {
        // an anchor's console g is late by the console's delay, never early: the largest calendar - g is the closest
        let mut best = anchors[0].1 - anchors[0].0;
        for (g, w) in &anchors[1..] {
            if w - g > best {
                best = w - g;
            }
        }
        note = format!(
            "no timesync records and no settimeofday line of timed: one offset, from the least-delayed of {} \
             anchor(s); a step of the guest's calendar is not corrected",
            anchors.len()
        );
        ("anchor", vec![(None, best)])
    } else {
        return Ok(None);
    };
    Ok(Some(UClock {
        method,
        segments,
        steps,
        note,
        crosscheck: None,
        coverage: None,
    }))
}

/// (g, lo, hi) of calendar time w: lo and hi differ where a backward step lets w fit two segments.
pub fn to_g(clock: &UClock, w: f64) -> (f64, f64, f64) {
    let segs = &clock.segments;
    let mut cands = Vec::new();
    for (i, (start, off)) in segs.iter().enumerate() {
        let g = w - off;
        let end = segs.get(i + 1).and_then(|s| s.0);
        if start.is_none_or(|s| g >= s) && end.is_none_or(|e| g < e) {
            cands.push(g);
        }
    }
    if cands.is_empty() {
        // in the gap a forward step leaves: the nearest reading
        let mut best: Option<(f64, f64)> = None;
        for (start, off) in segs {
            let c = ((w - off - start.unwrap_or(0.0)).abs(), w - off);
            let less = match best {
                None => true,
                Some(b) => c.0 < b.0 || (c.0 == b.0 && c.1 < b.1),
            };
            if less {
                best = Some(c);
            }
        }
        cands.push(best.unwrap().1);
    }
    let mut lo = cands[0];
    let mut hi = cands[0];
    for &c in &cands[1..] {
        if c < lo {
            lo = c;
        }
        if c > hi {
            hi = c;
        }
    }
    if hi - lo < AMBIGUOUS {
        let m = (lo + hi) / 2.0;
        return (m, m, m);
    }
    ((lo + hi) / 2.0, lo, hi)
}

fn ulog_event(clock: &UClock, w: f64, detail: &str) -> V {
    let (g, lo, hi) = to_g(clock, w);
    let note = if hi - lo >= AMBIGUOUS {
        format!("日历回拨的重叠区：g 在 {} 或 {}", py::f(lo, 2), py::f(hi, 2))
    } else {
        String::new()
    };
    event(g, "unified log", detail, Some(lo), Some(hi), &note)
}

/// The unified log's phases and loginwindow's login states ("state:NAME"), on g.
pub fn ulog_events(u: &Boot, clock: &UClock) -> R<V> {
    if u.lw_other {
        return Err("TypeError: expected string or bytes-like object, got 'list'".into());
    }
    let mut ev = V::Dict(Vec::new());
    let span = match u.wmin {
        Some(w) => format!("（统一日志从 g {} 起）", py::f(to_g(clock, w).0, 1)),
        None => String::new(),
    };
    let first = |suffix: &str| {
        let mut best: Option<f64> = None;
        for (p, w) in &u.first {
            if (p == suffix || p.ends_with(suffix)) && best.is_none_or(|b| *w < b) {
                best = Some(*w);
            }
        }
        best
    };
    let min = |ws: Vec<f64>| {
        ws.into_iter().fold(
            None,
            |b: Option<f64>, w| if b.is_none_or(|b| w < b) { Some(w) } else { b },
        )
    };
    let put = |ev: &mut V, key: &str, w: Option<f64>, detail: &str, why: &str| {
        let e = match w {
            Some(w) => ulog_event(clock, w, detail),
            None => missing(&format!("{why}{span}")),
        };
        ev.set(key, e);
    };
    put(
        &mut ev,
        "launchd_ulog",
        first("/sbin/launchd"),
        "the first /sbin/launchd line",
        "统一日志里没有 launchd 的行",
    );
    put(
        &mut ev,
        "windowserver",
        first("/WindowServer"),
        "the first WindowServer line",
        "统一日志里没有 WindowServer 的行",
    );
    let started = min(u
        .lw
        .iter()
        .filter(|(_, m)| m.contains(LW_STARTED))
        .map(|(w, _)| *w)
        .collect());
    if started.is_some() {
        put(&mut ev, "loginwindow", started, LW_STARTED, "");
    } else {
        put(
            &mut ev,
            "loginwindow",
            first("/loginwindow"),
            "the first loginwindow line",
            "统一日志里没有 loginwindow 的行",
        );
    }
    let mut states: Vec<(String, f64)> = Vec::new();
    for (w, m) in &u.lw {
        if let Some(s) = rxs().login_state.captures(m) {
            match states.iter_mut().find(|(k, _)| *k == s[1]) {
                Some(slot) => {
                    if *w < slot.1 {
                        slot.1 = *w;
                    }
                }
                None => states.push((s[1].to_string(), *w)),
            }
        }
    }
    for (s, w) in &states {
        ev.set(
            &format!("state:{s}"),
            ulog_event(clock, *w, &format!("login state: {s}")),
        );
    }
    let state = |name: &str| states.iter().find(|(k, _)| k == name).map(|(_, w)| *w);
    put(
        &mut ev,
        "autologin",
        state("CreateAndSwitch"),
        "login state: CreateAndSwitch",
        "统一日志里没有 loginwindow 的 CreateAndSwitch",
    );
    put(
        &mut ev,
        "desktop",
        state("LoginComplete"),
        "login state: LoginComplete",
        "统一日志里没有 loginwindow 的 LoginComplete",
    );
    put(
        &mut ev,
        "dock",
        first("/Dock.app/Contents/MacOS/Dock"),
        "the first Dock line",
        "统一日志里没有 Dock 的行",
    );
    put(
        &mut ev,
        "finder",
        first("/Finder.app/Contents/MacOS/Finder"),
        "the first Finder line",
        "统一日志里没有 Finder 的行",
    );
    let ready = min(u
        .lw
        .iter()
        .filter(|(_, m)| m.contains(DESKTOP_READY))
        .map(|(w, _)| *w)
        .collect());
    put(
        &mut ev,
        "desktop_ready_registered",
        ready,
        &format!("loginwindow: {DESKTOP_READY}"),
        "统一日志里没有 loginwindow 的 DeskTopReady",
    );
    Ok(ev)
}

/// (console g, unified log calendar time) of launchd messages that appear once in each: the same event twice.
pub fn launchd_pairs(lines: &[Line], cclock: &Clock, u: &Boot) -> Vec<(f64, f64)> {
    let Some(t0) = cclock.t0 else { return Vec::new() };
    let mut seen: Vec<(String, Vec<f64>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut add = |k: String, g: f64| match at.get(&k) {
        Some(&i) => seen[i].1.push(g),
        None => {
            at.insert(k.clone(), seen.len());
            seen.push((k, vec![g]));
        }
    };
    for l in lines {
        let (Some(m), Some(t)) = (console::rxs().launchd_console.captures(&l.msg), l.t) else {
            continue;
        };
        let g = t - t0;
        let msg = m[2].trim_end_matches(py::is_space).to_string();
        add(msg.clone(), g);
        if let Some(label) = m.get(1).filter(|l| !l.as_str().is_empty()) {
            add(format!("({}) {msg}", label.as_str()), g);
        }
    }
    let mut pairs: Vec<(f64, f64)> = Vec::new();
    for (msg, gs) in &seen {
        if let Some(ws) = u.launchd.get(msg) {
            if gs.len() == 1 && ws.len() == 1 {
                pairs.push((gs[0], ws[0]));
            }
        }
    }
    pairs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    pairs
}

/// `repr` of other_boots, for the text.
pub fn other_boots_repr(other: &[(V, usize)]) -> String {
    let items: Vec<String> = other.iter().map(|(k, n)| format!("{}: {n}", py::py_repr(k))).collect();
    format!("{{{}}}", items.join(", "))
}
