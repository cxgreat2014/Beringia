// SPDX-License-Identifier: GPL-2.0-only
//! beringiad.exe: the watchdog of armed runs (beringia_winhost::watchdog), started at logon by the scheduled task
//! `beringia.exe watchdog install` registers. A program of the Windows subsystem: no console, no window; it logs to
//! <state>\beringia-watchdog.log (state changes and incidents only). One runs at a time for a state directory
//! (Local\BeringiaWatchdog-<the directory's hash>): another state directory's (a test's) is another watchdog.
//! Testing: --dry-run (never shuts WSL down), --once (a single poll), --probe-command 'sleep 60' (a hang).
#![cfg_attr(windows, windows_subsystem = "windows")]
use std::path::PathBuf;
use std::time::Duration;

use beringia_winhost::host::{Host, RealHost};
use beringia_winhost::sys::NamedMutex;
use beringia_winhost::watchdog::{Options, Watchdog};
use beringia_winhost::wslconfig;
use clap::Parser;

#[derive(Parser)]
#[command(
    name = "beringiad",
    version,
    about = "Watches Beringia's armed runs in WSL and keeps their console log"
)]
struct Args {
    /// Where the armed markers are (run\armed, runN\armed) [default: %USERPROFILE%\xnu-work]
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// The WSL console log [default: .wslconfig's wsl2.debugConsoleLogFile]
    #[arg(long)]
    console_log: Option<PathBuf>,
    /// The distribution of a marker that names none
    #[arg(long, default_value = "Ubuntu-24.04")]
    distro: String,
    #[arg(long, default_value_t = 10)]
    poll_seconds: u64,
    #[arg(long, default_value_t = 20)]
    probe_timeout: u64,
    /// Probes without an answer in a row before a hang is declared
    #[arg(long, default_value_t = 3)]
    strikes: u32,
    #[arg(long, default_value_t = 10)]
    heartbeat_minutes: u64,
    /// What the probe runs in the distribution
    #[arg(long, default_value = "true")]
    probe_command: String,
    /// A run's console copies are at most this large
    #[arg(long, default_value_t = 64)]
    console_cap_mb: i64,
    /// [default: <state>\beringia-watchdog.log]
    #[arg(long)]
    log_file: Option<PathBuf>,
    /// Never shuts WSL down, never runs a stop script
    #[arg(long)]
    dry_run: bool,
    /// One poll, then exit
    #[arg(long)]
    once: bool,
    #[arg(long, default_value = "wsl.exe", hide = true)]
    wsl_exe: PathBuf,
}

fn main() {
    let a = Args::parse();
    let state_dir = a.state_dir.unwrap_or_else(wslconfig::state_dir);
    let console_log = a.console_log.or_else(wslconfig::console_log);
    let log_file = a.log_file.unwrap_or_else(|| state_dir.join("beringia-watchdog.log"));
    let _ = std::fs::create_dir_all(&state_dir);
    let mut wd = Watchdog::new(
        Options {
            state_dir: state_dir.clone(),
            console_log: console_log.clone(),
            distro: a.distro,
            probe_timeout: a.probe_timeout,
            strike_limit: a.strikes,
            heartbeat_minutes: a.heartbeat_minutes,
            probe_command: a.probe_command,
            console_cap: a.console_cap_mb << 20,
            dry_run: a.dry_run,
        },
        log_file,
    );
    let mut one = NamedMutex::new(&mutex_name(&state_dir)).ok();
    if let Some(m) = one.as_mut() {
        if !m.try_lock() {
            wd.log.line("another beringiad runs: this one ends");
            return;
        }
    }
    let shown = console_log
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "none".into());
    wd.log.line(&format!(
        "watchdog v4 (beringiad {}) started: state {}, console log {shown}, poll {}s, probe timeout {}s x {} strikes, \
         console copies up to {} MB, dryRun={}",
        env!("CARGO_PKG_VERSION"),
        state_dir.display(),
        a.poll_seconds,
        a.probe_timeout,
        a.strikes,
        a.console_cap_mb,
        if a.dry_run { "True" } else { "False" }
    ));
    match &console_log {
        None => wd
            .log
            .line("note: .wslconfig names no wsl2.debugConsoleLogFile: no console log to keep for a crash"),
        Some(p) if !p.exists() => wd.log.line(&format!(
            "note: {} does not exist (yet); set wsl2.debugConsoleLogFile in .wslconfig to keep crash consoles",
            p.display()
        )),
        _ => {}
    }
    let mut host = RealHost::new(a.wsl_exe, vec!["vmmemWSL".into(), "vmmem".into()]);
    loop {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wd.poll(&mut host)));
        if let Err(e) = r {
            let what = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            wd.log.line(&format!("error: {what}"));
        }
        if a.once {
            break;
        }
        host.sleep(Duration::from_secs(a.poll_seconds));
    }
}

/// The lock of the watchdog of `state_dir`: one per directory, the path's case not counting (Windows paths).
fn mutex_name(state_dir: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(state_dir.display().to_string().to_lowercase().as_bytes());
    let hex: String = h[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("BeringiaWatchdog-{hex}")
}
