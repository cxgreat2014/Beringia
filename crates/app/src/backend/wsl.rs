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
        self.program(&self.cli, args)
    }

    /// Any program in WSL (on Windows through wsl.exe; elsewhere run here).
    pub fn program(&self, program: &str, args: &[&str]) -> Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut c = Command::new("wsl.exe");
            if let Some(d) = &self.distro {
                c.args(["-d", d]);
            }
            c.arg("--").arg(program).args(args);
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes up
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
    }

    /// beringia's whole output, or None when it could not run, failed or took too long.
    fn output(&self, args: &[&str]) -> Option<String> {
        output_of(self.command(args))
    }
}

/// A command's whole output, or None when it could not run, failed or took too long.
fn output_of(mut cmd: Command) -> Option<String> {
    {
        let mut child = cmd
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

/// The host's memory in GB, rounded (Windows' installed total; elsewhere /proc/meminfo's), 0 when unknown.
pub fn host_memory_gb() -> u32 {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: m is a MEMORYSTATUSEX with its length set, as the call requires.
        if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
            return (m.ullTotalPhys as f64 / (1u64 << 30) as f64).round() as u32;
        }
        0
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("MemTotal:"))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
            })
            .map(|kb| (kb as f64 / (1u64 << 20) as f64).round() as u32)
            .unwrap_or(0)
    }
}

/// The configuration as beringia has it (`config show --json` and `config limits`).
fn read_config(c: &WslCommand) -> Option<Event> {
    let show = c.output(&["config", "show", "--json"])?;
    let limits = c.output(&["config", "limits"]);
    crate::model::settings::Config::from_cli(&show, limits.as_deref(), host_memory_gb()).map(Event::Config)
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

/// r0's run queue as `runq-list.py` prints it (developer mode).
pub fn parse_queue(text: &str) -> Option<crate::model::queue::Queue> {
    serde_json::from_str(text.trim()).ok()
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
    /// called after each event reaches `rx`: the window's repaint (the events come from other threads)
    waker: Waker,
}

/// What wakes the window; empty until `set_waker`.
type Waker = Arc<std::sync::Mutex<Option<Box<dyn Fn() + Send>>>>;

impl WslBackend {
    /// Have `wake` called whenever news arrives (main.rs: the window's repaint).
    pub fn set_waker(&self, wake: impl Fn() + Send + 'static) {
        if let Ok(mut g) = self.waker.lock() {
            *g = Some(Box::new(wake));
        }
    }

    /// Starts the status and doctor watcher.
    pub fn new(cmd: WslCommand) -> Self {
        // the workers send into `tx`; a forwarder passes each event on to `rx` and wakes the window
        let (tx, inner) = channel::<Event>();
        let (out, rx) = channel();
        let waker: Waker = Arc::new(std::sync::Mutex::new(None));
        let w = waker.clone();
        std::thread::spawn(move || {
            for e in inner {
                if out.send(e).is_err() {
                    return;
                }
                if let Some(f) = w.lock().ok().as_ref().and_then(|g| g.as_ref()) {
                    f();
                }
            }
        });
        let (c, t) = (cmd.clone(), tx.clone());
        let streaming = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        {
            let (c2, t2) = (cmd.clone(), tx.clone());
            std::thread::spawn(move || preview_loop(c2, t2));
            let (c3, t3) = (cmd.clone(), tx.clone());
            std::thread::spawn(move || disk_loop(c3, t3));
        }
        let mut following: Option<String> = None; // the run whose log is followed
        let mut last_shown = false;
        std::thread::spawn(move || {
            let mut since_doctor = DOCTOR_EVERY;
            // developer mode's run queue: the config key dev.queue names r0's runq-list.py (read with the doctor)
            let mut queue: Option<String> = None;
            let mut ticks = 0u32;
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
                if since_doctor >= DOCTOR_EVERY {
                    #[cfg(windows)]
                    let _ = t.send(Event::AudioOutputs {
                        names: beringia_windows::sound::win::output_devices(),
                    });
                }
                if up && since_doctor >= DOCTOR_EVERY {
                    if let Some(e) = read_config(&c) {
                        let _ = t.send(e);
                    }
                    if let Some(checks) = c.output(&["doctor", "--json"]).and_then(|o| parse_doctor(&o).ok()) {
                        let _ = t.send(Event::Doctor { checks });
                    }
                    // BERINGIA_DEV_QUEUE (beringia.exe's own environment) wins over the config key
                    queue = std::env::var("BERINGIA_DEV_QUEUE")
                        .ok()
                        .or_else(|| c.output(&["config", "get", "dev.queue"]))
                        .map(|o| o.trim().to_string())
                        .filter(|p| !p.is_empty());
                    since_doctor = Duration::ZERO;
                }
                ticks += 1;
                if let (true, Some(q)) = (up && ticks.is_multiple_of(2), queue.as_deref()) {
                    if let Some(qu) = output_of(c.program("python3", &["-I", q])).and_then(|o| parse_queue(&o)) {
                        let _ = t.send(Event::Queue(qu));
                    }
                }
                std::thread::sleep(STATUS_EVERY);
                since_doctor += STATUS_EVERY;
            }
        });
        WslBackend { cmd, tx, rx, waker }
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

/// The system disk and its drive, every 10 s: the VHDX named by the config (disk.vhdx, read again each minute), its
/// kind and sizes, the drive's free space and how much the file grew in the last hour (the low-space warning).
#[cfg(windows)]
fn disk_loop(c: WslCommand, t: Sender<Event>) {
    use std::collections::VecDeque;
    use std::time::Instant;
    let mut path = String::new();
    let mut read_at: Option<Instant> = None;
    let mut grown: VecDeque<(Instant, u64)> = VecDeque::new();
    loop {
        if read_at.is_none_or(|r| r.elapsed() >= Duration::from_secs(60)) {
            if let Some(o) = c.output(&["config", "get", "disk.vhdx"]) {
                path = o.trim().to_string();
            }
            read_at = Some(Instant::now());
        }
        if !path.is_empty() {
            let p = std::path::Path::new(&path);
            let ev = match crate::vhdx::info(p) {
                Ok(i) => {
                    let now = Instant::now();
                    grown.push_back((now, i.physical_size));
                    while grown
                        .front()
                        .is_some_and(|(at, _)| now.duration_since(*at) > Duration::from_secs(3600))
                    {
                        grown.pop_front();
                    }
                    if let Some(dir) = p.parent() {
                        if let Ok(l) = crate::disk::location(dir) {
                            let first = grown.front().map(|g| g.1).unwrap_or(i.physical_size);
                            let drive = path.chars().take(2).collect::<String>();
                            let _ = t.send(Event::HostDisk {
                                drive,
                                free_bytes: l.free,
                                growth_last_hour: i.physical_size.saturating_sub(first),
                            });
                        }
                    }
                    Event::Disk {
                        path: path.clone(),
                        present: true,
                        sparse: i.kind != crate::vhdx::Kind::Fixed,
                        size_bytes: i.virtual_size,
                        used_bytes: i.physical_size,
                    }
                }
                // a USB disk unplugged, a letter changed: the overview says so and Start is refused
                Err(_) => Event::Disk {
                    path: path.clone(),
                    present: false,
                    sparse: true,
                    size_bytes: 0,
                    used_bytes: 0,
                },
            };
            if t.send(ev).is_err() {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(10));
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
        // the keyboard and wheel settings of the configuration page (G4)
        let prefs = c
            .output(&["config", "show", "--json"])
            .and_then(|o| crate::model::settings::Config::from_cli(&o, None, 0))
            .map(|cfg| cfg.desktop_args())
            .unwrap_or_default();
        match (exe, vm) {
            (Some(exe), Some(vm)) if !vm.is_empty() => {
                if Command::new(&exe)
                    .args(["--instance", "0", "--vm", &vm])
                    .args(&prefs)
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

/// More memory than WSL reserves now: .wslconfig rewritten (the old file kept), WSL restarted, then the configuration
/// asks for it (memory.low_gib/high_gib, which the new reservation now holds).
fn reserve_memory(c: &WslCommand, gib: u32, t: &Sender<Event>) {
    let log = |line: String| {
        let _ = t.send(Event::Log {
            lines: vec![format!("wslconfig: {line}")],
        });
    };
    #[cfg(windows)]
    {
        match crate::wslconfig::apply(gib) {
            Ok(kept) => log(format!(
                "{gib} GiB reserved for macOS; the old file is {}",
                kept.display()
            )),
            Err(e) => return log(format!("not changed: {e}")),
        }
        // WSL reads .wslconfig at its start
        let mut sd = Command::new("wsl.exe");
        sd.arg("--shutdown");
        if output_of(sd).is_none() {
            log("wsl --shutdown failed: restart WSL to use the new reservation".into());
        }
        let low = gib.min(3);
        for (k, v) in [("memory.low_gib", low), ("memory.high_gib", gib - low)] {
            if c.output(&["config", "set", k, &v.to_string()]).is_none() {
                log(format!("config set {k} {v} failed"));
            }
        }
        if let Some(e) = read_config(c) {
            let _ = t.send(e);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (c, gib);
        log(".wslconfig is Windows'".into());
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
            Action::Start => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    // the user's system disk first, when there is one (it is gone after a restart of WSL)
                    #[cfg(windows)]
                    if let Some(p) = c
                        .output(&["config", "get", "disk.vhdx"])
                        .map(|o| o.trim().to_string())
                        .filter(|p| !p.is_empty())
                    {
                        if let Err(e) = crate::disk::attach(std::path::Path::new(&p)) {
                            let _ = t.send(Event::Log {
                                lines: vec![format!("disk: {e}")],
                            });
                        }
                    }
                    stream_lines(&c, &["start", "--json"], parse_start_line, &t)
                });
            }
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
            Action::ReserveMemory(gib) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || reserve_memory(&c, gib, &t));
            }
            Action::Configure(keys) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    for (k, v) in &keys {
                        if c.output(&["config", "set", k, v]).is_none() {
                            let _ = t.send(Event::Log {
                                lines: vec![format!("beringia: config set {k} {v} failed")],
                            });
                        }
                    }
                    // what beringia keeps, read back: a refused value shows as it was
                    if let Some(e) = read_config(&c) {
                        let _ = t.send(e);
                    }
                });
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
