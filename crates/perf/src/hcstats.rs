// SPDX-License-Identifier: GPL-2.0-only
//! What each kind of host call costs, from a run's trace.txt (`beringia perf hcstats RUN_DIR [FIRST [LAST]]`; was
//! tools/perf/hcstats.py, with the same arguments, output and exit status).
//!
//! Two sides of the same calls, each a line per interval (30 s, `stats_secs`):
//!
//! - XNU's round trips (hosted patch 0063, boot-arg `beringia_hcstats=1`): "BERINGIA hc N KIND: C calls, mean M ns,
//!   p50 A, p90 B, p99 D (bucket floors)", N the interval counted from 1;
//! - the loader's handling (native/linux/loader/cpustats.c, `beringia_xnu.ko stats_timing=1`): "xnu: handling, all
//!   CPUs, S s: KIND C calls mean M ns p50 A p90 B p99 D; KIND ...", its intervals counted here from 1 in the order of
//!   the lines.
//!
//! Over the intervals FIRST to LAST (default all), per kind: the calls (XNU's), each side's mean (the calls' total
//! time over their number) and the median of its interval medians (the upper one of an even count), and the
//! difference of the means: the world switch out and back with whatever the host does around the handler. The kinds
//! come by XNU's calls, most first; among equal counts (a kind the loader alone saw counts 0) by name, where the
//! Python's order was that of a set of strings and so changed from run to run. Neither side in the range: a line
//! saying so on stdout, exit 1. With no argument it prints its use and exits 2; a FIRST or LAST that `int()` refuses
//! or a trace.txt that cannot be read: "hcstats: MESSAGE" on stderr, exit 1, as the Python's traceback was. The
//! numbers are ASCII digits; the means are exact while a kind's calls times its mean stay below 2^53 ns.
use std::io::Write;

use regex::Regex;

const DOC: &str =
    "beringia perf hcstats: what a host call costs, from a run's trace.txt: XNU's round trips (hosted patch 0063, boot-arg
beringia_hcstats=1: \"BERINGIA hc N KIND: ...\") against the loader's handling of the same calls (beringia_xnu.ko
stats_timing=1: \"xnu: handling, all CPUs, ...\"), per kind, over every interval of the run or a range of them.

    beringia perf hcstats RUN_DIR [FIRST [LAST]]       intervals counted from 1, 30 s each (stats_secs)

Columns: calls (all CPUs), XNU's round trip and the loader's handling (means of the calls, and the calls' median
interval by interval, bucket floors, in ns), and their difference: the world switch out and back, with whatever the
host does around the handler (the state check, the FPU). The two sides' intervals are not aligned in time (each
starts its own clock), so a range is only approximately the same stretch of the run on both.";

/// One side's sums for a kind: the calls, their total time (calls times mean, ns) and each interval's median.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Side {
    pub calls: u128,
    pub total_ns: u128,
    pub medians: Vec<u128>,
}

impl Side {
    fn add(&mut self, n: u128, mean: u128, p50: u128) {
        self.calls += n;
        self.total_ns += n.saturating_mul(mean);
        self.medians.push(p50);
    }

    fn mean(&self) -> Option<f64> {
        (self.calls != 0).then(|| self.total_ns as f64 / self.calls as f64)
    }

    /// The upper median of the interval medians (0 for none).
    fn median(&self) -> u128 {
        let mut v = self.medians.clone();
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    }
}

/// Each kind's sums, in the order the kinds were first named.
pub type Kinds = Vec<(String, Side)>;

/// Both sides of a trace over the intervals `first..=last`, by kind in the order each side first named them.
pub fn read(text: &str, first: i128, last: i128) -> (Kinds, Kinds) {
    let xnu_re = Regex::new(
        r"BERINGIA hc ([0-9]+) (\w+): ([0-9]+) calls, mean ([0-9]+) ns, p50 ([0-9]+), p90 ([0-9]+), p99 ([0-9]+)",
    )
    .unwrap();
    let ldr_re = Regex::new(r"xnu: handling, all CPUs, [\d.]+ s: (.*)").unwrap();
    let kind_re = Regex::new(r"^(\w+) ([0-9]+) calls mean ([0-9]+) ns p50 ([0-9]+) p90 ([0-9]+) p99 ([0-9]+)").unwrap();
    let num = |s: &str| s.parse::<u128>().unwrap_or(u128::MAX);
    let (mut xnu, mut ldr): (Kinds, Kinds) = (Vec::new(), Vec::new());
    let slot = |v: &mut Kinds, kind: &str| -> usize {
        match v.iter().position(|(k, _)| k == kind) {
            Some(i) => i,
            None => {
                v.push((kind.to_string(), Side::default()));
                v.len() - 1
            }
        }
    };
    let mut ldr_ix: i128 = 0;
    for line in text.split_inclusive('\n') {
        if let Some(m) = xnu_re.captures(line) {
            let ix = i128::try_from(num(&m[1])).unwrap_or(i128::MAX);
            if first <= ix && ix <= last {
                let i = slot(&mut xnu, &m[2]);
                xnu[i].1.add(num(&m[3]), num(&m[4]), num(&m[5]));
            }
            continue;
        }
        if let Some(m) = ldr_re.captures(line) {
            ldr_ix += 1;
            if !(first <= ldr_ix && ldr_ix <= last) {
                continue;
            }
            for k in m[1].split("; ") {
                if let Some(km) = kind_re.captures(k) {
                    let i = slot(&mut ldr, &km[1]);
                    ldr[i].1.add(num(&km[2]), num(&km[3]), num(&km[4]));
                }
            }
        }
    }
    (xnu, ldr)
}

/// The table's rows, kinds by XNU's calls (most first), then by name.
pub fn table(xnu: &[(String, Side)], ldr: &[(String, Side)]) -> Vec<String> {
    let get = |v: &[(String, Side)], k: &str| v.iter().find(|(n, _)| n == k).map(|(_, s)| s.clone());
    let mut kinds: Vec<&str> = xnu.iter().chain(ldr).map(|(k, _)| k.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds.sort_by_key(|k| std::cmp::Reverse(get(xnu, k).map_or(0, |s| s.calls)));
    let mut rows = vec![
        "| kind | calls (XNU) | XNU round trip, mean / median ns | loader handling, mean / median ns | \
         switch and the rest, mean ns |"
            .to_string(),
        "|---|---|---|---|---|".to_string(),
    ];
    for kind in kinds {
        let (x, l) = (get(xnu, kind), get(ldr, kind));
        let xm = x.as_ref().and_then(Side::mean);
        let lm = l.as_ref().and_then(Side::mean);
        let side = |m: Option<f64>, s: &Option<Side>| match m {
            Some(m) => format!("{m:.0} / {}", s.as_ref().unwrap().median()),
            None => "-".to_string(),
        };
        let diff = match (xm, lm) {
            (Some(a), Some(b)) if kind != "idle" => format!("{:.0}", a - b),
            _ => "-".to_string(),
        };
        rows.push(format!(
            "| {kind} | {} | {} | {} | {diff} |",
            x.as_ref().map_or("-".to_string(), |s| s.calls.to_string()),
            side(xm, &x),
            side(lm, &l),
        ));
    }
    rows
}

/// `int(s)`: surrounding whitespace, a sign, ASCII digits with single underscores between them; a value past i128
/// is held at its end.
fn py_int(s: &str) -> Option<i128> {
    let s = s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c));
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let b = rest.as_bytes();
    let ok = !b.is_empty()
        && b.iter().enumerate().all(|(i, &c)| {
            c.is_ascii_digit()
                || (c == b'_' && i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit())
        });
    if !ok {
        return None;
    }
    let v = rest.replace('_', "").parse::<i128>().unwrap_or(i128::MAX);
    Some(if neg { -v } else { v })
}

/// `beringia perf hcstats ARGS`; returns the exit status.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    if args.is_empty() {
        let _ = writeln!(out, "{DOC}");
        return 2;
    }
    let dir = &args[0];
    let trace = if dir.is_empty() || dir.ends_with('/') {
        format!("{dir}trace.txt")
    } else {
        format!("{dir}/trace.txt")
    };
    let mut bounds = [1, 1_000_000_000];
    for (i, s) in args.iter().skip(1).take(2).enumerate() {
        match py_int(s) {
            Some(v) => bounds[i] = v,
            None => {
                let _ = writeln!(err, "hcstats: invalid literal for int() with base 10: '{s}'");
                return 1;
            }
        }
    }
    let text = match std::fs::read(&trace) {
        Ok(b) => String::from_utf8_lossy(&b).replace("\r\n", "\n").replace('\r', "\n"),
        Err(e) => {
            let _ = writeln!(err, "hcstats: {trace}: {e}");
            return 1;
        }
    };
    let (xnu, ldr) = read(&text, bounds[0], bounds[1]);
    if xnu.is_empty() && ldr.is_empty() {
        let _ = writeln!(
            out,
            "no host-call statistics in {trace} (beringia_hcstats=1, stats_timing=1)"
        );
        return 1;
    }
    for row in table(&xnu, &ldr) {
        let _ = writeln!(out, "{row}");
    }
    0
}
