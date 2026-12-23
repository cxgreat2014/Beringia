// SPDX-License-Identifier: GPL-2.0-only
//! `beringia stop --run [--unload]`: end a hosted XNU instance as root (ADR 0019): save dmesg into the run directory,
//! ask instance `N` to shut down via `/dev/beringia-ctl`, destroy instance `N` (releasing its CPUs, RAM, and
//! `/dev/beringia/<N>/*` back to the resident host pool), restore host settings if no other instance remains, and
//! disarm the watchdog. With `--unload`, also unloads `beringia_xnu.ko` and `beringia_host.ko` when no other instances
//! are active.
use std::fs;
use std::thread::sleep;
use std::time::Duration;

use beringia_core::Env;

use super::common::{num, var};
use super::ctl;
use super::lock::{wait_secs, Flock};
use super::sys::Sys;
use super::{host_settings, machine};

/// How XNU ended, as stop reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// a panic in this run's kernel log: no orderly shutdown
    Panicked,
    /// it had halted before the request: the run ended itself
    Before,
    /// it shut down and halted on the request: launchd's path, or the kernel's
    ShutDown(&'static str),
    /// it did not halt in time: destroyed as it was
    NotInTime,
}

impl Ended {
    /// The line stop prints (to stderr for NotInTime).
    pub fn line(&self) -> &'static str {
        match self {
            Ended::Panicked => "XNU panicked: no orderly shutdown (XNU PANIC in this run's kernel log)",
            Ended::Before => "XNU had halted before the shutdown request: the run ended itself",
            Ended::ShutDown("launchd's path") => "XNU shut down and halted (launchd's path)",
            Ended::ShutDown(_) => "XNU shut down and halted (the kernel's path)",
            Ended::NotInTime => "XNU did not halt in time: destroying it as it is",
        }
    }
}

/// "Shut down and halted" is said only of a halt that followed the request without a panic: a panic also leaves the
/// instance's state "halted", and a run that had halted before the request did not shut down on it.
pub fn ended(panicked: bool, path: Option<&'static str>) -> Ended {
    match (panicked, path) {
        (true, _) => Ended::Panicked,
        (false, Some("before")) => Ended::Before,
        (false, Some(p)) => Ended::ShutDown(p),
        (false, None) => Ended::NotInTime,
    }
}

/// A shutdown that did not halt in time: request XNU's thread dump into `stall-threads.txt` before escalation.
fn stall_threads(sys: &Sys, bi: u32, run_dir: &str, waited: u64, dmesg: &dyn Fn() -> String) {
    if ctl::dump(sys, bi, "1").is_err() {
        return;
    }
    let mut text = None;
    for _ in 0..15 {
        sleep(Duration::from_secs(1));
        text = machine::last_dump(&dmesg());
        if text.is_some() {
            break;
        }
    }
    if run_dir.is_empty() || !sys.path(run_dir).is_dir() {
        return;
    }
    let f = format!("{run_dir}/stall-threads.txt");
    let text = text.unwrap_or_else(|| "no whole thread dump in the kernel log within 15 s\n".into());
    if fs::write(sys.path(&f), text).is_ok() {
        eprintln!("XNU did not halt in {waited} s: its threads are in {f}");
    }
}

pub fn stop(env: &Env, sys: &Sys, unload: bool) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let state = var(env, "BERINGIA_STATE");
    let bi: u32 = num(env, "bi", 0);
    let _ = fs::create_dir_all(sys.path(state));
    let _lock = Flock::take(&sys.path(format!("{state}/run.lock")), wait_secs())
        .map_err(|e| format!("{state}/run.lock: {e}"))?
        .ok_or_else(|| format!("another boot or stop holds {state}/run.lock"))?;
    let was_active = machine::active(sys, bi);
    let win_run = var(env, "BERINGIA_WIN_RUN");
    let arm = if win_run.is_empty() {
        String::new()
    } else {
        format!("{win_run}/armed")
    };
    let mut run_dir = String::new();
    if !arm.is_empty() {
        if let Ok(t) = sys.read(&arm) {
            run_dir = t
                .lines()
                .find_map(|l| l.strip_prefix("run_dir_wsl="))
                .unwrap_or("")
                .to_string();
        }
    }
    if run_dir.is_empty() && !win_run.is_empty() && was_active {
        if let Some(l) = sys.value(format!("{win_run}/last")) {
            run_dir = l;
        }
    }
    let dmesg = || sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
    if !run_dir.is_empty() && sys.path(&run_dir).is_dir() {
        let _ = fs::write(sys.path(format!("{run_dir}/dmesg-stop.txt")), dmesg() + "\n");
    }

    // Orderly shutdown first via BERINGIA_CTL_SHUTDOWN, then escalate, then BERINGIA_CTL_DESTROY.
    let halted = || machine::halted(sys, bi);
    let wait_halted = |secs: u64| {
        let mut i = 0;
        while i < secs {
            if halted() {
                return true;
            }
            sleep(Duration::from_secs(2));
            i += 2;
        }
        halted()
    };
    let wait1 = num::<u64>(env, "BERINGIA_SHUTDOWN_WAIT", 60).min(120);
    let wait2 = num::<u64>(env, "BERINGIA_ESTOP_WAIT", 30).min(60);
    if was_active && var(env, "BERINGIA_SHUTDOWN") != "0" {
        let path = if halted() {
            Some("before")
        } else {
            if ctl::shutdown(sys, bi, false).is_err() {
                eprintln!("could not ask XNU to shut down; destroying as it is");
            }
            if wait_halted(wait1) {
                Some("launchd's path")
            } else {
                stall_threads(sys, bi, &run_dir, wait1, &dmesg);
                if ctl::shutdown(sys, bi, true).is_ok() && wait_halted(wait2) {
                    Some("the kernel's path")
                } else {
                    None
                }
            }
        };
        let e = ended(machine::panicked(var(env, "BERINGIA_LOG_PREFIX"), &dmesg()), path);
        if e == Ended::NotInTime {
            eprintln!("{}", e.line());
        } else {
            println!("{}", e.line());
        }
    }

    // Restore fail-fast settings before destroying if halted, so an IPI during teardown won't panic WSL.
    let mstate = var(env, "BERINGIA_MACHINE_STATE");
    if halted() {
        host_settings::restore(sys, mstate, bi, false);
    }

    if was_active {
        if let Err(e) = ctl::destroy(sys, bi) {
            eprintln!("warning: destroy instance {bi}: {e}");
        }
    }
    // End any beringia-gpud holding this instance's `/dev/beringia/<bi>/gpu` open.
    sys.quiet("fuser", ["-s", "-k", "-TERM", var(env, "BERINGIA_GPU_DEV")]);

    if machine::active(sys, bi) {
        return Err(format!(
            "instance {bi} is still active - the run stays armed; if destroy keeps failing, \
             restart WSL from Windows (beringia.exe wsl restart --force)"
        ));
    }

    let _ = fs::remove_file(sys.path(format!("{state}/disk")));
    host_settings::restore(sys, mstate, bi, false);

    // Optional explicit module unload when requested and no other instances are running.
    if unload && !machine::others_active(sys, bi) {
        if let Err(e) = ctl::cmd_host_unload(sys) {
            eprintln!("warning: {e}");
        }
    }

    let fs_script = env.root().join("tools/fs/beringia-fs.sh");
    if fs_script.is_file() {
        let _ = sys.quiet(&fs_script.to_string_lossy(), ["down"]);
    }
    let share = env.root().join("tools/net/beringia-share.sh");
    if !sys.quiet(&share.to_string_lossy(), ["down"]) {
        eprintln!("tools/net/beringia-share.sh down failed");
    }
    if !arm.is_empty() && sys.exists(&arm) {
        if !run_dir.is_empty() && sys.path(&run_dir).is_dir() {
            let _ = fs::rename(sys.path(&arm), sys.path(format!("{run_dir}/armed.stopped")));
        } else {
            let _ = fs::remove_file(sys.path(&arm));
        }
        println!(
            "watchdog disarmed{}",
            if run_dir.is_empty() {
                String::new()
            } else {
                format!(" (run directory {run_dir})")
            }
        );
    }
    if !win_run.is_empty() {
        let _ = fs::remove_file(sys.path(format!("{win_run}/last")));
    }
    let wl = var(env, "BERINGIA_WIN_LOCK");
    if !wl.is_empty() && sys.path(wl).is_dir() {
        let owner = sys
            .read(format!("{wl}/owner"))
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("distro=")).map(str::to_string))
            .unwrap_or_default();
        let me = machine::wsl_distro(sys);
        if was_active || (!owner.is_empty() && owner == me) {
            let _ = fs::remove_dir_all(sys.path(wl));
        } else {
            eprintln!(
                "left {wl}: it belongs to distribution '{}', and no run was active",
                if owner.is_empty() { "?" } else { &owner }
            );
        }
    }
    for l in end_side(&sys.path(state), Duration::from_secs(5)) {
        println!("{l}");
    }
    println!("stopped");
    Ok(())
}

/// The name under which the process that started a display side records itself in side.pids.
pub const OWNER: &str = "owner";

/// When the process started, in clock ticks since the boot (/proc/PID/stat's field 22): with the pid it names one
/// process and no later one, and it does not change when the process execs.
pub fn started(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(19)?.parse().ok()
}

/// The pid a desktop.pid names, when that process is still the one that wrote it: the file holds `PID START` (the
/// start time as [`started`] gives it), and a pid that went to another process is no desktop run. A file with the pid
/// alone (written before 2026-12-17) counts when the pid lives.
pub fn live_pid(text: &str, started: &dyn Fn(u32) -> Option<u64>) -> Option<i32> {
    let mut w = text.split_whitespace();
    let pid: u32 = w.next()?.parse().ok().filter(|p| *p > 0)?;
    let now = started(pid)?;
    match w.next() {
        Some(then) => (then.parse() == Ok(now)).then_some(pid as i32),
        None => Some(pid as i32),
    }
}

/// End what a display side recorded in `state`/side.pids (desktop::display::record) and did not end itself, because
/// the process that started it died: SIGTERM to each process that is still the one recorded, SIGKILL after `grace`.
/// One line per process ended; the file is removed. A line that names no such process is skipped. While the process
/// that started the side lives, nothing is done.
pub fn end_side(state: &std::path::Path, grace: Duration) -> Vec<String> {
    let file = state.join("side.pids");
    let Ok(text) = fs::read_to_string(&file) else {
        return Vec::new();
    };
    let mut live: Vec<(String, u32, u64)> = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (name, pid, start) = (w.next()?, w.next()?.parse().ok()?, w.next()?.parse().ok()?);
            (started(pid) == Some(start)).then(|| (name.to_string(), pid, start))
        })
        .collect();
    if live.iter().any(|(n, _, _)| n == OWNER) {
        return Vec::new();
    }
    let _ = fs::remove_file(&file);
    live.retain(|(n, _, _)| n != OWNER);
    for (_, pid, _) in &live {
        // SAFETY: a signal to a process that is the one the side recorded (same pid and start time)
        unsafe { libc::kill(*pid as i32, libc::SIGTERM) };
    }
    let gone = |pid: u32, start: u64| {
        started(pid) != Some(start)
            || fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|s| super::preflight::process_state(&s) == Some('Z'))
    };
    let t0 = std::time::Instant::now();
    while t0.elapsed() < grace && !live.iter().all(|(_, p, s)| gone(*p, *s)) {
        sleep(Duration::from_millis(50));
    }
    for (_, pid, start) in &live {
        if !gone(*pid, *start) {
            // SAFETY: as above
            unsafe { libc::kill(*pid as i32, libc::SIGKILL) };
        }
    }
    live.iter().map(|(n, p, _)| format!("ended {n} (pid {p})")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::display::record;

    #[test]
    fn a_panic_is_reported_before_any_shutdown_path() {
        assert_eq!(ended(true, Some("launchd's path")), Ended::Panicked);
        assert_eq!(ended(true, Some("before")), Ended::Panicked);
        assert_eq!(ended(true, None), Ended::Panicked);
        assert_eq!(ended(false, Some("launchd's path")), Ended::ShutDown("launchd's path"));
        assert_eq!(ended(false, Some("before")), Ended::Before);
        assert_eq!(ended(false, None), Ended::NotInTime);
    }

    fn sleeper() -> std::process::Child {
        std::process::Command::new("sleep").arg("60").spawn().unwrap()
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-side-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn stop_ends_what_the_side_started() {
        let d = dir("ends");
        let (mut a, mut b) = (sleeper(), sleeper());
        record(&d, "sleep", a.id());
        record(&d, "sleep", b.id());
        let ended = end_side(&d, Duration::from_secs(1));
        assert_eq!(ended.len(), 2, "{ended:?}");
        assert!(ended[0].starts_with("ended sleep (pid "), "{ended:?}");
        assert!(a.wait().is_ok_and(|s| !s.success()));
        assert!(b.wait().is_ok_and(|s| !s.success()));
        assert!(!d.join("side.pids").exists());
    }

    #[test]
    fn a_recycled_pid_is_left_alone() {
        let d = dir("recycled");
        let mut a = sleeper();
        fs::write(d.join("side.pids"), format!("beringia-gpud {} 1\n", a.id())).unwrap();
        assert!(end_side(&d, Duration::from_millis(200)).is_empty());
        assert!(a.try_wait().unwrap().is_none(), "the process was signalled");
        let _ = a.kill();
        let _ = a.wait();
    }

    #[test]
    fn a_bad_file_is_no_error() {
        let d = dir("bad");
        fs::write(
            d.join("side.pids"),
            "x\n\nberingia-gpud notanumber 5\nberingia-gpud 12\n",
        )
        .unwrap();
        assert!(end_side(&d, Duration::from_millis(100)).is_empty());
        assert!(!d.join("side.pids").exists());
        assert!(end_side(&d, Duration::from_millis(100)).is_empty());
    }

    #[test]
    fn each_instance_has_its_own_file() {
        let (d0, d1) = (dir("inst0"), dir("inst1"));
        let (mut a, mut b) = (sleeper(), sleeper());
        record(&d0, "sleep", a.id());
        record(&d1, "sleep", b.id());
        assert_eq!(end_side(&d0, Duration::from_secs(1)).len(), 1);
        let _ = a.wait();
        assert!(b.try_wait().unwrap().is_none());
        assert!(d1.join("side.pids").exists());
        assert_eq!(end_side(&d1, Duration::from_secs(1)).len(), 1);
        let _ = b.wait();
    }

    #[test]
    fn a_live_owner_ends_its_own_side() {
        let d = dir("owner");
        let mut a = sleeper();
        crate::desktop::display::record_owner(&d);
        record(&d, "sleep", a.id());
        assert!(end_side(&d, Duration::from_millis(200)).is_empty());
        assert!(a.try_wait().unwrap().is_none(), "the process was signalled");
        assert!(d.join("side.pids").exists());
        let _ = a.kill();
        let _ = a.wait();
    }

    #[test]
    fn a_stale_desktop_pid_is_no_desktop() {
        let started = |p: u32| (p == 4242).then_some(77u64);
        assert_eq!(live_pid("4242 77\n", &started), Some(4242));
        assert_eq!(live_pid("4242 78\n", &started), None);
        assert_eq!(live_pid("4243 77\n", &started), None);
        assert_eq!(live_pid("4242\n", &started), Some(4242));
        assert_eq!(live_pid("4243\n", &started), None);
        assert_eq!(live_pid("", &started), None);
        assert_eq!(live_pid("0 77", &started), None);
        assert_eq!(live_pid("-1", &started), None);
        assert_eq!(live_pid("x y", &started), None);
    }

    #[test]
    fn the_next_owner_ends_what_a_dead_one_left() {
        let d = dir("next-owner");
        let mut a = sleeper();
        fs::write(
            d.join("side.pids"),
            format!("owner 4194000 1\nsleep {} {}\n", a.id(), started(a.id()).unwrap()),
        )
        .unwrap();
        crate::desktop::display::record_owner(&d);
        assert!(a.wait().is_ok_and(|s| !s.success()), "the leftover was not ended");
        let now = fs::read_to_string(d.join("side.pids")).unwrap();
        assert_eq!(now.lines().count(), 1, "{now}");
        assert!(now.starts_with(&format!("owner {} ", std::process::id())), "{now}");
    }
}
