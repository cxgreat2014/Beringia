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
use crate::model::updates::MacosInstall;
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
    /// Active Beringia instance index (`0..63`, from `BERINGIA_INSTANCE` set by `beringia-ui.exe --instance N`, v0.6.0).
    pub fn instance_id(&self) -> u32 {
        std::env::var("BERINGIA_INSTANCE")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&v| v < 64)
            .unwrap_or(0)
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let inst = self.instance_id();
        if inst > 0 {
            let n = inst.to_string();
            let mut full = Vec::with_capacity(args.len() + 2);
            full.push("-i");
            full.push(&n);
            full.extend_from_slice(args);
            self.program(&self.cli, &full)
        } else {
            self.program(&self.cli, args)
        }
    }

    /// A program in WSL as root (on Windows `wsl.exe -u root`; elsewhere through sudo).
    pub fn root(&self, program: &str, args: &[&str]) -> Command {
        #[cfg(windows)]
        {
            let mut c = self.program(program, args);
            let mut all: Vec<std::ffi::OsString> = c.get_args().map(|a| a.to_owned()).collect();
            all.splice(0..0, ["-u".into(), "root".into()]);
            let mut r = Command::new("wsl.exe");
            r.args(all);
            use std::os::windows::process::CommandExt;
            r.creation_flags(0x0800_0000);
            c = r;
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new("sudo");
            c.arg("-n").arg(program).args(args);
            c
        }
    }

    /// Execute a program directly inside WSL bypassing the login shell (`wsl.exe -e`).
    /// Prevents `wsl.exe --` from expanding `$var` inside `sh -c` scripts before `sh` runs.
    pub fn exec_raw(&self, program: &str, args: &[&str]) -> Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut c = Command::new("wsl.exe");
            if let Some(d) = &self.distro {
                c.args(["-d", d]);
            }
            c.arg("-e").arg(program).args(args);
            c.creation_flags(0x0800_0000);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new(program);
            c.args(args);
            c
        }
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

/// Exit 127: the shell wsl.exe runs the command with found no such program (bash's "command not found").
const NOT_FOUND: i32 = 127;

/// A command's whole output, or None when it could not run, failed or took too long.
fn output_of(cmd: Command) -> Option<String> {
    run_of(cmd).ok()
}

/// A command's whole output, or its exit code when it failed (None: it could not run or took too long).
fn run_of(mut cmd: Command) -> Result<String, Option<i32>> {
    {
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
            .map_err(|_| None)?;
        let mut out = child.stdout.take().ok_or(None)?;
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut out, &mut s).ok().map(|_| s)
        });
        let end = std::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    let text = reader.join().ok().flatten().ok_or(None)?;
                    return if st.success() { Ok(text) } else { Err(st.code()) };
                }
                Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    return Err(None);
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
    #[serde(default)]
    hint: Option<String>,
}

/// One line of `beringia start --json`.
pub fn parse_start_line(line: &str) -> Option<Event> {
    let l: StartLine = serde_json::from_str(line.trim()).ok()?;
    if l.phase == "setup" {
        return (l.state == "waiting").then(|| Event::Setup {
            t: l.t,
            hint: l.hint.unwrap_or_default(),
        });
    }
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

/// The distribution the runtime package made (`wsl --import Beringia …`, docs/release.md), when `wsl.exe -l -q` (its
/// UTF-16 output) lists it: the panel's distribution unless BERINGIA_WSL_DISTRO names another.
pub const RUNTIME_DISTRO: &str = "Beringia";

pub fn lists_runtime_distro(wsl_l_q: &[u8]) -> bool {
    let units: Vec<u16> = wsl_l_q
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
        .lines()
        .any(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '\0') == RUNTIME_DISTRO)
}

/// `beringia setup`'s steps before the image step, in its order (crates/cli/src/install/setup.rs COMMON; the panel
/// does not link the CLI, and tests/wsl.rs checks this copy against that source). The tenth is image.prepare or
/// image.warm.
pub const SETUP_STEPS: [&str; 9] = [
    "runtime.link",
    "kdk.import",
    "key.check",
    "toolchain",
    "xnu.build",
    "kc.link",
    "update.unpack",
    "cryptexes",
    "image.build",
];

/// One line of `beringia setup --json` as a line of the install's stage "setup": each step is a tenth of it; the
/// image step's end is the stage's; a failed step is the stage failed, with the step's reason.
pub fn parse_setup_line(line: &str) -> Option<crate::model::install::Line> {
    use crate::model::install::Line;
    #[derive(Deserialize)]
    struct Step {
        step: String,
        state: String,
        #[serde(default)]
        progress: f32,
        #[serde(default)]
        message: String,
    }
    let s: Step = serde_json::from_str(line.trim()).ok()?;
    let last = s.step == "image.prepare" || s.step == "image.warm";
    let index = if last {
        Some(SETUP_STEPS.len())
    } else {
        SETUP_STEPS.iter().position(|n| *n == s.step)
    };
    let over = s.state == "done" || s.state == "skipped";
    let all = (SETUP_STEPS.len() + 1) as f32;
    let progress = match index {
        Some(i) if over => (i + 1) as f32 / all,
        Some(i) => (i as f32 + s.progress.clamp(0.0, 1.0)) / all,
        None => 0.0,
    };
    let state = match (s.state.as_str(), last && over) {
        ("failed", _) => "failed",
        (_, true) => "done",
        _ => "running",
    };
    Some(Line::new(
        "setup",
        state,
        if state == "failed" { 0.0 } else { progress },
        format!("{}: {}", s.step, s.message),
    ))
}

/// `beringia setup --json` (the command given) run to its end, each of its lines to `line`. Err: it ended badly;
/// the reason is what it wrote last on stderr (sudo's question for a password, a missing program), else its exit.
pub fn setup_lines(mut cmd: Command, line: &mut dyn FnMut(crate::model::install::Line)) -> Result<(), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("beringia setup: {e}"))?;
    // stderr is read beside stdout: a build writes a lot there
    let err = child.stderr.take().map(|e| {
        std::thread::spawn(move || {
            let mut last = String::new();
            for l in BufReader::new(e).lines().map_while(Result::ok) {
                if !l.trim().is_empty() {
                    last = l.trim().to_string();
                }
            }
            last
        })
    });
    if let Some(out) = child.stdout.take() {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(l) = parse_setup_line(&l) {
                line(l);
            }
        }
    }
    let status = child.wait().map_err(|e| format!("beringia setup: {e}"))?;
    let last = err.and_then(|h| h.join().ok()).unwrap_or_default();
    if status.success() {
        Ok(())
    } else if last.is_empty() {
        Err(format!("beringia setup: exit {}", status.code().unwrap_or(-1)))
    } else {
        Err(last)
    }
}

/// Where the user's key is kept in the distribution, under the home directory (setup's secrets folder).
pub const KEY_FILE: &str = "beringia-work/secrets/dsmos-osk.txt";

/// The shell commands that put what comes on standard input into [`KEY_FILE`], readable by its owner alone, and
/// print the file's path. No quote and no `$`: wsl.exe hands the line to a shell of its own first.
pub fn key_script() -> &'static str {
    "umask 077; mkdir -p ~/beringia-work/secrets && cat > ~/beringia-work/secrets/dsmos-osk.txt && echo \
     ~/beringia-work/secrets/dsmos-osk.txt"
}

/// The distribution an install makes: the one the panel was pointed at, else the runtime's own name.
pub fn install_distro(c: &WslCommand) -> String {
    c.distro.clone().unwrap_or_else(|| RUNTIME_DISTRO.to_string())
}

/// What Windows says about the machine now.
#[cfg(windows)]
fn host_event(c: &WslCommand, removed: bool) -> Event {
    use super::install::Host as _;
    let h = super::install::Windows {
        pause: Arc::new(AtomicBool::new(false)),
        cli: c.cli.clone(),
    };
    let kernel = h.kernel();
    Event::Host(crate::model::install::Host {
        wsl: kernel.is_some(),
        distro: h.has_distro(&install_distro(c)),
        kernel,
        reserved_gib: h.reserved_gib(),
        memory_gb: host_memory_gb(),
        name: install_distro(c),
        removed,
    })
}

/// One line of `beringia macos install --json`.
pub fn parse_install_line(line: &str) -> Option<Event> {
    serde_json::from_str(line.trim()).ok().map(Event::MacosInstall)
}

/// What the card must still be told when `beringia macos install` has ended: nothing when its last line was the last
/// step done or a failure; otherwise a failure of the step it was in (or "unpack" before any), with the end of what it
/// wrote on stderr (sudo's question for a password, a traceback) or its exit.
pub fn install_end(last: Option<&MacosInstall>, exit_ok: bool, stderr: &str) -> Option<MacosInstall> {
    if last.is_some_and(|l| l.finished() || l.failed()) {
        return None;
    }
    let tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    let why = match tail.last() {
        Some(l) => l.trim().to_string(),
        None if exit_ok => "beringia macos install ended before its last step".into(),
        None => "beringia macos install failed".into(),
    };
    Some(MacosInstall {
        step: last.map_or_else(|| "unpack".into(), |l| l.step.clone()),
        state: "failed".into(),
        progress: 0.0,
        message: why,
    })
}

/// A Windows path as WSL sees it (C:\\a\\b → /mnt/c/a/b), or None for one that is not on a drive letter.
pub fn wsl_path(p: &str) -> Option<String> {
    let mut c = p.chars();
    let (drive, colon) = (c.next()?, c.next()?);
    if !drive.is_ascii_alphabetic() || colon != ':' {
        return None;
    }
    let rest: String = c.collect::<String>().replace('\\', "/");
    Some(format!("/mnt/{}{}", drive.to_ascii_lowercase(), rest))
}

/// The macOS update over the user's system: the snapshot the user keeps first (kind "update"), the disk attached,
/// then `beringia macos install` with Apple's package (it unpacks it, restores the cryptexes, writes the system).
fn install_macos_update(c: &WslCommand, t: &Sender<Event>, snapshot: bool) {
    let fail = |step: &str, message: String| {
        let _ = t.send(Event::MacosInstall(crate::model::updates::MacosInstall {
            step: step.into(),
            state: "failed".into(),
            progress: 0.0,
            message,
        }));
    };
    #[cfg(windows)]
    {
        if snapshot {
            if let Err(e) = change_chain(c, t, |ch| ch.take(&local_id(), "update")) {
                return fail("snapshot", e);
            }
        }
        if let Some(p) = c
            .output(&["config", "get", "disk.vhdx"])
            .map(|o| o.trim().to_string())
            .filter(|p| !p.is_empty())
        {
            if let Err(e) = crate::disk::attach(std::path::Path::new(&p)) {
                return fail("unpack", format!("the system disk: {e}"));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = snapshot;
    let item = crate::manifest::macos_update();
    let Some(zip) = crate::manifest::download_dir().map(|d| d.join(&item.file)) else {
        return fail("unpack", "no download folder".into());
    };
    let zip = zip.to_string_lossy().into_owned();
    let zip = wsl_path(&zip).unwrap_or(zip);
    let args = [
        "macos",
        "install",
        "--zip",
        &zip,
        "--build",
        crate::manifest::MACOS_BUILD,
        "--json",
    ];
    let child = c
        .command(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(ch) => ch,
        Err(e) => return fail("unpack", format!("wsl.exe: {e}")),
    };
    // stderr on its own thread: a full pipe would stop the install while its stdout is read here
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut e, &mut s);
            s
        })
    });
    let mut last = None;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(Event::MacosInstall(m)) = parse_install_line(&line) {
                last = Some(m.clone());
                let _ = t.send(Event::MacosInstall(m));
            }
        }
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    let stderr = err.and_then(|h| h.join().ok()).unwrap_or_default();
    if let Some(e) = install_end(last.as_ref(), ok, &stderr) {
        let _ = t.send(Event::MacosInstall(e));
    }
}

/// `beringia status --json`.
/// macOS's `sw_vers` (ProductVersion, BuildVersion) as the Version event.
pub fn parse_sw_vers(text: &str) -> Option<Event> {
    let field = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    Some(Event::Version {
        product: field("ProductVersion:")?,
        build: field("BuildVersion:")?,
    })
}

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

/// Parse optional `v1.1.0` SSV / SIP / AMFI / OTA rollback fields from `beringia status --json`.
pub fn parse_system_integrity(text: &str) -> Option<Event> {
    let v: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    if v.get("sealed_root").is_none() && v.get("ota_notice").is_none() && v.get("sip_enabled").is_none() {
        return None;
    }
    let si: crate::model::machine::SystemIntegrity = serde_json::from_value(v).ok()?;
    Some(Event::SystemIntegrity(si))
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

/// The run queue's reader that dev.queue names, as a command: a Python file (r0's `runq-list.py`) through
/// `python3 -I`, any other a program of its own.
pub fn queue_reader(c: &WslCommand, reader: &str) -> Command {
    if reader.ends_with(".py") {
        c.program("python3", &["-I", reader])
    } else {
        c.program(reader, &[])
    }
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

/// Parse `beringia gpus --json` into host GPU adapter options (v0.4.0).
pub fn parse_gpus(text: &str) -> Vec<super::GpuOption> {
    serde_json::from_str(text.trim()).unwrap_or_default()
}

/// Parse `beringia apps list --json` into installed macOS app descriptors (v0.5.0).
pub fn parse_guest_apps(text: &str) -> Vec<super::GuestApp> {
    serde_json::from_str(text.trim()).unwrap_or_default()
}

/// Parse `beringia usb list --json` into Windows USB device descriptors (v0.6.0).
pub fn parse_usb_devices(text: &str) -> Vec<super::UsbDevice> {
    serde_json::from_str(text.trim()).unwrap_or_default()
}

pub struct WslBackend {
    cmd: WslCommand,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    /// called after each event reaches `rx`: the window's repaint (the events come from other threads)
    waker: Waker,
    /// the installer's downloads: true to fetch, false to pause (downloads_loop)
    downloads: Sender<bool>,
    /// set to stop the first-run install's downloads for now (backend/install.rs)
    pause: Arc<AtomicBool>,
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
            // developer mode's run queue: the config key dev.queue names its reader, r0's runq-list.py (read with
            // the doctor)
            let mut queue: Option<String> = None;
            let mut ticks = 0u32;
            loop {
                let probe = run_of(c.command(&["status", "--json"]));
                let cli_missing = probe == Err(Some(NOT_FOUND));
                let raw_status = probe.ok();
                let integrity = raw_status.as_deref().and_then(parse_system_integrity);
                let status = raw_status.as_deref().and_then(parse_status);
                let up = status.is_some();
                if t.send(Event::Wsl { up, cli_missing }).is_err() {
                    return; // the backend is gone
                }
                if let Some(si) = integrity {
                    let _ = t.send(si);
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
                                // macOS's own version & installed apps, asked once per run
                                let (c2, t2) = (c.clone(), t.clone());
                                std::thread::spawn(move || {
                                    let v = c2.output(&["exec", "-n", "--", "/usr/bin/sw_vers"]);
                                    if let Some(e) = v.as_deref().and_then(parse_sw_vers) {
                                        let _ = t2.send(e);
                                    }
                                    let df =
                                        c2.output(&["exec", "-n", "--", "/bin/df", "-k", "/", "/System/Volumes/Data"]);
                                    if let Some(e) = df.as_deref().and_then(parse_macos_df) {
                                        let _ = t2.send(e);
                                    }
                                    if let Some(apps_raw) = c2.output(&["apps", "list", "--json"]) {
                                        let list = parse_guest_apps(&apps_raw);
                                        if !list.is_empty() {
                                            let _ = t2.send(Event::Apps { list });
                                        }
                                    }
                                });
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
                    // after the first answer (or none) of beringia: the page asks both before it offers an install
                    #[cfg(windows)]
                    let _ = t.send(host_event(&c, false));
                    #[cfg(windows)]
                    let _ = t.send(Event::AudioOutputs {
                        names: beringia_windows::sound::win::output_devices(),
                    });
                    #[cfg(windows)]
                    let _ = t.send(Event::AudioInputs {
                        names: beringia_windows::sound::win::input_devices(),
                    });
                }
                if up && since_doctor >= DOCTOR_EVERY {
                    if let Some(e) = read_config(&c) {
                        let _ = t.send(e);
                    }
                    if let Some(checks) = c.output(&["doctor", "--json"]).and_then(|o| parse_doctor(&o).ok()) {
                        let _ = t.send(Event::Doctor { checks });
                    }
                    if let Some(out) = c.output(&["gpus", "--json"]) {
                        let _ = t.send(Event::Gpus { list: parse_gpus(&out) });
                    }
                    // BERINGIA_DEV_QUEUE (beringia-ui.exe's own environment) wins over the config key
                    queue = std::env::var("BERINGIA_DEV_QUEUE")
                        .ok()
                        .or_else(|| c.output(&["config", "get", "dev.queue"]))
                        .map(|o| o.trim().to_string())
                        .filter(|p| !p.is_empty());
                    since_doctor = Duration::ZERO;
                }
                ticks += 1;
                if let (true, Some(q)) = (up && ticks.is_multiple_of(2), queue.as_deref()) {
                    if let Some(qu) = output_of(queue_reader(&c, q)).and_then(|o| parse_queue(&o)) {
                        let _ = t.send(Event::Queue(qu));
                    }
                }
                std::thread::sleep(STATUS_EVERY);
                since_doctor += STATUS_EVERY;
            }
        });
        let (downloads, want) = channel();
        {
            let t = tx.clone();
            std::thread::spawn(move || downloads_loop(want, t));
        }
        WslBackend {
            cmd,
            tx,
            rx,
            waker,
            downloads,
            pause: Arc::new(AtomicBool::new(false)),
        }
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
                let _ = t.send(Event::Wsl {
                    up: false,
                    cli_missing: false,
                });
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
/// desktop scaled to 360 px twice a second. Opened again while it is missing (the relay starts with the desktop), and
/// 2 s after it was stopped: the next relay takes the same section over (crates/relay/src/section.rs), and a stopped
/// one is not held open in a loop.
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
        let sec_name = match c.instance_id() {
            0 => "beringia-vail2".to_string(),
            n => format!("beringia-vail2-{n}"),
        };
        match Section::open(&object_name(id, &sec_name)) {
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
                drop(sec);
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(_) => std::thread::sleep(Duration::from_secs(2)),
        }
    }
}

/// Probe shell snippet locating the auto-installed macOS system disk inside WSL across both the current user's
/// `$HOME` and the runtime distro's `/home/beringia` account (fixing Storage panel showing empty when `wsl.exe` runs
/// as `root`, v0.4.0).
pub const WSL_DISK_PROBE: &str = r#"for f in "${BERINGIA_WORK:-$HOME/beringia-work}/system/macos.img" "$HOME/beringia-work/system/macos.img" /home/beringia/beringia-work/system/macos.img /home/*/beringia-work/system/macos.img /home/beringia/beringia-work/assets/*/system.own.img /home/*/beringia-work/assets/*/system.own.img; do [ -f "$f" ] && stat -c '%s %b %n' "$f" 2>/dev/null && exit 0; done; exit 1"#;

/// Parse `stat -c '%s %b %n'` output into `(path, logical_size_bytes, physical_used_bytes)`.
/// Parse macOS `/bin/df -k / /System/Volumes/Data` output into `Event::DiskUsage`.
pub fn parse_macos_df(text: &str) -> Option<Event> {
    let mut system = 0u64;
    let mut data_used = 0u64;
    let mut free = 0u64;
    let mut seen = false;
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let used_kb = cols[2].parse::<u64>().ok()?;
        let avail_kb = cols[3].parse::<u64>().ok()?;
        let mount = cols.last().copied().unwrap_or("");
        seen = true;
        free = avail_kb.saturating_mul(1024);
        if mount == "/" {
            system = used_kb.saturating_mul(1024);
        } else if mount == "/System/Volumes/Data" {
            data_used = used_kb.saturating_mul(1024);
        }
    }
    seen.then_some(Event::DiskUsage {
        system,
        apps: 0,
        docs: 0,
        other: data_used,
        free,
    })
}

pub fn parse_wsl_disk_stat(out: &str) -> Option<(String, u64, u64)> {
    let mut parts = out.trim().splitn(3, ' ');
    let sz = parts.next()?.parse::<u64>().ok()?;
    let blk = parts.next()?.parse::<u64>().ok()?;
    let path = parts.next()?.trim();
    if path.is_empty() {
        return None;
    }
    Some((path.to_string(), sz, blk.saturating_mul(512)))
}

/// The system disk and its drive, every 10 s: the VHDX named by the config (disk.vhdx, read again each minute), its
/// kind and sizes, the drive's free space and how much the file grew in the last hour (the low-space warning).
#[cfg(windows)]
fn disk_loop(c: WslCommand, t: Sender<Event>) {
    use std::collections::VecDeque;
    use std::time::Instant;
    let mut path = String::new();
    // the chain's files below the top (snapshots): their space counts as the disk's
    let mut below: Vec<String> = Vec::new();
    let mut read_at: Option<Instant> = None;
    let mut grown: VecDeque<(Instant, u64)> = VecDeque::new();
    loop {
        if read_at.is_none_or(|r| r.elapsed() >= Duration::from_secs(60)) {
            if let Some(o) = c.output(&["config", "get", "disk.vhdx"]) {
                path = o.trim().to_string();
            }
            if let Some((ch, auto)) = chain(&c) {
                send_snapshots(&t, &ch, auto);
                below = ch.files[..ch.files.len() - 1].to_vec();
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
                        used_bytes: i.physical_size
                            + below
                                .iter()
                                .filter_map(|f| crate::vhdx::info(std::path::Path::new(f)).ok())
                                .map(|x| x.physical_size)
                                .sum::<u64>(),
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
        } else if let Some(out) = output_of(c.exec_raw("sh", &["-c", WSL_DISK_PROBE])) {
            if let Some((img_path, sz, used)) = parse_wsl_disk_stat(&out) {
                let now = Instant::now();
                grown.push_back((now, used));
                while grown
                    .front()
                    .is_some_and(|(at, _)| now.duration_since(*at) > Duration::from_secs(3600))
                {
                    grown.pop_front();
                }
                if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                    let local_p = std::path::PathBuf::from(&local);
                    if let Ok(l) = crate::disk::location(&local_p) {
                        let first = grown.front().map(|g| g.1).unwrap_or(used);
                        let drive = local_p.to_string_lossy().chars().take(2).collect::<String>();
                        let _ = t.send(Event::HostDisk {
                            drive,
                            free_bytes: l.free,
                            growth_last_hour: used.saturating_sub(first),
                        });
                    }
                }
                if t.send(Event::Disk {
                    path: format!("{img_path} (WSL)"),
                    present: true,
                    sparse: true,
                    size_bytes: sz,
                    used_bytes: used,
                })
                .is_err()
                {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// Notify a running `beringia-windows.exe` desktop window to hot-switch display mode live without restarting macOS.
#[cfg(windows)]
fn notify_window_mode(instance: u32, mode: &str) {
    use windows::core::w;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetPropW, PostMessageW, RegisterWindowMessageW};
    let code: usize = match mode {
        "borderless" => 1,
        "windows" => 2,
        _ => 0,
    };
    // SAFETY: enumerate top-level BeringiaDesktop windows (including hidden ones in Coherence mode) and post message
    unsafe {
        let msg = RegisterWindowMessageW(w!("BeringiaMode"));
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("BeringiaDesktop"), None) {
            if h.0.is_null() {
                break;
            }
            let prop = GetPropW(h, w!("BeringiaInstance")).0 as usize;
            if prop == instance as usize + 1 {
                let _ = PostMessageW(Some(h), msg, WPARAM(code), LPARAM(0));
            }
            prev = Some(h);
        }
    }
}

/// Notify a running `beringia-ui.exe --window` desktop window to switch Hybrid re-dock policy live.
#[cfg(windows)]
fn notify_window_redock(instance: u32, redock: &str) {
    use windows::core::w;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetPropW, PostMessageW, RegisterWindowMessageW};
    let code: usize = usize::from(redock == "explicit");
    // SAFETY: enumerate top-level BeringiaDesktop windows and post registered message
    unsafe {
        let msg = RegisterWindowMessageW(w!("BeringiaRedock"));
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("BeringiaDesktop"), None) {
            if h.0.is_null() {
                break;
            }
            let prop = GetPropW(h, w!("BeringiaInstance")).0 as usize;
            if prop == instance as usize + 1 {
                let _ = PostMessageW(Some(h), msg, WPARAM(code), LPARAM(0));
            }
            prev = Some(h);
        }
    }
}

/// Focus an already-running `BeringiaDesktop` window for `instance` (preventing duplicate `--window` processes
/// fighting over the single VAIL2 control connection and displays-agent link). Returns `true` if one already exists.
#[cfg(windows)]
fn focus_existing_desktop(instance: u32) -> bool {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetPropW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    // SAFETY: enumerate top-level BeringiaDesktop windows (including hidden ones in Coherence mode)
    unsafe {
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("BeringiaDesktop"), None) {
            if h.0.is_null() {
                break;
            }
            let prop = GetPropW(h, w!("BeringiaInstance")).0 as usize;
            if prop == instance as usize + 1 {
                if IsWindowVisible(h).as_bool() {
                    if IsIconic(h).as_bool() {
                        let _ = ShowWindow(h, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(h);
                }
                return true;
            }
            prev = Some(h);
        }
    }
    false
}

/// The desktop's window: `beringia-ui.exe --window` (self, or `BERINGIA_DESKTOP_EXE`) for WSL's VM (ADR 0020).
fn open_desktop(c: &WslCommand, t: &Sender<Event>) {
    #[cfg(windows)]
    {
        let inst = c.instance_id();
        if focus_existing_desktop(inst) {
            return;
        }
        let override_exe = std::env::var_os("BERINGIA_DESKTOP_EXE").map(std::path::PathBuf::from);
        let exe = override_exe.clone().or_else(|| std::env::current_exe().ok());
        let vm = vm_id(c);
        // the keyboard and wheel settings of the configuration page (G4)
        let prefs = c
            .output(&["config", "show", "--json"])
            .and_then(|o| crate::model::settings::Config::from_cli(&o, None, 0))
            .map(|cfg| cfg.desktop_args())
            .unwrap_or_default();
        // the window's mode (display.mode) as `beringia desktop` gives it, so that a reopened window is the same one:
        // borderless, with its way to beringia-displays-agent
        let mode: Vec<String> = c
            .output(&["desktop", "--window-args"])
            .map(|o| {
                o.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        match (exe, vm) {
            (Some(exe), Some(vm)) if !vm.is_empty() => {
                let mut cmd = Command::new(&exe);
                let is_legacy_windows_bin = exe
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("beringia-windows.exe"));
                if override_exe.is_none() || !is_legacy_windows_bin {
                    cmd.arg("--window");
                }
                let inst_s = inst.to_string();
                if cmd
                    .args(["--instance", &inst_s, "--vm", &vm])
                    .args(&prefs)
                    .args(&mode)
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

/// The installer's downloads (download.rs, manifest.rs): Apple's update package, then the KDK, one at a time into the
/// download folder; their state once a second while one runs, and when asked.
fn downloads_loop(want: Receiver<bool>, t: Sender<Event>) {
    use crate::download::{Fetch, State};
    let Some(dir) = crate::manifest::download_dir() else {
        return;
    };
    let mut fetches: Vec<Fetch> = [crate::manifest::macos_update(), crate::manifest::kdk()]
        .into_iter()
        .map(|i| Fetch::new(i, &dir))
        .collect();
    let mut on = false;
    let send = |f: &mut Fetch| -> State {
        let st = f.poll();
        let (state, done, total, error) = match &st {
            State::Idle => ("idle", 0, f.item.size, String::new()),
            State::Running { done, total } => ("running", *done, *total, String::new()),
            State::Paused { done, total } => ("paused", *done, *total, String::new()),
            State::Done => ("done", f.item.size, f.item.size, String::new()),
            State::Failed(e) => ("failed", 0, f.item.size, e.clone()),
        };
        let _ = t.send(Event::Download {
            name: f.item.name.clone(),
            state: state.into(),
            done,
            total,
            error,
        });
        st
    };
    for f in fetches.iter_mut() {
        send(f);
    }
    loop {
        match want.recv_timeout(Duration::from_secs(1)) {
            Ok(v) => on = v,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Err(_) => {}
        }
        if !on {
            for f in fetches.iter_mut() {
                f.pause();
            }
        }
        // the first that is not done runs; the others wait
        let mut started = false;
        for f in fetches.iter_mut() {
            let st = send(f);
            if on && !started && !matches!(st, State::Done) {
                started = true;
                match st {
                    State::Failed(_) => on = false,
                    State::Running { .. } => {}
                    _ => {
                        if let Err(e) = f.start() {
                            let _ = t.send(Event::Log {
                                lines: vec![format!("download: {e}")],
                            });
                            on = false;
                        }
                    }
                }
            }
        }
    }
}

/// Beringia's own update (selfupdate.rs): its newest release asked for, and with `install` its program fetched next to
/// this one, checked against the release's SHA256SUMS and put in its place (it runs from the next start). Windows'
/// curl.exe fetches, as for the installer's downloads.
#[cfg(windows)]
fn beringia_update(c: &WslCommand, t: &Sender<Event>, install: bool) {
    use crate::selfupdate;
    use std::os::windows::process::CommandExt;
    let current = env!("CARGO_PKG_VERSION");
    let send = |new: Option<String>, progress: String| {
        let _ = t.send(Event::Updates(crate::model::updates::Updates {
            beringia_version: current.into(),
            beringia_up_to_date: new.is_none() && progress.is_empty(),
            beringia_new: new,
            beringia_progress: progress,
            macos_available: None,
        }));
    };
    let curl = |url: &str, out: Option<&std::path::Path>| -> Result<String, String> {
        let mut c = Command::new("curl.exe");
        c.args([
            "-s",
            "-L",
            "--max-time",
            "600",
            "-H",
            "Accept: application/vnd.github+json",
        ])
        .arg("-H")
        .arg(format!("User-Agent: beringia/{current}"))
        .creation_flags(0x0800_0000);
        if let Some(o) = out {
            c.arg("-f").arg("-o").arg(o);
        }
        let o = c.arg(url).output().map_err(|e| format!("curl.exe: {e}"))?;
        if !o.status.success() {
            return Err(format!("curl.exe {url}: exit {}", o.status.code().unwrap_or(-1)));
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let json = match curl(&selfupdate::latest_url(), None) {
        Ok(j) => j,
        Err(e) => return send(None, e),
    };
    let offer = match selfupdate::offer(current, &json) {
        Ok(o) => o,
        Err(e) => return send(None, e),
    };
    let Some(o) = offer else {
        return send(None, String::new());
    };
    if !install {
        return send(Some(o.version), String::new());
    }
    send(Some(o.version.clone()), "downloading".into());
    let result = (|| -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
        let sums = curl(&o.sums_url, None)?;
        let sum = selfupdate::sum_for(&sums, &o.exe_name)
            .ok_or_else(|| format!("{} names no {}", selfupdate::SUMS, o.exe_name))?;
        // Stage verified update binaries in a user-writable folder first so installing into C:\Program Files\Beringia
        // can elevate cleanly with a single UAC prompt (ADR 0020).
        let stage_dir = crate::manifest::download_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("update");
        std::fs::create_dir_all(&stage_dir).map_err(|e| format!("{}: {e}", stage_dir.display()))?;
        let new_ui = stage_dir.join("beringia-ui.exe.new");
        curl(&o.exe_url, Some(&new_ui))?;
        if let Err(e) = selfupdate::check(&new_ui, &sum) {
            let _ = std::fs::remove_file(&new_ui);
            return Err(e);
        }
        let mut new_cli: Option<std::path::PathBuf> = None;
        if let Some((cli_name, cli_url)) = &o.cli {
            if let Some(cli_sum) = selfupdate::sum_for(&sums, cli_name) {
                let cli_tmp = stage_dir.join("beringia.exe.new");
                if curl(cli_url, Some(&cli_tmp)).is_ok() {
                    if selfupdate::check(&cli_tmp, &cli_sum).is_ok() {
                        new_cli = Some(cli_tmp);
                    } else {
                        let _ = std::fs::remove_file(&cli_tmp);
                    }
                }
            }
        }
        let install_dir = exe
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(crate::program::default_install_dir);
        let protected =
            crate::program::is_protected_dir(&install_dir) || !crate::program::is_writable_dir(&install_dir);
        if protected {
            let args = crate::program::InstallProgramArgs {
                program_dir: install_dir,
                ui_src: new_ui.clone(),
                cli_src: new_cli.clone(),
                daemon_src: None,
                add_path: true,
                machine: true,
            };
            crate::program::install_maybe_elevated(&args)?;
            let _ = std::fs::remove_file(&new_ui);
            if let Some(c) = new_cli {
                let _ = std::fs::remove_file(c);
            }
        } else {
            let mut local_new = exe.as_os_str().to_owned();
            local_new.push(".new");
            let local_new = std::path::PathBuf::from(local_new);
            std::fs::copy(&new_ui, &local_new).map_err(|e| format!("{}: {e}", local_new.display()))?;
            let _ = std::fs::remove_file(&new_ui);
            selfupdate::swap(&exe, &local_new).map_err(|e| format!("{}: {e}", exe.display()))?;
            if let Some(cli_tmp) = new_cli {
                let _ = std::fs::copy(&cli_tmp, install_dir.join("beringia.exe"));
                let _ = std::fs::remove_file(&cli_tmp);
            }
        }
        // what runs in WSL: the release's runtime for this machine's kernel (or fallback to any runtime package in the
        // release; `beringia setup --only runtime.link` builds the kernel tree + apfs.ko if not pre-bundled)
        let kernel = output_of(c.program("uname", &["-r"])).map(|k| k.trim().to_string());
        let Some((name, url, _, _)) = kernel
            .as_deref()
            .and_then(|k| selfupdate::runtime_asset_or_fallback(&json, &o.version, k))
        else {
            let _ = t.send(Event::Log {
                lines: vec![format!(
                    "update: the release has no runtime package for WSL's kernel {}",
                    kernel.unwrap_or_default()
                )],
            });
            return Ok(());
        };
        let sum = selfupdate::sum_for(&sums, &name).ok_or_else(|| format!("{} names no {name}", selfupdate::SUMS))?;
        let dir = crate::manifest::download_dir().ok_or("no download folder")?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let pkg = dir.join(&name);
        curl(&url, Some(&pkg))?;
        selfupdate::check(&pkg, &sum)?;
        let pkg_w = pkg.to_string_lossy().into_owned();
        let pkg_w = wsl_path(&pkg_w).unwrap_or(pkg_w);
        let script = selfupdate::runtime_script(&pkg_w, "", "/sys/class/beringia");
        let o2 = c
            .root("sh", &["-c", &script])
            .output()
            .map_err(|e| format!("wsl.exe: {e}"))?;
        if !o2.status.success() {
            return Err(format!("the runtime: {}", String::from_utf8_lossy(&o2.stderr).trim()));
        }
        output_of(c.command(&["setup", "--only", "runtime.link", "--json"]))
            .ok_or("the runtime is in place, but `beringia setup --only runtime.link` failed")?;
        let _ = std::fs::remove_file(&pkg);
        Ok(())
    })();
    match result {
        Ok(()) => send(Some(o.version), "ready".into()),
        Err(e) => send(Some(o.version), e),
    }
}

#[cfg(not(windows))]
fn beringia_update(_: &WslCommand, _: &Sender<Event>, _: bool) {}

/// The snapshot chain of the disk beringia config names (snapshots.rs), and whether automatic snapshots are on.
#[cfg(windows)]
fn chain(c: &WslCommand) -> Option<(crate::snapshots::Chain, bool)> {
    use crate::snapshots::{base_of, chain_of, record_path};
    let top = c.output(&["config", "get", "disk.vhdx"])?.trim().to_string();
    if top.is_empty() {
        return None;
    }
    let rec = std::fs::read_to_string(record_path(&base_of(&top))).ok();
    let auto = c
        .output(&["config", "get", "disk.auto_snapshots"])
        .is_none_or(|o| o.trim() != "false");
    Some((chain_of(&top, rec.as_deref()), auto))
}

/// The page's list: newest first, each with the space the changes after it take.
#[cfg(windows)]
fn send_snapshots(t: &Sender<Event>, ch: &crate::snapshots::Chain, auto: bool) {
    let list = ch
        .snaps
        .iter()
        .enumerate()
        .rev()
        .map(|(i, s)| super::Snapshot {
            name: String::new(),
            when: crate::snapshots::when(&s.id),
            size_bytes: crate::vhdx::info(std::path::Path::new(&ch.files[i + 1]))
                .map(|x| x.physical_size)
                .unwrap_or(0),
            id: s.id.clone(),
            kind: s.kind.clone(),
        })
        .collect();
    let _ = t.send(Event::Snapshots { auto, list });
}

/// Now as a snapshot id, YYYYMMDD-HHMMSS in local time.
#[cfg(windows)]
fn local_id() -> String {
    // SAFETY: no arguments; returns the time by value
    let n = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        n.wYear, n.wMonth, n.wDay, n.wHour, n.wMinute, n.wSecond
    )
}

/// Change the chain (macOS off): the disk detached from WSL, the steps run, the record and disk.vhdx written, the
/// page told. A failed step leaves the record as it was.
#[cfg(windows)]
fn change_chain(
    c: &WslCommand,
    t: &Sender<Event>,
    f: impl FnOnce(&mut crate::snapshots::Chain) -> Vec<crate::snapshots::Op>,
) -> Result<(), String> {
    let (mut ch, auto) = chain(c).ok_or("no system disk (disk.vhdx)")?;
    let _ = crate::disk::detach(std::path::Path::new(ch.top()));
    let ops = f(&mut ch);
    crate::snapshots::run(&ops)?;
    let rec = crate::snapshots::record_path(&ch.files[0]);
    std::fs::write(&rec, ch.to_json()).map_err(|e| format!("{rec}: {e}"))?;
    if c.output(&["config", "set", "disk.vhdx", ch.top()]).is_none() {
        return Err(format!("config set disk.vhdx {} failed", ch.top()));
    }
    send_snapshots(t, &ch, auto);
    Ok(())
}

/// The snapshot buttons.
fn snapshot_action(c: &WslCommand, t: &Sender<Event>, a: Action) {
    #[cfg(windows)]
    {
        let r = change_chain(c, t, |ch| match &a {
            Action::TakeSnapshot => ch.take(&local_id(), "manual"),
            Action::RestoreSnapshot(id) => match ch.snaps.iter().position(|s| &s.id == id) {
                Some(i) => ch.restore(i, &local_id()),
                None => Vec::new(),
            },
            Action::DeleteSnapshot(id) => match ch.snaps.iter().position(|s| &s.id == id) {
                Some(i) => ch.delete(i),
                None => Vec::new(),
            },
            _ => Vec::new(),
        });
        if let Err(e) = r {
            let _ = t.send(Event::Log {
                lines: vec![format!("snapshot: {e}")],
            });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (c, a);
        let _ = t.send(Event::Log {
            lines: vec!["snapshot: the system disk's snapshots are Windows'".into()],
        });
    }
}

/// Move the disk (with its snapshots and their record) to a folder, or grow it.
fn disk_action(c: &WslCommand, t: &Sender<Event>, a: Action) {
    let log = |line: String| {
        let _ = t.send(Event::Log {
            lines: vec![format!("disk: {line}")],
        });
    };
    #[cfg(windows)]
    {
        use std::path::{Path, PathBuf};
        let Some((ch, auto)) = chain(c) else {
            return log("no system disk (disk.vhdx)".into());
        };
        let _ = crate::disk::detach(Path::new(ch.top()));
        match a {
            Action::MoveDisk(dir) => {
                let rec = crate::snapshots::record_path(&ch.files[0]);
                let mut files: Vec<PathBuf> = ch.files.iter().map(PathBuf::from).collect();
                if Path::new(&rec).exists() {
                    files.push(PathBuf::from(&rec));
                }
                let mut last = 0;
                let r = crate::disk::move_files(&files, Path::new(&dir), &mut |done, total| {
                    let pct = (done * 100).checked_div(total).unwrap_or(0);
                    if pct >= last + 10 {
                        last = pct;
                        log(format!("moving: {pct} %"));
                    }
                });
                if let Err(e) = r {
                    return log(format!("not moved: {e}"));
                }
                let m = ch.moved_to(&dir);
                let rec = crate::snapshots::record_path(&m.files[0]);
                if m.files.len() > 1 {
                    if let Err(e) = std::fs::write(&rec, m.to_json()) {
                        log(format!("{rec}: {e}"));
                    }
                }
                if c.output(&["config", "set", "disk.vhdx", m.top()]).is_none() {
                    return log(format!("moved, but config set disk.vhdx {} failed", m.top()));
                }
                log(format!("moved to {dir}"));
                send_snapshots(t, &m, auto);
            }
            Action::CompactDisk => {
                // what macOS trimmed is unallocated in the files; CompactVirtualDisk gives it back to the drive
                let before: u64 = ch
                    .files
                    .iter()
                    .filter_map(|f| crate::vhdx::info(Path::new(f)).ok())
                    .map(|i| i.physical_size)
                    .sum();
                for f in ch.files.iter().rev() {
                    let mut last = 0;
                    if let Err(e) = crate::vhdx::compact(Path::new(f), &mut |done, total| {
                        let pct = (done * 100).checked_div(total).unwrap_or(0);
                        if pct >= last + 25 {
                            last = pct;
                            log(format!("compacting {}: {pct} %", f.rsplit('\\').next().unwrap_or(f)));
                        }
                    }) {
                        return log(format!("not compacted: {e}"));
                    }
                }
                let after: u64 = ch
                    .files
                    .iter()
                    .filter_map(|f| crate::vhdx::info(Path::new(f)).ok())
                    .map(|i| i.physical_size)
                    .sum();
                log(format!(
                    "compacted: {} MB given back",
                    before.saturating_sub(after) >> 20
                ));
            }
            Action::GrowDisk(bytes) => {
                // ResizeVirtualDisk does not take a differencing disk: the snapshots go first
                if ch.files.len() > 1 {
                    return log("not grown: delete the snapshots first".into());
                }
                if let Err(e) = crate::vhdx::resize(Path::new(ch.top()), bytes) {
                    return log(format!("not grown: {e}"));
                }
                // macOS grows its container after its next start (`beringia desktop` runs `beringia disk grow`)
                let _ = c.output(&["config", "set", "disk.grow_pending", "true"]);
                log(format!(
                    "grown to {} GB; macOS takes it after its next start",
                    bytes >> 30
                ));
            }
            _ => {}
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (c, a);
        log("the system disk is Windows'".into());
    }
}

/// At Start, automatic snapshots on and none today: one, then the automatic ones beyond seven deleted.
#[cfg(windows)]
fn daily_snapshot(c: &WslCommand, t: &Sender<Event>) {
    let Some((ch, true)) = chain(c) else { return };
    let id = local_id();
    if !ch.wants_daily(&id[..8]) {
        return;
    }
    if let Err(e) = change_chain(c, t, |ch| {
        let mut ops = ch.take(&id, "daily");
        ops.extend(ch.prune(7));
        ops
    }) {
        let _ = t.send(Event::Log {
            lines: vec![format!("snapshot: the day's was not taken: {e}")],
        });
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

/// Run `beringia start --json` and reconcile against `beringia status --json` if it exits without a terminal phase
/// (e.g. external `beringia stop` or unexpected exit), so the panel never stays wedged in `Power::Starting`.
fn run_start_stream(c: &WslCommand, t: &Sender<Event>) {
    let mut saw_terminal = false;
    let child = c
        .command(&["start", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        let _ = t.send(Event::Wsl {
            up: false,
            cli_missing: false,
        });
        return;
    };
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(e) = parse_start_line(&line) {
                if matches!(
                    &e,
                    Event::Phase {
                        state: PhaseState::Failed,
                        ..
                    } | Event::Phase {
                        phase: Phase::Desktop,
                        state: PhaseState::Done,
                        ..
                    }
                ) {
                    saw_terminal = true;
                }
                if t.send(e).is_err() {
                    break;
                }
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    if !saw_terminal {
        if let Some(out) = c.output(&["status", "--json"]) {
            if let Some(Event::Status { state, run_id }) = parse_status(&out) {
                if state == "running" {
                    let _ = t.send(Event::Phase {
                        phase: Phase::Desktop,
                        state: PhaseState::Done,
                        t: 0.0,
                        run_id: Some(run_id),
                        error: None,
                        help: None,
                    });
                } else {
                    let _ = t.send(Event::Phase {
                        phase: Phase::Modules,
                        state: PhaseState::Failed,
                        t: 0.0,
                        run_id: None,
                        error: Some("启动已中止".into()),
                        help: None,
                    });
                }
            }
        }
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
        let _ = t.send(Event::Wsl {
            up: false,
            cli_missing: false,
        });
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
                    // the day's snapshot first, when they are on (G3.3: before macOS writes anything today)
                    #[cfg(windows)]
                    daily_snapshot(&c, &t);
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
                    run_start_stream(&c, &t)
                });
            }
            Action::Shutdown => self.stream(&["stop", "--json"], parse_status),
            Action::Restart => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    stream_lines(&c, &["stop", "--json"], parse_status, &t);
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
                    run_start_stream(&c, &t);
                });
            }
            Action::OpenDesktop => open_desktop(&self.cmd, &self.tx),
            Action::CreateDisk { path, size, sparse } => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || create_disk(&c, &path, size, sparse, &t));
            }
            Action::StartDownloads => {
                let _ = self.downloads.send(true);
            }
            Action::InstallMacosUpdate { snapshot } => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || install_macos_update(&c, &t, snapshot));
            }
            Action::CheckUpdates | Action::UpdateBeringia => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                let install = matches!(action, Action::UpdateBeringia);
                std::thread::spawn(move || beringia_update(&c, &t, install));
            }
            Action::PauseDownloads => {
                let _ = self.downloads.send(false);
                self.pause.store(true, Ordering::SeqCst);
            }
            #[cfg(windows)]
            Action::Install {
                dir,
                program_dir,
                add_to_path,
                key,
                package,
                reserve,
            } => {
                let (c, t, pause) = (self.cmd.clone(), self.tx.clone(), self.pause.clone());
                pause.store(false, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let req = super::install::Request {
                        dir: dir.into(),
                        program_dir: program_dir.map(Into::into),
                        add_to_path,
                        distro: install_distro(&c),
                        key,
                        package: package.map(Into::into),
                        reserve,
                    };
                    let host = super::install::Windows {
                        pause,
                        cli: c.cli.clone(),
                    };
                    super::install::run(&req, &host, &mut |l| {
                        let _ = t.send(Event::Install(l));
                    });
                    let _ = t.send(host_event(&c, false));
                });
            }
            // only the distribution this panel imported into `dir` (install::made_here)
            #[cfg(windows)]
            Action::Uninstall { dir } => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    let name = install_distro(&c);
                    let end = super::install::remove(std::path::Path::new(&dir), &name);
                    let line = match &end {
                        Ok(()) => format!("uninstall: {name} removed from WSL"),
                        Err(e) => format!("uninstall: {e}"),
                    };
                    let _ = t.send(Event::Log { lines: vec![line] });
                    let _ = t.send(host_event(&c, end.is_ok()));
                });
            }
            Action::MoveDisk(_) | Action::GrowDisk(_) | Action::CompactDisk => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || disk_action(&c, &t, action));
            }
            Action::TakeSnapshot | Action::RestoreSnapshot(_) | Action::DeleteSnapshot(_) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || snapshot_action(&c, &t, action));
            }
            Action::SetAutoSnapshots(on) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    if c.output(&["config", "set", "disk.auto_snapshots", &on.to_string()])
                        .is_none()
                    {
                        let _ = t.send(Event::Log {
                            lines: vec!["beringia: config set disk.auto_snapshots failed".into()],
                        });
                    }
                });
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
                        } else if k == "display.mode" {
                            #[cfg(windows)]
                            notify_window_mode(c.instance_id(), v);
                        } else if k == "display.redock" {
                            #[cfg(windows)]
                            notify_window_redock(c.instance_id(), v);
                        } else if beringia_windows::live_config::is_live_key(k) {
                            #[cfg(windows)]
                            let _ = beringia_windows::live_config::send(c.instance_id(), k, v);
                        }
                    }
                    // what beringia keeps, read back: a refused value shows as it was
                    if let Some(e) = read_config(&c) {
                        let _ = t.send(e);
                    }
                });
            }
            Action::ExportDiagnostics => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    #[cfg(windows)]
                    let win_dest: Option<std::path::PathBuf> = std::env::var_os("USERPROFILE").map(|u| {
                        std::path::PathBuf::from(u)
                            .join("Desktop")
                            .join(format!("beringia-diag-{}.zip", local_id()))
                    });
                    #[cfg(not(windows))]
                    let win_dest: Option<std::path::PathBuf> = None;

                    let wsl_out = win_dest.as_ref().and_then(|p| wsl_path(&p.to_string_lossy()));
                    let out = match wsl_out.as_deref() {
                        Some(p) => c.output(&["diagnostics", "export", p]),
                        None => c.output(&["diagnostics", "export"]),
                    };
                    match out {
                        Some(path) => {
                            let shown = win_dest
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| path.trim().to_string());
                            #[cfg(windows)]
                            if let Some(p) = &win_dest {
                                let _ = Command::new("explorer.exe")
                                    .arg(format!("/select,{}", p.display()))
                                    .spawn();
                            }
                            let _ = t.send(Event::DiagnosticsExport {
                                ok: true,
                                detail: shown,
                            });
                        }
                        None => {
                            let _ = t.send(Event::DiagnosticsExport {
                                ok: false,
                                detail: "beringia diagnostics export failed".into(),
                            });
                        }
                    }
                });
            }
            Action::RefreshApps => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || match c.output(&["apps", "list", "--json"]) {
                    Some(raw) => {
                        let list = parse_guest_apps(&raw);
                        let n = list.len();
                        let _ = t.send(Event::Apps { list: list.clone() });
                        let _ = t.send(Event::AppsStatus {
                            ok: true,
                            detail: format!("Found {n} macOS app(s)"),
                        });
                        if let Some(dir) = crate::apps_sync::icon_cache_dir() {
                            // Re-export whenever any app icon is missing OR looks like an old blank stub (< 1500 B).
                            let need_icons = list.iter().any(|a| {
                                let p = dir.join(crate::apps_sync::icon_png_filename(&a.bundle_id));
                                std::fs::metadata(&p).map_or(true, |m| !m.is_file() || m.len() < 1500)
                            });
                            if need_icons {
                                let _ = std::fs::create_dir_all(&dir);
                                if let Some(wsl_dir) = wsl_path(&dir.to_string_lossy()) {
                                    if c.output(&["apps", "icons", &wsl_dir]).is_some() {
                                        let _ = t.send(Event::AppIconsReady);
                                    }
                                }
                            }
                        }
                    }
                    None => {
                        let _ = t.send(Event::AppsStatus {
                            ok: false,
                            detail: "beringia apps list failed (is macOS running?)".into(),
                        });
                    }
                });
            }
            Action::LaunchGuestApp(target) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || match c.output(&["launch", &target]) {
                    Some(_) => {
                        let _ = t.send(Event::AppsStatus {
                            ok: true,
                            detail: format!("Launched {target}"),
                        });
                    }
                    None => {
                        let _ = t.send(Event::AppsStatus {
                            ok: false,
                            detail: format!("Failed to launch {target}"),
                        });
                    }
                });
            }
            Action::InstallGuestApp(path) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    let arg = wsl_path(&path).unwrap_or_else(|| path.clone());
                    match c.output(&["install-app", &arg]) {
                        Some(msg) => {
                            let _ = t.send(Event::AppsStatus {
                                ok: true,
                                detail: if msg.trim().is_empty() {
                                    format!("Installed {path}")
                                } else {
                                    msg.trim().to_string()
                                },
                            });
                            if let Some(raw) = c.output(&["apps", "list", "--json"]) {
                                let _ = t.send(Event::Apps {
                                    list: parse_guest_apps(&raw),
                                });
                            }
                        }
                        None => {
                            let _ = t.send(Event::AppsStatus {
                                ok: false,
                                detail: format!("Failed to install {path}"),
                            });
                        }
                    }
                });
            }
            Action::SyncStartMenuApps => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    let apps = c
                        .output(&["apps", "list", "--json"])
                        .map(|o| parse_guest_apps(&o))
                        .unwrap_or_default();
                    #[cfg(windows)]
                    match crate::apps_sync::sync_start_menu(&c, &apps) {
                        Ok((synced, pruned)) => {
                            let _ = t.send(Event::AppsStatus {
                                ok: true,
                                detail: format!(
                                    "Synced {synced} Start Menu shortcut(s) to Beringia Apps (removed {pruned} stale)"
                                ),
                            });
                        }
                        Err(e) => {
                            let _ = t.send(Event::AppsStatus { ok: false, detail: e });
                        }
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = (
                            apps,
                            t.send(Event::AppsStatus {
                                ok: false,
                                detail: "Start Menu shortcut sync runs on Windows".into(),
                            }),
                        );
                    }
                });
            }
            Action::Sleep => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || match c.output(&["suspend", "--json"]) {
                    Some(_) => {
                        let _ = t.send(Event::Status {
                            state: "suspended".into(),
                            run_id: String::new(),
                        });
                    }
                    None => {
                        let _ = t.send(Event::Log {
                            lines: vec!["beringia: warm suspend failed".into()],
                        });
                    }
                });
            }
            Action::Resume => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || match c.output(&["resume", "--json"]) {
                    Some(_) => {
                        let _ = t.send(Event::Status {
                            state: "running".into(),
                            run_id: String::new(),
                        });
                    }
                    None => {
                        let _ = t.send(Event::Log {
                            lines: vec!["beringia: warm resume failed".into()],
                        });
                    }
                });
            }
            Action::RefreshUsb => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || match c.output(&["usb", "list", "--json"]) {
                    Some(raw) => {
                        let list = parse_usb_devices(&raw);
                        let n = list.len();
                        let _ = t.send(Event::UsbDevices { list });
                        let _ = t.send(Event::UsbStatus {
                            ok: true,
                            detail: format!("Detected {n} USB device(s)"),
                        });
                    }
                    None => {
                        let _ = t.send(Event::UsbStatus {
                            ok: false,
                            detail: "usbipd.exe unavailable (install usbipd-win)".into(),
                        });
                    }
                });
            }
            Action::AttachUsb(busid) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || {
                    let mut args: Vec<&str> = vec!["usb", "attach", &busid, "--auto-attach"];
                    let distro = c.distro.clone();
                    if let Some(d) = distro.as_deref() {
                        args.push("--distro");
                        args.push(d);
                    }
                    match c.output(&args) {
                        Some(msg) => {
                            let _ = t.send(Event::UsbStatus {
                                ok: true,
                                detail: msg.trim().to_string(),
                            });
                            if let Some(raw) = c.output(&["usb", "list", "--json"]) {
                                let _ = t.send(Event::UsbDevices {
                                    list: parse_usb_devices(&raw),
                                });
                            }
                        }
                        None => {
                            let _ = t.send(Event::UsbStatus {
                                ok: false,
                                detail: format!("Failed to attach USB {busid} (check usbipd bind)"),
                            });
                        }
                    }
                });
            }
            Action::DetachUsb(busid) => {
                let (c, t) = (self.cmd.clone(), self.tx.clone());
                std::thread::spawn(move || match c.output(&["usb", "detach", &busid]) {
                    Some(msg) => {
                        let _ = t.send(Event::UsbStatus {
                            ok: true,
                            detail: msg.trim().to_string(),
                        });
                        if let Some(raw) = c.output(&["usb", "list", "--json"]) {
                            let _ = t.send(Event::UsbDevices {
                                list: parse_usb_devices(&raw),
                            });
                        }
                    }
                    None => {
                        let _ = t.send(Event::UsbStatus {
                            ok: false,
                            detail: format!("Failed to detach USB {busid}"),
                        });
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
