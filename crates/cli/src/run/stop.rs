// SPDX-License-Identifier: GPL-2.0-only
//! `beringia stop --run`: end a hosted XNU run as root: save dmesg into the run directory, ask XNU to shut down, unload
//! the modules, put back the host settings boot changed, and disarm the watchdog (which also runs this when an armed
//! period expires). BERINGIA_INSTANCE=N ends instance N's run; the other instance's goes on. Moved from
//! scripts/run/stop.sh (migration step 5).
//!
//! XNU is first asked to shut down orderly (module parameter shutdown; BERINGIA_SHUTDOWN=0 skips that, and
//! BERINGIA_SHUTDOWN_WAIT / BERINGIA_ESTOP_WAIT set the two waits, 60 s and 30 s). Once rmmod has asked a hosted CPU
//! to stop, its next host call ends its run; one that stays in XNU without a host call for recall_secs is sent NMIs.
//! If that fails, rmmod waits for its CPU thread forever: restart WSL from Windows (docs/debugging/wsl.md).
use std::fs;
use std::thread::sleep;
use std::time::Duration;

use beringia_core::Env;

use super::common::{num, var};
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
    /// it did not halt in time: unloaded as it was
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
            Ended::NotInTime => "XNU did not halt in time: unloading it as it is",
        }
    }
}

/// "Shut down and halted" is said only of a halt that followed the request without a panic: a panic also leaves the
/// loader's state "halted", and a run that had halted before the request did not shut down on it (run
/// 20261207-124923 panicked at boot and was reported halted by launchd's path).
pub fn ended(panicked: bool, path: Option<&'static str>) -> Ended {
    match (panicked, path) {
        (true, _) => Ended::Panicked,
        (false, Some("before")) => Ended::Before,
        (false, Some(p)) => Ended::ShutDown(p),
        (false, None) => Ended::NotInTime,
    }
}

/// A shutdown that did not halt in time: XNU's threads (the hosted thread dump; with several CPUs a thread call that
/// holds tasks_threads_lock) into the run's stall-threads.txt before the escalation, so that what it waits for is
/// known (docs/current-issues.md: the shutdown that stalls in IOFramebuffer's paging-off handling).
fn stall_threads(sys: &Sys, dump: &str, run_dir: &str, waited: u64, dmesg: &dyn Fn() -> String) {
    if fs::write(sys.path(dump), "1\n").is_err() {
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

pub fn stop(env: &Env, sys: &Sys) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let state = var(env, "BERINGIA_STATE");
    let bi: u32 = num(env, "bi", 0);
    let _ = fs::create_dir_all(sys.path(state));
    // serialized with boot (which holds the lock only while it loads the modules)
    let _lock = Flock::take(&sys.path(format!("{state}/run.lock")), wait_secs())
        .map_err(|e| format!("{state}/run.lock: {e}"))?
        .ok_or_else(|| format!("another boot or stop holds {state}/run.lock"))?;
    let (xnu, host) = (var(env, "BERINGIA_XNU_MOD"), var(env, "BERINGIA_HOST_MOD"));
    let was_loaded = machine::active(sys, bi);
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
    // an expired run is no longer armed but may still be loaded: its directory is in run/last
    if run_dir.is_empty() && !win_run.is_empty() && machine::active(sys, bi) {
        if let Some(l) = sys.value(format!("{win_run}/last")) {
            run_dir = l;
        }
    }
    let dmesg = || sys.text("dmesg", [] as [&str; 0]).unwrap_or_default();
    if !run_dir.is_empty() && sys.path(&run_dir).is_dir() {
        let _ = fs::write(sys.path(format!("{run_dir}/dmesg-stop.txt")), dmesg() + "\n");
    }

    // An orderly end first: XNU shuts itself down (launchd gets SIGTERM, logd flushes, the disks are unmounted), then
    // it halts and the host calls abort. If it does not answer, the kernel's own shutdown path runs; then the VM is
    // freed from outside. The watchdog's stop timeout is 180 s: both waits stay inside it.
    let param = |p: &str| format!("/sys/module/{xnu}/parameters/{p}");
    let halted = || machine::halted(sys, xnu);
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
    let shutdown = sys.path(param("shutdown"));
    if machine::active(sys, bi) && var(env, "BERINGIA_SHUTDOWN") != "0" && writable(&shutdown) {
        let path = if halted() {
            Some("before")
        } else {
            if fs::write(&shutdown, "1\n").is_err() {
                eprintln!("could not ask XNU to shut down (ABI mismatch?); unloading as it is");
            }
            if wait_halted(wait1) {
                Some("launchd's path")
            } else {
                stall_threads(sys, &param("dump"), &run_dir, wait1, &dmesg);
                if fs::write(&shutdown, "escalate\n").is_ok() && wait_halted(wait2) {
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
    // "halted" means XNU made its halt call, not that every hosted CPU has come back. If one has not, rmmod waits for
    // it, and a kernel IPI to its Linux CPU may never complete (run 20261201-061639). With the fail-fast settings on,
    // the RCU stall that follows panics and resets the whole VM: put them back before unloading.
    let mstate = var(env, "BERINGIA_MACHINE_STATE");
    if halted() {
        host_settings::restore(sys, mstate, bi, false);
    }
    sys.quiet("rmmod", [xnu]);
    // beringia-gpud holds beringia_host while it has the instance's /dev/beringia-gpu open, and the loader's unload has
    // sent it a CLOSE for every ring: end it
    sys.quiet("fuser", ["-s", "-k", "-TERM", var(env, "BERINGIA_GPU_DEV")]);
    // a program that still has /dev/beringia-fb mapped or /dev/beringia-input open (a viewer) holds beringia_host until
    // it notices the framebuffer has gone (within a second): try for a few seconds
    for _ in 0..6 {
        if sys.quiet("rmmod", [host]) {
            break;
        }
        if !machine::loaded(sys).iter().any(|(_, m)| m == host) {
            break;
        }
        sleep(Duration::from_secs(1));
    }
    if machine::active(sys, bi) {
        // keep the run armed: XNU (or the host module) is still in the kernel, and the watchdog must keep watching it
        let mods: Vec<String> = machine::loaded(sys)
            .into_iter()
            .filter(|(i, _)| *i == bi)
            .map(|(_, m)| m)
            .collect();
        return Err(format!(
            "the modules of instance {bi} are still loaded ({} ) - the run stays armed; if rmmod keeps failing, \
             restart WSL from Windows (beringia.exe wsl restart --force)",
            mods.join(" ")
        ));
    }

    host_settings::restore(sys, mstate, bi, false);
    // the run's Windows folders: smbd and this run's password end with the run (the network stays up for the harvest)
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
    // The lock across distributions: this run's to release when this ended a loaded run, or when it was taken from
    // this distribution. Otherwise it may belong to a boot in another distribution that has not loaded yet.
    let wl = var(env, "BERINGIA_WIN_LOCK");
    if !wl.is_empty() && sys.path(wl).is_dir() {
        let owner = sys
            .read(format!("{wl}/owner"))
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("distro=")).map(str::to_string))
            .unwrap_or_default();
        let me = machine::wsl_distro(sys);
        if was_loaded || (!owner.is_empty() && owner == me) {
            let _ = fs::remove_dir_all(sys.path(wl));
        } else {
            eprintln!(
                "left {wl}: it belongs to distribution '{}', and no run was loaded",
                if owner.is_empty() { "?" } else { &owner }
            );
        }
    }
    // the display side of a desktop run whose own process died before it could end it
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
    // the process that started the side is alive: the side is its to end, in its own order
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
        // a zombie has ended: its parent has only not collected it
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

fn writable(p: &std::path::Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::display::record;

    /// A panic halts XNU as its own halt does: stop says so before it names a shutdown path (was
    /// tests/tools/test_halt_report.py's test_stop_reports_a_panic; run 20261207-124923 panicked at boot and passed as
    /// "shut down and halted").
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
        // collected here: end_side's signal ended them
        assert!(a.wait().is_ok_and(|s| !s.success()));
        assert!(b.wait().is_ok_and(|s| !s.success()));
        assert!(!d.join("side.pids").exists());
    }

    #[test]
    fn a_recycled_pid_is_left_alone() {
        let d = dir("recycled");
        let mut a = sleeper();
        // the pid of a live process, recorded with another process's start time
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
    /// A desktop run that is alive ends its own side, in its own order (the window is asked to close, and writes its
    /// last lines): stop --run, which that run itself calls, leaves it alone.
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
    /// desktop.pid names its process by pid and start time: a pid that went to another process, or a file that is not
    /// a pid, is no desktop run. A file with the pid alone (before 2026-12-17) is taken as it was.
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

    /// A desktop run that was killed before its boot left its window and relay, and no run for `stop` to end: the
    /// next desktop run ends them before it starts its own side.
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
