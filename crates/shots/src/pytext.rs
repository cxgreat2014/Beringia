// SPDX-License-Identifier: GPL-2.0-or-later
//! What the Python tools printed of Python itself, kept so that the migration's messages stay the same: `repr()` of a
//! text, an OS error and a UTF-8 decoding error as Python words them, `int()` of a text, `str.splitlines()`, and a
//! path as pathlib prints it.
use std::io;

/// Whether `str.isprintable()` holds for a character, near enough for messages: not a control character, no
/// whitespace but the space, not one of the common format characters.
fn printable(c: char) -> bool {
    !(c.is_control()
        || (c != ' ' && (c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)))
        || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}'))
}

/// `repr(str)`.
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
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

/// An OS error as Python words it: `[Errno 2] No such file or directory: 'frames.tsv'`.
pub fn os_error(e: &io::Error, path: &str) -> String {
    match e.raw_os_error() {
        Some(code) => {
            let text = io::Error::from_raw_os_error(code).to_string();
            let suffix = format!(" (os error {code})");
            format!(
                "[Errno {code}] {}: {}",
                text.strip_suffix(&suffix).unwrap_or(&text),
                repr(path)
            )
        }
        None => e.to_string(),
    }
}

/// A text from UTF-8 bytes, or the UnicodeDecodeError's message: `'utf-8' codec can't decode byte 0xff in position
/// 0: invalid start byte`.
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

/// `int(text)`: blanks around it, a sign, decimal digits with single underscores between them. Err is the
/// ValueError's message; a number that does not fit in 128 bits is an Err too.
pub fn int(text: &str) -> Result<i128, String> {
    let bad = || format!("invalid literal for int() with base 10: {}", repr(text));
    let s = text.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c));
    let (neg, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return Err(bad());
    }
    let digits: String = body.chars().filter(|&c| c != '_').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let v: i128 = digits.parse().map_err(|_| format!("{}: too large", repr(text)))?;
    Ok(if neg { -v } else { v })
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

/// A path as pathlib prints it: empty and "." parts dropped (a leading "//" kept, as POSIX allows), "." for none.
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

/// pathlib's `dir / name`, printed.
pub fn join(dir: &str, name: &str) -> String {
    if name.starts_with('/') {
        return pathlib(name);
    }
    match pathlib(dir).as_str() {
        "." => pathlib(name),
        d if d.ends_with('/') => format!("{d}{}", pathlib(name)),
        d => pathlib(&format!("{d}/{name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_words() {
        assert_eq!(repr("a'b"), "\"a'b\"");
        assert_eq!(repr("a\tb\x01"), "'a\\tb\\x01'");
        assert_eq!(
            utf8(b"a\xff").unwrap_err(),
            "'utf-8' codec can't decode byte 0xff in position 1: invalid start byte"
        );
        assert_eq!(
            utf8(b"\xe2\x82").unwrap_err(),
            "'utf-8' codec can't decode bytes in position 0-1: unexpected end of data"
        );
        assert_eq!(
            utf8(b"\xe2(").unwrap_err(),
            "'utf-8' codec can't decode byte 0xe2 in position 0: invalid continuation byte"
        );
        assert_eq!(int(" 1_0 "), Ok(10));
        assert_eq!(int("-3"), Ok(-3));
        assert!(int("1__0").is_err() && int("x").is_err() && int("").is_err());
        assert_eq!(splitlines("a\r\nb\rc\n"), ["a", "b", "c"]);
        assert_eq!(pathlib("./a//b/"), "a/b");
        assert_eq!(pathlib("."), ".");
        assert_eq!(join(".", "x.bmp"), "x.bmp");
        assert_eq!(join("/", "x"), "/x");
        assert_eq!(join("d/", "x"), "d/x");
    }
}
