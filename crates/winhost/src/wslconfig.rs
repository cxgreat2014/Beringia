// SPDX-License-Identifier: GPL-2.0-only
//! Where things are on this Windows machine: the state directory the watchdog and the restart share, and the console
//! log, which is .wslconfig's [wsl2] debugConsoleLogFile (WSL writes no console log without it; the restart and the
//! watchdog then have none to rotate or copy).
use std::path::{Path, PathBuf};

/// %USERPROFILE%\xnu-work: the armed markers (run\armed, runN\armed), the logs, the installed programs.
pub fn state_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    home.join("xnu-work")
}

/// The console log .wslconfig names, from its text.
pub fn console_log_in(text: &str) -> Option<PathBuf> {
    let mut in_wsl2 = false;
    for line in text.lines() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.starts_with('#') || l.starts_with(';') || l.is_empty() {
            continue;
        }
        if l.starts_with('[') {
            in_wsl2 = l
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .eq_ignore_ascii_case("wsl2");
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        if in_wsl2 && k.trim().eq_ignore_ascii_case("debugConsoleLogFile") {
            // WSL's parser takes \\ for one backslash; a value may be quoted
            let v = v.trim().trim_matches('"').replace("\\\\", "\\");
            if !v.is_empty() {
                return Some(PathBuf::from(v));
            }
        }
    }
    None
}

/// The console log of this user's .wslconfig, if it names one.
pub fn console_log() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
    console_log_in(&std::fs::read_to_string(Path::new(&home).join(".wslconfig")).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_console_log_is_wsl2s_debug_console_log_file() {
        let t = "[wsl2]\nmemory=16GB\ndebugConsole=true\ndebugConsoleLogFile=C:\\\\Users\\\\u\\\\xnu-work\\\\logs\\\\wsl-console.log\n\n[experimental]\nx=1\n";
        assert_eq!(
            console_log_in(t),
            Some(PathBuf::from(r"C:\Users\u\xnu-work\logs\wsl-console.log"))
        );
        assert_eq!(
            console_log_in("[wsl2]\ndebugconsolelogfile = \"D:\\log.txt\"\n"),
            Some(PathBuf::from(r"D:\log.txt"))
        );
        assert_eq!(console_log_in("[experimental]\ndebugConsoleLogFile=C:\\x\n"), None);
        assert_eq!(console_log_in("[wsl2]\n# debugConsoleLogFile=C:\\x\n"), None);
    }
}
