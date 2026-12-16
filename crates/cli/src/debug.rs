// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug boot-visual RUNNER [SECONDS]`: one boot's window capture (moved from scripts/run/boot-visual.sh,
//! migration step 5). Once a second, the desktop window's client area (tools/debug/boot-visual.ps1, via Windows
//! PowerShell) and /dev/beringia-fb (run::fb), while RUNNER (run as root by bash, from this process; it
//! must start the window, as tests/acceptance/display-acceptance.sh does) boots the guest. Output:
//! $BERINGIA_WIN_DIR/boot-visual/<timestamp>/: cap-*.png and frames.tsv (the window), window/ (the window's own dump,
//! BERINGIA_WINDOWS_DUMP), fb/ (the framebuffer), run.log, capture.log, and boot-visual.ps1 and shots.cs as executed.
//! A frame with the pixels of the one before is only its frames.tsv line, "=prev" (the format: crates/shots). The boot UI
//! continuity oracle reads the frames: beringia check boot-ui-check DIR (or DIR/window).
pub mod dyldsym;
pub mod flush_trace;
pub mod peek2bin;
pub mod stress_summary;
pub mod symbolize;
pub mod user_return;
pub mod vail_probe;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// A capture's frames: frames.tsv's lines less the header, and its PNG files.
pub fn frames(dir: &Path) -> String {
    let lines = fs::read_to_string(dir.join("frames.tsv"))
        .map(|t| t.lines().count().saturating_sub(1))
        .unwrap_or(0);
    let pngs = fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
                .count()
        })
        .unwrap_or(0);
    format!("{lines} ({pngs} files)")
}

fn out_file(p: &Path) -> Stdio {
    fs::File::create(p).map(Stdio::from).unwrap_or_else(|_| Stdio::null())
}

pub fn boot_visual(env: &beringia_core::Env, runner: &str, seconds: u64) -> Result<ExitCode, String> {
    let root = env.root().to_path_buf();
    let win = env.get("BERINGIA_WIN_DIR").unwrap_or("");
    if win.is_empty() {
        return Err("BERINGIA_WIN_DIR is empty (scripts/lib/env.sh)".into());
    }
    let ts = Command::new("date")
        .arg("+%Y%m%d-%H%M%S")
        .output()
        .map_err(|e| e.to_string())?;
    let out = Path::new(win)
        .join("boot-visual")
        .join(String::from_utf8_lossy(&ts.stdout).trim());
    fs::create_dir_all(out.join("window")).map_err(|e| format!("{}: {e}", out.display()))?;
    // the window's own dump: the desktop's start passes these to it (WSLENV, the directory as a Windows path);
    // 4 frames a second pin the display-surface handoff
    std::env::set_var("BERINGIA_WINDOWS_DUMP", out.join("window"));
    if std::env::var_os("BERINGIA_WINDOWS_DUMP_MS").is_none() {
        std::env::set_var("BERINGIA_WINDOWS_DUMP_MS", "250");
    }
    let wslpath = |p: &Path| {
        Command::new("wslpath")
            .arg("-w")
            .arg(p)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .map_err(|e| format!("wslpath: {e}"))
    };
    let win_out = wslpath(&out)?;
    for f in ["boot-visual.ps1", "shots.cs"] {
        fs::copy(root.join("tools/debug").join(f), out.join(f)).map_err(|e| format!("tools/debug/{f}: {e}"))?;
    }
    let win_ps1 = wslpath(&out.join("boot-visual.ps1"))?;
    let mut capture = Command::new("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &win_ps1,
            "-OutDir",
            &win_out,
        ])
        .args(["-Seconds", &seconds.to_string(), "-IntervalMs", "1000"])
        .stdout(out_file(&out.join("capture.log")))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("powershell.exe: {e}"))?;
    // the framebuffer, once its device is there (up to 5 minutes)
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fb_thread = {
        let (ended, out) = (ended.clone(), out.clone());
        std::thread::spawn(move || {
            use std::os::unix::fs::FileTypeExt;
            let dev = Path::new("/dev/beringia-fb");
            let is_dev = || fs::metadata(dev).is_ok_and(|m| m.file_type().is_char_device());
            for _ in 0..600 {
                if is_dev() || ended.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            if !is_dev() {
                let _ = fs::write(out.join("fbshot.log"), "no /dev/beringia-fb\n");
                return;
            }
            let sys = crate::run::sys::Sys::from_env();
            let t0 = std::time::Instant::now();
            let mut log = fs::File::create(out.join("fbshot.log")).ok();
            crate::run::fb::every(
                &sys,
                0,
                &out.join("fb"),
                Duration::from_secs(1),
                &|| ended.load(std::sync::atomic::Ordering::SeqCst) || t0.elapsed().as_secs() >= seconds,
                &mut |line| {
                    if let Some(f) = log.as_mut() {
                        let _ = writeln!(f, "{}", line.unwrap_or_else(|e| e));
                    }
                },
            );
        })
    };
    println!("==> capture {} (window 1 s, fb 1 s), runner {runner}", out.display());
    let rc = Command::new("bash")
        .arg(runner)
        .stdout(out_file(&out.join("run.log")))
        .stderr(
            fs::OpenOptions::new()
                .append(true)
                .open(out.join("run.log"))
                .map(Stdio::from)
                .unwrap_or(Stdio::null()),
        )
        .status()
        .map(|s| s.code().unwrap_or(1))
        .unwrap_or(127);
    let _ = capture.wait();
    ended.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = fb_thread.join();
    println!("run rc={rc}; out={}", out.display());
    println!(
        "frames: window {}, window dump {}, fb {}",
        frames(&out),
        frames(&out.join("window")),
        frames(&out.join("fb"))
    );
    Ok(ExitCode::from(rc.clamp(0, 255) as u8))
}

/// Set by SIGTERM or SIGINT while `beringia debug fbshot --every` runs: the series ends after the screenshot in hand
/// (timeout(1) ends it so, and a screenshot cut short would leave a file without its line).
static ENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn end_series(_: libc::c_int) {
    ENDED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// `beringia debug fbshot`: the framebuffer as OUT.png, one more screenshot in a series, or a series every SECONDS.
/// `asked` is --instance; BERINGIA_INSTANCE must be a number when it is set at all.
pub fn fbshot(
    sys: &crate::run::sys::Sys,
    asked: Option<u32>,
    series: bool,
    every: Option<f64>,
    out: &[String],
) -> Result<ExitCode, String> {
    use crate::run::fb;
    let env = std::env::var("BERINGIA_INSTANCE").unwrap_or_default();
    if !env.is_empty() && !env.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("not an instance number: {env}"));
    }
    let instance = asked.unwrap_or_else(|| env.parse().unwrap_or(0));
    let usage = |m: &str| {
        eprintln!("beringia debug fbshot: {m}");
        Ok(ExitCode::from(2))
    };
    // --every 0 is no series: one screenshot, as the script's truth test had it
    let every = every.filter(|&s| s != 0.0);
    if series || every.is_some() {
        if (series && every.is_some()) || if series { out.len() != 2 } else { out.len() > 1 } {
            return usage("--series DIR NAME, or --every SECONDS [DIR]");
        }
        let dir = Path::new(out.first().map_or(".", String::as_str));
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // a series on another clock, or one whose last line is cut short, is refused before any screenshot
        beringia_shots::Shots::resume(dir, "epoch_ms").map_err(|e| e.to_string())?;
        if series {
            let shot = fb::series_shot(sys, instance, dir, &out[1])?;
            println!("{}", fb::said(dir, &out[1], &shot));
            return Ok(ExitCode::SUCCESS);
        }
        let secs = every.unwrap();
        if !secs.is_finite() || secs < 0.0 {
            return usage("--every SECONDS: not below 0");
        }
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            libc::signal(libc::SIGTERM, end_series as *const () as libc::sighandler_t);
            libc::signal(libc::SIGINT, end_series as *const () as libc::sighandler_t);
        }
        let mut say = |line: Result<String, String>| match line {
            Ok(l) => println!("{l}"),
            Err(e) => eprintln!("{e}"),
        };
        let ended = || ENDED.load(std::sync::atomic::Ordering::SeqCst);
        fb::every(sys, instance, dir, Duration::from_secs_f64(secs), &ended, &mut say);
        return Ok(ExitCode::SUCCESS);
    }
    let path = match out {
        [] => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            fb::stamp(now.as_secs() as i64)
        }
        [p] => p.clone(),
        _ => return usage("one PNG file"),
    };
    let (w, h) = fb::png_shot(sys, instance, Path::new(&path))?;
    println!("{path} {w}x{h}");
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_count_the_lines_less_the_header_and_the_pngs() {
        let d = std::env::temp_dir().join(format!("beringia-frames-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        assert_eq!(frames(&d), "0 (0 files)");
        fs::write(d.join("frames.tsv"), "t\tfile\n1\ta.png\n2\t=prev\n").unwrap();
        fs::write(d.join("a.png"), "").unwrap();
        fs::write(d.join("x.txt"), "").unwrap();
        assert_eq!(frames(&d), "2 (1 files)");
        let _ = fs::remove_dir_all(&d);
    }
}
