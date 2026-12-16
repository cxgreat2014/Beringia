// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug flush-trace FILE` (was tools/debug/flush_trace.py): the XnuCpuMetal plugin's IOSurface flush trace
//! summed up. With XNU_CPU_METAL_FLUSH_TRACE set the plugin prints a line per IOSurface flushed when a command buffer
//! completes, "XCM FLUSH cb=0x7f1a sid=0x2a bytes=4096000" (also inside a `log show` line); the summary is the
//! flushes, their bytes, how many surfaces and command buffers, and the ten surfaces flushed most.
use std::collections::HashMap;
use std::io::Write;
use std::sync::LazyLock;

use beringia_perf::py::{self, Int};
use regex::Regex;

/// The trace summed up: flushes, bytes, flushes by surface (in the order first seen) and the command buffers seen.
#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub flushes: u64,
    pub bytes: i128,
    pub by_sid: Vec<(String, u64)>,
    pub per_cb: HashMap<String, u64>,
}

/// A hex number as a key: its value's digits, lower case, no leading zeros (a sign kept).
fn key(n: i128, text: &str) -> String {
    if n == i128::MIN {
        return text.to_ascii_lowercase();
    }
    if n < 0 {
        format!("-{:x}", -n)
    } else {
        format!("{n:x}")
    }
}

/// The trace's lines summed up; Err for a command buffer that is not a hex number (as int(cb, 16) refused it).
pub fn summary(text: &str) -> Result<Summary, String> {
    static FLUSH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"XCM FLUSH cb=(\S+) sid=0x([0-9a-fA-F]+) bytes=(\d+)").unwrap());
    let mut s = Summary::default();
    for line in text.split('\n') {
        let Some(m) = FLUSH.captures(line) else { continue };
        let cb = match py::parse_hex(&m[1]) {
            Int::Ok(v) => key(v, &m[1]),
            // more than 127 bits: the digits themselves keep it apart
            Int::TooBig => m[1].trim_start_matches(['0', 'x', 'X']).to_ascii_lowercase(),
            Int::Invalid => {
                return Err(format!(
                    "invalid literal for int() with base 16: {}",
                    py::repr_str(&m[1])
                ))
            }
        };
        let sid = {
            let d = m[2].trim_start_matches('0').to_ascii_lowercase();
            if d.is_empty() {
                "0".to_string()
            } else {
                d
            }
        };
        let bytes = match py::parse_int(&m[3], false) {
            Int::Ok(v) => v,
            _ => i128::MAX,
        };
        s.flushes += 1;
        s.bytes = s.bytes.saturating_add(bytes);
        match s.by_sid.iter_mut().find(|(k, _)| *k == sid) {
            Some(e) => e.1 += 1,
            None => s.by_sid.push((sid, 1)),
        }
        *s.per_cb.entry(cb).or_default() += 1;
    }
    Ok(s)
}

/// `beringia debug flush-trace FILE`.
pub fn main(file: &str, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let path = py::pathlib(file);
    let text = match std::fs::read(file) {
        Ok(b) => py::newlines(&String::from_utf8_lossy(&b)),
        Err(e) => {
            let _ = writeln!(err, "flush-trace: {}", py::os_error(&e, &path));
            return 1;
        }
    };
    let s = match summary(&text) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(err, "flush-trace: {e}");
            return 1;
        }
    };
    let _ = writeln!(
        out,
        "flushes: {} over {} bytes; {} surfaces; {} command buffers",
        s.flushes,
        s.bytes,
        s.by_sid.len(),
        s.per_cb.len()
    );
    let mut top = s.by_sid.clone();
    top.sort_by_key(|t| std::cmp::Reverse(t.1)); // stable: ties in the order first seen
    for (sid, n) in top.iter().take(10) {
        let _ = writeln!(out, "  sid=0x{sid} flushes={n}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    // was tests/tools/test_flush_trace.py
    #[test]
    fn summary_groups_by_sid_and_cb() {
        let s = summary(
            "XCM FLUSH cb=0x1 sid=0x2a bytes=4096000\nXCM FLUSH cb=0x2 sid=0x2a bytes=4096000\n\
             XCM FLUSH cb=0x3 sid=0x2b bytes=4096000\n",
        )
        .unwrap();
        assert_eq!(s.flushes, 3);
        assert_eq!(s.bytes, 3 * 4096000);
        assert_eq!(s.by_sid, [("2a".to_string(), 2), ("2b".to_string(), 1)]);
        assert_eq!(s.per_cb["2"], 1);
    }

    #[test]
    fn summary_parses_a_log_show_line() {
        let s = summary(
            "2026-12-05 10:00:43.123456-0800 0x1 Error 0x0 139 0 WindowServer: (XnuCpuMetal) XCM FLUSH cb=0x7f1a \
             sid=0x2a bytes=4096000\n",
        )
        .unwrap();
        assert_eq!(s.flushes, 1);
        assert_eq!(s.by_sid, [("2a".to_string(), 1)]);
    }

    #[test]
    fn empty_or_other_lines_are_ignored() {
        let s = summary("something else\n").unwrap();
        assert_eq!(s.flushes, 0);
        assert!(s.by_sid.is_empty());
    }

    #[test]
    fn one_number_is_one_key_and_a_bad_cb_stops() {
        // int(): 0x1, 1 and 0x001 are one command buffer; sid 0x2A and 0x02a one surface
        let s = summary(
            "XCM FLUSH cb=0x1 sid=0x2A bytes=1\nXCM FLUSH cb=1 sid=0x02a bytes=2\nXCM FLUSH cb=0x001 sid=0x0 bytes=3\n",
        )
        .unwrap();
        assert_eq!(s.per_cb.len(), 1);
        assert_eq!(s.by_sid, [("2a".to_string(), 2), ("0".to_string(), 1)]);
        assert_eq!(s.bytes, 6);
        assert_eq!(
            summary("XCM FLUSH cb=zz sid=0x1 bytes=1\n").unwrap_err(),
            "invalid literal for int() with base 16: 'zz'"
        );
    }

    #[test]
    fn the_ten_surfaces_flushed_most() {
        let mut t = String::new();
        for sid in 0..12 {
            for _ in 0..(sid % 3 + 1) {
                t.push_str(&format!("XCM FLUSH cb=0x1 sid=0x{sid:x} bytes=10\n"));
            }
        }
        let mut out = Vec::new();
        let d = std::env::temp_dir().join(format!("beringia-flush-{}", std::process::id()));
        std::fs::write(&d, &t).unwrap();
        assert_eq!(main(d.to_str().unwrap(), &mut out, &mut Vec::new()), 0);
        let _ = std::fs::remove_file(&d);
        let out = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "flushes: 24 over 240 bytes; 12 surfaces; 1 command buffers");
        assert_eq!(
            &lines[1..4],
            ["  sid=0x2 flushes=3", "  sid=0x5 flushes=3", "  sid=0x8 flushes=3"]
        );
        assert_eq!(lines.len(), 11);
        let mut err = Vec::new();
        assert_eq!(main("/nonexistent//x", &mut Vec::new(), &mut err), 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "flush-trace: [Errno 2] No such file or directory: '/nonexistent/x'\n"
        );
    }
}
