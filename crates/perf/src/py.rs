// SPDX-License-Identifier: GPL-2.0-only
//! What frame-budget, rates and present-trace got from Python itself, kept so that their output stays the same:
//! `repr(float)`, `"%.Nf"` and `"%g"`, `repr(str)`, `json.dumps`, `int()` and `float()` of text, `sum()`, `max()`,
//! text-mode lines with `errors="replace"`, OS errors as Python words them, and the part of argparse the three tools
//! use (their usage, help and error text, exit status 2). crates/checks uses it too, for the evidence checkers' output
//! and command lines.
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

/// `str.isspace()` (and `\s` of a `str` pattern): Unicode's White_Space and the separators \x1c-\x1f.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// `str.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// A Unicode decimal digit (general category Nd), which `\d`, `int()` and `float()` take as Python does.
fn is_decimal(c: char) -> bool {
    static ND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Nd}$").unwrap());
    let mut b = [0u8; 4];
    ND.is_match(c.encode_utf8(&mut b))
}

/// The value of a decimal digit: Unicode lays out each script's digits as runs of ten from its zero.
fn decimal_value(c: char) -> u32 {
    if c.is_ascii_digit() {
        return c as u32 - '0' as u32;
    }
    let mut zero = c as u32;
    while let Some(p) = zero.checked_sub(1).and_then(char::from_u32) {
        if !is_decimal(p) {
            break;
        }
        zero -= 1;
    }
    (c as u32 - zero) % 10
}

/// `_PyUnicode_TransformDecimalAndSpaceToASCII`, which `int()` and `float()` apply first: whitespace becomes a space,
/// a decimal digit its ASCII digit, any other non-ASCII character '?'.
fn to_ascii(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                c
            } else if is_space(c) {
                ' '
            } else if is_decimal(c) {
                char::from(b'0' + decimal_value(c) as u8)
            } else {
                '?'
            }
        })
        .collect()
}

/// Digits with single underscores between them (PEP 515), the underscores removed; None if not that.
fn digits_with_underscores(s: &str, radix: u32) -> Option<String> {
    let mut out = String::new();
    let mut last_underscore = true;
    for c in s.chars() {
        if c == '_' {
            if last_underscore {
                return None;
            }
            last_underscore = true;
        } else if c.is_digit(radix) {
            out.push(c);
            last_underscore = false;
        } else {
            return None;
        }
    }
    if last_underscore {
        return None;
    }
    Some(out)
}

/// What `int(text)` or `int(text, 0)` made of a text.
#[derive(Debug, Clone, PartialEq)]
pub enum Int {
    Ok(i128),
    /// Python would have made an integer of more than 127 bits, which these tools do not keep.
    TooBig,
    /// ValueError.
    Invalid,
}

/// `int(text)` (base 10) or, with `base0`, `int(text, 0)` (a 0x, 0o or 0b prefix, and no leading zeros otherwise).
pub fn parse_int(text: &str, base0: bool) -> Int {
    let ascii = to_ascii(text);
    let s = ascii.trim_matches(' ');
    let (negative, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = s.to_ascii_lowercase();
    let (radix, body) = if base0 && lower.len() >= 2 && lower.starts_with('0') {
        match &lower[1..2] {
            "x" => (16, &lower[2..]),
            "o" => (8, &lower[2..]),
            "b" => (2, &lower[2..]),
            _ => (10, &lower[..]),
        }
    } else {
        (10, &lower[..])
    };
    // After a prefix an underscore may come first ("0x_1f").
    let body = if radix != 10 {
        body.strip_prefix('_').unwrap_or(body)
    } else {
        body
    };
    let Some(digits) = digits_with_underscores(body, radix) else {
        return Int::Invalid;
    };
    if base0 && radix == 10 && digits.len() > 1 && digits.starts_with('0') && digits.bytes().any(|b| b != b'0') {
        return Int::Invalid;
    }
    match i128::from_str_radix(&digits, radix) {
        Ok(v) => Int::Ok(if negative { -v } else { v }),
        Err(_) => Int::TooBig,
    }
}

/// `float(text)`, or None where Python raises ValueError.
pub fn parse_float(text: &str) -> Option<f64> {
    static GRAMMAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^[+-]?(?:(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:e[+-]?[0-9]+)?|inf|infinity|nan)$").unwrap()
    });
    let ascii = to_ascii(text);
    let s = ascii.trim_matches(' ');
    // Underscores only between digits.
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'_' && !(i > 0 && b[i - 1].is_ascii_digit() && b.get(i + 1).is_some_and(|n| n.is_ascii_digit())) {
            return None;
        }
    }
    let s = s.replace('_', "");
    if !GRAMMAR.is_match(&s) {
        return None;
    }
    s.parse::<f64>().ok()
}

/// `repr(float)` (and `str(float)`): the shortest digits that read back, in fixed notation from 1e-4 up to 1e16.
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let e = format!("{x:e}");
    let (mantissa, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let decpt = exp + 1;
    let n = digits.len() as i32;
    let body = if decpt <= -4 || decpt > 16 {
        let mut m = digits[..1].to_string();
        if n > 1 {
            m.push('.');
            m.push_str(&digits[1..]);
        }
        let e = decpt - 1;
        format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
    } else if decpt <= 0 {
        format!("0.{}{digits}", "0".repeat((-decpt) as usize))
    } else if decpt >= n {
        format!("{digits}{}.0", "0".repeat((decpt - n) as usize))
    } else {
        format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
    };
    format!("{sign}{body}")
}

/// `"%.Nf" % x`.
pub fn fixed(x: f64, prec: usize) -> String {
    if x.is_nan() {
        "nan".into()
    } else if x.is_infinite() {
        if x > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        }
    } else {
        format!("{x:.prec$}")
    }
}

/// `"%g" % x`: six significant digits, trailing zeros dropped, exponent form below 1e-4 and from 1e6.
pub fn g(x: f64) -> String {
    if !x.is_finite() {
        return fixed(x, 0);
    }
    let e = format!("{x:.5e}");
    let (mantissa, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let trim = |s: String| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if !(-4..6).contains(&exp) {
        format!(
            "{}e{}{:02}",
            trim(mantissa.to_string()),
            if exp < 0 { '-' } else { '+' },
            exp.abs()
        )
    } else {
        trim(format!("{x:.*}", (5 - exp) as usize))
    }
}

/// Whether `str.isprintable()` holds for a character, near enough for error messages: not a control character, not
/// a format character of the common ones, and no whitespace but the space.
fn printable(c: char) -> bool {
    !(c.is_control()
        || (c != ' ' && is_space(c))
        || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}'))
}

/// `repr(str)`.
pub fn repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// A value as `json.dumps` writes it.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    List(Vec<Json>),
    /// Keys in insertion order (a dict's).
    Dict(Vec<(String, Json)>),
}

impl Json {
    /// A dict from its items.
    pub fn dict<const N: usize>(items: [(&str, Json); N]) -> Json {
        Json::Dict(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    /// None or the value.
    pub fn opt<T>(v: Option<T>, f: impl FnOnce(T) -> Json) -> Json {
        v.map(f).unwrap_or(Json::Null)
    }

    /// The value of a key of a dict.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Dict(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// A JSON string with `ensure_ascii`: every character outside space to tilde escaped.
fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// `json.dumps(value, indent=indent, sort_keys=sort_keys)` (`allow_nan` as Python's default: NaN, Infinity).
pub fn dumps(value: &Json, indent: usize, sort_keys: bool) -> String {
    let mut out = String::new();
    dump(value, indent, sort_keys, 0, &mut out);
    out
}

/// `json.dumps(value)`: one line, items apart by ", " and keys from values by ": ".
pub fn dumps_line(value: &Json) -> String {
    let mut out = String::new();
    dump_line(value, &mut out);
    out
}

fn dump_line(value: &Json, out: &mut String) {
    match value {
        Json::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump_line(item, out);
            }
            out.push(']');
        }
        Json::Dict(items) => {
            out.push('{');
            for (i, (k, v)) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                json_str(k, out);
                out.push_str(": ");
                dump_line(v, out);
            }
            out.push('}');
        }
        scalar => dump(scalar, 0, false, 0, out),
    }
}

fn dump(value: &Json, indent: usize, sort_keys: bool, level: usize, out: &mut String) {
    let newline = |out: &mut String, level: usize| {
        out.push('\n');
        out.push_str(&" ".repeat(indent * level));
    };
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(i) => out.push_str(&i.to_string()),
        Json::Float(f) if f.is_nan() => out.push_str("NaN"),
        Json::Float(f) if f.is_infinite() => out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Json::Float(f) => out.push_str(&float_repr(*f)),
        Json::Str(s) => json_str(s, out),
        Json::List(items) if items.is_empty() => out.push_str("[]"),
        Json::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, level + 1);
                dump(item, indent, sort_keys, level + 1, out);
            }
            newline(out, level);
            out.push(']');
        }
        Json::Dict(items) if items.is_empty() => out.push_str("{}"),
        Json::Dict(items) => {
            let mut items: Vec<&(String, Json)> = items.iter().collect();
            if sort_keys {
                items.sort_by(|a, b| a.0.cmp(&b.0));
            }
            out.push('{');
            for (i, (k, v)) in items.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, level + 1);
                json_str(k, out);
                out.push_str(": ");
                dump(v, indent, sort_keys, level + 1, out);
            }
            newline(out, level);
            out.push('}');
        }
    }
}

/// `sum()` of floats (CPython 3.12 and later): Neumaier's compensated sum, started from the integer 0.
pub fn fsum(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let mut values = values.into_iter();
    // 0 + the first float is that float (but -0.0 becomes 0.0).
    let first = values.next()?;
    let mut total = 0.0 + first;
    let mut c = 0.0;
    for x in values {
        let t = total + x;
        if total.abs() >= x.abs() {
            c += (total - t) + x;
        } else {
            c += (x - t) + total;
        }
        total = t;
    }
    if c != 0.0 && c.is_finite() {
        total += c;
    }
    Some(total)
}

/// `max(values)`: the first value that no later one is greater than (`>`, so NaN is kept only in front).
pub fn max_f(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    values.into_iter().fold(None, |m, v| match m {
        Some(m) if v.partial_cmp(&m) != Some(std::cmp::Ordering::Greater) => Some(m),
        _ => Some(v),
    })
}

/// `min(values)`, as `max_f` with `<`.
pub fn min_f(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    values.into_iter().fold(None, |m, v| match m {
        Some(m) if v.partial_cmp(&m) != Some(std::cmp::Ordering::Less) => Some(m),
        _ => Some(v),
    })
}

/// A stable merge sort by `<` alone, as Python's `sorted` compares: it never needs a total order (NaN, or values
/// that cannot be compared, which `lt` reports as an error and which stop the sort).
pub fn try_sort<T: Clone, E>(v: Vec<T>, lt: &mut impl FnMut(&T, &T) -> Result<bool, E>) -> Result<Vec<T>, E> {
    if v.len() < 2 {
        return Ok(v);
    }
    let mut right = v;
    let left = right.drain(..right.len() / 2).collect();
    let (left, right) = (try_sort(left, lt)?, try_sort(right, lt)?);
    let mut out = Vec::with_capacity(left.len() + right.len());
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        // Take from the right only when it is less, so equal values keep their order.
        if lt(&right[j], &left[i])? {
            out.push(right[j].clone());
            j += 1;
        } else {
            out.push(left[i].clone());
            i += 1;
        }
    }
    out.extend_from_slice(&left[i..]);
    out.extend_from_slice(&right[j..]);
    Ok(out)
}

/// `sorted(values)` of floats.
pub fn sorted_f(values: Vec<f64>) -> Vec<f64> {
    match try_sort::<f64, ()>(values, &mut |a, b| Ok(a < b)) {
        Ok(v) => v,
        Err(()) => unreachable!(),
    }
}

/// An OS error as Python words it: `[Errno 2] No such file or directory: 'gpud.log'`.
pub fn os_error(e: &io::Error, path: &str) -> String {
    match e.raw_os_error() {
        Some(code) => {
            let text = io::Error::from_raw_os_error(code).to_string();
            let text = text
                .strip_suffix(&format!(" (os error {code})"))
                .unwrap_or(&text)
                .to_string();
            format!("[Errno {code}] {text}: {}", repr_str(path))
        }
        None => format!("{e}: {}", repr_str(path)),
    }
}

/// The lines of a file read in text mode: invalid UTF-8 replaced (`errors="replace"`), \r\n and a lone \r read as
/// \n, each line with its \n (the last one without, if the file does not end in one).
pub struct Lines<R> {
    reader: R,
    buf: Vec<u8>,
    pending: VecDeque<String>,
}

impl<R: BufRead> Lines<R> {
    pub fn new(reader: R) -> Self {
        Lines {
            reader,
            buf: Vec::new(),
            pending: VecDeque::new(),
        }
    }

    pub fn next_line(&mut self) -> io::Result<Option<String>> {
        if let Some(l) = self.pending.pop_front() {
            return Ok(Some(l));
        }
        self.buf.clear();
        if self.reader.read_until(b'\n', &mut self.buf)? == 0 {
            return Ok(None);
        }
        let mut start = 0;
        let b = &self.buf;
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\r' {
                let mut line = String::from_utf8_lossy(&b[start..i]).into_owned();
                line.push('\n');
                self.pending.push_back(line);
                i += if b.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            } else {
                i += 1;
            }
        }
        if start < b.len() {
            self.pending
                .push_back(String::from_utf8_lossy(&b[start..]).into_owned());
        }
        Ok(self.pending.pop_front())
    }
}

/// A file opened for its lines (`open(path, errors="replace")`), through gzip for a `.gz` name when `gzip` is set.
pub fn open_lines(path: &str, gzip: bool) -> Result<Lines<Box<dyn BufRead>>, String> {
    let f = File::open(path).map_err(|e| os_error(&e, path))?;
    if f.metadata().map(|m| m.is_dir()).unwrap_or(false) {
        return Err(os_error(&io::Error::from_raw_os_error(21), path));
    }
    let reader: Box<dyn BufRead> = if gzip && path.ends_with(".gz") {
        Box::new(BufReader::new(flate2::read::MultiGzDecoder::new(BufReader::new(f))))
    } else {
        Box::new(BufReader::new(f))
    };
    Ok(Lines::new(reader))
}

/// A whole file's text as `Path.read_text(errors="replace")` reads it.
pub fn read_text(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n"))
}

/// `str.splitlines()`.
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if matches!(
            c,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            out.push(&s[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' && it.peek().map(|p| p.1) == Some('\n') {
                it.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// One option of a tool's command line.
pub struct Opt {
    /// The long name, `--csv`.
    pub long: &'static str,
    /// Whether it takes a value (else it is a flag).
    pub takes_value: bool,
}

/// A tool's command line, as its argparse parser had it: `-h/--help`, the options, then the positional argument.
pub struct Cli {
    /// The usage line(s), `usage: ...\n`.
    pub usage: &'static str,
    /// What `-h` prints.
    pub help: &'static str,
    /// The program's name in error lines.
    pub prog: &'static str,
    pub options: &'static [Opt],
    /// The positional argument's name; "" for none.
    pub positional: &'static str,
    /// Whether it takes one or more (`nargs="+"`) rather than exactly one.
    pub many: bool,
    /// The options that must be given (`required=True`).
    pub required: &'static [&'static str],
    /// The options whose value is a number (`type=float`): an error at once for one that is not.
    pub floats: &'static [&'static str],
    /// The options whose value is an integer (`type=int`), likewise.
    pub ints: &'static [&'static str],
}

/// The parsed command line: the options' values (a flag's is "") and the positional values.
#[derive(Debug, Default)]
pub struct Args {
    pub options: Vec<(&'static str, String)>,
    pub positional: Vec<String>,
}

impl Args {
    /// The last value given for an option.
    pub fn get(&self, long: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(k, _)| *k == long)
            .map(|(_, v)| v.as_str())
    }
}

/// How a parse ended without arguments to run on: the exit status, after printing help or an error.
pub type Exit = i32;

enum Class {
    /// A value ('A').
    Value,
    /// An option: `None` for help, else the index of the option; its explicit value and whether an '=' gave it.
    Opt(Option<usize>, Option<String>, bool),
    /// An option the parser does not know ('O', goes to the extras).
    Unknown,
    /// The first `--` ('-').
    Dashes,
}

impl Cli {
    fn error(&self, err: &mut dyn Write, msg: &str) -> Exit {
        let _ = writeln!(err, "{}{}: error: {msg}", self.usage, self.prog);
        2
    }

    /// An option's value as its type takes it: argparse stops at the first that is not a number.
    fn value(&self, opt: usize, v: &str, err: &mut dyn Write) -> Result<(), Exit> {
        let long = self.options[opt].long;
        if self.floats.contains(&long) && parse_float(v).is_none() {
            return Err(self.error(err, &format!("argument {long}: invalid float value: {}", repr_str(v))));
        }
        if self.ints.contains(&long) && parse_int(v, false) == Int::Invalid {
            return Err(self.error(err, &format!("argument {long}: invalid int value: {}", repr_str(v))));
        }
        Ok(())
    }

    fn name(&self, opt: Option<usize>) -> String {
        match opt {
            None => "-h/--help".into(),
            Some(i) => self.options[i].long.into(),
        }
    }

    /// Every option string: (string, None for help or the option's index).
    fn strings(&self) -> Vec<(&'static str, Option<usize>)> {
        let mut v = vec![("-h", None), ("--help", None)];
        v.extend(self.options.iter().enumerate().map(|(i, o)| (o.long, Some(i))));
        v
    }

    /// argparse's `_parse_optional`.
    fn classify(&self, arg: &str, err: &mut dyn Write) -> Result<Class, Exit> {
        static NEGATIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-\d+$|^-\d*\.\d+$").unwrap());
        let strings = self.strings();
        if !arg.starts_with('-') {
            return Ok(Class::Value);
        }
        if let Some((_, o)) = strings.iter().find(|(s, _)| *s == arg) {
            return Ok(Class::Opt(*o, None, false));
        }
        if arg.len() == 1 {
            return Ok(Class::Value);
        }
        if let Some((name, value)) = arg.split_once('=') {
            if let Some((_, o)) = strings.iter().find(|(s, _)| *s == name) {
                return Ok(Class::Opt(*o, Some(value.to_string()), true));
            }
        }
        // Prefixes: a long option abbreviated, or a short one with its value run on.
        let mut found: Vec<(&str, Option<usize>, Option<String>, bool)> = Vec::new();
        if arg.starts_with("--") {
            let (prefix, value) = match arg.split_once('=') {
                Some((p, v)) => (p, Some(v.to_string())),
                None => (arg, None),
            };
            for (s, o) in &strings {
                if s.starts_with(prefix) {
                    found.push((s, *o, value.clone(), value.is_some()));
                }
            }
        } else {
            let short = arg.get(..2).unwrap_or(arg);
            for (s, o) in &strings {
                if *s == short {
                    found.push((s, *o, Some(arg[2..].to_string()), false));
                } else if s.starts_with(arg) {
                    found.push((s, *o, None, false));
                }
            }
        }
        if found.len() > 1 {
            let names: Vec<&str> = found.iter().map(|f| f.0).collect();
            return Err(self.error(
                err,
                &format!("ambiguous option: {arg} could match {}", names.join(", ")),
            ));
        }
        if let Some((_, o, value, sep)) = found.pop() {
            return Ok(Class::Opt(o, value, sep));
        }
        if NEGATIVE.is_match(arg) || arg.contains(' ') {
            return Ok(Class::Value);
        }
        Ok(Class::Unknown)
    }

    /// Parse the arguments, or print help or a usage error and give the exit status.
    pub fn parse(&self, argv: &[String], out: &mut dyn Write, err: &mut dyn Write) -> Result<Args, Exit> {
        let mut classes = Vec::new();
        let mut after_dashes = false;
        for a in argv {
            classes.push(if after_dashes {
                Class::Value
            } else if a == "--" {
                after_dashes = true;
                Class::Dashes
            } else {
                self.classify(a, err)?
            });
        }
        let mut args = Args::default();
        let mut extras: Vec<String> = Vec::new();
        let mut positional_done = false;
        let mut i = 0;
        while i < argv.len() {
            match &classes[i] {
                Class::Value | Class::Dashes => {
                    // A run of values (and the `--`) up to the next option.
                    let mut j = i;
                    while j < argv.len() && matches!(classes[j], Class::Value | Class::Dashes) {
                        j += 1;
                    }
                    let run: Vec<usize> = (i..j).collect();
                    let values: Vec<usize> = run
                        .iter()
                        .copied()
                        .filter(|&k| matches!(classes[k], Class::Value))
                        .collect();
                    if !positional_done && !self.positional.is_empty() && !values.is_empty() {
                        // The positional takes one value (or, with nargs="+", all of them) and the `--`s around it.
                        let take = if self.many { values.len() } else { 1 };
                        let last = values[take - 1];
                        let mut end = last + 1;
                        while end < j && matches!(classes[end], Class::Dashes) {
                            end += 1;
                        }
                        args.positional = values[..take].iter().map(|&k| argv[k].clone()).collect();
                        positional_done = true;
                        extras.extend((end..j).map(|k| argv[k].clone()));
                    } else {
                        extras.extend(run.iter().map(|&k| argv[k].clone()));
                    }
                    i = j;
                }
                Class::Unknown => {
                    extras.push(argv[i].clone());
                    i += 1;
                }
                Class::Opt(o, value, sep) => {
                    let (mut o, mut value, mut sep) = (*o, value.clone(), *sep);
                    let mut flags: Vec<Option<usize>> = Vec::new();
                    let mut stop = i + 1;
                    loop {
                        let takes_value = o.is_some_and(|k| self.options[k].takes_value);
                        let Some(v) = value.clone() else {
                            if takes_value {
                                if i + 1 < argv.len() && matches!(classes[i + 1], Class::Value) {
                                    self.value(o.unwrap(), &argv[i + 1], err)?;
                                    args.options.push((self.options[o.unwrap()].long, argv[i + 1].clone()));
                                    stop = i + 2;
                                } else {
                                    return Err(
                                        self.error(err, &format!("argument {}: expected one argument", self.name(o)))
                                    );
                                }
                            } else {
                                flags.push(o);
                            }
                            break;
                        };
                        if takes_value {
                            self.value(o.unwrap(), &v, err)?;
                            args.options.push((self.options[o.unwrap()].long, v));
                            break;
                        }
                        // A flag with a value run on: more short flags (only -h is one), or an error.
                        let single_dash = o.is_none() && !sep && !argv[i].starts_with("--");
                        if single_dash && !v.is_empty() {
                            if v.starts_with('-') {
                                return Err(self.error(
                                    err,
                                    &format!("argument {}: ignored explicit argument {}", self.name(o), repr_str(&v)),
                                ));
                            }
                            flags.push(o);
                            let next = format!("-{}", &v[..v.chars().next().unwrap().len_utf8()]);
                            if next == "-h" {
                                let rest = &v[1..];
                                o = None;
                                (value, sep) = if rest.is_empty() {
                                    (None, false)
                                } else if let Some(r) = rest.strip_prefix('=') {
                                    (Some(r.to_string()), true)
                                } else {
                                    (Some(rest.to_string()), false)
                                };
                                continue;
                            }
                            extras.push(format!("-{v}"));
                            break;
                        }
                        return Err(self.error(
                            err,
                            &format!("argument {}: ignored explicit argument {}", self.name(o), repr_str(&v)),
                        ));
                    }
                    for f in flags {
                        match f {
                            None => {
                                let _ = out.write_all(self.help.as_bytes());
                                return Err(0);
                            }
                            Some(k) => args.options.push((self.options[k].long, String::new())),
                        }
                    }
                    i = stop;
                }
            }
        }
        let mut missing: Vec<&str> = self
            .required
            .iter()
            .copied()
            .filter(|r| args.get(r).is_none())
            .collect();
        if !positional_done && !self.positional.is_empty() {
            missing.push(self.positional);
        }
        if !missing.is_empty() {
            return Err(self.error(
                err,
                &format!("the following arguments are required: {}", missing.join(", ")),
            ));
        }
        if !extras.is_empty() {
            return Err(self.error(err, &format!("unrecognized arguments: {}", extras.join(" "))));
        }
        Ok(args)
    }
}

/// `int(text, 16)`: blanks around it, a sign, an optional 0x, hex digits with single underscores between them.
pub fn parse_hex(text: &str) -> Int {
    let ascii = to_ascii(text);
    let s = ascii.trim_matches(' ');
    let (negative, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = s.to_ascii_lowercase();
    let body = match lower.strip_prefix("0x") {
        Some(rest) => rest.strip_prefix('_').unwrap_or(rest),
        None => &lower[..],
    };
    let Some(digits) = digits_with_underscores(body, 16) else {
        return Int::Invalid;
    };
    match i128::from_str_radix(&digits, 16) {
        Ok(v) => Int::Ok(if negative { -v } else { v }),
        Err(_) => Int::TooBig,
    }
}

/// Text from UTF-8 bytes, or the UnicodeDecodeError's message: `'utf-8' codec can't decode byte 0xff in position 0:
/// invalid start byte`.
pub fn utf8(data: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(data).map_err(|e| {
        let at = e.valid_up_to();
        let (end, why) = match e.error_len() {
            None => (data.len(), "unexpected end of data"),
            Some(_) if matches!(data[at], 0xc2..=0xf4) => (at + 1, "invalid continuation byte"),
            Some(_) => (at + 1, "invalid start byte"),
        };
        if end - at == 1 {
            format!(
                "'utf-8' codec can't decode byte 0x{:02x} in position {at}: {why}",
                data[at]
            )
        } else {
            format!("'utf-8' codec can't decode bytes in position {at}-{}: {why}", end - 1)
        }
    })
}

/// Text read in text mode: \r\n and a lone \r become \n (universal newlines).
pub fn newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// The lines of a text as `for line in file` gives them: each with its \n, the last one without if the text does not
/// end in one.
pub fn lines_keep(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

/// `str.split()`: runs of whitespace separate, none at either end.
pub fn split_ws(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// A path as pathlib prints it (and an OSError names a pathlib path): empty and "." parts dropped, a leading "//"
/// kept (POSIX allows it), "." for none.
pub fn pathlib(p: &str) -> String {
    let lead = if p.starts_with("//") && !p.starts_with("///") {
        "//"
    } else if p.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    match (lead, parts.is_empty()) {
        ("", true) => ".".into(),
        (l, _) => format!("{l}{}", parts.join("/")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_is_pythons() {
        for (x, s) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (13.4, "13.4"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1.5e16, "1.5e+16"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.0 / 3.0, "0.3333333333333333"),
            (123456789.125, "123456789.125"),
            (f64::INFINITY, "inf"),
            (-1e-300, "-1e-300"),
        ] {
            assert_eq!(float_repr(x), s);
        }
    }

    #[test]
    fn int_and_float_of_text() {
        assert_eq!(parse_int("0x1f", true), Int::Ok(31));
        assert_eq!(parse_int("0x_1f", true), Int::Ok(31));
        assert_eq!(parse_int("012", true), Int::Invalid);
        assert_eq!(parse_int("012", false), Int::Ok(12));
        assert_eq!(parse_int("00", true), Int::Ok(0));
        assert_eq!(parse_int("1_000", true), Int::Ok(1000));
        assert_eq!(parse_int("1__0", true), Int::Invalid);
        assert_eq!(parse_int("-\u{663}", true), Int::Ok(-3));
        assert_eq!(parse_int("0[1635226]", false), Int::Invalid);
        assert_eq!(parse_int(&"9".repeat(40), false), Int::TooBig);
        assert_eq!(parse_float("1_0.5"), Some(10.5));
        assert_eq!(parse_float("-Infinity"), Some(f64::NEG_INFINITY));
        assert_eq!(parse_float("1.2.3"), None);
        assert_eq!(parse_float("."), None);
        assert_eq!(parse_float("1e5"), Some(1e5));
    }

    #[test]
    fn g_and_fixed() {
        assert_eq!(g(6.944), "6.944");
        assert_eq!(g(100.0), "100");
        assert_eq!(g(0.05), "0.05");
        assert_eq!(g(16.67), "16.67");
        assert_eq!(g(1e6), "1e+06");
        assert_eq!(fixed(f64::NAN, 3), "nan");
        assert_eq!(fixed(2.0005, 3), "2.001");
    }

    #[test]
    fn neumaier_sum() {
        assert_eq!(fsum([0.1; 10]), Some(1.0));
        assert_eq!(fsum([1e100, 1.0, -1e100]), Some(1.0));
        assert_eq!(fsum([-0.0]), Some(0.0));
    }

    #[test]
    fn json_escapes_and_layout() {
        let v = Json::dict([("b", Json::List(vec![])), ("a", Json::Str("é\"\u{1f600}".into()))]);
        assert_eq!(
            dumps(&v, 1, true),
            "{\n \"a\": \"\\u00e9\\\"\\ud83d\\ude00\",\n \"b\": []\n}"
        );
    }
}
