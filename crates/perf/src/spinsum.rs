// SPDX-License-Identifier: GPL-2.0-only
//! Where the samples of a spindump report were taken (`beringia perf spinsum REPORT [--kernel KERNEL_UNSTRIPPED]
//! [--nm NM] [--top N] [--proc NAME]`; was tools/perf/spinsum.py, with the same arguments, output and exit status).
//!
//! The report is spindump's heavy format (`spindump -i TRACE -o REPORT`, as tools/perf/boot-record.sh runs it): a
//! "Process: NAME [PID]" line starts a process; under it each thread's frames are lines of two leading spaces, an
//! indent, a count and the frame, children indented deeper than their parent; kernel frames have a * before the
//! count. A sample is counted where it was taken (self time): a frame's count less its children's. A blank line, a
//! "  Thread" line or "  Binary Images" ends the stack; other lines are skipped.
//!
//! Prints the samples (kernel and user), the processes by samples with their kernel share (the first --top, default
//! 40, by Python's slice, so a negative N leaves out the last -N), the kernel's self time by function and the way into
//! the kernel (the first --top of each; up to three kernel frames joined by " > "), and the user self time by binary
//! and by function (25 each). With --proc only that process's samples count.
//!
//! A kernel frame is named by its address ([0x...]): with --kernel, the symbol at or below it in the kernel's text
//! or other sections (`NM --defined-only KERNEL`, symbols of type t or s, either case), if it is less than 0x40000
//! past it; a kext's address (0xffffff7f00000000 up to the kernel) as kext@ its page; else the address. Without an
//! address, the frame's first 40 characters. A user frame is named by the binary in its "(BINARY + N) [0x" and its
//! function, the text before " + " and " (", 70 characters at most.
//!
//! Equal counts keep the order they were first seen in. Counts are ASCII digits. Exit status: 0; 2 for bad
//! arguments (clap's text, not argparse's); 1, with "spinsum: MESSAGE" on stderr where the Python died with a
//! traceback: an unreadable report, nm missing or failing or printing an address that `int(x, 16)` refuses, or a
//! "Process:" line with no name.
use std::collections::HashMap;
use std::io::Write;
use std::process::Command;

use clap::Parser;
use regex::Regex;

#[derive(Parser, Debug)]
#[command(
    name = "beringia perf spinsum",
    args_override_self = true,
    infer_long_args = true,
    about = "Where the samples of a spindump report (heavy format) were taken"
)]
struct Args {
    /// The report (`spindump -i TRACE -o REPORT`)
    report: String,
    /// The unstripped kernel, for the kernel frames' symbols
    #[arg(long)]
    kernel: Option<String>,
    /// The nm that reads --kernel
    #[arg(long, default_value = "/usr/lib/llvm-21/bin/llvm-nm")]
    nm: String,
    /// How many processes and kernel functions to list
    #[arg(long, default_value = "40", value_parser = parse_int, allow_negative_numbers = true)]
    top: i128,
    /// Count only this process's samples
    #[arg(long)]
    proc: Option<String>,
}

/// `int(s)` as argparse's `type=int` reads it.
fn parse_int(s: &str) -> Result<i128, String> {
    py_int(s, 10).ok_or_else(|| format!("invalid int value: '{s}'"))
}

/// `int(s, radix)` for radix 10 or 16: surrounding whitespace, a sign, for 16 an optional 0x, digits with single
/// underscores between them (and after the 0x); a value past i128 is held at its end.
fn py_int(s: &str, radix: u32) -> Option<i128> {
    let s = s.trim_matches(is_space);
    let (neg, mut rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let mut prefixed = false;
    if radix == 16 {
        if let Some(r) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            rest = r;
            prefixed = true;
        }
    }
    let b = rest.as_bytes();
    let digit = |c: u8| (c as char).is_digit(radix);
    let ok = !b.is_empty()
        && b.iter().enumerate().all(|(i, &c)| {
            digit(c)
                || (c == b'_' && (i > 0 && digit(b[i - 1]) || i == 0 && prefixed) && i + 1 < b.len() && digit(b[i + 1]))
        });
    if !ok {
        return None;
    }
    let v = i128::from_str_radix(&rest.replace('_', ""), radix).unwrap_or(i128::MAX);
    Some(if neg { -v } else { v })
}

/// `str.isspace()`: Unicode's White_Space and the separators \x1c-\x1f.
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// The kernel's symbols, by address.
#[derive(Debug, Default)]
pub struct Symbols {
    syms: Vec<(i128, String)>,
}

impl Symbols {
    /// From nm's output: the lines of an address, a type t or s (either case) and a name.
    pub fn from_nm(text: &str) -> Result<Symbols, String> {
        let mut syms = Vec::new();
        for line in splitlines(text) {
            let p: Vec<&str> = line.split(is_space).filter(|w| !w.is_empty()).collect();
            if p.len() >= 3 && "ts".contains(p[1].to_lowercase().as_str()) {
                let addr =
                    py_int(p[0], 16).ok_or_else(|| format!("invalid literal for int() with base 16: '{}'", p[0]))?;
                syms.push((addr, p[2].to_string()));
            }
        }
        syms.sort();
        Ok(Symbols { syms })
    }

    /// The name of a kernel address, given as the hex digits after 0x.
    pub fn name(&self, hex: &str) -> String {
        let digits = hex.trim_start_matches('0');
        if digits.len() > 32 {
            // past every symbol's reach and the kexts' range
            return format!("0x{digits}");
        }
        let addr = u128::from_str_radix(hex, 16).unwrap_or(0);
        // an address past i128 is past every symbol's reach too
        if let (true, Ok(a)) = (addr >= 0xffffff8000000000, i128::try_from(addr)) {
            let i = self.syms.partition_point(|(s, _)| *s <= a);
            if i > 0 && a.saturating_sub(self.syms[i - 1].0) < 0x40000 {
                return self.syms[i - 1].1.clone();
            }
        }
        if (0xffffff7f00000000..0xffffff8000000000).contains(&addr) {
            return format!("kext@{:#x}", addr & !0xfff);
        }
        format!("{addr:#x}")
    }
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

/// A count per key, in the order the keys came.
#[derive(Debug, Default)]
struct Counter {
    index: HashMap<String, usize>,
    items: Vec<(String, i128)>,
}

impl Counter {
    fn add(&mut self, key: &str, n: i128) {
        match self.index.get(key) {
            Some(&i) => self.items[i].1 += n,
            None => {
                self.index.insert(key.to_string(), self.items.len());
                self.items.push((key.to_string(), n));
            }
        }
    }

    /// `Counter.most_common(n)`: the largest first, equal ones in the order they came; none for n <= 0.
    fn most_common(&self, n: i128) -> Vec<(String, i128)> {
        let mut v = self.items.clone();
        v.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        v.truncate(n.clamp(0, v.len() as i128) as usize);
        v
    }
}

/// A frame on the stack: its column, count, its children's counts, whether it is the kernel's, its name (for a user
/// frame binary and function) and for a kernel frame the way into the kernel.
struct Frame {
    col: usize,
    count: i128,
    childsum: i128,
    kern: bool,
    key: String,
    binary: String,
    entry: String,
}

/// The samples of a report, counted where they were taken.
#[derive(Default)]
struct Tally {
    proc: Option<String>,
    only: Option<String>,
    per_proc: Vec<(String, [i128; 2])>,
    kself: Counter,
    kentry: Counter,
    uself: Counter,
    ufunc: Vec<((String, String), i128)>,
    ufunc_index: HashMap<(String, String), usize>,
    stack: Vec<Frame>,
}

impl Tally {
    /// Pops the frames at column `upto` or deeper, counting their own samples.
    fn close(&mut self, upto: usize) {
        while self.stack.last().is_some_and(|f| f.col >= upto) {
            let f = self.stack.pop().unwrap();
            let own = f.count - f.childsum;
            let Some(proc) = &self.proc else { continue };
            if own <= 0 || self.only.as_ref().is_some_and(|o| o != proc) {
                continue;
            }
            let i = match self.per_proc.iter().position(|(n, _)| n == proc) {
                Some(i) => i,
                None => {
                    self.per_proc.push((proc.clone(), [0, 0]));
                    self.per_proc.len() - 1
                }
            };
            self.per_proc[i].1[usize::from(f.kern)] += own;
            if f.kern {
                self.kself.add(&f.key, own);
                self.kentry.add(&f.entry, own);
            } else {
                self.uself.add(&f.binary, own);
                let k = (f.binary, f.key);
                match self.ufunc_index.get(&k) {
                    Some(&i) => self.ufunc[i].1 += own,
                    None => {
                        self.ufunc_index.insert(k.clone(), self.ufunc.len());
                        self.ufunc.push((k, own));
                    }
                }
            }
        }
    }
}

/// The first `n` characters of `s`.
fn head(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// `seq[:n]`'s length.
fn slice_len(len: usize, n: i128) -> usize {
    if n >= 0 {
        n.min(len as i128) as usize
    } else {
        (len as i128 + n).max(0) as usize
    }
}

/// The report summed up, as the tool prints it.
pub fn summarize(text: &str, syms: &Symbols, top: i128, only: Option<&str>) -> Result<String, String> {
    let frame_re = Regex::new(r"^( *)(\*?)([0-9]+) +(.*)$").unwrap();
    let addr_re = Regex::new(r"\[(0x[0-9a-f]+)\]").unwrap();
    let bin_re = Regex::new(r"\(([^()]+?) \+ \d+\) \[0x").unwrap();
    let mut t = Tally {
        only: only.filter(|o| !o.is_empty()).map(str::to_string),
        ..Default::default()
    };
    for line in text.split_inclusive('\n') {
        if line.starts_with("Process:") {
            t.close(0);
            // line.split(None, 1)[1]: what follows the first word and the whitespace after it
            let rest = line.trim_start_matches(is_space);
            let after = rest
                .find(is_space)
                .map_or("", |i| rest[i..].trim_start_matches(is_space));
            if after.is_empty() {
                return Err(format!(
                    "a Process: line with no name: {:?}",
                    line.trim_end_matches('\n')
                ));
            }
            let name = after.rsplit_once(" [").map_or(after, |(a, _)| a);
            t.proc = Some(name.trim_matches(is_space).to_string());
            continue;
        }
        let body = line.strip_suffix('\n').unwrap_or(line);
        let m = frame_re.captures(body);
        let Some(m) = m.filter(|_| line.starts_with("  ")) else {
            if line.trim_matches(is_space).is_empty()
                || line.starts_with("  Thread")
                || line.starts_with("  Binary Images")
            {
                t.close(0);
            }
            continue;
        };
        let col = m[1].len() + m[2].len();
        let count: i128 = m[3].parse().unwrap_or(i128::MAX);
        let kern = &m[2] == "*";
        let rest = &m[4];
        t.close(col);
        if let Some(parent) = t.stack.last_mut() {
            parent.childsum += count;
        }
        let frame = if kern {
            let key = match addr_re.captures(rest) {
                Some(a) => syms.name(&a[1][2..]),
                None => head(rest, 40).to_string(),
            };
            let entry = match t.stack.last() {
                Some(p) if p.kern => {
                    if p.entry.matches(" > ").count() >= 2 {
                        p.entry.clone()
                    } else {
                        format!("{} > {key}", p.entry)
                    }
                }
                _ => key.clone(),
            };
            Frame {
                col,
                count,
                childsum: 0,
                kern,
                key,
                binary: String::new(),
                entry,
            }
        } else {
            let binary = bin_re.captures(rest).map_or("?".to_string(), |b| b[1].to_string());
            let func = rest.split(" + ").next().unwrap().split(" (").next().unwrap();
            Frame {
                col,
                count,
                childsum: 0,
                kern,
                key: head(func, 70).to_string(),
                binary,
                entry: String::new(),
            }
        };
        t.stack.push(frame);
    }
    t.close(0);

    let total: i128 = t.per_proc.iter().map(|(_, [u, k])| u + k).sum();
    let ktotal: i128 = t.per_proc.iter().map(|(_, [_, k])| k).sum();
    let utotal = total - ktotal;
    let pct = |n: i128, of: i128| format!("{:5.1}", 100.0 * n as f64 / of as f64);
    let mut o = format!(
        "samples {total} (1 per ms on a CPU): kernel {ktotal} ({:.1}%), user {utotal}\n",
        100.0 * ktotal as f64 / total.max(1) as f64
    );
    o.push_str("\n== processes by samples: total, kernel share\n");
    let mut procs = t.per_proc.clone();
    procs.sort_by_key(|(_, [u, k])| std::cmp::Reverse(u + k));
    for (name, [u, k]) in &procs[..slice_len(procs.len(), top)] {
        o.push_str(&format!(
            "{:7}  {}%  kernel {:3.0}%  {name}\n",
            u + k,
            pct(u + k, total),
            100.0 * *k as f64 / (u + k) as f64
        ));
    }
    o.push_str("\n== kernel self time by function\n");
    for (key, n) in t.kself.most_common(top) {
        o.push_str(&format!("{n:7}  {}%  {key}\n", pct(n, ktotal.max(1))));
    }
    o.push_str("\n== the way into the kernel (first kernel frames), self samples below it\n");
    for (key, n) in t.kentry.most_common(top) {
        o.push_str(&format!("{n:7}  {}%  {key}\n", pct(n, ktotal.max(1))));
    }
    o.push_str("\n== user self time by binary\n");
    for (key, n) in t.uself.most_common(25) {
        o.push_str(&format!("{n:7}  {}%  {key}\n", pct(n, utotal.max(1))));
    }
    o.push_str("\n== user self time by function\n");
    let mut ufunc = t.ufunc.clone();
    ufunc.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for ((binary, func), n) in ufunc.iter().take(25) {
        o.push_str(&format!("{n:7}  {}%  {binary}  {func}\n", pct(*n, utotal.max(1))));
    }
    Ok(o)
}

/// `beringia perf spinsum ARGS`; returns the exit status.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let a = match Args::try_parse_from(std::iter::once("beringia perf spinsum".to_string()).chain(args.iter().cloned()))
    {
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
    match run(&a) {
        Ok(text) => {
            let _ = write!(out, "{text}");
            0
        }
        Err(e) => {
            let _ = writeln!(err, "spinsum: {e}");
            1
        }
    }
}

fn run(a: &Args) -> Result<String, String> {
    let mut syms = Symbols::default();
    if let Some(kernel) = a.kernel.as_deref().filter(|k| !k.is_empty()) {
        let r = Command::new(&a.nm)
            .arg("--defined-only")
            .arg(kernel)
            .output()
            .map_err(|e| format!("{}: {e}", a.nm))?;
        if !r.status.success() {
            return Err(format!("{} --defined-only {kernel}: {}", a.nm, r.status));
        }
        let text = String::from_utf8(r.stdout).map_err(|e| format!("{}: its output: {e}", a.nm))?;
        syms = Symbols::from_nm(&text.replace("\r\n", "\n").replace('\r', "\n"))?;
    }
    let bytes = std::fs::read(&a.report).map_err(|e| format!("{}: {e}", a.report))?;
    let text = String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    summarize(&text, &syms, a.top, a.proc.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_as_python_reads_it() {
        assert_eq!(py_int("ffffff8000200000", 16), Some(0xffffff8000200000));
        assert_eq!(py_int("0x_ff", 16), Some(255));
        assert_eq!(py_int("0X1f", 16), Some(31));
        assert_eq!(py_int("_ff", 16), None);
        assert_eq!(py_int("0x", 16), None);
        assert_eq!(py_int("g", 16), None);
        assert_eq!(py_int(" 1_0 ", 10), Some(10));
    }

    #[test]
    fn slices_as_python_cuts_them() {
        assert_eq!(slice_len(5, 3), 3);
        assert_eq!(slice_len(5, -2), 3);
        assert_eq!(slice_len(5, -9), 0);
        assert_eq!(slice_len(5, 99), 5);
    }
}
