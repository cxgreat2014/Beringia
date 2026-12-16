// SPDX-License-Identifier: GPL-2.0-only
//! What boot-timeline.py got from Python itself, kept so that the output stays the same: its values (a JSON
//! document's, with dicts in insertion order), `json.loads` and `json.dump(indent=1, ensure_ascii=False)`, `repr` and
//! `%`-formatting of floats, `round`, `statistics.mean` and `median`, `float()`, the `strptime` formats the tool
//! reads, text-mode reading (universal newlines, invalid UTF-8 replaced) and `os.path`'s string rules.
use std::io::{self, BufRead};

use regex::Regex;

/// A Python value as `json` reads and writes it: dicts keep their keys' order of insertion.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Null,
    Bool(bool),
    Int(i128),
    /// An int too large for i128, as its decimal digits.
    Big(String),
    Float(f64),
    Str(String),
    List(Vec<V>),
    Dict(Vec<(String, V)>),
}

impl V {
    pub fn str(s: impl Into<String>) -> V {
        V::Str(s.into())
    }

    /// `None` for None, else Float.
    pub fn opt(x: Option<f64>) -> V {
        x.map_or(V::Null, V::Float)
    }

    /// `d.get(key)`; None when this is not a dict or has no such key.
    pub fn get(&self, key: &str) -> Option<&V> {
        match self {
            V::Dict(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `d[key] = value`: a key already there keeps its place.
    pub fn set(&mut self, key: &str, value: V) {
        if let V::Dict(items) = self {
            match items.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = value,
                None => items.push((key.to_string(), value)),
            }
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, V::Null)
    }

    /// The number of an int, float or bool (what `%f` accepts).
    pub fn num(&self) -> Option<f64> {
        match self {
            V::Bool(b) => Some(*b as i32 as f64),
            V::Int(i) => Some(*i as f64),
            V::Big(s) => s.parse().ok(),
            V::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            V::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Python's truth value.
    pub fn truthy(&self) -> bool {
        match self {
            V::Null => false,
            V::Bool(b) => *b,
            V::Int(i) => *i != 0,
            V::Big(_) => true,
            V::Float(f) => *f != 0.0,
            V::Str(s) => !s.is_empty(),
            V::List(l) => !l.is_empty(),
            V::Dict(d) => !d.is_empty(),
        }
    }

    /// Python's name of the value's type, for an error message.
    pub fn type_name(&self) -> &'static str {
        match self {
            V::Null => "NoneType",
            V::Bool(_) => "bool",
            V::Int(_) | V::Big(_) => "int",
            V::Float(_) => "float",
            V::Str(_) => "str",
            V::List(_) => "list",
            V::Dict(_) => "dict",
        }
    }

    /// Hashable (usable as a dict key).
    pub fn hashable(&self) -> bool {
        !matches!(self, V::List(_) | V::Dict(_))
    }

    /// Python's `==` of two hashable values as dict keys: numbers by value (True is 1, and the one NaN json makes is
    /// itself), strings by text.
    pub fn key_eq(&self, other: &V) -> bool {
        match (self, other) {
            (V::Null, V::Null) => true,
            (V::Str(a), V::Str(b)) => a == b,
            (V::Big(a), V::Big(b)) => a == b,
            (V::Big(_), _) | (_, V::Big(_)) => false,
            (a, b) => match (a.num(), b.num()) {
                (Some(x), Some(y)) => x == y || (x.is_nan() && y.is_nan()),
                _ => false,
            },
        }
    }
}

/// `d[key]` of a dict, or an error as Python's would read.
pub fn item<'a>(v: &'a V, key: &str) -> Result<&'a V, String> {
    match v {
        V::Dict(_) => v.get(key).ok_or_else(|| format!("KeyError: {}", repr_str(key))),
        V::List(_) => Err("TypeError: list indices must be integers or slices, not str".into()),
        other => Err(format!(
            "TypeError: '{}' object is not subscriptable",
            other.type_name()
        )),
    }
}

/// `d.get(key)` of what must be a dict.
pub fn get<'a>(v: &'a V, key: &str) -> Result<Option<&'a V>, String> {
    match v {
        V::Dict(_) => Ok(v.get(key)),
        other => Err(format!(
            "AttributeError: '{}' object has no attribute 'get'",
            other.type_name()
        )),
    }
}

/// A number for `%f` or arithmetic, or Python's TypeError.
pub fn num(v: &V) -> Result<f64, String> {
    v.num()
        .ok_or_else(|| format!("TypeError: must be real number, not {}", v.type_name()))
}

// ---- json.loads ---------------------------------------------------------------------------------------------------

/// `json.loads`: Python's grammar (NaN, Infinity and -Infinity included; a duplicate key keeps its first place and
/// takes the last value). A lone surrogate escape becomes U+FFFD (Python keeps it as a lone surrogate).
pub fn json_loads(s: &str) -> Result<V, String> {
    let b = s.as_bytes();
    let mut p = Parser { b, i: 0 };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.i != b.len() {
        return Err(format!("Extra data: char {}", p.i));
    }
    Ok(v)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what}: char {}", self.i))
    }

    fn lit(&mut self, word: &str) -> bool {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<V, String> {
        if depth > 900 {
            return self.err("RecursionError");
        }
        let Some(&c) = self.b.get(self.i) else {
            return self.err("Expecting value");
        };
        match c {
            b'{' => self.object(depth),
            b'[' => self.array(depth),
            b'"' => Ok(V::Str(self.string()?)),
            b'n' if self.lit("null") => Ok(V::Null),
            b't' if self.lit("true") => Ok(V::Bool(true)),
            b'f' if self.lit("false") => Ok(V::Bool(false)),
            b'N' if self.lit("NaN") => Ok(V::Float(f64::NAN)),
            b'I' if self.lit("Infinity") => Ok(V::Float(f64::INFINITY)),
            b'-' if self.lit("-Infinity") => Ok(V::Float(f64::NEG_INFINITY)),
            b'-' | b'0'..=b'9' => self.number(),
            _ => self.err("Expecting value"),
        }
    }

    fn number(&mut self) -> Result<V, String> {
        let start = self.i;
        let digit = |p: &Self| p.b.get(p.i).is_some_and(u8::is_ascii_digit);
        if self.b[self.i] == b'-' {
            self.i += 1;
        }
        match self.b.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                while digit(self) {
                    self.i += 1;
                }
            }
            _ => {
                self.i = start;
                return self.err("Expecting value");
            }
        }
        let int_end = self.i;
        if self.b.get(self.i) == Some(&b'.') && self.b.get(self.i + 1).is_some_and(u8::is_ascii_digit) {
            self.i += 1;
            while digit(self) {
                self.i += 1;
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if digit(self) {
                while digit(self) {
                    self.i += 1;
                }
            } else {
                self.i = save;
            }
        }
        let text = std::str::from_utf8(&self.b[start..self.i]).unwrap();
        if self.i == int_end {
            Ok(int_value(text))
        } else {
            Ok(V::Float(text.parse().unwrap()))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let start = self.i;
            while self.i < self.b.len() && !matches!(self.b[self.i], b'"' | b'\\') && self.b[self.i] >= 0x20 {
                self.i += 1;
            }
            out.push_str(std::str::from_utf8(&self.b[start..self.i]).unwrap());
            match self.b.get(self.i) {
                None => return self.err("Unterminated string starting at"),
                Some(b'"') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    let Some(&e) = self.b.get(self.i + 1) else {
                        return self.err("Unterminated string starting at");
                    };
                    self.i += 2;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let c = if (0xd800..0xdc00).contains(&hi)
                                && self.b[self.i..].starts_with(b"\\u")
                                && self.b.len() >= self.i + 6
                            {
                                let save = self.i;
                                self.i += 2;
                                let lo = self.hex4()?;
                                if (0xdc00..0xe000).contains(&lo) {
                                    char::from_u32(0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00))
                                } else {
                                    self.i = save;
                                    None
                                }
                            } else {
                                char::from_u32(hi)
                            };
                            out.push(c.unwrap_or('\u{fffd}'));
                        }
                        _ => {
                            self.i -= 2;
                            return self.err("Invalid \\escape");
                        }
                    }
                }
                Some(_) => return self.err("Invalid control character at"),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok());
        match h.filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())) {
            Some(h) => {
                self.i += 4;
                Ok(u32::from_str_radix(h, 16).unwrap())
            }
            None => self.err("Invalid \\uXXXX escape"),
        }
    }

    fn array(&mut self, depth: usize) -> Result<V, String> {
        self.i += 1;
        let mut out = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(V::List(out));
        }
        loop {
            self.ws();
            out.push(self.value(depth + 1)?);
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(V::List(out));
                }
                _ => return self.err("Expecting ',' delimiter"),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<V, String> {
        self.i += 1;
        let mut out = V::Dict(Vec::new());
        self.ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(out);
        }
        loop {
            self.ws();
            if self.b.get(self.i) != Some(&b'"') {
                return self.err("Expecting property name enclosed in double quotes");
            }
            let k = self.string()?;
            self.ws();
            if self.b.get(self.i) != Some(&b':') {
                return self.err("Expecting ':' delimiter");
            }
            self.i += 1;
            self.ws();
            let v = self.value(depth + 1)?;
            out.set(&k, v);
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(out);
                }
                _ => return self.err("Expecting ',' delimiter"),
            }
        }
    }
}

/// An int's value from its decimal digits (an optional '-' first).
fn int_value(text: &str) -> V {
    match text.parse::<i128>() {
        Ok(i) => V::Int(i),
        Err(_) => {
            let (neg, digits) = text.strip_prefix('-').map_or((false, text), |d| (true, d));
            let digits = digits.trim_start_matches('0');
            V::Big(format!("{}{digits}", if neg { "-" } else { "" }))
        }
    }
}

// ---- json.dump(indent=1, ensure_ascii=False) ----------------------------------------------------------------------

/// `json.dump(v, f, ensure_ascii=False, indent=1)`.
pub fn json_dump(v: &V) -> String {
    let mut out = String::new();
    dump(v, 0, &mut out);
    out
}

fn dump(v: &V, level: usize, out: &mut String) {
    match v {
        V::Null => out.push_str("null"),
        V::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        V::Int(i) => out.push_str(&i.to_string()),
        V::Big(s) => out.push_str(s),
        V::Float(f) => out.push_str(&json_float(*f)),
        V::Str(s) => json_str(s, out),
        V::List(items) if items.is_empty() => out.push_str("[]"),
        V::Dict(items) if items.is_empty() => out.push_str("{}"),
        V::List(items) => {
            out.push('[');
            for (n, x) in items.iter().enumerate() {
                out.push_str(if n > 0 { ",\n" } else { "\n" });
                out.push_str(&" ".repeat(level + 1));
                dump(x, level + 1, out);
            }
            out.push('\n');
            out.push_str(&" ".repeat(level));
            out.push(']');
        }
        V::Dict(items) => {
            out.push('{');
            for (n, (k, x)) in items.iter().enumerate() {
                out.push_str(if n > 0 { ",\n" } else { "\n" });
                out.push_str(&" ".repeat(level + 1));
                json_str(k, out);
                out.push_str(": ");
                dump(x, level + 1, out);
            }
            out.push('\n');
            out.push_str(&" ".repeat(level));
            out.push('}');
        }
    }
}

/// A float as json writes it: its repr, NaN, Infinity or -Infinity.
pub fn json_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        repr_float(f)
    }
}

/// A dict key as json writes a non-string key (`other_boots`' keys are the log's boot_uuid values).
pub fn json_key(v: &V) -> String {
    match v {
        V::Str(s) => s.clone(),
        V::Null => "null".into(),
        V::Bool(b) => if *b { "true" } else { "false" }.into(),
        V::Float(f) => json_float(*f),
        other => py_str(other),
    }
}

fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---- str, repr and %-formatting -----------------------------------------------------------------------------------

/// `repr(float)` (and `str`): the shortest digits that read back, in exponent form below 1e-4 and from 1e16 up.
pub fn repr_float(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.into();
    }
    let e = format!("{x:e}");
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let (sign, mant) = mant.strip_prefix('-').map_or(("", mant), |m| ("-", m));
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    if !(-4..16).contains(&exp) {
        let m = if digits.len() > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits
        };
        return format!("{sign}{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    }
    let point = exp + 1;
    let n = digits.len() as i32;
    if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat(-point as usize))
    } else if point >= n {
        format!("{sign}{digits}{}.0", "0".repeat((point - n) as usize))
    } else {
        format!("{sign}{}.{}", &digits[..point as usize], &digits[point as usize..])
    }
}

/// `repr(str)`: single quotes unless the text has one and no double quote.
pub fn repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// `str(v)`.
pub fn py_str(v: &V) -> String {
    match v {
        V::Str(s) => s.clone(),
        other => py_repr(other),
    }
}

/// `repr(v)`.
pub fn py_repr(v: &V) -> String {
    match v {
        V::Null => "None".into(),
        V::Bool(b) => if *b { "True" } else { "False" }.into(),
        V::Int(i) => i.to_string(),
        V::Big(s) => s.clone(),
        V::Float(f) => repr_float(*f),
        V::Str(s) => repr_str(s),
        V::List(l) => format!("[{}]", l.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        V::Dict(d) => format!(
            "{{{}}}",
            d.iter()
                .map(|(k, x)| format!("{}: {}", repr_str(k), py_repr(x)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `"%.Nf" % x`.
pub fn f(x: f64, prec: usize) -> String {
    if x.is_nan() {
        "nan".into()
    } else if x.is_infinite() {
        if x > 0.0 { "inf" } else { "-inf" }.into()
    } else {
        format!("{x:.prec$}")
    }
}

/// `"%+.Nf" % x`.
pub fn f_signed(x: f64, prec: usize) -> String {
    let s = f(x, prec);
    if s.starts_with('-') {
        s
    } else {
        format!("+{s}")
    }
}

/// `"{:,.0f}".format(x)`.
pub fn f_thousands(x: f64) -> String {
    let s = f(x, 0);
    let (sign, digits) = s.strip_prefix('-').map_or(("", s.as_str()), |d| ("-", d));
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return s;
    }
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

/// `"%Ns" % s` (right-aligned) or `"%-Ns"` (left), counting characters as Python does.
pub fn pad(s: &str, width: usize, left: bool) -> String {
    let n = s.chars().count();
    if n >= width {
        return s.to_string();
    }
    let fill = " ".repeat(width - n);
    if left {
        format!("{s}{fill}")
    } else {
        format!("{fill}{s}")
    }
}

/// `s[:n]` of a str.
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ---- numbers ------------------------------------------------------------------------------------------------------

/// `round(x, n)` of a float: the decimal nearest x's exact value (ties to even), read back.
pub fn round(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.n$}").parse().unwrap()
}

/// `round(x)` of a float, as a float (ties to even).
pub fn round0(x: f64) -> f64 {
    x.round_ties_even()
}

/// `statistics.median`: the middle value, or the mean of the two middle ones.
pub fn median(xs: &[f64]) -> f64 {
    let mut v = xs.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// `statistics.mean` of floats: their exact sum divided by their number, rounded once (as Python's Fraction
/// arithmetic does). Values more than 2^60 apart in scale fall back to a plain sum.
pub fn mean_floats(xs: &[f64]) -> f64 {
    let n = xs.len() as u64;
    let parts: Vec<(i128, i32)> = xs.iter().filter(|x| **x != 0.0).map(|x| decompose(*x)).collect();
    if xs.iter().any(|x| !x.is_finite()) || parts.is_empty() {
        return xs.iter().sum::<f64>() / n as f64;
    }
    let emin = parts.iter().map(|p| p.1).min().unwrap();
    let emax = parts.iter().map(|p| p.1).max().unwrap();
    if emax - emin > 60 || n > 1 << 12 {
        return xs.iter().sum::<f64>() / n as f64;
    }
    let s: i128 = parts.iter().map(|(m, e)| m << (e - emin)).sum();
    divide(s, n, emin)
}

/// `statistics.mean` of ints: an int when the mean is whole, else the float nearest it.
pub fn mean_ints(xs: &[i128]) -> V {
    let n = xs.len() as i128;
    let s: i128 = xs.iter().sum();
    if s % n == 0 {
        V::Int(s / n)
    } else {
        V::Float(divide(s, n as u64, 0))
    }
}

/// x as m * 2^e with an integer m.
fn decompose(x: f64) -> (i128, i32) {
    let bits = x.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = (bits & ((1 << 52) - 1)) as i128;
    let (m, e) = if exp == 0 {
        (frac, -1074)
    } else {
        (frac | (1 << 52), exp - 1075)
    };
    (if x < 0.0 { -m } else { m }, e)
}

/// The float nearest s * 2^e / n (ties to even).
fn divide(s: i128, n: u64, e: i32) -> f64 {
    if s == 0 {
        return 0.0;
    }
    let neg = s < 0;
    let a = s.unsigned_abs();
    let shift = a.leading_zeros().saturating_sub(1);
    let a = a << shift;
    let (q, r) = (a / n as u128, a % n as u128);
    let bits = 128 - q.leading_zeros();
    let (mant, exp) = if bits > 53 {
        let drop = bits - 53;
        let rest = q & ((1u128 << drop) - 1);
        let half = 1u128 << (drop - 1);
        let mut m = q >> drop;
        if rest > half || (rest == half && (r != 0 || m & 1 == 1)) {
            m += 1;
        }
        (m, e - shift as i32 + drop as i32)
    } else {
        (q, e - shift as i32)
    };
    let v = mant as f64 * 2f64.powi(exp);
    if neg {
        -v
    } else {
        v
    }
}

/// `str.isspace()`, and `\s` of a str pattern: Unicode's White_Space and the separators \x1c-\x1f.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python's digits with an underscore allowed between two of them, the underscores taken out; None otherwise.
fn underscores(t: &str) -> Option<String> {
    let b: Vec<char> = t.chars().collect();
    let mut out = String::new();
    for (i, &c) in b.iter().enumerate() {
        if c == '_' {
            if !(i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit()) {
                return None;
            }
        } else if !c.is_ascii() {
            return None;
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// `float(s)`: surrounding whitespace, an underscore between digits, inf, infinity and nan in any case.
pub fn float(s: &str) -> Option<f64> {
    underscores(s.trim_matches(is_space))?.parse().ok()
}

/// `int(text) / 10 ** len(text)`, correctly rounded as Python divides ints; None where `int(text)` raises.
pub fn int_over_pow10(text: &str) -> Option<f64> {
    let t = underscores(text.trim_matches(is_space))?;
    let (sign, digits) = match t.strip_prefix(['+', '-']) {
        Some(d) => (&t[..1], d),
        None => ("", t.as_str()),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    format!("{sign}{digits}e-{}", text.chars().count()).parse().ok()
}

// ---- time ---------------------------------------------------------------------------------------------------------

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to y-m-d (proleptic Gregorian), None for a date `datetime.date` refuses.
fn days(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

const DATE: &str = r"(\d\d\d\d)-(1[0-2]|0[1-9]|[1-9])-(3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])";
const TIME: &str = r"(2[0-3]|[0-1]\d|\d):([0-5]\d|\d):(6[0-1]|[0-5]\d|\d)";

fn n(c: &regex::Captures, i: usize) -> i64 {
    c[i].trim().parse().unwrap()
}

/// `calendar.timegm(time.strptime(s, "%Y-%m-%dT%H:%M:%S"))` (the T in either case, as strptime matches it); None
/// where strptime raises ValueError.
pub fn timegm_t(s: &str) -> Option<i64> {
    static RX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let rx = RX.get_or_init(|| Regex::new(&format!("^{DATE}[Tt]{TIME}$").replace(r"\d", "[0-9]")).unwrap());
    let c = rx.captures(s)?;
    let d = days(n(&c, 1), n(&c, 2), n(&c, 3))?;
    Some(d * 86400 + n(&c, 4) * 3600 + n(&c, 5) * 60 + n(&c, 6))
}

/// `calendar.timegm(time.strptime(s, "%Y-%m-%d %H:%M:%S"))`, or strptime's ValueError.
pub fn timegm_space(s: &str) -> Result<i64, String> {
    static RX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let rx = RX.get_or_init(|| Regex::new(&format!(r"^{DATE}[\s\x1c-\x1f]+{TIME}$").replace(r"\d", "[0-9]")).unwrap());
    let c = rx.captures(s).ok_or_else(|| {
        format!(
            "ValueError: time data {} does not match format '%Y-%m-%d %H:%M:%S'",
            repr_str(s)
        )
    })?;
    let d = days(n(&c, 1), n(&c, 2), n(&c, 3)).ok_or("ValueError: day is out of range for month")?;
    Ok(d * 86400 + n(&c, 4) * 3600 + n(&c, 5) * 60 + n(&c, 6))
}

/// `datetime.datetime.strptime(s, "%Y-%m-%d %H:%M:%S.%f %z").timestamp()`; None where that raises ValueError.
pub fn ips_timestamp(s: &str) -> Option<f64> {
    static RX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let rx = RX.get_or_init(|| {
        let z = r"([+-]\d\d:?[0-5]\d(?::?[0-5]\d(?:\.\d{1,6})?)?|Z)";
        Regex::new(&format!(r"^{DATE}[\s\x1c-\x1f]+{TIME}\.([0-9]{{1,6}})[\s\x1c-\x1f]+{z}$").replace(r"\d", "[0-9]"))
            .unwrap()
    });
    let c = rx.captures(s)?;
    let (h, mi, sec) = (n(&c, 4), n(&c, 5), n(&c, 6));
    if sec > 59 {
        return None;
    }
    let d = days(n(&c, 1), n(&c, 2), n(&c, 3))?;
    let us: i64 = format!("{:0<6}", &c[7]).parse().unwrap();
    let z = c[8].to_string();
    let off_us = if z == "Z" {
        0
    } else {
        let mut z = z;
        if z.as_bytes()[3] == b':' {
            z = format!("{}{}", &z[..3], &z[4..]);
            if z.len() > 5 {
                if z.as_bytes()[5] != b':' {
                    return None;
                }
                z = format!("{}{}", &z[..5], &z[6..]);
            }
        }
        let int = |t: &str| t.parse::<i64>().ok();
        let hours = int(&z[1..3])?;
        let minutes = int(&z[3..5])?;
        let seconds = if z.len() > 5 { int(&z[5..z.len().min(7)])? } else { 0 };
        let rest = if z.len() > 8 { &z[8..] } else { "" };
        let frac: i64 = int(&format!("{rest:0<6}"))?;
        let total = (hours * 3600 + minutes * 60 + seconds) * 1_000_000 + frac;
        if total >= 86_400_000_000 {
            return None;
        }
        if z.starts_with('-') {
            -total
        } else {
            total
        }
    };
    let local = ((d * 86400 + h * 3600 + mi * 60 + sec) * 1_000_000 + us) as i128;
    Some((local - off_us as i128) as f64 / 1e6)
}

// ---- files --------------------------------------------------------------------------------------------------------

/// Each line of a file as Python's text mode reads it, invalid UTF-8 replaced: \n, \r\n and a lone \r end a line;
/// `f` gets the line without its ending.
pub fn each_line(mut r: impl BufRead, mut f: impl FnMut(&str) -> Result<(), String>) -> Result<(), String> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf).map_err(|e| format!("OSError: {e}"))? == 0 {
            return Ok(());
        }
        // a read ends at "\n" or at the end of the file, so a "\r" before that "\n" is a "\r\n"
        let mut body: &[u8] = &buf;
        if body.last() == Some(&b'\n') {
            body = &body[..body.len() - 1];
        }
        if body.last() == Some(&b'\r') {
            body = &body[..body.len() - 1];
        }
        for piece in body.split(|&b| b == b'\r') {
            f(&String::from_utf8_lossy(piece))?;
        }
    }
}

/// A whole file's lines ([`each_line`]).
pub fn read_lines(path: &str) -> Result<Vec<String>, String> {
    let file = std::fs::File::open(path).map_err(|e| os_error(&e, path))?;
    let mut out = Vec::new();
    each_line(io::BufReader::new(file), |l| {
        out.push(l.to_string());
        Ok(())
    })
    .map_err(|e| format!("{path}: {e}"))?;
    Ok(out)
}

/// Python's message of an OSError on path.
pub fn os_error(e: &io::Error, path: &str) -> String {
    let code = e.raw_os_error().unwrap_or(0);
    let text = e.to_string();
    let text = text.split(" (os error").next().unwrap_or(&text).to_string();
    format!("[Errno {code}] {text}: {}", repr_str(path))
}

/// `os.path.join(a, b)`.
pub fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') || a.is_empty() {
        b.to_string()
    } else if a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

/// `os.path.basename`.
pub fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// `os.path.normpath`.
pub fn normpath(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let lead = if p.starts_with("//") && !p.starts_with("///") {
        2
    } else if p.starts_with('/') {
        1
    } else {
        0
    };
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." if lead == 0 && (parts.is_empty() || parts.last() == Some(&"..")) => parts.push(".."),
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let s = format!("{}{}", "/".repeat(lead), parts.join("/"));
    if s.is_empty() {
        ".".into()
    } else {
        s
    }
}

/// `os.path.abspath`.
pub fn abspath(p: &str) -> String {
    if p.starts_with('/') {
        normpath(p)
    } else {
        let cwd = std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        normpath(&join(&cwd, p))
    }
}
