// SPDX-License-Identifier: GPL-2.0-only
//! Property lists as DroidVM's darwin-tool.py held and wrote them: its values are Python's (str, int, float, bool,
//! bytes, datetime, plistlib.UID, list, dict), read from XML and binary plists as plistlib read them and from
//! OpenStep text as the format has it ([`super::openstep`]), and written by `plistlib.dumps(value, fmt=...)` (keys
//! sorted) and `json.dumps(value)`. The writers here give the same bytes:
//!
//! - **xml1**: plistlib's header and DOCTYPE, `<plist version="1.0">`, the value at no indent, each level one tab;
//!   an empty dict or array as `<dict/>`, `<array/>`; strings with \r\n and \r made \n and `&`, `<`, `>` escaped,
//!   a control character other than tab, newline and carriage return refused; data as base64 lines at the
//!   element's indent, 76 columns less 8 for each tab; reals as Python's `repr`.
//! - **binary1**: `bplist00`, the objects in plistlib's order (depth first, a dict's keys before its values), each
//!   scalar written once however often it occurs (a dict's keys and string values share), references and offsets
//!   as narrow as their count allows, and the 32-byte trailer.
//! - **json**: `json.dumps`' default form: `, ` and `: `, keys in their order, non-ASCII as `\uXXXX`; data and dates
//!   are refused, as Python refuses them.
use std::collections::HashMap;

/// A dictionary: its keys in the order they first came, a key given again replacing the value in place.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dict(pub Vec<(String, Value)>);

impl Dict {
    pub fn insert(&mut self, key: String, value: Value) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key, value)),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The entries by key, as `sorted(d.items())` gives them.
    fn sorted(&self) -> Vec<&(String, Value)> {
        let mut v: Vec<&(String, Value)> = self.0.iter().collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    /// plistlib's range: -2**63 to 2**64 - 1
    Int(i128),
    Real(f64),
    Bool(bool),
    Data(Vec<u8>),
    /// microseconds since 2001-01-01 00:00:00 (a naive datetime, as plistlib gives it)
    Date(i64),
    Uid(u64),
    Array(Vec<Value>),
    Dict(Dict),
}

/// Seconds from 1970-01-01 to 2001-01-01.
const EPOCH_2001: i64 = 978_307_200;

fn from_plist(v: plist::Value) -> Result<Value, String> {
    Ok(match v {
        plist::Value::String(s) => Value::Str(s),
        plist::Value::Integer(i) => match (i.as_signed(), i.as_unsigned()) {
            (Some(n), _) => Value::Int(n.into()),
            (_, Some(n)) => Value::Int(n.into()),
            _ => return Err(format!("integer {i:?}")),
        },
        plist::Value::Real(f) => Value::Real(f),
        plist::Value::Boolean(b) => Value::Bool(b),
        plist::Value::Data(d) => Value::Data(d),
        plist::Value::Date(d) => {
            let t = std::time::SystemTime::from(d);
            let micros = match t.duration_since(std::time::UNIX_EPOCH) {
                Ok(after) => after.as_micros() as i64,
                Err(e) => -(e.duration().as_micros() as i64),
            };
            Value::Date(micros - EPOCH_2001 * 1_000_000)
        }
        plist::Value::Uid(u) => Value::Uid(u.get()),
        plist::Value::Array(a) => Value::Array(a.into_iter().map(from_plist).collect::<Result<_, _>>()?),
        plist::Value::Dictionary(d) => {
            let mut out = Dict::default();
            for (k, v) in d {
                out.insert(k, from_plist(v)?);
            }
            Value::Dict(out)
        }
        other => return Err(format!("unsupported value {other:?}")),
    })
}

/// A property list file's value: XML or binary (by its first bytes, `<?xml` or `bplist`), else OpenStep text.
pub fn read(bytes: &[u8]) -> Result<Value, String> {
    if bytes.starts_with(b"bplist") {
        if !bytes.starts_with(b"bplist00") {
            return Err("Invalid file".into());
        }
        let v = plist::Value::from_reader(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
        return from_plist(v);
    }
    if bytes.starts_with(b"<?xml") {
        // an XML processor's line ends: \r\n and a lone \r are \n (expat's, plistlib's parser)
        let text = replace_all(&replace_all(bytes, b"\r\n", b"\n"), b"\r", b"\n");
        let v = plist::Value::from_reader_xml(&text[..]).map_err(|e| e.to_string())?;
        return from_plist(v);
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("'utf-8' codec can't decode: {e}"))?;
    super::openstep::parse(text)
}

/// Every `from` in `text` replaced by `to` (`bytes.replace`).
pub fn replace_all(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// Python's `repr(float)`: the shortest digits that read back the same, positional from 1e-4 up to below 1e16,
/// else in exponent form (`1e+16`, `1.5e-05`); `.0` on a whole number.
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.into();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let e = format!("{:e}", x.abs());
    let (mantissa, exp) = e.split_once('e').expect("{:e} has an exponent");
    let exp: i32 = exp.parse().expect("a decimal exponent");
    let digits = mantissa.replace('.', "");
    // the value is 0.DIGITS times 10 to the power of point
    let point = exp + 1;
    let n = digits.len() as i32;
    let body = if !(-3..=16).contains(&point) {
        let m = if n > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits.clone()
        };
        format!("{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    } else if point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else if point >= n {
        format!("{digits}{}.0", "0".repeat((point - n) as usize))
    } else {
        format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
    };
    format!("{sign}{body}")
}

/// What `print(value)` shows of a scalar (`plutil -extract KEY raw`): a string as it is, a number as Python writes
/// it, True or False, a date as `str(datetime)`. Python would print a container's or data's `repr`; that is refused
/// here.
pub fn print_text(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::Str(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::Real(f) => float_repr(*f),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Date(micros) => {
            let t = date_text(*micros).replace('T', " ").replace('Z', "");
            match micros.rem_euclid(1_000_000) {
                0 => t,
                us => format!("{t}.{us:06}"),
            }
        }
        _ => return Err("only a string, a number, a boolean or a date is extracted raw".into()),
    })
}

/// A JSON string as json.dumps writes it (ensure_ascii).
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
            _ => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn json_into(v: &Value, out: &mut String) -> Result<(), String> {
    match v {
        Value::Str(s) => json_str(s, out),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Real(f) if f.is_nan() => out.push_str("NaN"),
        Value::Real(f) if f.is_infinite() => out.push_str(if *f > 0.0 { "Infinity" } else { "-Infinity" }),
        Value::Real(f) => out.push_str(&float_repr(*f)),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                json_into(x, out)?;
            }
            out.push(']');
        }
        Value::Dict(d) => {
            out.push('{');
            for (i, (k, x)) in d.0.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                json_str(k, out);
                out.push_str(": ");
                json_into(x, out)?;
            }
            out.push('}');
        }
        Value::Data(_) => return Err("Object of type bytes is not JSON serializable".into()),
        Value::Date(_) => return Err("Object of type datetime is not JSON serializable".into()),
        Value::Uid(_) => return Err("Object of type UID is not JSON serializable".into()),
    }
    Ok(())
}

/// `json.dumps(value)`, encoded (no newline at the end).
pub fn json(v: &Value) -> Result<Vec<u8>, String> {
    let mut s = String::new();
    json_into(v, &mut s)?;
    Ok(s.into_bytes())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut s = String::new();
    for c in data.chunks(3) {
        let n =
            (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                s.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// The civil date and time of microseconds since 2001-01-01, as `%04d-%02d-%02dT%02d:%02d:%02dZ`.
fn date_text(micros: i64) -> String {
    let secs = micros.div_euclid(1_000_000) + EPOCH_2001;
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

struct Xml {
    out: Vec<u8>,
    level: usize,
}

impl Xml {
    fn line(&mut self, text: &str) {
        if !text.is_empty() {
            self.out.extend("\t".repeat(self.level).as_bytes());
            self.out.extend(text.as_bytes());
        }
        self.out.push(b'\n');
    }

    fn escape(text: &str) -> Result<String, String> {
        if text.chars().any(|c| c < ' ' && !matches!(c, '\t' | '\n' | '\r')) {
            return Err("strings can't contain control characters; use bytes instead".into());
        }
        Ok(text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"))
    }

    fn simple(&mut self, element: &str, text: Option<&str>) -> Result<(), String> {
        match text {
            Some(t) => {
                let t = Xml::escape(t)?;
                self.line(&format!("<{element}>{t}</{element}>"));
            }
            None => self.line(&format!("<{element}/>")),
        }
        Ok(())
    }

    fn value(&mut self, v: &Value) -> Result<(), String> {
        match v {
            Value::Str(s) => self.simple("string", Some(s))?,
            Value::Bool(true) => self.simple("true", None)?,
            Value::Bool(false) => self.simple("false", None)?,
            Value::Int(i) => self.simple("integer", Some(&i.to_string()))?,
            Value::Real(f) => self.simple("real", Some(&float_repr(*f)))?,
            Value::Dict(d) if d.0.is_empty() => self.simple("dict", None)?,
            Value::Dict(d) => {
                self.line("<dict>");
                self.level += 1;
                for (k, x) in d.sorted() {
                    self.simple("key", Some(k))?;
                    self.value(x)?;
                }
                self.level -= 1;
                self.line("</dict>");
            }
            Value::Data(data) => {
                self.line("<data>");
                let width = 76usize.saturating_sub(8 * self.level).max(16);
                for chunk in data.chunks(width / 4 * 3) {
                    self.line(&base64(chunk));
                }
                self.line("</data>");
            }
            Value::Date(micros) => self.simple("date", Some(&date_text(*micros)))?,
            Value::Array(a) if a.is_empty() => self.simple("array", None)?,
            Value::Array(a) => {
                self.line("<array>");
                self.level += 1;
                for x in a {
                    self.value(x)?;
                }
                self.level -= 1;
                self.line("</array>");
            }
            Value::Uid(_) => return Err("unsupported type: <class 'plistlib.UID'>".into()),
        }
        Ok(())
    }
}

/// `plistlib.dumps(value, fmt=FMT_XML)`.
pub fn xml(v: &Value) -> Result<Vec<u8>, String> {
    let mut x = Xml {
        out: b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n"
            .to_vec(),
        level: 0,
    };
    x.line("<plist version=\"1.0\">");
    x.value(v)?;
    x.line("</plist>");
    Ok(x.out)
}

/// What makes two scalars one object of a binary plist: their type and value (0.0 and -0.0 are one; NaN never
/// equals another).
#[derive(Hash, PartialEq, Eq)]
enum Scalar<'a> {
    Str(&'a str),
    Int(i128),
    Bool(bool),
    Real(u64),
    Date(i64),
    Data(&'a [u8]),
}

#[derive(Clone, Copy)]
enum Obj<'a> {
    Key(&'a str),
    Val(&'a Value),
}

fn scalar(o: Obj<'_>) -> Option<Scalar<'_>> {
    Some(match o {
        Obj::Key(s) => Scalar::Str(s),
        Obj::Val(Value::Str(s)) => Scalar::Str(s),
        Obj::Val(Value::Int(i)) => Scalar::Int(*i),
        Obj::Val(Value::Bool(b)) => Scalar::Bool(*b),
        Obj::Val(Value::Real(f)) if f.is_nan() => return None,
        Obj::Val(Value::Real(f)) => Scalar::Real(if *f == 0.0 { 0 } else { f.to_bits() }),
        Obj::Val(Value::Date(d)) => Scalar::Date(*d),
        Obj::Val(Value::Data(d)) => Scalar::Data(d),
        Obj::Val(_) => return None,
    })
}

struct Binary<'a> {
    objs: Vec<Obj<'a>>,
    scalars: HashMap<Scalar<'a>, usize>,
    /// a container's (or NaN's, or a UID's) object number, by its address
    others: HashMap<usize, usize>,
}

fn addr(v: &Value) -> usize {
    v as *const Value as usize
}

impl<'a> Binary<'a> {
    fn flatten(&mut self, o: Obj<'a>) {
        let n = self.objs.len();
        match scalar(o) {
            Some(k) => {
                if self.scalars.contains_key(&k) {
                    return;
                }
                self.scalars.insert(k, n);
            }
            None => {
                let Obj::Val(v) = o else {
                    unreachable!("a key is a string")
                };
                if self.others.contains_key(&addr(v)) {
                    return;
                }
                self.others.insert(addr(v), n);
            }
        }
        self.objs.push(o);
        match o {
            Obj::Val(Value::Dict(d)) => {
                let items = d.sorted();
                for (k, _) in &items {
                    self.flatten(Obj::Key(k));
                }
                for (_, v) in &items {
                    self.flatten(Obj::Val(v));
                }
            }
            Obj::Val(Value::Array(a)) => {
                for v in a {
                    self.flatten(Obj::Val(v));
                }
            }
            _ => {}
        }
    }

    fn number(&self, o: Obj<'a>) -> usize {
        match (scalar(o), o) {
            (Some(k), _) => self.scalars[&k],
            (None, Obj::Val(v)) => self.others[&addr(v)],
            (None, Obj::Key(_)) => unreachable!("a key is a string"),
        }
    }
}

/// The width of a count or offset: 1, 2, 4 or 8 bytes.
fn width(count: u64) -> usize {
    match count {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xffff_ffff => 4,
        _ => 8,
    }
}

fn be(out: &mut Vec<u8>, value: u64, width: usize) {
    out.extend(&value.to_be_bytes()[8 - width..]);
}

fn size(out: &mut Vec<u8>, token: u8, n: usize) {
    let n = n as u64;
    if n < 15 {
        out.push(token | n as u8);
        return;
    }
    out.push(token | 0xf);
    let w = width(n);
    out.push(0x10 | w.trailing_zeros() as u8);
    be(out, n, w);
}

/// `plistlib.dumps(value, fmt=FMT_BINARY)`.
pub fn binary(v: &Value) -> Result<Vec<u8>, String> {
    let mut b = Binary {
        objs: Vec::new(),
        scalars: HashMap::new(),
        others: HashMap::new(),
    };
    b.flatten(Obj::Val(v));
    let refw = width(b.objs.len() as u64);
    let mut out = b"bplist00".to_vec();
    let mut offsets = Vec::with_capacity(b.objs.len());
    for &o in &b.objs {
        offsets.push(out.len() as u64);
        let v = match o {
            Obj::Key(s) => {
                string(&mut out, s);
                continue;
            }
            Obj::Val(v) => v,
        };
        match v {
            Value::Bool(false) => out.push(0x08),
            Value::Bool(true) => out.push(0x09),
            Value::Int(i) if *i < 0 => {
                let n = i64::try_from(*i).map_err(|_| format!("OverflowError: {i}"))?;
                out.push(0x13);
                out.extend(n.to_be_bytes());
            }
            Value::Int(i) => {
                let u = *i as u128;
                if u < 1 << 63 {
                    let w = width(u as u64);
                    out.push(0x10 | w.trailing_zeros() as u8);
                    be(&mut out, u as u64, w);
                } else if u < 1 << 64 {
                    out.push(0x14);
                    out.extend(u.to_be_bytes());
                } else {
                    return Err(format!("OverflowError: {i}"));
                }
            }
            Value::Real(f) => {
                out.push(0x23);
                out.extend(f.to_be_bytes());
            }
            Value::Date(micros) => {
                out.push(0x33);
                out.extend((*micros as f64 / 1e6).to_be_bytes());
            }
            Value::Data(d) => {
                size(&mut out, 0x40, d.len());
                out.extend(d);
            }
            Value::Str(s) => string(&mut out, s),
            Value::Uid(u) => {
                let w = width(*u);
                out.push(0x80 | (w as u8 - 1));
                be(&mut out, *u, w);
            }
            Value::Array(a) => {
                size(&mut out, 0xa0, a.len());
                for x in a {
                    be(&mut out, b.number(Obj::Val(x)) as u64, refw);
                }
            }
            Value::Dict(d) => {
                let items = d.sorted();
                size(&mut out, 0xd0, items.len());
                for (k, _) in &items {
                    be(&mut out, b.number(Obj::Key(k)) as u64, refw);
                }
                for (_, x) in &items {
                    be(&mut out, b.number(Obj::Val(x)) as u64, refw);
                }
            }
        }
    }
    let table = out.len() as u64;
    let offw = width(table);
    for o in &offsets {
        be(&mut out, *o, offw);
    }
    out.extend([0u8; 6]);
    out.push(offw as u8);
    out.push(refw as u8);
    for n in [b.objs.len() as u64, b.number(Obj::Val(v)) as u64, table] {
        out.extend(n.to_be_bytes());
    }
    Ok(out)
}

/// A string object: ASCII as such, anything else as UTF-16 (big-endian).
fn string(out: &mut Vec<u8>, s: &str) {
    if s.is_ascii() {
        size(out, 0x50, s.len());
        out.extend(s.as_bytes());
    } else {
        let units: Vec<u16> = s.encode_utf16().collect();
        size(out, 0x60, units.len());
        for u in units {
            out.extend(u.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(pairs: Vec<(&str, Value)>) -> Value {
        let mut d = Dict::default();
        for (k, v) in pairs {
            d.insert(k.into(), v);
        }
        Value::Dict(d)
    }

    fn sample() -> Value {
        dict(vec![
            ("b", Value::Str("x".into())),
            (
                "a",
                Value::Array(vec![
                    Value::Int(1),
                    Value::Int(-2),
                    Value::Int(300),
                    Value::Bool(true),
                    Value::Str("x".into()),
                ]),
            ),
            ("c", Value::Real(1.5)),
            ("d", Value::Data(b"\x00\x01binary".to_vec())),
            ("e", dict(vec![])),
            ("f", Value::Array(vec![])),
            ("é", Value::Str("ünïcode & <tags>".into())),
            ("g", Value::Date(0)),
        ])
    }

    #[test]
    fn floats_print_as_python_s_repr() {
        for (x, want) in [
            (1.0, "1.0"),
            (1.5, "1.5"),
            (-0.0, "-0.0"),
            (0.1, "0.1"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (123456789012345680.0, "1.2345678901234568e+17"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (2.5e300, "2.5e+300"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            assert_eq!(float_repr(x), want, "{x}");
        }
    }

    #[test]
    fn xml_is_plistlib_s() {
        let got = String::from_utf8(xml(&sample()).unwrap()).unwrap();
        let want = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>a</key>
\t<array>
\t\t<integer>1</integer>
\t\t<integer>-2</integer>
\t\t<integer>300</integer>
\t\t<true/>
\t\t<string>x</string>
\t</array>
\t<key>b</key>
\t<string>x</string>
\t<key>c</key>
\t<real>1.5</real>
\t<key>d</key>
\t<data>
\tAAFiaW5hcnk=
\t</data>
\t<key>e</key>
\t<dict/>
\t<key>f</key>
\t<array/>
\t<key>g</key>
\t<date>2001-01-01T00:00:00Z</date>
\t<key>é</key>
\t<string>ünïcode &amp; &lt;tags&gt;</string>
</dict>
</plist>
";
        assert_eq!(got, want);
        assert!(xml(&Value::Str("a\u{1}".into())).is_err());
        assert_eq!(
            String::from_utf8(xml(&Value::Str("a\r\nb\rc".into())).unwrap())
                .unwrap()
                .lines()
                .nth(3),
            Some("<string>a")
        );
    }

    #[test]
    fn long_data_wraps_as_plistlib_does() {
        // at one tab: 68 columns, 51 bytes a line
        let v = dict(vec![("d", Value::Data(vec![7u8; 120]))]);
        let s = String::from_utf8(xml(&v).unwrap()).unwrap();
        let lines: Vec<&str> = s.lines().filter(|l| l.starts_with("\tBw")).collect();
        assert_eq!(lines.iter().map(|l| l.len() - 1).collect::<Vec<_>>(), [68, 68, 24]);
        assert_eq!(date_text(-1_000_000), "2000-12-31T23:59:59Z");
        assert_eq!(date_text(86_400_000_000 * 366 + 3_723_000_000), "2002-01-02T01:02:03Z");
    }

    #[test]
    fn json_is_json_dumps() {
        let v = dict(vec![
            ("b", Value::Str("q\"\\\n\t\u{7f}é😀".into())),
            (
                "a",
                Value::Array(vec![Value::Int(1), Value::Real(2.0), Value::Bool(false)]),
            ),
            ("e", dict(vec![])),
        ]);
        assert_eq!(
            String::from_utf8(json(&v).unwrap()).unwrap(),
            r#"{"b": "q\"\\\n\t\u007f\u00e9\ud83d\ude00", "a": [1, 2.0, false], "e": {}}"#
        );
        assert!(json(&Value::Data(vec![])).is_err());
    }

    #[test]
    fn binary_is_plistlib_s_and_reads_back() {
        let b = binary(&sample()).unwrap();
        // header, then the dict: 8 entries; "x" written once (b's value and the array's last), as 1 and true
        assert!(b.starts_with(b"bplist00\xd8"));
        assert_eq!(b.windows(2).filter(|w| w == b"\x51x").count(), 1);
        let back = from_plist(plist::Value::from_reader(std::io::Cursor::new(&b)).unwrap()).unwrap();
        let Value::Dict(mut want) = sample() else {
            unreachable!()
        };
        want.0.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(back, Value::Dict(want));
        // the trailer: 1-byte offsets and refs, the object count, the top object 0
        let t = &b[b.len() - 32..];
        assert_eq!(&t[..8], &[0, 0, 0, 0, 0, 0, 1, 1]);
        assert_eq!(u64::from_be_bytes(t[16..24].try_into().unwrap()), 0);
    }

    #[test]
    fn binary_sizes_and_wide_integers() {
        let long = "y".repeat(300);
        let b = binary(&Value::Array(vec![
            Value::Str(long.clone()),
            Value::Int(1 << 40),
            Value::Int((1u128 << 64) as i128 - 1),
            Value::Real(0.0),
            Value::Real(-0.0),
        ]))
        .unwrap();
        // a 300-character string: 0x5f, then its length as a 2-byte int (0x11)
        assert!(b.windows(4).any(|w| w == [0x5f, 0x11, 0x01, 0x2c]));
        assert!(b.windows(9).any(|w| w == [0x13, 0, 0, 1, 0, 0, 0, 0, 0]));
        assert!(b.windows(1).any(|w| w == [0x14]));
        // 0.0 and -0.0 are one object: 5 objects in all (the array, the string, two ints, one real)
        let t = &b[b.len() - 32..];
        assert_eq!(u64::from_be_bytes(t[8..16].try_into().unwrap()), 5);
    }

    #[test]
    fn reading_picks_the_format_by_its_first_bytes() {
        let x = b"<?xml version=\"1.0\"?><plist><dict><key>k</key><integer>0x10</integer></dict></plist>";
        assert_eq!(read(x).unwrap(), dict(vec![("k", Value::Int(16))]));
        assert_eq!(read(b"{k = v;}").unwrap(), dict(vec![("k", Value::Str("v".into()))]));
        assert!(read(b"bplist01junk").is_err());
        assert!(read(b"{k = \xff;}").is_err());
        assert_eq!(print_text(&Value::Bool(true)).unwrap(), "True");
        assert_eq!(
            print_text(&Value::Date(1_500_000)).unwrap(),
            "2001-01-01 00:00:01.500000"
        );
        assert!(print_text(&dict(vec![])).is_err());
    }
}
