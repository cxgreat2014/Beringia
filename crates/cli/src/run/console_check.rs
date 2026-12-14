// SPDX-License-Identifier: GPL-2.0-only
//! `beringia console-check RUN_DIR RUN_ID [LOG_PREFIX]`: whether a run directory's console copies hold only the run's
//! own bytes. One key=value line for meta.txt: "console_check=ok", or "console_check=FAIL <reasons>" (exit 1).
//!
//! The watchdog copies only the run's part of the host-side console log, which holds every VM start since its last
//! rotation (gigabytes): its copies (console.log, console-<time>.log, console-tail.log, console-before.log) are each
//! at most its cap (BERINGIA_CONSOLE_CAP_MB, 64 MB as the watchdog's -ConsoleCapMB) and a few note lines;
//! console-run.log is experiment's own cut and starts at this run's marker. A FAIL:
//! - a watchdog copy over the cap (with 64 KB for note lines);
//! - console.log with the begin marker of another run of the same instance ("LOG_PREFIX run ID begins", boot)
//!   before this run's own, or anywhere when it has none: runs of one instance never overlap, so such a marker is
//!   another run's history (another instance's runs may overlap this one and are not counted).
use std::fs;
use std::path::Path;

/// Whether `rest` (what follows "PREFIX run ") is a run id and " begins": YYYYMMDD-HHMMSS, maybe -iN.
fn run_id_begins(rest: &str) -> Option<&str> {
    let id = rest.split(' ').next()?;
    let b = id.as_bytes();
    let ok = b.len() >= 15
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'-'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && (b.len() == 15 || (b[15..].starts_with(b"-i") && b.len() > 17 && b[17..].iter().all(u8::is_ascii_digit)));
    (ok && rest[id.len()..].starts_with(" begins")).then_some(id)
}

/// The check's verdict: Ok, or the reasons.
pub fn check(run_dir: &Path, run_id: &str, prefix: &str, cap_mb: u64) -> Result<(), Vec<String>> {
    let cap = cap_mb * 1024 * 1024 + 65536;
    let mut fails = Vec::new();
    let mut names: Vec<_> = fs::read_dir(run_dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for n in names
        .iter()
        .filter(|n| n.starts_with("console") && n.ends_with(".log") && *n != "console-run.log")
    {
        let Ok(m) = fs::metadata(run_dir.join(n)) else { continue };
        if m.is_file() && m.len() > cap {
            fails.push(format!("{n} is {} bytes, over the cap of {cap_mb} MB", m.len()));
        }
    }
    if let Ok(bytes) = fs::read(run_dir.join("console.log")) {
        let text = String::from_utf8_lossy(&bytes);
        let p = format!("{prefix} run ");
        let me = format!("{prefix} run {run_id} begins");
        let (mut others, mut first) = (0, None);
        for l in text.lines() {
            if l.contains(&me) {
                break;
            }
            let Some(i) = l.find(&p) else { continue };
            if let Some(id) = run_id_begins(&l[i + p.len()..]) {
                others += 1;
                first.get_or_insert_with(|| id.to_string());
            }
        }
        if others > 0 {
            fails.push(format!(
                "console.log has the begin marker of {others} other run(s) of this instance before this run's (the \
                 first: {})",
                first.unwrap_or_else(|| "-".into())
            ));
        }
    }
    if fails.is_empty() {
        Ok(())
    } else {
        Err(fails)
    }
}

/// The line for meta.txt, and the exit status.
pub fn run(run_dir: &Path, run_id: &str, prefix: &str) -> (String, u8) {
    let cap: u64 = std::env::var("BERINGIA_CONSOLE_CAP_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64);
    match check(run_dir, run_id, prefix, cap) {
        Ok(()) => ("console_check=ok".into(), 0),
        Err(f) => (format!("console_check=FAIL {}", f.join("; ")), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-console-check-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn console_check_fails_on_another_runs_marker() {
        let d = dir("marker");
        let id = "20261214-100000";
        fs::write(
            d.join("console.log"),
            format!("beringia: run {id} begins\nberingia: run 20261214-110000 begins\n"),
        )
        .unwrap();
        assert_eq!(
            run(&d, id, "beringia:"),
            ("console_check=ok".into(), 0),
            "after this run's own: its later history"
        );
        fs::write(
            d.join("console.log"),
            format!("x beringia: run 20261213-090000 begins\r\nberingia: run {id} begins\n"),
        )
        .unwrap();
        let (line, rc) = run(&d, id, "beringia:");
        assert_eq!(rc, 1);
        assert_eq!(line, "console_check=FAIL console.log has the begin marker of 1 other run(s) of this instance before this run's (the first: 20261213-090000)");
        fs::write(
            d.join("console.log"),
            "beringia1: run 20261213-090000-i1 begins\nberingia: run notanid begins\n",
        )
        .unwrap();
        assert_eq!(run(&d, id, "beringia:").1, 0, "the other instance's, and no id");
        fs::write(d.join("console.log"), "beringia1: run 20261213-090000-i1 begins\n").unwrap();
        assert_eq!(
            run(&d, &format!("{id}-i1"), "beringia1:").1,
            1,
            "no own marker: anywhere"
        );
    }

    #[test]
    fn a_copy_over_the_cap() {
        let d = dir("cap");
        fs::write(d.join("console-tail.log"), vec![b'x'; 2 * 1024 * 1024 + 65537]).unwrap();
        fs::write(d.join("console-run.log"), vec![b'x'; 3 * 1024 * 1024]).unwrap();
        let r = check(&d, "20261214-100000", "beringia:", 2).unwrap_err();
        assert_eq!(
            r,
            vec![format!(
                "console-tail.log is {} bytes, over the cap of 2 MB",
                2 * 1024 * 1024 + 65537
            )]
        );
    }
}
