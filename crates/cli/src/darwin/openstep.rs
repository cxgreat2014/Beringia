// SPDX-License-Identifier: GPL-2.0-only
//! OpenStep ("old-style ASCII") property lists, read as Apple's and GNUstep's descriptions of the format give it:
//!
//! - a **dictionary** is `{ KEY = VALUE; ... }`, each pair ended by `;`, the key a string; a key given again
//!   replaces the value in place;
//! - an **array** is `( VALUE, VALUE )`, a comma after the last value allowed;
//! - a **quoted string** is `"..."` with the escapes `\\`, `\"`, `\n`, `\t`, `\r`, `\a`, `\b`, `\f`, `\v`, one to
//!   three octal digits (`\101`; above `\177` the Latin-1 character), `\U` and one to four hex digits (a UTF-16
//!   unit; a surrogate pair is two of them); a backslash before any other character is that character;
//! - an **unquoted string** is one or more of `A-Z a-z 0-9 _ $ / : . -` (numbers are strings too);
//! - **data** is `<0fbd777 1c2735ae>`: pairs of hex digits, white space and comments between pairs ignored;
//! - `//` to the end of the line and `/* ... */` are comments, anywhere white space is.
//!
//! The file is one value with nothing but white space and comments after it.
use super::plist::{Dict, Value};

/// Deeper than this is refused rather than risking the stack.
const MAX_DEPTH: usize = 512;

/// The value an OpenStep text holds.
pub fn parse(text: &str) -> Result<Value, String> {
    let mut r = Reader {
        s: text.as_bytes(),
        i: 0,
    };
    r.skip()?;
    if r.i == r.s.len() {
        return Err("empty property list".into());
    }
    let v = r.value(0)?;
    r.skip()?;
    if r.i != r.s.len() {
        return Err(r.err("unexpected text after the property list"));
    }
    Ok(v)
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

fn unquoted(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"_$/:.-".contains(&c)
}

fn hex(c: u8) -> Option<u32> {
    (c as char).to_digit(16)
}

impl Reader<'_> {
    fn err(&self, what: &str) -> String {
        let line = 1 + self.s[..self.i.min(self.s.len())]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        format!("line {line}: {what}")
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    /// Past white space and comments.
    fn skip(&mut self) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() || c == b'\x0b' => self.i += 1,
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'/') => {
                    while self.peek().is_some_and(|c| c != b'\n' && c != b'\r') {
                        self.i += 1;
                    }
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'*') => {
                    let start = self.i;
                    self.i += 2;
                    loop {
                        if self.i + 1 >= self.s.len() {
                            self.i = start;
                            return Err(self.err("unterminated comment"));
                        }
                        if &self.s[self.i..self.i + 2] == b"*/" {
                            self.i += 2;
                            break;
                        }
                        self.i += 1;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// The value at the current place (white space already skipped).
    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err(self.err("nested too deeply"));
        }
        match self.peek() {
            Some(b'{') => self.dict(depth),
            Some(b'(') => self.array(depth),
            Some(b'<') => self.data(),
            Some(b'"') | Some(_) => self.string().map(Value::Str),
            None => Err(self.err("a value expected, the end found")),
        }
    }

    fn dict(&mut self, depth: usize) -> Result<Value, String> {
        self.i += 1;
        let mut d = Dict::default();
        loop {
            self.skip()?;
            if self.peek() == Some(b'}') {
                self.i += 1;
                return Ok(Value::Dict(d));
            }
            let key = self.string()?;
            self.skip()?;
            if self.peek() != Some(b'=') {
                return Err(self.err("'=' expected after a key"));
            }
            self.i += 1;
            self.skip()?;
            let v = self.value(depth + 1)?;
            self.skip()?;
            if self.peek() != Some(b';') {
                return Err(self.err("';' expected after a value"));
            }
            self.i += 1;
            d.insert(key, v);
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, String> {
        self.i += 1;
        let mut a = Vec::new();
        loop {
            self.skip()?;
            if self.peek() == Some(b')') {
                self.i += 1;
                return Ok(Value::Array(a));
            }
            a.push(self.value(depth + 1)?);
            self.skip()?;
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b')') => {}
                _ => return Err(self.err("',' or ')' expected after an array's value")),
            }
        }
    }

    fn data(&mut self) -> Result<Value, String> {
        self.i += 1;
        let mut out = Vec::new();
        loop {
            self.skip()?;
            match self.peek() {
                Some(b'>') => {
                    self.i += 1;
                    return Ok(Value::Data(out));
                }
                Some(c) if hex(c).is_some() => {
                    let lo = self.s.get(self.i + 1).and_then(|&c| hex(c));
                    let Some(lo) = lo else {
                        return Err(self.err("data: hex digits come in pairs"));
                    };
                    out.push((hex(c).unwrap() * 16 + lo) as u8);
                    self.i += 2;
                }
                None => return Err(self.err("unterminated data")),
                Some(_) => return Err(self.err("data: a hex digit or '>' expected")),
            }
        }
    }

    /// The character here, taken whole (the text is valid UTF-8).
    fn char_here(&mut self) -> char {
        let n = match self.s[self.i] {
            0x00..=0x7f => 1,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => 4,
        };
        let c = std::str::from_utf8(&self.s[self.i..self.i + n])
            .unwrap()
            .chars()
            .next()
            .unwrap();
        self.i += n;
        c
    }

    /// A quoted or unquoted string.
    fn string(&mut self) -> Result<String, String> {
        match self.peek() {
            Some(b'"') => self.quoted(),
            Some(c) if unquoted(c) => {
                let start = self.i;
                while self.peek().is_some_and(unquoted) {
                    self.i += 1;
                }
                // only ASCII was taken
                Ok(String::from_utf8(self.s[start..self.i].to_vec()).unwrap())
            }
            None => Err(self.err("a string expected, the end found")),
            Some(_) => {
                Err(self.err("a string expected (quote it if it has characters other than A-Z a-z 0-9 _ $ / : . -)"))
            }
        }
    }

    fn quoted(&mut self) -> Result<String, String> {
        let start = self.i;
        self.i += 1;
        let mut out = String::new();
        // a \U high surrogate waiting for its low half
        let mut high: Option<u32> = None;
        loop {
            let Some(c) = self.peek() else {
                self.i = start;
                return Err(self.err("unterminated string"));
            };
            if c == b'"' {
                self.i += 1;
                if high.is_some() {
                    return Err(self.err("a lone surrogate in \\U"));
                }
                return Ok(out);
            }
            if c != b'\\' {
                if high.is_some() {
                    return Err(self.err("a lone surrogate in \\U"));
                }
                out.push(self.char_here());
                continue;
            }
            self.i += 1;
            let Some(e) = self.peek() else {
                continue;
            };
            self.i += 1;
            let ch = match e {
                b'a' => 0x07,
                b'b' => 0x08,
                b'f' => 0x0c,
                b'n' => 0x0a,
                b'r' => 0x0d,
                b't' => 0x09,
                b'v' => 0x0b,
                b'0'..=b'7' => {
                    let mut n = (e - b'0') as u32;
                    for _ in 0..2 {
                        match self.peek() {
                            Some(d @ b'0'..=b'7') => {
                                n = n * 8 + (d - b'0') as u32;
                                self.i += 1;
                            }
                            _ => break,
                        }
                    }
                    if n > 0xff {
                        return Err(self.err("an octal escape above \\377"));
                    }
                    n
                }
                b'U' => {
                    let mut n = 0;
                    let mut digits = 0;
                    while digits < 4 {
                        match self.peek().and_then(hex) {
                            Some(d) => {
                                n = n * 16 + d;
                                self.i += 1;
                                digits += 1;
                            }
                            None => break,
                        }
                    }
                    if digits == 0 {
                        return Err(self.err("\\U without hex digits"));
                    }
                    match (high.take(), n) {
                        (None, 0xd800..=0xdbff) => {
                            high = Some(n);
                            continue;
                        }
                        (Some(h), 0xdc00..=0xdfff) => 0x10000 + ((h - 0xd800) << 10) + (n - 0xdc00),
                        (None, 0xdc00..=0xdfff) | (Some(_), _) => return Err(self.err("a lone surrogate in \\U")),
                        (None, n) => n,
                    }
                }
                // \\, \" and any other character: itself
                _ => {
                    self.i -= 1;
                    self.char_here() as u32
                }
            };
            if high.is_some() {
                return Err(self.err("a lone surrogate in \\U"));
            }
            out.push(char::from_u32(ch).expect("not a surrogate"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> Value {
        Value::Str(x.into())
    }

    fn dict(pairs: &[(&str, Value)]) -> Value {
        let mut d = Dict::default();
        for (k, v) in pairs {
            d.insert(k.to_string(), v.clone());
        }
        Value::Dict(d)
    }

    #[test]
    fn dictionaries_arrays_and_both_kinds_of_string() {
        let v = parse("{ CFBundleName = Kext; Libs = (\"com.apple.kpi\", x); N = 1; E = {}; A = (); Q = \"\"; }");
        assert_eq!(
            v.unwrap(),
            dict(&[
                ("CFBundleName", s("Kext")),
                ("Libs", Value::Array(vec![s("com.apple.kpi"), s("x")])),
                ("N", s("1")),
                ("E", dict(&[])),
                ("A", Value::Array(vec![])),
                ("Q", s("")),
            ])
        );
        // a comma after an array's last value; nesting; a key given again keeps its place
        assert_eq!(
            parse("{ a = ((1), {b = c;},); z = 1; a = 2; }").unwrap(),
            dict(&[("a", s("2")), ("z", s("1"))])
        );
        assert_eq!(
            parse("{a=((1),{b=c;},);}").unwrap(),
            dict(&[(
                "a",
                Value::Array(vec![Value::Array(vec![s("1")]), dict(&[("b", s("c"))])])
            )])
        );
        // any value at the top
        assert_eq!(parse(" (a, \"b c\") ").unwrap(), Value::Array(vec![s("a"), s("b c")]));
        assert_eq!(parse("plain").unwrap(), s("plain"));
        assert_eq!(parse("a_b$c/d:e.f-g9").unwrap(), s("a_b$c/d:e.f-g9"));
    }

    #[test]
    fn every_escape_of_a_quoted_string() {
        let cases = [
            (r#""\\""#, "\\"),
            (r#""\"""#, "\""),
            (r#""\n\t\r""#, "\n\t\r"),
            (r#""\a\b\f\v""#, "\u{7}\u{8}\u{c}\u{b}"),
            (r#""\101\102C""#, "ABC"),
            // three octal digits at most; above \177 the Latin-1 character
            (r#""\1014""#, "A4"),
            (r#""\0""#, "\0"),
            (r#""\351t""#, "ét"),
            (r#""\U00e9\U263a""#, "é☺"),
            (r#""\U41Z""#, "AZ"),
            (r#""\Ud83d\Ude00""#, "😀"),
            // any other character: itself
            (r#""\q\'\é""#, "q'é"),
            ("\"a\\\nb\"", "a\nb"),
            ("\"é日本 ;={}()\"", "é日本 ;={}()"),
            ("\"line\nbreak\"", "line\nbreak"),
        ];
        for (text, want) in cases {
            assert_eq!(parse(text), Ok(s(want)), "{text}");
        }
        // escapes in keys too
        assert_eq!(parse(r#"{"a\"b\t" = c;}"#).unwrap(), dict(&[("a\"b\t", s("c"))]));
        for bad in [
            r#""\U""#,
            r#""\Ud800""#,
            r#""\Udc00""#,
            r#""\Ud800x""#,
            r#""\400""#,
            "\"open",
            "\"x\\",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn data_in_hex_pairs() {
        assert_eq!(
            parse("<0fbd777 1c2735ae>"),
            Err("line 1: data: hex digits come in pairs".into())
        );
        assert_eq!(
            parse("{a = <0fbd7771 c2735ae0>; b = <>; c = < 0F /* x */ bd >;}").unwrap(),
            dict(&[
                ("a", Value::Data(vec![0x0f, 0xbd, 0x77, 0x71, 0xc2, 0x73, 0x5a, 0xe0])),
                ("b", Value::Data(vec![])),
                ("c", Value::Data(vec![0x0f, 0xbd])),
            ])
        );
        for bad in ["<0f1>", "<0g>", "<0f", "<0 f>"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn comments_wherever_white_space_is() {
        let text = "// head\n/* a */ /* b */ { a /* c */ = // d\n b ; /* e */ c = ( x , /* f */ ) ; } // tail";
        assert_eq!(
            parse(text).unwrap(),
            dict(&[("a", s("b")), ("c", Value::Array(vec![s("x")]))])
        );
        // inside an unquoted string a slash is the string's
        assert_eq!(parse("{a = http://x;}").unwrap(), dict(&[("a", s("http://x"))]));
        assert!(parse("{a = b; /* open }").is_err());
    }

    #[test]
    fn what_the_format_does_not_allow_is_refused() {
        for bad in [
            "",
            "  // nothing\n",
            "{a = b}",
            "{a = b;",
            "{a = b;;}",
            "{a = ;}",
            "{= b;}",
            "{a;}",
            "{a = b, }",
            "{a = b c;}",
            "(a b)",
            "(,)",
            "{a = x+y;}",
            "{a = é;}",
            "{a = 'q';}",
            "{a = b;} junk",
            "{a = b;} {}",
            "}",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse("{\n a = b;\n c = d\n}"),
            Err("line 4: ';' expected after a value".into())
        );
        let deep = "(".repeat(MAX_DEPTH + 2) + &")".repeat(MAX_DEPTH + 2);
        assert!(parse(&deep).unwrap_err().contains("nested too deeply"));
        let ok = "(".repeat(MAX_DEPTH) + &")".repeat(MAX_DEPTH);
        assert!(parse(&ok).is_ok());
    }
}
