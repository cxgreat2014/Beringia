// SPDX-License-Identifier: GPL-2.0-only
//! What the registry's Python (tools/build, before 2026-12-16) did with paths and JSON, so that the paths it prints,
//! the files it hashes and the manifests it writes stay the same.
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// `str(PurePosixPath(s))`: repeated slashes and `.` components dropped, no trailing slash, `.` for nothing.
pub fn norm(s: &str) -> String {
    let lead = if s.starts_with("//") && !s.starts_with("///") {
        "//"
    } else if s.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let out = format!("{lead}{}", parts.join("/"));
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

/// `Path(a) / b`, normalized.
pub fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        norm(b)
    } else {
        norm(&format!("{a}/{b}"))
    }
}

/// `Path.resolve()` (not strict): the symbolic links of the part that exists followed, `..` taken lexically after.
pub fn resolve(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")).join(p)
    };
    let mut out = PathBuf::from("/");
    let mut rest = abs.components().skip(1).collect::<Vec<_>>().into_iter();
    while let Some(c) = rest.next() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::Normal(n) => {
                let next = out.join(n);
                match fs::canonicalize(&next) {
                    Ok(real) => out = real,
                    Err(_) => {
                        out = next;
                        for c in rest.by_ref() {
                            match c {
                                Component::ParentDir => {
                                    out.pop();
                                }
                                Component::Normal(n) => out.push(n),
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// `PurePath.relative_to(base).as_posix()`, or None if `p` is not under `base`.
pub fn relative(p: &Path, base: &Path) -> Option<String> {
    let rel = p.strip_prefix(base).ok()?;
    let s = rel.to_string_lossy().into_owned();
    Some(if s.is_empty() { ".".into() } else { s })
}

/// `Path.suffix`: the last dot and what follows it in the name, not for a name that starts with its only dot.
pub fn suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[i..],
        _ => "",
    }
}

/// The files `Path.rglob("*")` finds under `root` that `is_file()`: every entry at every depth, links to files
/// included, the directories that are links not entered.
pub fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            let link = e.file_type().is_ok_and(|t| t.is_symlink());
            if path.is_dir() {
                if !link {
                    stack.push(path);
                }
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out
}

/// `str(value)` of what `json.loads` gave, for the messages that print one.
pub fn str_of(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn escape(s: &str, out: &mut String) {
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
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn number(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() => format!("{f:?}"),
        _ => n.to_string(),
    }
}

/// `json.dumps(value, indent=1, sort_keys=True)`: one-space indents, keys in order, ASCII only.
pub fn dumps_indent1(v: &Value) -> String {
    fn go(v: &Value, depth: usize, out: &mut String) {
        let pad = |d: usize| " ".repeat(d);
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&number(n)),
            Value::String(s) => escape(s, out),
            Value::Array(a) if a.is_empty() => out.push_str("[]"),
            Value::Array(a) => {
                out.push_str("[\n");
                for (i, x) in a.iter().enumerate() {
                    out.push_str(&pad(depth + 1));
                    go(x, depth + 1, out);
                    out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(depth));
                out.push(']');
            }
            Value::Object(m) if m.is_empty() => out.push_str("{}"),
            Value::Object(m) => {
                out.push_str("{\n");
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                for (i, k) in keys.iter().enumerate() {
                    out.push_str(&pad(depth + 1));
                    escape(k, out);
                    out.push_str(": ");
                    go(&m[*k], depth + 1, out);
                    out.push_str(if i + 1 < keys.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(depth));
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    go(v, 0, &mut out);
    out
}

/// A JSON string as `json.dumps` writes it (ASCII only).
pub fn quote(s: &str) -> String {
    let mut out = String::new();
    escape(s, &mut out);
    out
}

/// `shlex.quote`.
pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b))
    {
        return s.into();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn paths_as_pathlib_writes_them() {
        assert_eq!(norm("/a//b/./c/"), "/a/b/c");
        assert_eq!(norm("a/../b"), "a/../b");
        assert_eq!(norm(""), ".");
        assert_eq!(norm("./"), ".");
        assert_eq!(join("/w", "x/./y"), "/w/x/y");
        assert_eq!(join("/w", "/abs"), "/abs");
        assert_eq!(suffix("a.pyc"), ".pyc");
        assert_eq!(suffix(".pyc"), "");
        assert_eq!(suffix("a."), "");
    }

    #[test]
    fn json_as_python_writes_it() {
        let v = json!({"b": [1, "é", {}], "a": {"z": true, "y": null}, "c": [], "d": 1.5, "e": "a\"\\\n\u{1}"});
        assert_eq!(
            dumps_indent1(&v),
            "{\n \"a\": {\n  \"y\": null,\n  \"z\": true\n },\n \"b\": [\n  1,\n  \"\\u00e9\",\n  {}\n ],\n \"c\": [],\n \
             \"d\": 1.5,\n \"e\": \"a\\\"\\\\\\n\\u0001\"\n}"
        );
        assert_eq!(quote("😀"), "\"\\ud83d\\ude00\"");
    }

    #[test]
    fn shell_quote_as_shlex() {
        assert_eq!(shell_quote("a/b-c.d"), "a/b-c.d");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\"'\"'s'");
    }
}
