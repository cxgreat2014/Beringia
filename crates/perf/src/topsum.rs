// SPDX-License-Identifier: GPL-2.0-only
//! The processes that kept the hosted CPUs busy, from tools/perf/macos-top.sh's log (`beringia perf topsum LOG
//! [N]`; was tools/perf/topsum.py, with the same arguments, output and exit status).
//!
//! The log is `top -l COUNT -n 20 -o cpu -stats pid,command,cpu,time,threads,state` as macos-top.sh runs it: each
//! sample starts at "Processes:", has a "CPU usage: U% user, S% sys, I% idle" line and a table under the header
//! "PID COMMAND ...". The command may hold spaces, so a row's %CPU is its fourth word from the right and the command
//! is everything between the PID and that. The first sample has no CPU deltas and is left out. For each other
//! sample the tool prints the machine's shares and the N (default 6) busiest processes, then each process's mean
//! %CPU over those samples (100% is one CPU), the twelve busiest.
//!
//! Python's rules are kept where the log could reach them: invalid UTF-8 is replaced, the lines are split where
//! `str.splitlines` splits them and the words where `str.split` does, %CPU is read as `float()` reads it (nan and
//! inf too; a word it refuses leaves the row out), and N as `int()` reads it (N of 0 or less names none). A
//! process's %CPU in one sample is the sum of its rows. Among equal values the first seen comes first; a NaN sorts
//! after every number. Digits are ASCII digits.
use std::io::Write;
use std::path::Path;

use regex::Regex;

const DOC: &str =
    "beringia perf topsum: the processes that kept the hosted CPUs busy, from tools/perf/macos-top.sh's log.

    beringia perf topsum LOG [N]

LOG is the probe's /var/tmp/LABEL.log copied out of the run's image (tools/debug/run-files.sh). Prints, for each top
sample after the first (which has no CPU deltas), the machine's user/sys/idle shares and the N (default 6) busiest
processes, then each process's mean %CPU over the samples (100% is one CPU).";

/// One sample: the user, sys and idle shares as top wrote them ("?" if it wrote none), and each command's %CPU in
/// the order the table lists them.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub load: [String; 3],
    pub procs: Vec<(String, f64)>,
}

/// The samples of a log, the first one included.
pub fn samples(text: &str) -> Vec<Sample> {
    let load_re = Regex::new(r"CPU usage: ([\d.]+)% user, ([\d.]+)% sys, ([\d.]+)% idle").unwrap();
    let mut all = Vec::new();
    for chunk in text.split("Processes:").skip(1) {
        let load = match load_re.captures(chunk) {
            Some(c) => [c[1].to_string(), c[2].to_string(), c[3].to_string()],
            None => ["?".to_string(), "?".to_string(), "?".to_string()],
        };
        let mut procs: Vec<(String, f64)> = Vec::new();
        let mut table = false;
        for line in splitlines(chunk) {
            let t = split(line);
            if t.len() >= 2 && t[0] == "PID" && t[1] == "COMMAND" {
                table = true;
                continue;
            }
            if table && t.len() >= 6 && t[0].bytes().all(|b| b.is_ascii_digit()) {
                if let Some(cpu) = py_float(t[t.len() - 4]) {
                    let name = t[1..t.len() - 4].join(" ");
                    match procs.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, v)) => *v += cpu,
                        None => procs.push((name, 0.0 + cpu)),
                    }
                }
            }
        }
        all.push(Sample { load, procs });
    }
    all
}

/// `Counter.most_common(n)`: the largest first, equal ones in the order they came; NaN last.
fn most_common(items: &[(String, f64)], n: i128) -> Vec<(String, f64)> {
    let key = |v: f64| if v.is_nan() { f64::NEG_INFINITY } else { v };
    let mut v = items.to_vec();
    v.sort_by(|a, b| key(b.1).partial_cmp(&key(a.1)).unwrap());
    v.truncate(n.clamp(0, v.len() as i128) as usize);
    v
}

/// `%.0f`, with Python's spelling of NaN.
fn f0(x: f64) -> String {
    if x.is_nan() {
        "nan".to_string()
    } else {
        format!("{x:.0}")
    }
}

/// `beringia perf topsum ARGS`; returns the exit status.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    if args.is_empty() {
        let _ = writeln!(out, "{DOC}");
        return 2;
    }
    let n = match args.get(1) {
        None => 6,
        Some(s) => match py_int(s) {
            Some(n) => n,
            None => {
                let _ = writeln!(err, "topsum: invalid literal for int() with base 10: '{s}'");
                return 1;
            }
        },
    };
    let text = match std::fs::read(Path::new(&args[0])) {
        Ok(b) => universal_newlines(&String::from_utf8_lossy(&b)),
        Err(e) => {
            let _ = writeln!(err, "topsum: {}: {e}", args[0]);
            return 1;
        }
    };
    let all: Vec<Sample> = samples(&text).into_iter().skip(1).collect();
    let mut total: Vec<(String, f64)> = Vec::new();
    for (i, s) in all.iter().enumerate() {
        for (name, v) in &s.procs {
            match total.iter_mut().find(|(n, _)| n == name) {
                Some((_, t)) => *t += v,
                None => total.push((name.clone(), *v)),
            }
        }
        let busiest: Vec<String> = most_common(&s.procs, n)
            .iter()
            .map(|(k, v)| format!("{k} {}", f0(*v)))
            .collect();
        let _ = writeln!(
            out,
            "{:2}  user {}% sys {}% idle {}%: {}",
            i + 1,
            s.load[0],
            s.load[1],
            s.load[2],
            busiest.join(", ")
        );
    }
    if !all.is_empty() {
        let means: Vec<String> = most_common(&total, 12)
            .iter()
            .map(|(k, v)| format!("{k} {}", f0(v / all.len() as f64)))
            .collect();
        let _ = writeln!(out, "mean %CPU: {}", means.join(", "));
    }
    0
}

/// `str.isspace()`: Unicode's White_Space and the separators \x1c-\x1f.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// `str.split()`.
fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// `str.splitlines()`: lines end at \n, \r, \r\n, \v, \f, \x1c-\x1e, \x85,   and  .
fn splitlines(s: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            lines.push(&s[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && it.peek().map(|&(_, c)| c) == Some('\n') {
                it.next();
                start += 1;
            }
        }
    }
    if start < s.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// Text as a file opened in text mode reads it: \r\n and a lone \r become \n.
fn universal_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// The digits of `int()` and `float()`: ASCII digits, single underscores allowed between two of them.
fn digits(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let ok = !b.is_empty()
        && b.iter().enumerate().all(|(i, &c)| {
            c.is_ascii_digit()
                || (c == b'_' && i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit())
        });
    ok.then(|| s.replace('_', ""))
}

/// `int(s)`: surrounding whitespace, a sign, digits; a value past i128 is held at its end.
fn py_int(s: &str) -> Option<i128> {
    let s = s.trim_matches(is_space);
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let d = digits(rest)?;
    let v = d.parse::<i128>().unwrap_or(i128::MAX);
    Some(if neg { -v } else { v })
}

/// `float(s)`: surrounding whitespace, then what Rust parses (a decimal with an optional exponent, inf, infinity or
/// nan, in any case, signed or not: the same grammar), with Python's single underscores between digits.
fn py_float(s: &str) -> Option<f64> {
    let s = s.trim_matches(is_space);
    let b = s.as_bytes();
    let underscores_ok = b.iter().enumerate().all(|(i, &c)| {
        c != b'_' || (i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit())
    });
    if !underscores_ok {
        return None;
    }
    s.replace('_', "").parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_as_python_reads_them() {
        assert_eq!(py_float("1_0.5"), Some(10.5));
        assert_eq!(py_float("1e1_0"), Some(1e10));
        assert_eq!(py_float("1__0"), None);
        assert_eq!(py_float("_1"), None);
        assert_eq!(py_float("1."), Some(1.0));
        assert_eq!(py_float(".5"), Some(0.5));
        assert_eq!(py_float("-InF"), Some(f64::NEG_INFINITY));
        assert!(py_float("nan").unwrap().is_nan());
        assert_eq!(py_float("0x10"), None);
        assert_eq!(py_float("1,5"), None);
        assert_eq!(py_float("++1"), None);
    }

    #[test]
    fn ints_as_python_reads_them() {
        assert_eq!(py_int(" +7 "), Some(7));
        assert_eq!(py_int("-1_000"), Some(-1000));
        assert_eq!(py_int("1.0"), None);
        assert_eq!(py_int(""), None);
    }

    #[test]
    fn lines_end_where_python_ends_them() {
        assert_eq!(splitlines("a\r\nb\x0cc\u{2028}d\n"), vec!["a", "b", "c", "d"]);
        assert_eq!(splitlines("a\n\nb"), vec!["a", "", "b"]);
    }
}
