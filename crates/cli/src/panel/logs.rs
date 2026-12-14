// SPDX-License-Identifier: GPL-2.0-only
//! `beringia logs --json (--last | --follow RUN_ID) [-n N]`: the lines of a run's console.log the control panel's log
//! card shows, one JSON line each, {"run_id": …, "line": …}: macOS's own lines without the host's prefix
//! ("[time] beringia: xnuN: "), the host's bookkeeping (timer fires, forwarded interrupts) and other kernel messages left
//! out. --last: the last N lines of the newest run; --follow: the last N, then every new line until the run's directory
//! goes or the caller ends it. The runs are in BERINGIA_RUNS_DIR (the configuration's).
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::desktop::runner::dumps;

/// The line as the window shows it, or None.
pub fn clean(line: &str) -> Option<String> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    if !rest[..close]
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c.is_whitespace())
        || close == 0
    {
        return None;
    }
    let rest = rest[close + 1..].strip_prefix(" beringia: xnu")?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = rest[digits..].strip_prefix(": ")?.trim_end_matches(['\r', '\n']);
    if rest.trim().is_empty() {
        return None;
    }
    // "host timer fire N", "forwarded N irqs", "kernel_startup_initialize_upto"
    let number_then = |p: &str, after: &str| {
        rest.strip_prefix(p).is_some_and(|r| {
            let d = r.chars().take_while(char::is_ascii_digit).count();
            d > 0 && r[d..].starts_with(after)
        })
    };
    if number_then("host timer fire ", "")
        || number_then("forwarded ", " irqs")
        || rest.starts_with("kernel_startup_initialize_upto")
    {
        return None;
    }
    Some(rest.to_string())
}

fn emit(out: &mut dyn Write, run_id: &str, line: &str) -> bool {
    writeln!(out, "{}", dumps(&[("run_id", json!(run_id)), ("line", json!(line))]))
        .and_then(|()| out.flush())
        .is_ok()
}

fn is_run_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 15 && b[..8].iter().all(u8::is_ascii_digit) && b[8] == b'-' && b[9..].iter().all(u8::is_ascii_digit)
}

pub fn run(base: &Path, follow: Option<&str>, n: usize, out: &mut dyn Write) -> Result<i32, String> {
    if base.as_os_str().is_empty() || !base.is_dir() {
        return Err("no runs directory".into());
    }
    let run = match follow {
        Some(r) => r.to_string(),
        None => {
            let mut runs: Vec<String> = std::fs::read_dir(base)
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|r| is_run_id(r) && base.join(r).join("console.log").is_file())
                .collect();
            runs.sort();
            match runs.pop() {
                Some(r) => r,
                None => return Ok(0),
            }
        }
    };
    let path = base.join(&run).join("console.log");
    let mut f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let complete = text.rfind('\n').map_or(0, |i| i + 1);
    let lines: Vec<String> = text.split_inclusive('\n').filter_map(clean).collect();
    let tail = if n > 0 {
        &lines[lines.len().saturating_sub(n)..]
    } else {
        &[][..]
    };
    for l in tail {
        if !emit(out, &run, l) {
            return Ok(0);
        }
    }
    if follow.is_none() {
        return Ok(0);
    }
    // what came after the last whole line is read again with the rest
    let mut pos = complete as u64;
    let mut pending = Vec::new();
    while base.join(&run).is_dir() {
        let _ = f.seek(SeekFrom::Start(pos));
        let mut more = Vec::new();
        let _ = f.read_to_end(&mut more);
        if more.is_empty() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        pos += more.len() as u64;
        pending.extend_from_slice(&more);
        while let Some(i) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=i).collect();
            if let Some(l) = clean(&String::from_utf8_lossy(&line)) {
                if !emit(out, &run, &l) {
                    return Ok(0);
                }
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSOLE: &str = "[ 8239.40] beringia: xnu0: host timer fire 9 cpu 0
[ 8239.41] beringia: xnu0: forwarded 5 irqs (vec 237; cpu 0 was at kernel 0xffffff802054e608)
[ 8239.42] systemd-journald[43]: /dev/kmsg buffer overrun, some messages lost.
[ 8239.44] beringia: xnu0: IONVRAM.cpp:start:1447 - ...
[ 8239.45] beringia: xnu0: panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed
";

    #[test]
    fn keeps_macos_lines_without_the_prefix_and_drops_noise() {
        let out: Vec<String> = CONSOLE.lines().filter_map(clean).collect();
        assert_eq!(
            out,
            [
                "IONVRAM.cpp:start:1447 - ...",
                "panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed"
            ]
        );
    }

    #[test]
    fn last_prints_the_newest_runs_tail_as_json() {
        let d = std::env::temp_dir().join(format!("beringia-logs-{}", std::process::id()));
        for (run, text) in [
            ("20261214-030000", "[1] beringia: xnu0: old\n"),
            ("20261214-040000", CONSOLE),
        ] {
            std::fs::create_dir_all(d.join(run)).unwrap();
            std::fs::write(d.join(run).join("console.log"), text).unwrap();
        }
        let mut out = Vec::new();
        assert_eq!(run(&d, None, 1, &mut out).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"run_id\": \"20261214-040000\", \"line\": \"panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed\"}\n"
        );
    }
}
