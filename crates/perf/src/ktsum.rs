// SPDX-License-Identifier: GPL-2.0-only
//! A boot second by second, from a kernel trace file (`beringia perf ktsum TRACE [--marks NAME=SECONDS,...] [--top
//! N]`; was tools/perf/ktsum.py, with the same arguments, output and exit status).
//!
//! The file is what `ktrace dump -E` writes (tools/perf/boot-record.sh): a header chunk (tag 0x55aa0300, the
//! timebase's numerator and denominator first), then chunks of a 16-byte header (tag, two half-words, length) each,
//! padded to 8 bytes; the events are in the chunks with tag 0x1e00, 64-byte kd_buf records (time, four arguments,
//! the thread, the debug id, the CPU) after an 8-byte time. Time is XNU's mach_absolute_time in seconds, as in
//! boot-timeline.
//!
//! It needs the scheduler's events (class 1 subclass 0x40), the trace's own thread and exec records (class 7, always
//! there) and for the disk the disk's (class 3 subclass 2). CPU time is what the switches say (MACH_SCHED,
//! MACH_STACK_HANDOFF: the thread in arg5 leaves the CPU, the one in arg2 takes it): each stretch goes to the process
//! name of the thread that ran, or "(idle)" for a CPU's idle thread (the one that logs MACH_IDLE), split at the
//! seconds and at the marks. A thread's time before its exec belongs to the program it was.
//!
//! Prints the events and their span, the busiest event classes, then: each second's busy share, execs, threads made,
//! disk MB read and written and the five busiest; the CPU time by process name (the --top busiest, default 40); the
//! programs by execs; each stretch between the marks (start, the marks in the order given, end); the disk requests
//! by the process whose thread issued them; and the requests' latency.
//!
//! The sums are Python's: a second's share of a stretch that crosses seconds is a float, the rest are integers, and
//! a sum that mixes them adds as Python's `sum` does (Neumaier's compensation once a float comes, Python 3.12 on).
//! Equal values keep the order they were first seen in. Exit status: 0; 2 for bad arguments (clap's text, not
//! argparse's); 1 with "not a chunked trace file (tag 0x...)" on stderr; 1 with "ktsum: MESSAGE" where the Python
//! died with a traceback: a file that cannot be read, is empty or shorter than its header, a chunk of events cut off
//! by the end of the file at other than a record's end, a trace with no events, or whose events all have one time
//! (the events per second), a timebase denominator of 0, or a mark that is not NAME=SECONDS or whose seconds are not
//! finite (the marks are read after the first lines are printed, as in the Python).
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "beringia perf ktsum",
    args_override_self = true,
    infer_long_args = true,
    about = "A boot second by second, from a kernel trace file (ktrace dump -E)"
)]
struct Args {
    /// The trace file
    trace: String,
    /// Points in the boot to sum up between, NAME=SECONDS,... (seconds of mach_absolute_time)
    #[arg(long, default_value = "")]
    marks: String,
    /// How many process names to list by CPU time
    #[arg(long, default_value = "40", value_parser = parse_int, allow_negative_numbers = true)]
    top: i128,
}

pub const HEADER_TAG: u32 = 0x55aa0300;
pub const EVENTS_TAG: u32 = 0x1e00;
const SCHED: u32 = 0x01400000;
const HANDOFF: u32 = 0x01400008;
const IDLE: u32 = 0x01400024;
const NEWTHREAD: u32 = 0x07000004;
const EXEC: u32 = 0x07000008;
const S_NEWTHREAD: u32 = 0x07010004;
const S_EXEC: u32 = 0x07010008;
const WANT: [u32; 5] = [0x0140, 0x0700, 0x0701, 0x0302, 0x0401];

/// One kd_buf record.
#[derive(Debug, Clone, Copy)]
pub struct Event {
    pub ts: u64,
    pub args: [u64; 4],
    pub tid: u64,
    pub did: u32,
    pub cpu: u32,
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

/// A trace file's timebase (numerator, denominator) and its events, in file order.
pub fn parse(data: &[u8]) -> Result<((u32, u32), Vec<Event>), Error> {
    if data.is_empty() {
        return Err(Error::Crash("cannot mmap an empty file".into()));
    }
    if data.len() < 16 {
        return Err(Error::Crash(format!(
            "the file is {} bytes, shorter than a chunk header",
            data.len()
        )));
    }
    let tag = u32_at(data, 0);
    if tag != HEADER_TAG {
        return Err(Error::Exit(format!("not a chunked trace file (tag {tag:#x})")));
    }
    if data.len() < 24 {
        return Err(Error::Crash("the file ends before the timebase".into()));
    }
    let timebase = (u32_at(data, 16), u32_at(data, 20));
    if timebase.1 == 0 {
        return Err(Error::Crash("division by zero: the timebase's denominator is 0".into()));
    }
    let len = data.len() as u128;
    let mut off = 16 + ((u64_at(data, 8) as u128 + 7) & !7);
    let mut events = Vec::new();
    while off + 16 <= len {
        let o = off as usize;
        let (tag, ln) = (u32_at(data, o), u64_at(data, o + 8) as u128);
        if tag == EVENTS_TAG && ln >= 8 + 64 {
            let start = off + 24;
            let end = start + (ln - 8) / 64 * 64;
            let chunk = &data[start.min(len) as usize..end.min(len) as usize];
            if !chunk.len().is_multiple_of(64) {
                return Err(Error::Crash(format!(
                    "the chunk of events at offset {off} is cut off inside a record by the end of the file"
                )));
            }
            for r in chunk.as_chunks::<64>().0 {
                events.push(Event {
                    ts: u64_at(r, 0),
                    args: [u64_at(r, 8), u64_at(r, 16), u64_at(r, 24), u64_at(r, 32)],
                    tid: u64_at(r, 40),
                    did: u32_at(r, 48),
                    cpu: u32_at(r, 52),
                });
            }
        }
        off += 16 + ((ln + 7) & !7);
    }
    Ok((timebase, events))
}

/// How the tool stops early: `sys.exit(MESSAGE)` in the Python, or where it died with a traceback.
#[derive(Debug, PartialEq)]
pub enum Error {
    Exit(String),
    Crash(String),
}

/// A Python number: the CPU times are integers until a share of a second makes one a float.
#[derive(Debug, Clone, Copy)]
enum Num {
    I(i128),
    F(f64),
}

impl Num {
    fn f(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(x) => x,
        }
    }

    fn add(self, o: Num) -> Num {
        match (self, o) {
            (Num::I(a), Num::I(b)) => Num::I(a + b),
            _ => Num::F(self.f() + o.f()),
        }
    }

    fn sub(self, o: Num) -> Num {
        match (self, o) {
            (Num::I(a), Num::I(b)) => Num::I(a - b),
            _ => Num::F(self.f() - o.f()),
        }
    }

    fn is_zero(self) -> bool {
        self.f() == 0.0
    }

    /// Python's comparison: an integer and a float compare exactly.
    fn cmp(self, o: Num) -> Ordering {
        match (self, o) {
            (Num::I(a), Num::I(b)) => a.cmp(&b),
            (Num::F(a), Num::F(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
            (Num::I(a), Num::F(b)) => cmp_int_float(a, b),
            (Num::F(a), Num::I(b)) => cmp_int_float(b, a).reverse(),
        }
    }
}

/// An integer against a float, exactly (a NaN counts as equal).
fn cmp_int_float(i: i128, x: f64) -> Ordering {
    const LIMIT: f64 = 170141183460469231731687303715884105728.0; // 2^127
    if x.is_nan() {
        return Ordering::Equal;
    }
    if x >= LIMIT {
        return Ordering::Less;
    }
    if x < -LIMIT {
        return Ordering::Greater;
    }
    let fl = x.floor();
    match i.cmp(&(fl as i128)) {
        Ordering::Equal if x > fl => Ordering::Less,
        o => o,
    }
}

/// Python's `max(a, b)` and `min(a, b)`: the first of equal ones.
fn max(a: Num, b: Num) -> Num {
    if b.cmp(a) == Ordering::Greater {
        b
    } else {
        a
    }
}

fn min(a: Num, b: Num) -> Num {
    if b.cmp(a) == Ordering::Less {
        b
    } else {
        a
    }
}

/// Python's `sum()` (3.12 on): integers exactly, then from the first float on Neumaier's compensated sum.
fn py_sum(vals: impl IntoIterator<Item = Num>) -> Num {
    let mut it = vals.into_iter();
    let mut acc: i128 = 0;
    let mut f = loop {
        match it.next() {
            None => return Num::I(acc),
            Some(Num::I(v)) => acc += v,
            Some(Num::F(x)) => break acc as f64 + x,
        }
    };
    let mut c = 0.0;
    for v in it {
        let x = v.f();
        let t = f + x;
        if f.abs() >= x.abs() {
            c += (f - t) + x;
        } else {
            c += (x - t) + f;
        }
        f = t;
    }
    if c != 0.0 && c.is_finite() {
        f += c;
    }
    Num::F(f)
}

/// A value per name, in the order the names came (Python's `Counter`).
#[derive(Debug, Clone)]
struct Counter<V> {
    index: HashMap<String, usize>,
    items: Vec<(String, V)>,
}

impl<V: Copy> Counter<V> {
    fn new() -> Self {
        Counter {
            index: HashMap::new(),
            items: Vec::new(),
        }
    }

    fn get(&self, k: &str) -> Option<V> {
        self.index.get(k).map(|&i| self.items[i].1)
    }

    fn slot(&mut self, k: &str, zero: V) -> &mut V {
        let i = match self.index.get(k) {
            Some(&i) => i,
            None => {
                self.index.insert(k.to_string(), self.items.len());
                self.items.push((k.to_string(), zero));
                self.items.len() - 1
            }
        };
        &mut self.items[i].1
    }

    /// `most_common(n)`: the largest first, equal ones in the order they came; none for n <= 0.
    fn most_common(&self, n: i128, cmp: impl Fn(V, V) -> Ordering) -> Vec<(String, V)> {
        let mut v = self.items.clone();
        v.sort_by(|a, b| cmp(b.1, a.1));
        v.truncate(n.clamp(0, v.len() as i128) as usize);
        v
    }
}

/// What one second of the trace holds.
#[derive(Debug, Clone)]
struct Bin {
    cpu: Counter<Num>,
    execs: i128,
    threads: i128,
    /// Bytes read, bytes written, reads, writes.
    io: [u128; 4],
}

impl Bin {
    fn new() -> Self {
        Bin {
            cpu: Counter::new(),
            execs: 0,
            threads: 0,
            io: [0; 4],
        }
    }
}

/// The text in four arguments: their bytes up to the first NUL, as Latin-1.
fn text(a: &[u64; 4]) -> String {
    a.iter()
        .flat_map(|v| v.to_le_bytes())
        .take_while(|&b| b != 0)
        .map(char::from)
        .collect()
}

/// The first 18 characters of a name.
fn short(n: &str) -> &str {
    n.char_indices().nth(18).map_or(n, |(i, _)| &n[..i])
}

/// `%.<prec>f`, with Python's spelling of NaN.
fn f(x: f64, prec: usize) -> String {
    if x.is_nan() {
        "nan".into()
    } else {
        format!("{x:.prec$}")
    }
}

/// `int(x)` of a float, an error for one that is not finite.
fn trunc(x: f64) -> Result<i128, Error> {
    if x.is_finite() {
        Ok(x.trunc() as i128)
    } else {
        Err(Error::Crash(format!("cannot convert float {} to integer", f(x, 0))))
    }
}

/// `int(s)` as argparse's `type=int` reads it.
fn parse_int(s: &str) -> Result<i128, String> {
    py_int(s).ok_or_else(|| format!("invalid int value: '{s}'"))
}

/// `str.isspace()`: Unicode's White_Space and the separators \x1c-\x1f.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Single underscores between ASCII digits, as `int()` and `float()` allow them.
fn underscores_ok(s: &str) -> bool {
    let b = s.as_bytes();
    b.iter().enumerate().all(|(i, &c)| {
        c != b'_' || (i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit())
    })
}

/// `int(s)`: surrounding whitespace, a sign, ASCII digits; a value past i128 is held at its end.
fn py_int(s: &str) -> Option<i128> {
    let s = s.trim_matches(is_space);
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if rest.is_empty() || !underscores_ok(rest) || !rest.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
        return None;
    }
    let v = rest.replace('_', "").parse::<i128>().unwrap_or(i128::MAX);
    Some(if neg { -v } else { v })
}

/// `float(s)`: surrounding whitespace, then the grammar Rust's parse shares with it, with its underscores.
fn py_float(s: &str) -> Option<f64> {
    let s = s.trim_matches(is_space);
    if !underscores_ok(s) {
        return None;
    }
    s.replace('_', "").parse().ok()
}

/// The marks: start, NAME=SECONDS for each non-empty item of `marks`, end.
fn read_marks(marks: &str, t_first: f64, t_last: f64) -> Result<Vec<(String, f64)>, Error> {
    let mut v = vec![("start".to_string(), t_first)];
    for m in marks.split(',').filter(|m| !m.is_empty()) {
        let mut parts = m.split('=');
        let name = parts.next().unwrap();
        let secs = parts
            .next()
            .ok_or_else(|| Error::Crash(format!("a mark without =SECONDS: '{m}'")))?;
        let t = py_float(secs).ok_or_else(|| Error::Crash(format!("could not convert string to float: '{secs}'")))?;
        v.push((name.to_string(), t));
    }
    v.push(("end".to_string(), t_last));
    Ok(v)
}

/// `int(round(x))`: half to even; an error for a value that is not finite.
fn round(x: f64) -> Result<i128, Error> {
    if x.is_finite() {
        Ok(x.round_ties_even() as i128)
    } else {
        Err(Error::Crash(format!("cannot round {}", f(x, 0))))
    }
}

/// A stretch between two marks, in trace time: its ends and each name's CPU time in it.
struct Stretch {
    lo: i128,
    hi: i128,
    acc: Counter<i128>,
}

struct State<'a> {
    scale: f64,
    idle_tids: &'a HashSet<u64>,
    tid_pid: HashMap<u64, u64>,
    pid_name: HashMap<u64, String>,
    bins: BTreeMap<i128, Bin>,
    cpu_tot: Counter<i128>,
    stretches: Vec<Stretch>,
}

impl State<'_> {
    fn name_of(&self, tid: u64) -> String {
        if self.idle_tids.contains(&tid) {
            return "(idle)".into();
        }
        let pid = self.tid_pid.get(&tid).copied().unwrap_or(0);
        self.pid_name.get(&pid).cloned().unwrap_or_else(|| format!("pid {pid}"))
    }

    fn bin(&mut self, b: i128) -> &mut Bin {
        self.bins.entry(b).or_insert_with(Bin::new)
    }

    /// The time from `t0` to `t1` that `tid` had a CPU.
    fn charge(&mut self, tid: u64, t0: i128, t1: i128) -> Result<(), Error> {
        if t1 <= t0 {
            return Ok(());
        }
        let n = self.name_of(tid);
        for s in &mut self.stretches {
            if t0 < s.hi && t1 > s.lo {
                *s.acc.slot(&n, 0) += t1.min(s.hi) - t0.max(s.lo);
            }
        }
        *self.cpu_tot.slot(&n, 0) += t1 - t0;
        let scale = self.scale;
        let (b0, b1) = (trunc(t0 as f64 * scale)?, trunc(t1 as f64 * scale)?);
        if b0 == b1 {
            let v = self.bin(b0).cpu.slot(&n, Num::I(0));
            *v = v.add(Num::I(t1 - t0));
        } else {
            for b in b0..=b1 {
                let lo = max(Num::I(t0), Num::F(b as f64 / scale));
                let hi = min(Num::I(t1), Num::F((b + 1) as f64 / scale));
                if hi.cmp(lo) == Ordering::Greater {
                    let v = self.bin(b).cpu.slot(&n, Num::I(0));
                    *v = v.add(hi.sub(lo));
                }
            }
        }
        Ok(())
    }
}

/// The report of a trace file's bytes, as the tool prints it, and the error it stopped at, if any (the report then
/// holds what was printed before it).
pub fn report(data: &[u8], marks: &str, top: i128) -> (String, Option<Error>) {
    let mut o = String::new();
    let r = report_into(data, marks, top, &mut o);
    (o, r.err())
}

fn report_into(data: &[u8], marks: &str, top: i128, o: &mut String) -> Result<(), Error> {
    let ((numer, denom), events) = parse(data)?;
    let scale = numer as f64 / denom as f64 / 1e9;

    // pass 1: the span, the classes, the idle threads, the order
    let mut classes: Counter<i128> = Counter::new();
    let mut idle_tids = HashSet::new();
    let mut disorder = 0;
    let (Some(first), Some(_)) = (events.first(), events.last()) else {
        return Err(Error::Crash("the trace has no events".into()));
    };
    let first_ts = first.ts;
    let mut last_ts = first.ts;
    for e in &events {
        if e.ts < last_ts {
            disorder += 1;
        } else {
            last_ts = e.ts;
        }
        *classes.slot(&format!("{}", e.did >> 16), 0) += 1;
        if e.did & !3 == IDLE {
            idle_tids.insert(e.tid);
        }
    }
    let (t_first, t_last) = (first_ts as f64 * scale, last_ts as f64 * scale);
    let span = t_last - t_first;
    if span == 0.0 {
        return Err(Error::Crash(
            "float division by zero: the events all have one time".into(),
        ));
    }
    let n_events = events.len();
    o.push_str(&format!(
        "{n_events} events, {} s to {} s ({} events/s); {disorder} out of time order\n",
        f(t_first, 3),
        f(t_last, 3),
        f(n_events as f64 / span, 0)
    ));
    for (i, c) in classes.most_common(12, |a, b| a.cmp(&b)) {
        let i: u32 = i.parse().unwrap();
        o.push_str(&format!(
            "  class {:#04x} subclass {:#04x}: {c:8} events ({}/s)\n",
            i >> 8,
            i & 0xff,
            f(c as f64 / span, 0)
        ));
    }

    let marks = read_marks(marks, t_first, t_last)?;
    let mut stretches = Vec::new();
    for w in marks.windows(2) {
        stretches.push(Stretch {
            lo: round(w[0].1 / scale)?,
            hi: round(w[1].1 / scale)?,
            acc: Counter::new(),
        });
    }
    let mut st = State {
        scale,
        idle_tids: &idle_tids,
        tid_pid: HashMap::new(),
        pid_name: HashMap::from([(0, "kernel_task".to_string())]),
        bins: BTreeMap::new(),
        cpu_tot: Counter::new(),
        stretches,
    };
    let mut exec_names: Counter<i128> = Counter::new();
    let mut exec_log: Vec<f64> = Vec::new();
    let mut io_proc: Counter<[u128; 4]> = Counter::new();
    let mut io_open: HashMap<u64, i128> = HashMap::new();
    let mut io_lat: Vec<f64> = Vec::new();
    let mut on_cpu: Vec<(u32, (u64, i128))> = Vec::new(); // cpu -> (tid, since), in the order the CPUs came
    let mut pending_thread: HashMap<u64, u64> = HashMap::new(); // creating tid -> pid of the thread just made
    let mut pending_exec: HashMap<u64, u64> = HashMap::new();
    let mut reads: Vec<(i128, u128)> = Vec::new();
    let (mut threads_made, mut execs) = (0i128, 0i128);

    for e in &events {
        if !WANT.contains(&(e.did >> 16)) {
            continue;
        }
        let c = e.did & !3;
        let ts = e.ts as i128;
        let [a1, a2, _, a4] = e.args;
        if c == SCHED || c == HANDOFF {
            let pos = on_cpu.iter().position(|(cpu, _)| *cpu == e.cpu);
            match pos {
                Some(p) => {
                    let (tid, since) = on_cpu[p].1;
                    st.charge(tid, since, ts)?;
                    on_cpu[p].1 = (a2, ts);
                }
                None => {
                    st.charge(e.tid, first_ts as i128, ts)?;
                    on_cpu.push((e.cpu, (a2, ts)));
                }
            }
        } else if c == NEWTHREAD {
            st.tid_pid.insert(a1, a2);
            pending_thread.insert(e.tid, a2);
            st.bin(trunc(e.ts as f64 * scale)?).threads += 1;
            threads_made += 1;
        } else if c == S_NEWTHREAD {
            if let Some(pid) = pending_thread.remove(&e.tid) {
                st.pid_name.entry(pid).or_insert_with(|| text(&e.args));
            }
        } else if c == EXEC {
            st.tid_pid.insert(e.tid, a1);
            pending_exec.insert(e.tid, a1);
            st.bin(trunc(e.ts as f64 * scale)?).execs += 1;
            execs += 1;
        } else if c == S_EXEC {
            let pid = pending_exec.remove(&e.tid).or_else(|| st.tid_pid.get(&e.tid).copied());
            if let Some(p) = on_cpu.iter().position(|(cpu, (tid, _))| *cpu == e.cpu && *tid == e.tid) {
                // what the thread did before the exec belongs to the program it was
                st.charge(e.tid, on_cpu[p].1 .1, ts)?;
                on_cpu[p].1 = (e.tid, ts);
            }
            if let Some(pid) = pid {
                let n = text(&e.args);
                st.pid_name.insert(pid, n.clone());
                *exec_names.slot(&n, 0) += 1;
                exec_log.push(e.ts as f64 * scale);
            }
        } else if e.did >> 16 == 0x0302 {
            let flags = (c & 0xffff) >> 2;
            if flags & 1 != 0 {
                if let Some(t0) = io_open.remove(&a1) {
                    io_lat.push((ts - t0) as f64 * scale * 1e3);
                }
            } else {
                io_open.insert(a1, ts);
                let n = st.name_of(e.tid);
                let read = flags & 2 != 0;
                let (bytes, count) = if read { (0, 2) } else { (1, 3) };
                let b = st.bin(trunc(e.ts as f64 * scale)?);
                b.io[bytes] += a4 as u128;
                b.io[count] += 1;
                let p = io_proc.slot(&n, [0; 4]);
                p[bytes] += a4 as u128;
                p[count] += 1;
                if read {
                    reads.push((ts, a4 as u128));
                }
            }
        }
    }
    for (_, (tid, since)) in on_cpu.clone() {
        st.charge(tid, since, last_ts as i128)?;
    }

    o.push_str(&format!(
        "\n{} CPUs; {threads_made} threads made, {execs} execs, {} process names\n",
        on_cpu.len(),
        exec_names.items.len()
    ));
    o.push_str(
        "\n== second by second: busy share of the CPUs, execs, threads made, disk MB read/written (requests), the \
         five busiest\n",
    );
    let nbins = trunc(t_last)? + 2;
    for (&b, bin) in st.bins.range(trunc(t_first)?..nbins) {
        let tot = py_sum(bin.cpu.items.iter().map(|(_, v)| *v));
        if tot.is_zero() {
            continue;
        }
        let idle = bin.cpu.get("(idle)").unwrap_or(Num::I(0));
        let busiest: Vec<String> = bin
            .cpu
            .most_common(7, Num::cmp)
            .into_iter()
            .filter(|(n, _)| n != "(idle)")
            .take(5)
            .map(|(n, v)| format!("{} {}", short(&n), f(v.f() * scale * 1e3, 0)))
            .collect();
        o.push_str(&format!(
            "{b:3} s  busy {:>5}%  exec {:3}  thr {:4}  rd {:>6} MB ({:4})  wr {:>5} MB ({:4}) | {}\n",
            f(100.0 * tot.sub(idle).f() / tot.f(), 1),
            bin.execs,
            bin.threads,
            f(bin.io[0] as f64 / 1e6, 1),
            bin.io[2],
            f(bin.io[1] as f64 / 1e6, 1),
            bin.io[3],
            busiest.join(", ")
        ));
    }
    let busy: i128 = st
        .cpu_tot
        .items
        .iter()
        .filter(|(n, _)| n != "(idle)")
        .map(|(_, v)| v)
        .sum();
    let idle_tot = st.cpu_tot.get("(idle)").unwrap_or(0);
    o.push_str(&format!(
        "\n== CPU time by process name over the trace: {} s busy, {} s idle\n",
        f(busy as f64 * scale, 1),
        f(idle_tot as f64 * scale, 1)
    ));
    for (n, v) in st.cpu_tot.most_common(top + 1, |a, b| a.cmp(&b)) {
        if n != "(idle)" {
            o.push_str(&format!(
                "{:>8} ms  {:>5}%  execs {:4}  {n}\n",
                f(v as f64 * scale * 1e3, 0),
                f(100.0 * v as f64 / busy as f64, 1),
                exec_names.get(&n).unwrap_or(0)
            ));
        }
    }
    o.push_str("\n== programs by the number of execs\n");
    for (n, c) in exec_names.most_common(25, |a, b| a.cmp(&b)) {
        o.push_str(&format!(
            "{c:5}  {:>8} ms  {n}\n",
            f(st.cpu_tot.get(&n).unwrap_or(0) as f64 * scale * 1e3, 0)
        ));
    }
    o.push_str("\n== between the marks: seconds, busy share, execs, MB read, the eight busiest (ms)\n");
    for (w, s) in marks.windows(2).zip(&st.stretches) {
        let ((n0, t0), (n1, t1)) = (&w[0], &w[1]);
        let tot = match s.acc.items.iter().map(|(_, v)| v).sum::<i128>() {
            0 => 1,
            t => t,
        };
        let idle = s.acc.get("(idle)").unwrap_or(0);
        let ex = exec_log.iter().filter(|&&t| *t0 <= t && t < *t1).count();
        let rd: u128 = reads
            .iter()
            .filter(|(t, _)| s.lo <= *t && *t < s.hi)
            .map(|(_, size)| size)
            .sum();
        let busiest: Vec<String> = s
            .acc
            .most_common(9, |a, b| a.cmp(&b))
            .into_iter()
            .filter(|(n, _)| n != "(idle)")
            .map(|(n, v)| format!("{} {}", short(&n), f(v as f64 * scale * 1e3, 0)))
            .collect();
        o.push_str(&format!(
            "{n0} -> {n1}: {} s, busy {}%, {ex} execs, {} MB read | {}\n",
            f(t1 - t0, 2),
            f(100.0 * (tot - idle) as f64 / tot as f64, 1),
            f(rd as f64 / 1e6, 0),
            busiest.join(", ")
        ));
    }
    o.push_str(
        "\n== disk requests by the process whose thread issued them: MB read (requests), MB written (requests)\n",
    );
    let mut procs = io_proc.items.clone();
    procs.sort_by_key(|(_, v)| std::cmp::Reverse(v[0] + v[1]));
    for (n, v) in procs.iter().take(25) {
        o.push_str(&format!(
            "{:>8} MB ({:5})  {:>7} MB ({:5})  {n}\n",
            f(v[0] as f64 / 1e6, 1),
            v[2],
            f(v[1] as f64 / 1e6, 1),
            v[3]
        ));
    }
    if !io_lat.is_empty() {
        let mut lat = io_lat;
        lat.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        let len = lat.len();
        let pct = |q: f64| lat[(len - 1).min((q * len as f64) as usize)];
        let mean = py_sum(lat.iter().map(|&x| Num::F(x))).f() / len as f64;
        o.push_str(&format!(
            "\n== disk request latency, ms: {len} requests, mean {}, p50 {}, p90 {}, p99 {}, max {}\n",
            f(mean, 2),
            f(pct(0.5), 2),
            f(pct(0.9), 2),
            f(pct(0.99), 2),
            f(lat[len - 1], 1)
        ));
    }
    Ok(())
}

/// `beringia perf ktsum ARGS`; returns the exit status.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let a = match Args::try_parse_from(std::iter::once("beringia perf ktsum".to_string()).chain(args.iter().cloned())) {
        Ok(a) => a,
        Err(e) => {
            let text = e.render().to_string();
            if e.use_stderr() {
                let _ = write!(err, "{text}");
                return 2;
            }
            let _ = write!(out, "{text}");
            return 0;
        }
    };
    let data = match std::fs::read(&a.trace) {
        Ok(d) => d,
        Err(e) => {
            let _ = writeln!(err, "ktsum: {}: {e}", a.trace);
            return 1;
        }
    };
    let (text, error) = report(&data, &a.marks, a.top);
    let _ = write!(out, "{text}");
    match error {
        None => 0,
        Some(Error::Exit(m)) => {
            let _ = writeln!(err, "{m}");
            1
        }
        Some(Error::Crash(m)) => {
            let _ = writeln!(err, "ktsum: {m}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_as_python_sums() {
        assert!(matches!(py_sum([Num::I(1), Num::I(2)]), Num::I(3)));
        let tenths = py_sum(std::iter::repeat_n(Num::F(0.1), 10)).f();
        assert_eq!(tenths, 1.0);
        let big = py_sum([Num::F(1e100), Num::F(1.0), Num::F(-1e100), Num::I(1)]).f();
        assert_eq!(big, 2.0);
    }

    #[test]
    fn integers_and_floats_compare_exactly() {
        let big = 1i128 << 53;
        assert_eq!(cmp_int_float(big + 1, big as f64), Ordering::Greater);
        assert_eq!(cmp_int_float(3, 3.5), Ordering::Less);
        assert_eq!(cmp_int_float(-3, -3.5), Ordering::Greater);
        assert_eq!(cmp_int_float(4, 4.0), Ordering::Equal);
        assert_eq!(cmp_int_float(i128::MAX, f64::INFINITY), Ordering::Less);
    }
}
