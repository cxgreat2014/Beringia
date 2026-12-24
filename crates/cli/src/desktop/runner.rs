// SPDX-License-Identifier: GPL-2.0-only
//! `beringia start [--json]`, `stop [--json]`, `status [--json]`: the desktop entry with its phases as events (moved
//! from tools/beringia/runner.py, migration step 5). The control panel runs them; start and stop go through
//! `sudo -n` when a user calls them, keeping the user's configuration, since macOS's entry (`beringia desktop`) and the
//! run's state in /run are root's.
use std::io::{BufRead, BufReader};
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const PHASES: [&str; 6] = super::phases::PHASES;

fn help(phase: &str) -> &'static str {
    match phase {
        "modules" => "docs/debugging.md#booting",
        "kernel" => "docs/debugging.md#reading-a-panic",
        "login" => "docs/debugging.md#macoss-own-logs",
        _ => "docs/debugging.md#the-screen",
    }
}

/// JSON as Python's json.dumps wrote it: ", " and ": ", the keys in the order given.
pub fn dumps(pairs: &[(&str, Value)]) -> String {
    let fields: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}: {}", Value::from(*k), v))
        .collect();
    format!("{{{}}}", fields.join(", "))
}

/// How start and stop run again as root when a user called them: through `sudo -n` (the runtime's user may, without a
/// password: cargo xtask release), keeping the user's configuration (found through SUDO_USER) and the run's settings,
/// and the caller's PATH (sudo's secure_path drops WSL's Windows directories, and the desktop's window is a Windows
/// program). None when it already is root, or when a test's stand-in entry (BERINGIA_DESKTOP_SCRIPT) runs.
pub fn root_argv(argv: &[String], euid: u32, desktop_script: Option<&str>) -> Option<Vec<String>> {
    if euid == 0 || desktop_script.is_some_and(|s| !s.is_empty()) {
        return None;
    }
    let mut v: Vec<String> = [
        "sudo",
        "-n",
        "--preserve-env=BERINGIA_CONFIG,BERINGIA_INSTANCE,BERINGIA_EMIT_PHASES",
        "env",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push(format!("PATH={}", std::env::var("PATH").unwrap_or_default()));
    v.extend(argv.iter().cloned());
    Some(v)
}

/// exec sudo as root_argv says, when it says so (start and stop); returns only when nothing is to be done or exec failed.
pub fn again_as_root() -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let mut argv: Vec<String> = vec![std::env::current_exe()
        .map_err(|e| e.to_string())?
        .display()
        .to_string()];
    argv.extend(std::env::args().skip(1));
    let script = std::env::var("BERINGIA_DESKTOP_SCRIPT").ok();
    // SAFETY: no arguments
    let euid = unsafe { libc::geteuid() };
    if let Some(a) = root_argv(&argv, euid, script.as_deref()) {
        let e = Command::new(&a[0]).args(&a[1..]).exec();
        return Err(format!("sudo: {e}"));
    }
    Ok(())
}

fn state_dir(instance: u32) -> PathBuf {
    match std::env::var("BERINGIA_STATE_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from(format!("/run/beringia/{instance}")),
    }
}

/// The desktop entry: BERINGIA_DESKTOP_SCRIPT (a test's stand-in), else this program's `desktop`.
fn entry(stop: bool) -> Command {
    let mut c = match std::env::var("BERINGIA_DESKTOP_SCRIPT") {
        Ok(s) if !s.is_empty() => Command::new(s),
        _ => {
            let mut c = Command::new(std::env::current_exe().unwrap_or_else(|_| "beringia".into()));
            c.arg("desktop");
            c
        }
    };
    if stop {
        c.arg("--stop");
    }
    c
}

fn entry_exists() -> Result<(), String> {
    match std::env::var("BERINGIA_DESKTOP_SCRIPT") {
        Ok(s) if !s.is_empty() && !Path::new(&s).is_file() => Err(format!("desktop entry script not found: {s}")),
        _ => Ok(()),
    }
}

fn modules_loaded(instance: u32) -> bool {
    let sysfs = std::env::var("BERINGIA_SYSFS")
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "/sys".into());
    Path::new(&format!("{sysfs}/class/beringia/inst{instance}")).is_dir()
}

fn pid_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// The desktop run's pid, while desktop.pid still names that process (not a pid that went to another one).
fn read_pid(sdir: &Path) -> Option<i32> {
    crate::run::stop::live_pid(
        &std::fs::read_to_string(sdir.join("desktop.pid")).ok()?,
        &crate::run::stop::started,
    )
}

/// BERINGIA_INSTANCE for a command `stop` runs, when what it would inherit (`env`) names another instance than the
/// one asked for, or none where one was. None: leave the environment as it is (the one machine has no instance set).
pub fn instance_env(env: Option<&str>, instance: u32) -> Option<String> {
    match env.filter(|e| !e.is_empty()) {
        None => (instance != 0).then(|| instance.to_string()),
        Some(e) => (e.parse() != Ok(instance)).then(|| instance.to_string()),
    }
}

/// One of the commands that end a run whose desktop died (FORCE), for this instance: this program's own, or a test's
/// stand-in (BERINGIA_FORCE_SCRIPT, given the same arguments).
fn force_command(args: &[&str], instance: u32) -> Command {
    let mut c = match std::env::var("BERINGIA_FORCE_SCRIPT") {
        Ok(s) if !s.is_empty() => Command::new(s),
        _ => Command::new(std::env::current_exe().unwrap_or_else(|_| "beringia".into())),
    };
    c.args(args);
    if let Some(i) = instance_env(std::env::var("BERINGIA_INSTANCE").ok().as_deref(), instance) {
        c.env("BERINGIA_INSTANCE", i);
    }
    c
}

fn write_status(sdir: &Path, state: &str, run_id: &str) {
    let _ = std::fs::create_dir_all(sdir);
    let _ = std::fs::write(
        sdir.join("status.json"),
        dumps(&[("state", json!(state)), ("run_id", json!(run_id))]),
    );
}

/// The instance's state: stopped, starting, running or stopping, and its run's id.
pub fn get_status(instance: u32) -> (String, String) {
    let sdir = state_dir(instance);
    let alive = read_pid(&sdir).is_some_and(pid_alive);
    let loaded = modules_loaded(instance);
    if !alive && !loaded {
        return ("stopped".into(), String::new());
    }
    let saved: Value = std::fs::read_to_string(sdir.join("status.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let state = saved.get("state").and_then(Value::as_str).unwrap_or("").to_string();
    let run_id = saved.get("run_id").and_then(Value::as_str).unwrap_or("").to_string();
    if ["starting", "running", "stopping"].contains(&state.as_str()) {
        return (state, run_id);
    }
    ((if loaded { "running" } else { "starting" }).into(), run_id)
}

fn emit(ev: &[(&str, Value)], as_json: bool) {
    if as_json {
        println!("{}", dumps(ev));
        return;
    }
    let get = |k: &str| ev.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
    let s = |k: &str| get(k).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let t = get("t").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let mut extra = String::new();
    if !s("run_id").is_empty() {
        extra += &format!(" run_id={}", s("run_id"));
    }
    if !s("error").is_empty() {
        extra += &format!(" error={}", s("error"));
    }
    if !s("help").is_empty() {
        extra += &format!(" ({})", s("help"));
    }
    if !s("hint").is_empty() {
        extra += &format!(" ({})", s("hint"));
    }
    println!("[{t:5.1}s] {}: {}{extra}", s("phase"), s("state"));
}

fn secs(t0: Instant) -> Value {
    json!((t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0)
}

fn status_line(state: &str, run_id: &str, instance: u32) -> String {
    let assets_dir = std::env::var("BERINGIA_ASSETS")
        .ok()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/home/beringia".into());
            std::path::PathBuf::from(home).join("beringia-work/assets")
        });
    let ota = crate::run::ota::load_state(&assets_dir);
    dumps(&[
        ("state", json!(state)),
        ("run_id", json!(run_id)),
        ("instance", json!(instance)),
        ("sealed_root", json!(ota.sealed_root)),
        ("sip_enabled", json!(ota.sip_enabled)),
        ("amfi_enforced", json!(ota.amfi_enforced)),
        ("ota_status", json!(ota.status)),
        ("ota_notice", json!(ota.rollback_notice)),
    ])
}

pub fn cmd_status(instance: u32, as_json: bool) -> i32 {
    let (state, run_id) = get_status(instance);
    if as_json {
        println!("{}", status_line(&state, &run_id, instance));
    } else {
        println!(
            "{state}{}",
            if run_id.is_empty() {
                String::new()
            } else {
                format!(" (run {run_id})")
            }
        );
    }
    0
}

/// How long stop waits for a desktop run that was asked to end (macOS's own shutdown, then the unload) before it ends
/// the run itself.
pub const STOP_WAIT: Duration = Duration::from_secs(120);

/// What ends a run whose desktop died, as this program's own commands, in order: the run, then its network (which a
/// living desktop takes down itself, after the harvest).
pub const FORCE: [&[&str]; 2] = [&["stop", "--run"], &["net", "down"]];

/// After the desktop run was asked to end: wait (every `step`, up to `wait`) until the instance's modules are gone;
/// when they stay (the desktop's process died, and nothing is ending the run), `force` once, and look again.
/// Ok(false): the run ended by itself; Ok(true): the force ended it.
pub fn settle(
    loaded: &mut dyn FnMut() -> bool,
    force: &mut dyn FnMut() -> bool,
    wait: Duration,
    step: Duration,
) -> Result<bool, String> {
    let t0 = std::time::Instant::now();
    loop {
        if !loaded() {
            return Ok(false);
        }
        if t0.elapsed() >= wait {
            break;
        }
        std::thread::sleep(step);
    }
    if force() && !loaded() {
        return Ok(true);
    }
    Err("macOS is still running: 'beringia stop --run' did not end it (as root: beringia stop --run)".into())
}

pub fn cmd_stop(instance: u32, as_json: bool) -> i32 {
    let sdir = state_dir(instance);
    let (state, run_id) = get_status(instance);
    // a status that says stopped over loaded modules is a run whose desktop died: it is ended below
    if state == "stopped" && !modules_loaded(instance) {
        // no run; a desktop run that was killed before its boot left its window and relay all the same
        crate::run::stop::end_side(&sdir, Duration::from_secs(5));
        if as_json {
            println!("{}", status_line("stopped", "", instance));
        } else {
            println!("stopped (already stopped)");
        }
        return 0;
    }
    write_status(&sdir, "stopping", &run_id);
    let pid = read_pid(&sdir);
    let term = || {
        if let Some(p) = pid.filter(|p| pid_alive(*p)) {
            // SAFETY: a signal to the entry's process
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
    };
    if entry_exists().is_ok() {
        let mut ask = entry(true);
        if let Some(i) = instance_env(std::env::var("BERINGIA_INSTANCE").ok().as_deref(), instance) {
            ask.env("BERINGIA_INSTANCE", i);
        }
        let ok = ask
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            term();
        }
    } else {
        term();
    }
    // a desktop run that lives ends the run itself; one that died left XNU running, and nothing would end it
    let desktop_lives = pid.is_some_and(pid_alive);
    let ended = settle(
        &mut || modules_loaded(instance),
        &mut || {
            let run = |args: &[&str]| {
                force_command(args, instance)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            };
            let ended = run(FORCE[0]);
            // nothing else takes this run's network down; a run that did not end is still using it
            if !modules_loaded(instance) {
                run(FORCE[1]);
            }
            ended
        },
        if desktop_lives { STOP_WAIT } else { Duration::ZERO },
        Duration::from_secs(1),
    );
    if let Err(e) = ended {
        write_status(&sdir, "running", &run_id);
        if as_json {
            println!(
                "{}",
                dumps(&[
                    ("state", json!("running")),
                    ("run_id", json!(run_id)),
                    ("instance", json!(instance)),
                    ("error", json!(e)),
                ])
            );
        } else {
            eprintln!("{e}");
        }
        return 1;
    }
    // Wait for `beringia desktop` (`desktop.pid`) to finish post-shutdown cleanup (log harvest, net down, removing
    // desktop.pid) before reporting "stopped", otherwise an immediate Restart -> `beringia start` sees the old
    // desktop.pid still alive and aborts with "already starting".
    if let Some(p) = pid {
        let deadline = Instant::now() + Duration::from_secs(30);
        while pid_alive(p) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(150));
        }
        if pid_alive(p) {
            term();
            let grace = Instant::now() + Duration::from_secs(5);
            while pid_alive(p) && Instant::now() < grace {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    write_status(&sdir, "stopped", "");
    if as_json {
        println!("{}", status_line("stopped", "", instance));
    } else {
        println!("stopped");
    }
    0
}

/// `BERINGIA_RUN <id>`
fn run_line(line: &str) -> Option<String> {
    let mut w = line.split_whitespace();
    (w.next() == Some("BERINGIA_RUN")).then_some(())?;
    let id = w.next()?;
    w.next().is_none().then(|| id.to_string())
}

/// `BERINGIA_PHASE <phase> done|failed|waiting [SECONDS] [why...]`: (phase, state, why)
pub fn phase_line(line: &str) -> Option<(String, String, String)> {
    let rest = line.strip_prefix("BERINGIA_PHASE")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut w = rest.split_whitespace();
    let phase = w.next()?.to_string();
    let state = w.next()?.to_string();
    if !["done", "failed", "waiting"].contains(&state.as_str()) {
        return None;
    }
    let _seconds = w.next();
    Some((phase, state, w.collect::<Vec<_>>().join(" ")))
}

/// The event of a phase that waits for the person at the window (`setup`): its hint is what they do next.
pub fn waiting_event(phase: &str, t: Value, hint: &str) -> Vec<(&'static str, Value)> {
    let hint = if hint.is_empty() {
        super::phases::SETUP_HINT
    } else {
        hint
    };
    vec![
        ("phase", json!(phase)),
        ("state", json!("waiting")),
        ("t", t),
        ("hint", json!(hint)),
    ]
}

pub fn cmd_start(instance: u32, instance_asked: bool, as_json: bool) -> i32 {
    let sdir = state_dir(instance);
    let t0 = Instant::now();
    let fail = |phase: &str, error: String| {
        emit(
            &[
                ("phase", json!(phase)),
                ("state", json!("failed")),
                ("t", secs(t0)),
                ("error", json!(error)),
                ("help", json!(help(phase))),
            ],
            as_json,
        );
        1
    };
    let (state, run_id) = get_status(instance);
    if state != "stopped" {
        let what = if run_id.is_empty() {
            "active".to_string()
        } else {
            run_id
        };
        return fail(
            "modules",
            format!("instance {instance} is already {state} (run {what})"),
        );
    }
    if let Err(e) = entry_exists() {
        return fail("modules", e);
    }
    write_status(&sdir, "starting", "");
    let mut c = entry(false);
    // BERINGIA_INSTANCE unset is one run with the full default budget; an explicit 0..63 shares the machine
    // (docs/adr/0019-dynamic-multi-instance.md): set only when an instance was asked for
    if instance != 0 || instance_asked {
        c.env("BERINGIA_INSTANCE", instance.to_string());
    }
    c.env("BERINGIA_EMIT_PHASES", "1");
    // stdout and stderr into one pipe, in the order written
    let mut p = [0i32; 2];
    // SAFETY: a pipe into an array of two, each end owned from here
    let (r, w) = unsafe {
        if libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return fail("modules", "pipe failed".into());
        }
        (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1]))
    };
    let w2 = match w.try_clone() {
        Ok(w2) => w2,
        Err(e) => return fail("modules", e.to_string()),
    };
    let child = c
        .stdin(Stdio::null())
        .stdout(Stdio::from(w))
        .stderr(Stdio::from(w2))
        .spawn();
    drop(c);
    let mut child = match child {
        Ok(ch) => ch,
        Err(e) => return fail("modules", format!("the desktop entry did not start: {e}")),
    };
    let mut reached: Vec<String> = Vec::new();
    let (mut run_id, mut failed_phase, mut phase_error, mut last_error) =
        (String::new(), String::new(), String::new(), String::new());
    for line in BufReader::new(std::fs::File::from(r)).lines() {
        let Ok(line) = line else { break };
        let line = line.trim_end().to_string();
        if line.is_empty() {
            continue;
        }
        if let Some(id) = run_line(&line) {
            run_id = id;
            reached.clear();
            failed_phase.clear();
            phase_error.clear();
            last_error.clear();
            write_status(&sdir, "starting", &run_id);
            continue;
        }
        if let Some((ph, st, why)) = phase_line(&line) {
            if !PHASES.contains(&ph.as_str()) {
                continue;
            }
            if st == "failed" {
                failed_phase = ph;
                phase_error = why;
                continue;
            }
            if st == "waiting" {
                // macOS's own setup is on the screen: the person at the window goes on from here
                emit(&waiting_event(&ph, secs(t0), &why), as_json);
                continue;
            }
            reached.push(ph.clone());
            let mut ev = vec![("phase", json!(ph)), ("state", json!("done")), ("t", secs(t0))];
            if ph == "desktop" {
                if !run_id.is_empty() {
                    ev.push(("run_id", json!(run_id)));
                }
                write_status(&sdir, "running", &run_id);
            }
            emit(&ev, as_json);
            continue;
        }
        let low = line.to_lowercase();
        if low.contains("error:") || low.contains("failed") || low.contains("panic") {
            last_error = line;
        }
    }
    let rc = child.wait().ok().and_then(|s| {
        use std::os::unix::process::ExitStatusExt;
        s.code().or_else(|| s.signal().map(|n| 128 + n))
    });
    let rc = rc.unwrap_or(1);
    write_status(&sdir, "stopped", "");
    // the entry was asked to end (`beringia stop`, Ctrl-C): it ended as asked
    if rc == 130 {
        return 0;
    }
    if rc != 0 {
        // the phase the boot stopped before: the one the watcher named, else the first one it did not show
        let phase = if failed_phase.is_empty() {
            super::phases::ORDER
                .iter()
                .find(|p| !reached.iter().any(|r| r == *p))
                .copied()
                .unwrap_or("desktop")
                .to_string()
        } else {
            failed_phase
        };
        let error = [phase_error, last_error]
            .into_iter()
            .find(|e| !e.is_empty())
            .unwrap_or_else(|| format!("desktop entry exited with code {rc}"));
        fail(&phase, error);
    }
    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_goes_through_sudo_with_the_settings_kept() {
        let cli: Vec<String> = ["/usr/local/bin/beringia", "start", "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let a = root_argv(&cli, 1000, None).unwrap();
        assert_eq!(a[..2], ["sudo", "-n"]);
        assert!(a.contains(&"--preserve-env=BERINGIA_CONFIG,BERINGIA_INSTANCE,BERINGIA_EMIT_PHASES".to_string()));
        assert!(a[a.len() - 4].starts_with("PATH="));
        assert_eq!(a[a.len() - 3..], cli[..]);
    }

    #[test]
    fn root_and_a_test_entry_run_as_they_are() {
        let cli = vec!["beringia".to_string()];
        assert!(root_argv(&cli, 0, None).is_none());
        assert!(root_argv(&cli, 1000, Some("/tmp/fake")).is_none());
    }

    #[test]
    fn phase_and_run_lines_parse_as_runner_py_did() {
        assert_eq!(
            phase_line("BERINGIA_PHASE login failed 600.0 not reached within 600 s"),
            Some(("login".into(), "failed".into(), "not reached within 600 s".into()))
        );
        assert_eq!(
            phase_line("BERINGIA_PHASE modules done 31.0"),
            Some(("modules".into(), "done".into(), String::new()))
        );
        assert_eq!(phase_line("BERINGIA_PHASE modules started 1"), None);
        assert_eq!(
            phase_line("BERINGIA_PHASE setup waiting 41.5 finish macOS's setup in the window"),
            Some((
                "setup".into(),
                "waiting".into(),
                "finish macOS's setup in the window".into()
            ))
        );
    }

    #[test]
    fn the_setup_event_tells_the_person_what_to_do() {
        let ev = waiting_event("setup", json!(41.5), "");
        assert_eq!(
            dumps(&ev),
            r#"{"phase": "setup", "state": "waiting", "t": 41.5, "hint": "finish macOS's setup in the window"}"#
        );
        assert_eq!(run_line("BERINGIA_RUN 20261211-120000"), Some("20261211-120000".into()));
        assert_eq!(run_line("BERINGIA_RUN a b"), None);
        assert_eq!(
            dumps(&[("state", json!("x")), ("t", json!(1.5))]),
            r#"{"state": "x", "t": 1.5}"#
        );
    }
    #[test]
    fn a_run_that_ended_needs_no_force() {
        let mut forced = 0;
        let r = settle(
            &mut || false,
            &mut || {
                forced += 1;
                true
            },
            Duration::from_secs(1),
            Duration::from_millis(10),
        );
        assert_eq!((r, forced), (Ok(false), 0));
    }

    #[test]
    fn a_slow_stop_is_waited_for() {
        let (mut asked, mut forced) = (0, 0);
        let r = settle(
            &mut || {
                asked += 1;
                asked <= 3
            },
            &mut || {
                forced += 1;
                true
            },
            Duration::from_secs(1),
            Duration::from_millis(10),
        );
        assert_eq!((r, forced), (Ok(false), 0));
    }

    #[test]
    fn a_dead_desktop_is_forced() {
        let forced = std::cell::Cell::new(false);
        let r = settle(
            &mut || !forced.get(),
            &mut || {
                forced.set(true);
                true
            },
            Duration::from_millis(50),
            Duration::from_millis(10),
        );
        assert_eq!(r, Ok(true));
    }

    #[test]
    fn a_failed_force_is_an_error() {
        let r = settle(
            &mut || true,
            &mut || false,
            Duration::from_millis(30),
            Duration::from_millis(10),
        );
        assert!(
            r.as_ref().is_err_and(|e| e.starts_with("macOS is still running")),
            "{r:?}"
        );
    }
    /// `beringia -i 1 stop` ends instance 1: what it runs gets the instance, also when the environment names
    /// another or none. The one machine (no instance asked, none in the environment) stays without one.
    #[test]
    fn what_stop_runs_gets_the_instance() {
        assert_eq!(instance_env(None, 0), None);
        assert_eq!(instance_env(None, 1), Some("1".into()));
        assert_eq!(instance_env(Some("0"), 1), Some("1".into()));
        assert_eq!(instance_env(Some("1"), 0), Some("0".into()));
        assert_eq!(instance_env(Some("1"), 1), None);
        assert_eq!(instance_env(Some(""), 0), None);
    }
}
