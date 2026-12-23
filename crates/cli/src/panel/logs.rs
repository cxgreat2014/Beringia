// SPDX-License-Identifier: GPL-2.0-only
//! `beringia logs --json (--last | --follow RUN_ID) [-n N]`: the lines of a run's logs the control panel's log
//! card shows, one JSON line each, {"run_id": …, "line": …}: macOS's own lines without the host's prefix
//! ("[time] beringia: xnuN: "), the host's bookkeeping (timer fires, forwarded interrupts) and other kernel messages left
//! out.
//!
//! Sources (automatic fallback so release users without watchdog `console.log` still get full logs):
//! - `--last`: prefers `console.log`, falling back to `dmesg.txt` (filtered via `clean`), then `phases.log` and
//!   `macos-logs/system.log`.
//! - `--follow <RUN_ID>`: follows `console.log` when present; otherwise streams live kernel logs (`dmesg --follow`)
//!   filtered via `clean`, seeded with any existing `dmesg.txt` / `phases.log` lines.
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
    let after_ts = &rest[close + 1..];
    // Support both legacy (` beringia: xnu<N>: `) and ADR 0019 multi-instance (` beringia<N>: xnu: `) prefixes.
    let rest = if let Some(r) = after_ts.strip_prefix(" beringia: xnu") {
        let digits = r.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        r[digits..].strip_prefix(": ")?
    } else {
        let r = after_ts.strip_prefix(" beringia")?;
        let digits = r.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        r[digits..].strip_prefix(": xnu: ")?
    }
    .trim_end_matches(['\r', '\n']);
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
    b.len() >= 15 && b[..8].iter().all(u8::is_ascii_digit) && b[8] == b'-' && b[9..15].iter().all(u8::is_ascii_digit)
}

fn has_any_log(dir: &Path) -> bool {
    dir.join("console.log").is_file()
        || dir.join("dmesg.txt").is_file()
        || dir.join("phases.log").is_file()
        || dir.join("macos-logs/system.log").is_file()
}

/// Read historical log lines from a run directory, preferring `console.log` -> `dmesg.txt` -> `phases.log` ->
/// `macos-logs/system.log`.
fn read_run_lines(dir: &Path) -> Result<(Vec<String>, Option<PathBuf>), String> {
    for (rel, filtered) in [
        ("console.log", true),
        ("dmesg.txt", true),
        ("phases.log", false),
        ("macos-logs/system.log", false),
    ] {
        let p = dir.join(rel);
        if !p.is_file() {
            continue;
        }
        let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<String> = if filtered {
            text.split_inclusive('\n').filter_map(clean).collect()
        } else {
            text.lines()
                .map(|l| l.trim_end_matches(['\r', '\n']).to_string())
                .filter(|l| !l.trim().is_empty())
                .collect()
        };
        if !lines.is_empty() || rel == "console.log" {
            return Ok((lines, Some(p)));
        }
    }
    Ok((Vec::new(), None))
}

fn follow_dmesg(base: &Path, run: &str, n: usize, out: &mut dyn Write) -> Result<i32, String> {
    // Seed initial tail from current `dmesg` snapshot (capped to last `n` cleaned lines) if n > 0
    if n > 0 {
        if let Ok(snap) = Command::new("dmesg")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .or_else(|_| {
                Command::new("sudo")
                    .args(["-n", "dmesg"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
            })
        {
            if snap.status.success() {
                let text = String::from_utf8_lossy(&snap.stdout);
                let lines: Vec<String> = text.split_inclusive('\n').filter_map(clean).collect();
                for l in &lines[lines.len().saturating_sub(n)..] {
                    if !emit(out, run, l) {
                        return Ok(0);
                    }
                }
            }
        }
    }
    let spawn_new = |sudo: bool| -> std::io::Result<std::process::Child> {
        if sudo {
            Command::new("sudo")
                .args(["-n", "dmesg", "--follow-new"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        } else {
            Command::new("dmesg")
                .arg("--follow-new")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        }
    };
    let mut child = spawn_new(false)
        .or_else(|_| spawn_new(true))
        .map_err(|e| format!("dmesg --follow-new: {e}"))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return Ok(0);
    };
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if !base.join(run).is_dir() {
            break;
        }
        if let Some(l) = clean(&line) {
            if !emit(out, run, &l) {
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(0)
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
                .filter(|r| is_run_id(r) && has_any_log(&base.join(r)))
                .collect();
            runs.sort();
            match runs.pop() {
                Some(r) => r,
                None => return Ok(0),
            }
        }
    };
    let run_dir = base.join(&run);
    let console_path = run_dir.join("console.log");
    if follow.is_some() && !console_path.is_file() {
        return follow_dmesg(base, &run, n, out);
    }
    if follow.is_none() {
        let (lines, _) = read_run_lines(&run_dir)?;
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
        return Ok(0);
    }
    let mut f = std::fs::File::open(&console_path).map_err(|e| format!("{}: {e}", console_path.display()))?;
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
    // what came after the last whole line is read again with the rest
    let mut pos = complete as u64;
    let mut pending = Vec::new();
    while run_dir.is_dir() {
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
        let _ = std::fs::remove_dir_all(&d);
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

    #[test]
    fn last_falls_back_to_dmesg_txt_and_phases_log_for_release_users() {
        let d = std::env::temp_dir().join(format!("beringia-logs-fb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("20261222-100000")).unwrap();
        std::fs::write(d.join("20261222-100000").join("dmesg.txt"), CONSOLE).unwrap();
        let mut out = Vec::new();
        assert_eq!(run(&d, None, 1, &mut out).unwrap(), 0);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"run_id\": \"20261222-100000\", \"line\": \"panic(cpu 0 caller 0xffffff8020bc195c): IONVRAMCHRPHandler creation failed\"}\n"
        );
        // Newer run with only phases.log
        std::fs::create_dir_all(d.join("20261222-110000")).unwrap();
        std::fs::write(
            d.join("20261222-110000").join("phases.log"),
            "BERINGIA_PHASE desktop done 28.4\n",
        )
        .unwrap();
        let mut out2 = Vec::new();
        assert_eq!(run(&d, None, 5, &mut out2).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(
            String::from_utf8(out2).unwrap(),
            "{\"run_id\": \"20261222-110000\", \"line\": \"BERINGIA_PHASE desktop done 28.4\"}\n"
        );
    }

    #[test]
    fn clean_accepts_adr0019_beringia_n_xnu_prefix() {
        assert_eq!(
            clean("[150547.406375] beringia0: xnu: Beringia loader, ABI 6, instance 0\n"),
            Some("Beringia loader, ABI 6, instance 0".into())
        );
        assert_eq!(
            clean("[150547.610430] beringia0: xnu: forwarded 100 irqs (vec 251)\n"),
            None
        );
        assert_eq!(clean("[150547.623543] misc dxg: dxgk: Ioctl failed: -2\n"), None);
    }
}
