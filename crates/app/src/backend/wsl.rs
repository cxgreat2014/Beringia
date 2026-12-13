// SPDX-License-Identifier: GPL-2.0-only
//! The backend of the real machine: `beringia … --json` in WSL (on Windows through wsl.exe; elsewhere the command
//! itself, which the tests and a run inside WSL use). The GUI has no logic of its own here: it runs the commands and
//! reads their JSON (plan, Global Constraints).
//!
//! - status (`beringia status --json`) every 2 s: WSL answers or not, and the machine's state;
//! - doctor (`beringia doctor --json`) at the start and every minute: the checks before a start;
//! - Start: `beringia start --json`, one phase line at a time; Shut Down: `beringia stop --json`;
//! - while macOS runs: `beringia stats --json`, a line of figures a second, and `beringia logs --follow RUN`;
//!   while it is off, the last run's tail (`beringia logs --last`).
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use super::{Backend, Event, PhaseState};
use crate::model::machine::Phase;
use crate::model::Action;

const STATUS_EVERY: Duration = Duration::from_secs(2);
const DOCTOR_EVERY: Duration = Duration::from_secs(60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// How beringia is reached: the WSL distribution (None: WSL's default) and the command's path in it.
#[derive(Clone, Debug)]
pub struct WslCommand {
    pub distro: Option<String>,
    pub cli: String,
}

impl WslCommand {
    pub fn command(&self, args: &[&str]) -> Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut c = Command::new("wsl.exe");
            if let Some(d) = &self.distro {
                c.args(["-d", d]);
            }
            c.arg("--").arg(&self.cli).args(args);
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes up
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new(&self.cli);
            c.args(args);
            c
        }
    }

    /// The command's whole output, or None when it could not run, failed or took too long.
    fn output(&self, args: &[&str]) -> Option<String> {
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut out, &mut s).ok().map(|_| s)
        });
        let end = std::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    let text = reader.join().ok().flatten()?;
                    return st.success().then_some(text);
                }
                Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    return None;
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct StartLine {
    phase: String,
    state: String,
    t: f32,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    help: Option<String>,
}

/// One line of `beringia start --json`.
pub fn parse_start_line(line: &str) -> Option<Event> {
    let l: StartLine = serde_json::from_str(line.trim()).ok()?;
    let phase = match l.phase.as_str() {
        "modules" => Phase::Modules,
        "kernel" => Phase::Kernel,
        "windowserver" => Phase::WindowServer,
        "login" => Phase::Login,
        "desktop" => Phase::Desktop,
        _ => return None,
    };
    let state = match l.state.as_str() {
        "done" => PhaseState::Done,
        "failed" => PhaseState::Failed,
        _ => return None,
    };
    Some(Event::Phase {
        phase,
        state,
        t: l.t,
        run_id: l.run_id,
        error: l.error,
        help: l.help,
    })
}

/// `beringia status --json`.
pub fn parse_status(text: &str) -> Option<Event> {
    #[derive(Deserialize)]
    struct Status {
        state: String,
        #[serde(default)]
        run_id: String,
    }
    let s: Status = serde_json::from_str(text.trim()).ok()?;
    Some(Event::Status {
        state: s.state,
        run_id: s.run_id,
    })
}

/// One line of `beringia stats --json`.
pub fn parse_stats_line(line: &str) -> Option<Event> {
    serde_json::from_str(line.trim()).ok().map(Event::Figures)
}

/// One line of `beringia logs --json`.
pub fn parse_log_line(line: &str) -> Option<Event> {
    #[derive(Deserialize)]
    struct L {
        line: String,
    }
    let l: L = serde_json::from_str(line.trim()).ok()?;
    Some(Event::Log { lines: vec![l.line] })
}

/// One check of `beringia doctor --json`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Check {
    pub id: String,
    pub state: String,
    pub detail: String,
    #[serde(default)]
    pub fix: String,
}

impl Check {
    pub fn ok(&self) -> bool {
        self.state == "ok"
    }
}

pub fn parse_doctor(text: &str) -> Result<Vec<Check>, String> {
    serde_json::from_str(text.trim()).map_err(|e| e.to_string())
}

pub struct WslBackend {
    cmd: WslCommand,
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

impl WslBackend {
    /// Starts the status and doctor watcher.
    pub fn new(cmd: WslCommand) -> Self {
        let (tx, rx) = channel();
        let (c, t) = (cmd.clone(), tx.clone());
        let streaming = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        {
            let (c2, t2) = (cmd.clone(), tx.clone());
            std::thread::spawn(move || preview_loop(c2, t2));
        }
        let mut following: Option<String> = None; // the run whose log is followed
        let mut last_shown = false;
        std::thread::spawn(move || {
            let mut since_doctor = DOCTOR_EVERY;
            loop {
                let status = c.output(&["status", "--json"]).and_then(|o| parse_status(&o));
                let up = status.is_some();
                if t.send(Event::Wsl { up }).is_err() {
                    return; // the backend is gone
                }
                if let Some(s) = status {
                    // while macOS runs, one stats stream (restarted when it ends)
                    if matches!(&s, Event::Status { state, .. } if state == "running")
                        && !streaming.swap(true, Ordering::SeqCst)
                    {
                        let (c2, t2, flag) = (c.clone(), t.clone(), streaming.clone());
                        std::thread::spawn(move || {
                            stream_lines(&c2, &["stats", "--json"], parse_stats_line, &t2);
                            flag.store(false, Ordering::SeqCst);
                        });
                    }
                    match &s {
                        // the running run's log, followed; once per run
                        Event::Status { state, run_id } if state == "running" && !run_id.is_empty() => {
                            if following.as_deref() != Some(run_id.as_str()) {
                                following = Some(run_id.clone());
                                let (c2, t2, run) = (c.clone(), t.clone(), run_id.clone());
                                std::thread::spawn(move || {
                                    let args = ["logs", "--follow", run.as_str(), "-n", "20", "--json"];
                                    stream_lines(&c2, &args, parse_log_line, &t2)
                                });
                            }
                        }
                        // off: the last run's tail, once
                        Event::Status { state, .. } if state == "stopped" && !last_shown => {
                            last_shown = true;
                            let (c2, t2) = (c.clone(), t.clone());
                            std::thread::spawn(move || {
                                stream_lines(&c2, &["logs", "--last", "-n", "20", "--json"], parse_log_line, &t2)
                            });
                        }
                        _ => {}
                    }
                    let _ = t.send(s);
                }
                if up && since_doctor >= DOCTOR_EVERY {
                    if let Some(checks) = c.output(&["doctor", "--json"]).and_then(|o| parse_doctor(&o).ok()) {
                        let _ = t.send(Event::Doctor { checks });
                    }
                    since_doctor = Duration::ZERO;
                }
                std::thread::sleep(STATUS_EVERY);
                since_doctor += STATUS_EVERY;
            }
        });
        WslBackend { cmd, tx, rx }
    }

    /// A command whose stdout lines become events as they come.
    fn stream(&self, args: &'static [&'static str], parse: fn(&str) -> Option<Event>) {
        let (c, t) = (self.cmd.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let child = c
                .command(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .stdin(Stdio::null())
                .spawn();
            let Ok(mut child) = child else {
                let _ = t.send(Event::Wsl { up: false });
                return;
            };
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(e) = parse(&line) {
                        let _ = t.send(e);
                    }
                }
            }
            let _ = child.wait();
        });
    }
}

/// WSL's VM id (`wslinfo --vm-id`, without braces): the VAIL section and the desktop window are named after it.
#[cfg(windows)]
fn vm_id(c: &WslCommand) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let mut w = Command::new("wsl.exe");
    if let Some(d) = &c.distro {
        w.args(["-d", d]);
    }
    w.args(["--", "wslinfo", "--vm-id"]).creation_flags(0x0800_0000);
    let o = w.output().ok()?;
    let id = String::from_utf8_lossy(&o.stdout)
        .trim()
        .trim_matches(|ch| ch == '{' || ch == '}')
        .to_string();
    (!id.is_empty()).then_some(id)
}

/// The overview's picture while macOS runs: instance 0's VAIL section (beringia-relay's, mapped read-only), its
/// desktop scaled to 360 px twice a second. Opened again while it is missing (the relay starts with the desktop).
#[cfg(windows)]
fn preview_loop(c: WslCommand, t: Sender<Event>) {
    use beringia_windows::section::{object_name, Section};
    let mut vm = None;
    loop {
        if vm.is_none() {
            vm = vm_id(&c);
        }
        let Some(id) = vm.as_deref() else {
            std::thread::sleep(Duration::from_secs(5));
            continue;
        };
        match Section::open(&object_name(id, "beringia-vail2")) {
            Ok(sec) => {
                let mut last = None;
                while !sec.view().stopped() {
                    if let Some(th) = crate::preview::from_view(sec.view(), 360) {
                        if last.as_ref() != Some(&th) {
                            last = Some(th.clone());
                            if t.send(Event::Preview(th)).is_err() {
                                return;
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            Err(_) => std::thread::sleep(Duration::from_secs(2)),
        }
    }
}

/// The desktop's window: beringia-windows.exe (beside beringia.exe, or BERINGIA_DESKTOP_EXE) for WSL's VM.
fn open_desktop(c: &WslCommand, t: &Sender<Event>) {
    #[cfg(windows)]
    {
        let exe = std::env::var_os("BERINGIA_DESKTOP_EXE")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|e| e.parent().map(|d| d.join("beringia-windows.exe")))
            });
        let vm = vm_id(c);
        match (exe, vm) {
            (Some(exe), Some(vm)) if !vm.is_empty() => {
                if Command::new(&exe)
                    .args(["--instance", "0", "--vm", &vm])
                    .spawn()
                    .is_err()
                {
                    let _ = t.send(Event::Log {
                        lines: vec![format!("beringia: cannot start {}", exe.display())],
                    });
                }
            }
            _ => {
                let _ = t.send(Event::Log {
                    lines: vec!["beringia: the desktop window or WSL's VM id was not found".into()],
                });
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (c, t);
    }
}

/// The new-disk sheet's Create: each step a log line, the end a Disk event (or the error).
fn create_disk(c: &WslCommand, path: &str, size: u64, sparse: bool, t: &Sender<Event>) {
    let log = |line: String| {
        let _ = t.send(Event::Log {
            lines: vec![format!("disk: {line}")],
        });
    };
    #[cfg(windows)]
    {
        let p = std::path::Path::new(path);
        let mut last = 0u64;
        let r = crate::disk::create_system_disk(c, p, size, sparse, &mut |l| log(l), &mut |done, total| {
            let pct = (done * 100).checked_div(total).unwrap_or(0);
            if pct >= last + 10 {
                last = pct;
                log(format!("allocating: {pct} %"));
            }
        });
        match r {
            Ok(()) => {
                let used = crate::vhdx::info(p).map(|i| i.physical_size).unwrap_or(0);
                let _ = t.send(Event::Disk {
                    path: path.into(),
                    present: true,
                    sparse,
                    size_bytes: size,
                    used_bytes: used,
                });
            }
            Err(e) => log(format!("failed: {e}")),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (c, size, sparse);
        log(format!("{path}: a system disk is made on Windows"));
    }
}

/// Runs a command and sends each stdout line it parses, until the command ends.
fn stream_lines(c: &WslCommand, args: &[&str], parse: fn(&str) -> Option<Event>, t: &Sender<Event>) {
    let child = c
        .command(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        let _ = t.send(Event::Wsl { up: false });
        return;
    };
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(e) = parse(&line) {
                if t.send(e).is_err() {
                    break;
                }
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl Backend for WslBackend {
    fn poll(&mut self) -> Vec<Event> {
        self.rx.try_iter().collect()
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Start => self.stream(&["start", "--json"], parse_start_line),
            Action::Shutdown => self.stream(&["stop", "--json"], parse_status),
            Action::Restart => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    stream_lines(&c, &["stop", "--json"], parse_status, &t);
                    stream_lines(&c, &["start", "--json"], parse_start_line, &t);
                });
            }
            Action::OpenDesktop => open_desktop(&self.cmd, &self.tx),
            Action::CreateDisk { path, size, sparse } => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || create_disk(&c, &path, size, sparse, &t));
            }
            // sleep, restart, the desktop window and its mode: task G2.1's remaining commands
            other => {
                let _ = self.tx.send(Event::Log {
                    lines: vec![format!("beringia: {} is not available yet", other.name())],
                });
            }
        }
    }
}
