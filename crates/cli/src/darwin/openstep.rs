// SPDX-License-Identifier: GPL-2.0-only
//! Property lists in the OpenStep text format (`{ key = value; list = (a, b); }`), read as openstep_parser 2.0.3
//! reads them (the package DroidVM's darwin-tool.py used): the same values from the same text, and an error where it
//! raises one. This reader follows that parser's steps, so its notice applies: Copyright (c) 2015, Ignacio Calderon,
//! under the two-clause BSD terms in LICENSES/openstep_parser.txt (NOTICE.md).
//!
//! What that parser does, and so this one:
//! - the top level is a dictionary, its `{` the first character; a file that starts with `//` is read from the
//!   first `{` on. Whatever follows the dictionary's `}` is ignored.
//! - between the parts, white space (space, tab, newline, carriage return) and at most one `/* ... */` comment at a
//!   time (each step that skips white space skips one).
//! - a key is a quoted string (up to the next `"`, no escapes) or the characters up to `;`, `=` or white space.
//! - a value is a dictionary, an array (`( a, b, )`, a trailing comma allowed) or a string: quoted (a `"` after a
//!   backslash does not end it; then `\"`, `\'`, `\0`, `\\`, `\n` and `\t` are replaced, one after the other, over
//!   the whole string) or the characters up to `;`, `,`, `}`, `)` or white space. `<0fbd>` data and numbers are
//!   such strings: nothing is typed.
//! - a key given twice keeps its first place and its last value.
use super::plist::{Dict, Value};

fn white(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn ends_key(c: char) -> bool {
    matches!(c, ';' | '=') || white(c)
}

fn ends_literal(c: char) -> bool {
    matches!(c, ';' | ',' | '}' | ')') || white(c)
}

/// The escapes of a quoted string, in the order they are replaced.
const ESCAPES: [(&str, &str); 6] = [
    ("\\\"", "\""),
    ("\\'", "'"),
    ("\\0", "\0"),
    ("\\\\", "\\"),
    ("\\n", "\n"),
    ("\\t", "\t"),
];

struct Text(Vec<char>);

type Step<T> = Result<(T, usize), String>;

impl Text {
    fn at(&self, i: usize) -> Result<char, String> {
        self.0
            .get(i)
            .copied()
            .ok_or_else(|| format!("OpenStep property list: the text ends at character {i}"))
    }

    fn expect(&self, i: usize, what: &str) -> String {
        format!(
            "OpenStep property list: {what} at character {i}, found {:?}",
            self.0.get(i).copied().unwrap_or_default()
        )
    }

    fn padding(&self, mut i: usize) -> Result<usize, String> {
        let n = self.0.len();
        while i < n && white(self.0[i]) {
            i += 1;
        }
        if i + 1 < n && self.0[i] == '/' && self.0[i + 1] == '*' {
            i += 2;
            while !(self.at(i)? == '*' && self.at(i + 1)? == '/') {
                i += 1;
            }
            i += 2;
        }
        while i < n && white(self.0[i]) {
            i += 1;
        }
        Ok(i)
    }

    fn dictionary(&self, i: usize) -> Step<Value> {
        if self.at(i)? != '{' {
            return Err(self.expect(i, "expected { as a dictionary's start"));
        }
        let mut d = Dict::default();
        let mut i = self.padding(i + 1)?;
        while self.at(i)? != '}' {
            i = self.entry(i, &mut d)?;
            i = self.padding(i)?;
        }
        Ok((Value::Dict(d), self.padding(i + 1)?))
    }

    fn array(&self, i: usize) -> Step<Value> {
        if self.at(i)? != '(' {
            return Err(self.expect(i, "expected ( as an array's start"));
        }
        let mut a = Vec::new();
        let mut i = self.padding(i + 1)?;
        while self.at(i)? != ')' {
            let (v, j) = self.value(i)?;
            a.push(v);
            i = match self.at(j)? {
                ')' => j,
                ',' => j + 1,
                _ => return Err(self.expect(j, "expected , after a value")),
            };
            i = self.padding(i)?;
        }
        Ok((Value::Array(a), self.padding(i + 1)?))
    }

    /// One `key = value;` into `d`; the index after it (at the `}` when the `;` is left out).
    fn entry(&self, i: usize, d: &mut Dict) -> Result<usize, String> {
        let (key, i) = self.key(i)?;
        if self.at(i)? != '=' {
            return Err(self.expect(i, "expected = after a key"));
        }
        let (v, i) = self.value(self.padding(i + 1)?)?;
        d.insert(key, v);
        match self.at(i)? {
            '}' => Ok(i),
            ';' => Ok(i + 1),
            _ => Err(self.expect(i, "expected ; after a value")),
        }
    }

    fn key(&self, i: usize) -> Step<String> {
        let mut i = self.padding(i)?;
        let (start, end);
        if self.at(i)? == '"' {
            i += 1;
            start = i;
            while self.at(i)? != '"' {
                i += 1;
            }
            end = i;
            i += 1;
        } else {
            start = i;
            while !ends_key(self.at(i)?) {
                i += 1;
            }
            end = i;
        }
        let key = self.0[start..end].iter().collect();
        Ok((key, self.padding(i)?))
    }

    fn literal(&self, i: usize) -> Step<String> {
        let mut i = self.padding(i)?;
        let text;
        if self.at(i)? == '"' {
            i += 1;
            let start = i;
            while self.at(i)? != '"' || self.0[i - 1] == '\\' {
                i += 1;
            }
            let mut s: String = self.0[start..i].iter().collect();
            for (from, to) in ESCAPES {
                s = s.replace(from, to);
            }
            text = s;
            i += 1;
        } else {
            let start = i;
            while !ends_literal(self.at(i)?) {
                i += 1;
            }
            text = self.0[start..i].iter().collect();
        }
        Ok((text, self.padding(i)?))
    }

    fn value(&self, i: usize) -> Step<Value> {
        match self.at(i)? {
            '{' => self.dictionary(i),
            '(' => self.array(i),
            _ => self.literal(i).map(|(s, i)| (Value::Str(s), i)),
        }
    }
}

/// The dictionary `text` holds.
pub fn parse(text: &str) -> Result<Value, String> {
    let t = Text(text.chars().collect());
    let mut i = 0;
    if t.at(0)? == '/' && t.at(1)? == '/' {
        while t.at(i)? != '{' {
            i += 1;
        }
    }
    Ok(t.dictionary(i)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        Value::Str(v.into())
    }

    fn d(pairs: Vec<(&str, Value)>) -> Value {
        let mut d = Dict::default();
        for (k, v) in pairs {
            d.insert(k.into(), v);
        }
        Value::Dict(d)
    }

    #[test]
    fn dictionaries_arrays_and_both_kinds_of_strings() {
        let v = parse(
            "{\n\tName = \"A b\";\n\tList = (one, \"two, three\", (x), {k = v;});\n\tSub = { a = 1; b = <0fbd>; };\n}",
        )
        .unwrap();
        assert_eq!(
            v,
            d(vec![
                ("Name", s("A b")),
                (
                    "List",
                    Value::Array(vec![
                        s("one"),
                        s("two, three"),
                        Value::Array(vec![s("x")]),
                        d(vec![("k", s("v"))])
                    ])
                ),
                ("Sub", d(vec![("a", s("1")), ("b", s("<0fbd>"))])),
            ])
        );
    }

    #[test]
    fn the_last_entry_s_semicolon_and_an_array_s_last_comma_may_be_left_out() {
        assert_eq!(parse("{a=b}").unwrap(), d(vec![("a", s("b"))]));
        assert_eq!(
            parse("{a=(x,y,);}").unwrap(),
            d(vec![("a", Value::Array(vec![s("x"), s("y")]))])
        );
        assert_eq!(parse("{}").unwrap(), d(vec![]));
        assert_eq!(parse("{a=();}").unwrap(), d(vec![("a", Value::Array(vec![]))]));
        // an empty value, as the parser takes it
        assert_eq!(parse("{a=;}").unwrap(), d(vec![("a", s(""))]));
    }

    #[test]
    fn comments_line_comments_at_the_start_and_white_space() {
        let v = parse("// !$*UTF8*$!\n{ /* c1 */ a /* c2 */ = /* c3 */ b /* c4 */ ; }").unwrap();
        assert_eq!(v, d(vec![("a", s("b"))]));
        // a /* */ comment inside a quoted string is text
        assert_eq!(parse("{a = \"/* x */\";}").unwrap(), d(vec![("a", s("/* x */"))]));
        // what follows the dictionary is ignored
        assert_eq!(parse("{a=b;} trailing (").unwrap(), d(vec![("a", s("b"))]));
    }

    #[test]
    fn quoted_strings_take_their_escapes_one_after_the_other() {
        let v = parse(r#"{a = "q\"x\'y\tz\nw"; b = "\\n"; c = "\\0"; "k k" = "";}"#).unwrap();
        // "\\n": \\ becomes \, and the \n that leaves becomes a newline; "\\0": \0 goes first, so \ and NUL
        assert_eq!(
            v,
            d(vec![
                ("a", s("q\"x'y\tz\nw")),
                ("b", s("\n")),
                ("c", s("\\\0")),
                ("k k", s(""))
            ])
        );
    }

    #[test]
    fn a_key_given_twice_keeps_its_place_and_its_last_value() {
        let v = parse("{a=1; b=2; a=3;}").unwrap();
        assert_eq!(v, d(vec![("a", s("3")), ("b", s("2"))]));
    }

    #[test]
    fn what_the_parser_refuses() {
        for bad in [
            "",
            "/",
            " {a=b;}",           // white space before the dictionary
            "/* c */ {a=b;}",    // a comment before it
            "(a, b)",            // an array at the top level
            "{a b;}",            // no =
            "{a=b c;}",          // two words
            "{a=b",              // the end of the text
            "{a=(x y);}",        // no ,
            "{a=\"open;}",       // an unended string
            "{/* unended }",     // an unended comment
            "{a=<0f bd>;}",      // data with a space: two words
            "{a=b;} /* x */ /*", // fine: after the dictionary
        ] {
            let r = parse(bad);
            if bad.ends_with("/*") {
                assert!(r.is_ok(), "{bad:?}");
            } else {
                assert!(r.is_err(), "{bad:?}: {r:?}");
            }
        }
    }
}
