// SPDX-License-Identifier: GPL-2.0-only
//! `local.env`: a developer's settings beside the repository's root (git-ignored), or in the file `BERINGIA_LOCAL_ENV`
//! names. It was a shell file that `scripts/lib/env.sh` sourced; the two forms it ever held are what is read here:
//!
//! ```text
//! NAME=VALUE                      # always: the caller's value is replaced
//! : "${NAME:=VALUE}"              # only when NAME is unset or empty
//! ```
//!
//! VALUE as the shell reads it in those places: a word of plain characters, `'...'` (taken as it is) and `"..."`, with
//! `$NAME` and `${NAME}` replaced by the value so far (unset: nothing). Blank lines and `#` comments, also after an
//! entry, are skipped. Anything else (`export`, a command, `$(...)`, `${NAME:-...}`, a `~` to expand) is an error that
//! names the line: a line skipped in silence would leave its setting at a default nobody chose.
use std::collections::BTreeMap;
use std::fmt;

/// A part of a value: text, or a variable's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    Var(String),
}

/// How an entry assigns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `NAME=VALUE`
    Set,
    /// `: "${NAME:=VALUE}"`
    Default,
}

/// One entry, with its line number (from 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub line: usize,
    pub name: String,
    pub kind: Kind,
    pub value: Vec<Piece>,
}

/// A line that is neither form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEnvError {
    pub line: usize,
    pub text: String,
    pub why: String,
}

impl fmt::Display for LocalEnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "local.env line {}: {} (only NAME=VALUE and : \"${{NAME:=VALUE}}\" are read): {}",
            self.line, self.why, self.text
        )
    }
}

impl std::error::Error for LocalEnvError {}

/// Every entry of a local.env, in order.
pub fn parse(src: &str) -> Result<Vec<Entry>, LocalEnvError> {
    let mut out = Vec::new();
    for (i, raw) in src.lines().enumerate() {
        let line = i + 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let err = |why: &str| LocalEnvError {
            line,
            text: t.to_string(),
            why: why.to_string(),
        };
        let (name, kind, value, rest) = if let Some(r) = t.strip_prefix(": \"${") {
            let (name, r) = name(r).ok_or_else(|| err("no variable name after ${"))?;
            let r = r
                .strip_prefix(":=")
                .ok_or_else(|| err("only ${NAME:=VALUE} is read in a : line"))?;
            let (value, r) = pieces(r, '}').map_err(err)?;
            let r = r.strip_prefix("}\"").ok_or_else(|| err("no }\" after the value"))?;
            (name, Kind::Default, value, r)
        } else {
            let (name, r) = name(t).ok_or_else(|| err("not an assignment"))?;
            let r = r.strip_prefix('=').ok_or_else(|| err("not an assignment"))?;
            let (value, r) = word(r).map_err(err)?;
            (name, Kind::Set, value, r)
        };
        // after the entry: nothing, or a comment (which the shell only takes after a blank)
        if !(rest.is_empty()
            || rest.starts_with([' ', '\t']) && (rest.trim_start().is_empty() || rest.trim_start().starts_with('#')))
        {
            return Err(err("more than one entry, or a command, on the line"));
        }
        out.push(Entry {
            line,
            name,
            kind,
            value,
        });
    }
    Ok(out)
}

/// A value with its variables replaced from `vars` (unset: nothing, as the shell does).
pub fn expand(value: &[Piece], vars: &BTreeMap<String, String>) -> String {
    value
        .iter()
        .map(|p| match p {
            Piece::Text(t) => t.as_str(),
            Piece::Var(v) => vars.get(v).map(String::as_str).unwrap_or(""),
        })
        .collect()
}

/// A shell variable name at the start of `s`, and what follows it.
fn name(s: &str) -> Option<(String, &str)> {
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c == '_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit()))
        .map_or(s.len(), |(i, _)| i);
    (end > 0).then(|| (s[..end].to_string(), &s[end..]))
}

/// `$NAME` or `${NAME}` (`s` starts after the `$`).
fn var(s: &str) -> Result<(Piece, &str), &'static str> {
    if let Some(r) = s.strip_prefix('{') {
        let (n, r) = name(r).ok_or("a ${...} that is not ${NAME}")?;
        let r = r.strip_prefix('}').ok_or("a ${...} that is not ${NAME}")?;
        return Ok((Piece::Var(n), r));
    }
    if s.starts_with('(') {
        return Err("a command substitution");
    }
    let (n, r) = name(s).ok_or("a $ that is not $NAME")?;
    Ok((Piece::Var(n), r))
}

fn push_text(out: &mut Vec<Piece>, c: char) {
    if let Some(Piece::Text(t)) = out.last_mut() {
        t.push(c);
    } else {
        out.push(Piece::Text(c.to_string()));
    }
}

fn push(out: &mut Vec<Piece>, p: Piece) {
    match (out.last_mut(), p) {
        (Some(Piece::Text(t)), Piece::Text(more)) => t.push_str(&more),
        (_, p) => out.push(p),
    }
}

/// The inside of double quotes, up to `stop` (not taken).
fn pieces(mut s: &str, stop: char) -> Result<(Vec<Piece>, &str), &'static str> {
    let mut out = Vec::new();
    loop {
        let Some(c) = s.chars().next() else {
            return Err("an unterminated value");
        };
        if c == stop {
            return Ok((out, s));
        }
        match c {
            '$' => {
                let (p, r) = var(&s[1..])?;
                push(&mut out, p);
                s = r;
            }
            '`' => return Err("a command substitution"),
            '\\' => return Err("a backslash (write the character itself)"),
            '"' => return Err("a quote inside the value"),
            _ => {
                push_text(&mut out, c);
                s = &s[c.len_utf8()..];
            }
        }
    }
}

/// An assignment's value: plain characters, '...' and "..." parts, up to a blank or the end.
fn word(mut s: &str) -> Result<(Vec<Piece>, &str), &'static str> {
    let mut out = Vec::new();
    if s.starts_with('~') {
        return Err("a ~ to expand (write the path)");
    }
    loop {
        let Some(c) = s.chars().next() else {
            return Ok((out, s));
        };
        match c {
            ' ' | '\t' => return Ok((out, s)),
            '\'' => {
                let end = s[1..].find('\'').ok_or("an unterminated '...'")?;
                push(&mut out, Piece::Text(s[1..1 + end].to_string()));
                s = &s[end + 2..];
            }
            '"' => {
                let (p, r) = pieces(&s[1..], '"')?;
                for p in p {
                    push(&mut out, p);
                }
                s = &r[1..];
            }
            '$' => {
                let (p, r) = var(&s[1..])?;
                push(&mut out, p);
                s = r;
            }
            '`' => return Err("a command substitution"),
            '\\' | ';' | '|' | '&' | '<' | '>' | '(' | ')' => return Err("a shell construct"),
            _ => {
                push_text(&mut out, c);
                s = &s[c.len_utf8()..];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(src: &str) -> Entry {
        let mut v = parse(src).unwrap();
        assert_eq!(v.len(), 1, "{src}");
        v.remove(0)
    }

    #[test]
    fn the_two_forms_and_their_values() {
        let vars = BTreeMap::from([("W".to_string(), "/w".to_string())]);
        for (src, name, kind, want) in [
            ("A=/x/y", "A", Kind::Set, "/x/y"),
            ("A='/x y'", "A", Kind::Set, "/x y"),
            ("A=\"$W/k\"", "A", Kind::Set, "/w/k"),
            ("A=${W}/s/x.txt   # a comment", "A", Kind::Set, "/w/s/x.txt"),
            ("A=", "A", Kind::Set, ""),
            ("A=a#b", "A", Kind::Set, "a#b"),
            ("A=$NOPE/x", "A", Kind::Set, "/x"),
            (
                ": \"${B:=-v debug=0x8 serial=3}\"",
                "B",
                Kind::Default,
                "-v debug=0x8 serial=3",
            ),
            (
                ": \"${B:=$W/wt/build}\"   # overridable",
                "B",
                Kind::Default,
                "/w/wt/build",
            ),
            (": \"${B:=${W}'s}\"", "B", Kind::Default, "/w's"),
        ] {
            let e = one(src);
            assert_eq!((e.name.as_str(), e.kind), (name, kind), "{src}");
            assert_eq!(expand(&e.value, &vars), want, "{src}");
        }
    }

    #[test]
    fn local_env_rejects_what_it_cannot_read_with_the_line() {
        for (src, line) in [
            ("A=1\nexport B=2\n", 2),
            ("# c\n\nA=$(id -u)\n", 3),
            ("A=`id`\n", 1),
            ("A=1 B=2\n", 1),
            ("A=1 cmd\n", 1),
            (": \"${A:-x}\"\n", 1),
            ("A=${B:-x}\n", 1),
            ("A=~/x\n", 1),
            ("if true; then A=1; fi\n", 1),
            ("A=\"x\n", 1),
            ("A=1; B=2\n", 1),
            ("source other.env\n", 1),
            ("A=\\x\n", 1),
            ("A=$1\n", 1),
        ] {
            let e = parse(src).expect_err(src);
            assert_eq!(e.line, line, "{src}");
            assert!(e.to_string().starts_with(&format!("local.env line {line}: ")), "{e}");
        }
    }
}
