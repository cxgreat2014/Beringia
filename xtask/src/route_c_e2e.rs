// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask route-c-e2e --out DIR [--list] [--real] [--soak SECONDS] [--self-test] [--skip-build]
//! [--distro NAME] [--repo PATH]` (was tests/gpu/route-c-e2e.py, with the same arguments, output, files and exit
//! status): Route C V1's end-to-end runner, the stages that run without a macOS guest.
//!
//! Default: build the Linux/Windows-stage artifacts, then run the six stage suites in this order:
//!
//! ```text
//! capture-ring      tools/macos/test/capture_ring_test.c   (the capture wire format on a real ring)
//! capture-surface   crates/gpud/tests/capture_surface.rs   (two-slot registry, epoch, ACK, stall, geometry)
//! capture-chain     tests/gpu/route-c-chain.sh             (capture ring -> gpud -> viewer-link v2 -> fake relay)
//! viewer-link2      crates/gpud/tests/link2.rs             (viewer-link v2's daemon end against a relay, no guest)
//! relay             crates/relay/tests/relay.rs            (beringia-relay into a VAIL v2 section, no guest)
//! windows           cargo xtask test-windows               (beringia-windows.exe on a fake relay, on Windows)
//! ```
//!
//! Each stage prints PASS <stage> or FAIL <stage>; the command exits 0 only when every stage passed. Every stage's
//! output is kept under --out, and a failure's tail is printed, so nothing is hidden. --out must not be inside the
//! repository (the runner refuses with exit 2).
//!
//! What this is not: this machine cannot run the guest half. ScreenCaptureKit, TCC, the capture ring through the kext,
//! beringia-gpud's CAPTURE counters, the real VAIL section and the visible desktop window all need a runq macOS boot:
//! those are the capture-probe, capture-agent, capture-presenter and capture-soak gates. The local run proves the stage
//! suites and their protocols only; it never reports a real gate as PASS. `--real` prints the pending gate checklist
//! with the exact commands and required observations and exits 0 without booting anything. `--soak` is a
//! real-gate-only mode: it prints the soak procedure and exits 2 locally instead of faking a run.
//!
//! It runs in WSL, as xtask does: every stage is a command there, the Windows stage too (`cargo xtask test-windows`
//! runs the Windows programs through WSL's interop). The script could also be started from Windows, where it ran each
//! command through `wsl.exe -d DISTRO --exec bash -lc`; xtask is built for Linux only, so `--distro` names the
//! distribution in summary.txt and changes nothing else. A command runs as `bash -lc 'cd REPO && COMMAND'`, REPO
//! being --repo or the repository xtask belongs to. A stage's timeout kills the stage's session (each command starts
//! its own); the stage is then reported FAIL with its log. Where the script stopped with a traceback (a directory that
//! cannot be made, output that is not UTF-8) this ends with `route-c-e2e: MESSAGE` and status 1; an interrupt during a
//! run ends with `route-c-e2e: interrupted` and status 130.
use std::fs::{self, DirBuilder, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use beringia_artifacts::py::{join, norm, resolve, shell_quote};
use beringia_perf::py::{self, Cli, Int, Opt};

/// The WSL distribution named in summary.txt unless --distro names another.
pub const DISTRO: &str = "Ubuntu-24.04";

/// One stage suite: its name, kind, timeout and the command line run in the repository.
#[derive(Debug, Clone, Copy)]
pub struct Stage {
    pub name: &'static str,
    pub kind: &'static str,
    pub timeout: u64,
    pub command: &'static str,
}

const fn stage(name: &'static str, timeout: u64, command: &'static str) -> Stage {
    Stage {
        name,
        kind: "linux",
        timeout,
        command,
    }
}

/// The six stage suites, in order.
pub const STAGES: [Stage; 6] = [
    stage(
        "capture-ring",
        300,
        ". scripts/lib/env.sh && exec \"$BERINGIA_GPUD_OUT/capture-ring-test\"",
    ),
    stage(
        "capture-surface",
        600,
        "cargo test -q --locked -p beringia-gpud --test capture_surface",
    ),
    stage("capture-chain", 300, "bash tests/gpu/route-c-chain.sh"),
    stage(
        "viewer-link2",
        600,
        "cargo test -q --locked -p beringia-gpud --test link2",
    ),
    stage("relay", 600, "cargo test -q --locked -p beringia-relay"),
    stage("windows", 1200, ". scripts/lib/env.sh && cargo xtask test-windows"),
];

/// The self-test's one stage points at a binary that does not exist; it must FAIL visibly and exit 1.
pub const SELF_TEST_STAGES: [Stage; 1] = [stage(
    "capture-ring",
    120,
    ". scripts/lib/env.sh && exec \"$BERINGIA_GPUD_OUT/route-c-e2e-self-test-missing\"",
)];

/// The three build steps: label, timeout, command.
const BUILD_STEPS: [(&str, u64, &str); 3] = [
    (
        "build/gpud",
        1800,
        ". scripts/lib/env.sh && bash gpu/dxg/scripts/build-m2v-bridge.sh && \
         cargo xtask artifacts manifest write m2v-bridge && \
         cargo xtask gpud && \
         cargo xtask artifacts manifest write gpud",
    ),
    ("build/agent-check", 1200, "bash tests/gpu/build-agent-check.sh"),
    (
        "build/windows",
        900,
        ". scripts/lib/env.sh && cargo xtask windows && cargo xtask artifacts manifest write windows",
    ),
];

const PROVENANCE: &str = ". scripts/lib/env.sh && cargo xtask artifacts provenance";

/// Where the runner is and how it runs a command line.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// The repository xtask belongs to, resolved: --out may not be inside it, and summary.txt names it.
    pub repo: String,
    /// The program and arguments a command line is given to: `bash -lc`.
    pub shell: Vec<String>,
    /// The distribution summary.txt names (--distro).
    pub distro: String,
}

impl Ctx {
    pub fn new(repo: &Path) -> Ctx {
        Ctx {
            repo: resolve(repo).to_string_lossy().into_owned(),
            shell: vec!["bash".into(), "-lc".into()],
            distro: DISTRO.into(),
        }
    }

    fn argv(&self, script: String) -> Vec<String> {
        let mut v = self.shell.clone();
        v.push(script);
        v
    }
}

/// Why a run stopped before its verdict.
#[derive(Debug, PartialEq)]
pub enum Stop {
    /// Where the script stopped with a traceback: `route-c-e2e: MESSAGE`, status 1.
    Error(String),
    /// SIGINT during a run: `route-c-e2e: interrupted`, status 130.
    Interrupted,
}

type Res<T> = Result<T, Stop>;

/// Set by SIGINT once `main` has asked for it (a run, not the other modes).
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

fn say(w: &mut dyn Write, text: &str) {
    let _ = writeln!(w, "{text}");
    let _ = w.flush();
}

fn os_err(e: &std::io::Error, path: &str) -> Stop {
    Stop::Error(py::os_error(e, path))
}

/// `Path.mkdir(parents=True, exist_ok=True)`, its errors naming the path as pathlib does.
fn mkdir(path: &str) -> Res<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let parent = parent(path);
            if parent == path {
                return Err(os_err(&e, path));
            }
            mkdir(&parent)?;
            match fs::create_dir(path) {
                Ok(()) => Ok(()),
                Err(_) if Path::new(path).is_dir() => Ok(()),
                Err(e) => Err(os_err(&e, path)),
            }
        }
        Err(_) if Path::new(path).is_dir() => Ok(()),
        Err(e) => Err(os_err(&e, path)),
    }
}

/// `PurePath.parent` of a normalized path.
fn parent(path: &str) -> String {
    match path.rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(1) if path.starts_with("//") => "//".into(),
        Some(i) => path[..i].into(),
    }
}

fn inside_repo(ctx: &Ctx, path: &str) -> bool {
    resolve(Path::new(path)).starts_with(&ctx.repo)
}

/// The last `lines` lines of a log, "" if it cannot be read.
pub fn tail(path: &str, lines: usize) -> String {
    match py::read_text(Path::new(path)) {
        Ok(text) => {
            let all = py::splitlines(&text);
            all[all.len().saturating_sub(lines)..].join("\n")
        }
        Err(_) => String::new(),
    }
}

/// The status as Popen's returncode: the exit code, or minus the signal.
fn returncode(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| -status.signal().unwrap_or(0))
}

/// How one logged command went: whether it passed, its seconds, and "ok", "exit N", "timeout after Ns" or the error
/// that kept it from starting.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    pub seconds: f64,
    pub detail: String,
}

/// Kill a stage's session (it is its own process group) and the stage.
fn kill_tree(child: &mut Child) {
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
    let _ = child.kill();
}

/// Run `argv` with its output and errors in `log` (a `$ COMMAND` line first), in its own session, for at most
/// `timeout` seconds.
pub fn run_logged(argv: &[String], log: &str, timeout: u64) -> Res<Outcome> {
    mkdir(&parent(log))?;
    let header = argv.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
    let started = Instant::now();
    let failed = |detail: String| Outcome {
        ok: false,
        seconds: started.elapsed().as_secs_f64(),
        detail,
    };
    let mut file = match File::create(log) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(failed(py::os_error(&e, log))),
        Err(e) => return Err(os_err(&e, log)),
    };
    file.write_all(format!("$ {header}\n").as_bytes())
        .map_err(|e| os_err(&e, log))?;
    let (out, errs) = match (file.try_clone(), file.try_clone()) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Err(os_err(&e, log)),
    };
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]).stdout(out).stderr(errs);
    // start_new_session: the stage and what it starts are one session, killed together on a timeout
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(failed(py::os_error(&e, &argv[0]))),
        Err(e) => return Err(os_err(&e, &argv[0])),
    };
    drop(file);
    let deadline = started + Duration::from_secs(timeout);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| Stop::Error(e.to_string()))? {
            let code = returncode(status);
            let seconds = started.elapsed().as_secs_f64();
            return Ok(if code != 0 {
                Outcome {
                    ok: false,
                    seconds,
                    detail: format!("exit {code}"),
                }
            } else {
                Outcome {
                    ok: true,
                    seconds,
                    detail: "ok".into(),
                }
            });
        }
        if interrupted() {
            return Err(Stop::Interrupted);
        }
        let now = Instant::now();
        if now >= deadline {
            kill_tree(&mut child);
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(10));
            }
            return Ok(failed(format!("timeout after {timeout}s")));
        }
        thread::sleep((deadline - now).min(Duration::from_millis(20)));
    }
}

/// A command line run in the repository with its output captured (subprocess.run, text mode).
#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Why a captured command gave no result.
#[derive(Debug, PartialEq)]
pub enum CaptureError {
    /// It could not be started (OSError).
    Os(String),
    /// Its output was not UTF-8 (UnicodeDecodeError).
    Decode(String),
    /// SIGINT while it ran (KeyboardInterrupt; the shell is killed).
    Interrupted,
}

impl From<CaptureError> for Stop {
    fn from(e: CaptureError) -> Stop {
        match e {
            CaptureError::Os(m) | CaptureError::Decode(m) => Stop::Error(m),
            CaptureError::Interrupted => Stop::Interrupted,
        }
    }
}

fn reader(mut pipe: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut v = Vec::new();
        let _ = pipe.read_to_end(&mut v);
        v
    })
}

fn decode(bytes: &[u8]) -> Result<String, CaptureError> {
    py::utf8(bytes).map(py::newlines).map_err(CaptureError::Decode)
}

/// Run `cd REPO && SCRIPT` and capture its output (the provenance and freshness checks). A timeout kills the shell
/// and gives status 124 with `timeout after Ns` as its errors.
pub fn capture(ctx: &Ctx, script: &str, timeout: u64, repo: &str) -> Result<Captured, CaptureError> {
    let argv = ctx.argv(format!("cd {} && {script}", shell_quote(repo)));
    let started = Instant::now();
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| CaptureError::Os(py::os_error(&e, &argv[0])))?;
    let out = reader(child.stdout.take().unwrap());
    let err = reader(child.stderr.take().unwrap());
    let deadline = started + Duration::from_secs(timeout);
    let timed_out = |child: &mut Child| {
        let _ = child.kill();
        let _ = child.wait();
        Captured {
            code: 124,
            stdout: String::new(),
            stderr: format!("timeout after {timeout}s"),
        }
    };
    // communicate(): both pipes to their end, then the status, all within the timeout
    while !(out.is_finished() && err.is_finished()) {
        if interrupted() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CaptureError::Interrupted);
        }
        if Instant::now() >= deadline {
            return Ok(timed_out(&mut child));
        }
        thread::sleep(Duration::from_millis(10));
    }
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| CaptureError::Os(e.to_string()))? {
            break s;
        }
        if Instant::now() >= deadline {
            return Ok(timed_out(&mut child));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let stdout = decode(&out.join().unwrap_or_default())?;
    let stderr = decode(&err.join().unwrap_or_default())?;
    Ok(Captured {
        code: returncode(status),
        stdout,
        stderr,
    })
}

/// What `--real` prints (and writes to real-run-checklist.txt with --out).
pub const REAL_CHECKLIST: &str = r#"Route C V1 real-run gate checklist
==================================
STATUS: PENDING. This run did NOT boot macOS, did NOT use runq, and did NOT start a VM.
Nothing below has been run. The first go/no-go is capture-probe; if capture-probe fails, stop and evaluate C2/C3
before building or running capture-agent/capture-presenter.

Preconditions for every gate
----------------------------
* Run on the run-queue machine, with the user's authorization. runq only; never headless.
* Keep the desktop's window on (beringia display side, as beringia desktop and
  tests/acceptance/display-acceptance.sh start it: beringia-windows.exe, gpud and beringia-relay).
* Boot variant pipe+present2: beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2.
* The desktop (surface 0) stays in its window; the captured windows (surfaces 1..16) open beside it, in the
  same beringia-windows.exe, from the same relay and section.
* Windows display settings are not changed (1920x1080 / 2560x1440 active signal stay as they are).
* Image edits are made on the per-run disk copy by experiment.sh --image-patch, never on the golden
  image. experiment.sh runs one --image-patch shell line from the repository root and appends the
  mount point as its last argument; the strings below consume that argument once through a shell
  function and never pass "$MNT" to experiment.sh itself.
* The probe path below is this tree's build directory ($BERINGIA_WORK/wt/gpu-main/build/tools/macos,
  BERINGIA_BUILD in local.env); substitute it if the run uses another build.

capture-probe (FIRST GO/NO-GO)
------------------------------
Build the probe and the window owner:
  bash tools/macos/build.sh capture-probe redwindow
One image patch installs redwindow first and capture-probe second, then grants TCC by path
(--aqua installs one user-session agent; --agent would install LoginWindow and Aqua copies):
  beringia experiment --note "capture-probe" --keep-running \
    --image-patch 'patch() { m=$1; "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.capture-probe "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/capture-probe" --owner redwindow --delay 30 --seconds 60 "$m" && "$BERINGIA_CLI" image patch tcc-grant kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe "$m"; }; patch'
Layer 0 is required: the shared selector (tools/macos/sck-window.m) drops every window whose
windowLayer != 0, while redwindow defaults to NSScreenSaverWindowLevel. Pass redwindow --level 0
(or the selector finds nothing). Enumeration guarantee: capture-probe sleeps --delay 30 s and then
calls getShareableContent exactly once. redwindow is installed before it as a RunAtLoad LaunchAgent
and its 640x400 layer-0 window must already be on screen when the delay ends; if it is not, the
probe exits 4 ("no matching window"). Exit 4 is an ordering/enumeration failure, not a TCC failure:
increase --delay and rerun, and do not record it as a capture-probe go/no-go result. No window id is needed
because --owner redwindow selects the window. For an explicit id, run capture-probe --list once: it
prints the enumerated "[i] id=... layer=... owner=..." lines and returns before "selected id=...",
so read the id from those lines in /var/tmp/org.beringia.capture-probe.log.
Required observations:
  * The log shows TCC preflight=1 before any stream (the grant survives launchctl kickstart -k
    system/com.apple.tccd and a second agent start).
  * selected id=... owner='redwindow'; one window's SCK stream runs 60 s at >=55 frames/s at --fps 60.
  * The IOSurface checksum matches the guest; distinct seeds; dirty rects non-empty while it changes.
  * Resize, minimize and close are handled without a crash or a stalled stream.
  * PASS only if all of the above hold; otherwise this is the go/no-go failure to escalate.

capture-agent - agent + beringia-gpud (one window)
--------------------------------------------------
Build check (executable locally, already green): bash tests/gpu/build-agent-check.sh
capture-agent has no relay, so start the trial with BERINGIA_CAPTURE_SINK=1: the A3 test sink acknowledges
each frame at once. Without it gpud publishes over viewer-link v2 and, with no relay, both slots
fill and later frames are counted as dropped (the correct product default, not a capture-agent failure).
One image patch installs redwindow and the agent, then grants TCC by path:
  export BERINGIA_CAPTURE_SINK=1
  beringia experiment --note "capture-agent agent one window" --keep-running \
    --image-patch 'patch() { m=$1; "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.redwindow "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --owner redwindow --delay 20 --seconds 60 --fps 60 "$m" && "$BERINGIA_CLI" image patch tcc-grant kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m"; }; patch'
--aqua installs one LaunchAgent in the user session; --agent would install two (LoginWindow and
Aqua) and they can race for the same windows. Ordering: the agent's --delay 20 keeps its single
enumeration after redwindow's window exists. redwindow must be installed with --level 0 (the
selector drops layer != 0). Exit 4 is an ordering failure, not capture/TCC; increase --delay and
rerun (or confirm the window with the agent's --list) instead of scoring capture-agent. First isolate the
transport with no window at all: beringia-capture --synthetic --seconds 60 --fps 60.
Required observations:
  * gpud counters: CAPTURE surfaces=1 dropped=0 (with BERINGIA_CAPTURE_SINK=1).
  * >=55 frames/s for 60 s; the agent log reports sent=/avg_fps=/kicks= and exits 0.
  * The agent's started: line reports pointPixelScale; V1 requires 1.00. Record it.
  * Full-screen T5/T6 counters are unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
  * Restart tccd, rerun, and confirm the path grant still produces surfaces=1 (record both runs).

Product TCC prompt (capture-probe and capture-agent with the product prompt) - PENDING
--------------------------------------------------------------------------------------
capture-probe/capture-agent grant screen capture by path and never exercise the product prompt. Install the agent with
--request in an Aqua LaunchAgent, approve the prompt, confirm preflight=1 and a stream, relaunch
and confirm the saved grant. Not run; see the acceptance note section 4. Do not report this path
as delivered until that run is recorded.

capture-presenter - relay + window surfaces + desktop regression (two windows)
----------------------------------------------------------------------------
Build the Windows side (beringia-windows.exe, beringia-relay): cargo xtask windows
One image patch installs two redwindow instances (two windows) and the agent, then grants TCC:
  beringia experiment --note "capture-presenter two windows" --keep-running \
    --image-patch 'patch() { m=$1; "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.redwindow1 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.redwindow2 "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/redwindow" --level 0 --seconds 300 "$m" && "$BERINGIA_CLI" image patch probe-daemon --aqua org.beringia.capture "$BERINGIA_WORK/wt/gpu-main/build/tools/macos/beringia-capture" --all --owner redwindow --delay 30 --seconds 300 "$m" && "$BERINGIA_CLI" image patch tcc-grant kTCCServiceScreenCapture /usr/local/libexec/beringia/beringia-capture "$m"; }; patch'
The two redwindows open at the same centre; both are on-screen layer-0 windows (--level 0), so
--all --owner redwindow captures exactly those two processes' windows (surfaces with their IOSurface ids)
without depending on other applications' windows being closed. --delay 30 keeps the agent's one
enumeration after both windows exist; if exit 4 still recurs, relaunch the agent once the windows exist and
do not score capture-presenter on that run.
The display side is started as for the desktop (beringia display): gpud publishes the desktop as
surface 0 and the captured windows beside it on viewer link v2 ("viewer link v2 READY path=..."), and
beringia-relay runs in the WSLg SYSTEM distribution (wsl.exe --system -u wslg), the one with the DAX mount
/mnt/shared_memory that Windows maps:
  /mnt/wslg/distro$BERINGIA_BUILD/windows/beringia-relay --instance 0 --vm <VM-GUID>
It prints VAIL2_RELAY_READY file=... path=...; path= is the Windows object (WSL\<VM-GUID>\wslg\<name>),
which beringia-windows.exe --instance 0 --vm <VM-GUID> opens itself.
Required observations:
  * CAPTURE surfaces=2 (the two redwindows only); each window >=55 frames/s from the window's
    per-surface "beringia-windows: surface N shown COUNT" line at its end (and/or the relay's published=),
    not from gpud's aggregate CAPTURE counters alone. Both per-surface counts must grow.
  * unknown=0 is the FULL-SCREEN stats line (display_stats: sent=... unknown=...); the capture path
    has no unknown counter. The window path's counters are gpud's CAPTURE ... dropped=0 and the
    relay's VIEWER_LINK2 ... dropped=/acks=. Bounded drops of NEW frames are allowed only if the
    log proves no OLD frame was overwritten; an unacknowledged slot is never reused.
  * Full-screen T5/T6 counters unchanged and the full-screen rate still ~143.5/s while both windows run.
  * No duplicate/stale/wrong-epoch ACK (the relay's ignored=0); beringia-windows.exe's RSS is flat.
  * Input observation: click a known point in window A, type a known string, and verify the guest
    focused the expected window; then click a point of A covered by B and confirm B receives it.
    Input is global HID routing (no per-surface targeting): the records go up viewer link v2 to gpud, which
    writes them to the input device (gpud's VIEWER_LINK2 inputs=).
  * capture-agent uses one window (surfaces=1); capture-presenter uses two windows (surfaces=2).

capture-soak - 30 minutes (real gate only; see --soak SECONDS)
--------------------------------------------------------------
Keep the capture-presenter setup running for 1800 s; sample every 60 s and record the run id, commit, commands and
observations in docs/research/2026-12-05-route-c-update.md before the next boot.
"#;

/// What `--soak SECONDS` prints, {seconds} replaced.
const SOAK_CHECKLIST: &str = r#"Route C V1 30-minute soak (REAL GATE ONLY; nothing was run)
===========================================================
This mode never executes locally: a fake-producer soak would exercise the window's test harness,
not the guest, beringia-gpud or the real VAIL section, so it would not be the gate. It prints the
procedure and exits 2.

Setup: the completed capture-presenter configuration (two visible window surfaces beside the desktop's window,
the relay running). Keep every process up for {seconds} s without a restart.
  * agent: the capture-presenter command with --seconds {seconds}
  * relay and beringia-windows.exe: as the display side starts them, kept running
Sample every 60 s:
  * beringia-windows.exe's RSS and thread/handle counts, and the relay's published=/acks= (VAIL2_RELAY_STATS);
  * beringia-gpud's CAPTURE lines (surfaces, dropped, partial, stalled, acks) and VIEWER_LINK2 lines;
  * the full-screen stats line's unknown= counter, and T5/T6 counters/frame rate.
Required observations:
  * {seconds} s continuous with no crash, no restart and no process death.
  * beringia-windows.exe's RSS and slot counts bounded and flat (no monotonic growth); no unACKed-slot growth.
  * Both surfaces' rates (>=55 frames/s each) and the desktop window's rate hold;
    the full-screen unknown= stays 0 (the capture path has no unknown counter).
Record the run id, commit, commands and observations in docs/research/2026-12-05-route-c-update.md.
"#;

/// `--skip-build` consumes these: gpud and the Windows side must be fresh.
fn artifact_check(ctx: &Ctx, repo: &str, w: &mut dyn Write) -> Res<bool> {
    let checks = [
        (
            "gpud",
            ". scripts/lib/env.sh && cargo xtask artifacts check --need gpud",
        ),
        (
            "windows",
            ". scripts/lib/env.sh && cargo xtask artifacts check --need windows",
        ),
    ];
    for (label, script) in checks {
        let result = capture(ctx, script, 120, repo)?;
        if result.code != 0 {
            say(w, &format!("FAIL artifact check: {label} is stale or has no manifest"));
            let text = if result.stderr.is_empty() {
                &result.stdout
            } else {
                &result.stderr
            };
            for line in py::splitlines(text) {
                say(w, &format!("  {line}"));
            }
            return Ok(false);
        }
    }
    Ok(true)
}

fn native_run(ctx: &Ctx, command: &str, log: &str, timeout: u64, repo: &str) -> Res<Outcome> {
    run_logged(
        &ctx.argv(format!("cd {} && {command}", shell_quote(repo))),
        log,
        timeout,
    )
}

fn pass(ok: bool) -> &'static str {
    if ok {
        "PASS"
    } else {
        "FAIL"
    }
}

/// The three build steps, up to the first that fails: whether each passed.
fn build_steps(ctx: &Ctx, out: &str, repo: &str, w: &mut dyn Write) -> Res<Vec<bool>> {
    let mut results = Vec::new();
    for (label, timeout, command) in BUILD_STEPS {
        let log = join(out, &format!("{}.log", label.replace('/', "-")));
        let r = native_run(ctx, command, &log, timeout, repo)?;
        results.push(r.ok);
        say(
            w,
            &format!("{} {label} {}s (log {log})", pass(r.ok), py::fixed(r.seconds, 1)),
        );
        if !r.ok {
            if Path::new(&log).exists() {
                say(w, &tail(&log, 40));
            }
            break;
        }
    }
    Ok(results)
}

/// One stage's line in summary.txt.
pub fn stage_line(name: &str, ok: bool, detail: &str, seconds: f64) -> String {
    format!("{name}: {} ({detail}, {}s)", pass(ok), py::fixed(seconds, 1))
}

/// summary.txt's lines: the header, the provenance, one line a stage, the pending real gates and the result.
pub fn summary(
    repo: &str,
    distro: &str,
    build_ok: bool,
    provenance: &[String],
    stages: &[(String, Outcome)],
    total: usize,
) -> Vec<String> {
    let passed = stages.iter().filter(|(_, o)| o.ok).count();
    let ok = passed == total && build_ok;
    let mut v = vec![
        "route-c-e2e local stages (no guest, no macOS boot, no runq, no VM)".to_string(),
        format!("repo: {repo}"),
        format!("distro: {distro}"),
        format!("build: {}", pass(build_ok)),
    ];
    v.extend(provenance.iter().cloned());
    for (name, o) in stages {
        v.push(stage_line(name, o.ok, &o.detail, o.seconds));
    }
    v.extend(
        [
            "capture-probe: PENDING (real runq gate; run --real)",
            "capture-agent (agent + gpud): PENDING (real runq gate; run --real)",
            "capture-presenter (relay + window surfaces): PENDING (real runq gate; run --real)",
            "capture-soak: PENDING (real runq gate; run --soak SECONDS)",
        ]
        .map(String::from),
    );
    v.push(format!("result: {} ({passed}/{total} local stages)", pass(ok)));
    v
}

/// The local run: the build (or, with --skip-build, the freshness check), the stages, summary.txt. Its status: 0 when
/// all passed, 1 when one failed, 2 when --out is inside the repository or --skip-build finds a stale artifact.
pub fn run_local(
    ctx: &Ctx,
    out: &str,
    skip_build: bool,
    stages: &[Stage],
    repo: Option<&str>,
    skip_artifact_check: bool,
    w: &mut dyn Write,
) -> Res<i32> {
    if inside_repo(ctx, out) {
        say(
            w,
            &format!(
                "FAIL setup: --out {out} is inside the repository ({}); write logs outside it",
                ctx.repo
            ),
        );
        return Ok(2);
    }
    mkdir(out)?;
    let repo = repo.unwrap_or(&ctx.repo);

    let mut build_ok = true;
    if skip_build {
        if !skip_artifact_check && !artifact_check(ctx, repo, w)? {
            say(w, "FAIL preflight: --skip-build refuses stale artifacts");
            return Ok(2);
        }
        say(w, "SKIP build (--skip-build)");
    } else {
        let steps = build_steps(ctx, out, repo, w)?;
        build_ok = !steps.is_empty() && steps.iter().all(|&ok| ok);
        if !build_ok {
            say(w, "FAIL build (a build step failed; the stages are not run)");
        }
    }

    let mut results: Vec<(String, Outcome)> = Vec::new();
    for s in stages {
        if !build_ok {
            results.push((
                s.name.into(),
                Outcome {
                    ok: false,
                    seconds: 0.0,
                    detail: "not run: build failed".into(),
                },
            ));
            say(w, &format!("FAIL {} (not run: build failed)", s.name));
            continue;
        }
        let log = join(out, &format!("{}.log", s.name));
        let command = s.command.replace("{out}", out.trim_end_matches('/'));
        let r = native_run(ctx, &command, &log, s.timeout, repo)?;
        say(
            w,
            &format!("{} {} {}s (log {log})", pass(r.ok), s.name, py::fixed(r.seconds, 1)),
        );
        if !r.ok {
            if Path::new(&log).exists() {
                say(w, &tail(&log, 40));
            } else {
                say(w, &format!("  {}", r.detail));
            }
        }
        results.push((s.name.into(), r));
    }

    let provenance = capture(ctx, PROVENANCE, 120, repo)?;
    let provenance_lines: Vec<String> = if provenance.code == 0 {
        py::splitlines(&provenance.stdout)
            .into_iter()
            .map(String::from)
            .collect()
    } else {
        vec!["provenance: unavailable".into()]
    };
    let lines = summary(
        &ctx.repo,
        &ctx.distro,
        build_ok,
        &provenance_lines,
        &results,
        stages.len(),
    );
    let path = join(out, "summary.txt");
    fs::write(&path, lines.join("\n") + "\n").map_err(|e| os_err(&e, &path))?;
    let last = lines.last().cloned().unwrap_or_default();
    say(w, &last);
    say(w, &format!("summary: {path}"));
    Ok(if last.starts_with("result: PASS") { 0 } else { 1 })
}

fn write_and_say(ctx: &Ctx, text: &str, out: Option<&str>, name: &str, w: &mut dyn Write) -> Res<()> {
    say(w, text);
    let Some(out) = out else { return Ok(()) };
    if inside_repo(ctx, out) {
        say(w, &format!("not writing {name} inside the repository ({})", ctx.repo));
        return Ok(());
    }
    mkdir(out)?;
    let path = join(out, name);
    fs::write(&path, text).map_err(|e| os_err(&e, &path))?;
    say(w, &format!("checklist: {path}"));
    Ok(())
}

/// `--real`: the checklist printed (and written under --out); status 0.
pub fn print_real(ctx: &Ctx, out: Option<&str>, w: &mut dyn Write) -> Res<i32> {
    write_and_say(ctx, REAL_CHECKLIST, out, "real-run-checklist.txt", w)?;
    say(
        w,
        "route-c-e2e --real: checklist printed; no boot, no runq, no VM was started.",
    );
    Ok(0)
}

/// The soak procedure for a run of `seconds`.
pub fn soak_checklist(seconds: i128) -> String {
    SOAK_CHECKLIST.replace("{seconds}", &seconds.to_string())
}

/// `--soak SECONDS`: the procedure printed (and written under --out); status 2, since it never runs locally.
pub fn print_soak(ctx: &Ctx, seconds: i128, out: Option<&str>, w: &mut dyn Write) -> Res<i32> {
    write_and_say(ctx, &soak_checklist(seconds), out, "soak-checklist.txt", w)?;
    say(
        w,
        &format!(
            "route-c-e2e --soak {seconds}: REFUSED locally (real-gate-only mode); no boot, no runq, no VM was started."
        ),
    );
    Ok(2)
}

/// `tempfile.mkdtemp(prefix=...)`: a new directory, mode 0700, in TMPDIR (or /tmp).
fn mkdtemp(prefix: &str) -> Res<String> {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let base = std::env::temp_dir();
    let base = norm(&resolve(&base).to_string_lossy());
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ (u64::from(std::process::id()) << 32);
    for _ in 0..100 {
        let mut name = String::from(prefix);
        for _ in 0..8 {
            // xorshift
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            name.push(CHARS[(seed % CHARS.len() as u64) as usize] as char);
        }
        let path = join(&base, &name);
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(os_err(&e, &path)),
        }
    }
    Err(Stop::Error(format!(
        "[Errno 17] No usable temporary directory name found in {base}"
    )))
}

/// `--self-test`: the runner's failure path, one stage pointed at a binary that does not exist. Its checks are
/// printed; status 0 when all hold.
pub fn self_test(ctx: &Ctx, out: Option<&str>, repo: Option<&str>, w: &mut dyn Write) -> Res<i32> {
    let out = match out {
        None => mkdtemp("route-c-e2e-self-test-")?,
        Some(o) => join(o, "self-test"),
    };
    let mut buffer: Vec<u8> = Vec::new();
    let code = run_local(ctx, &out, true, &SELF_TEST_STAGES, repo, true, &mut buffer)?;
    let printed = String::from_utf8_lossy(&buffer).into_owned();
    let log = join(&out, "capture-ring.log");
    let log_text = if Path::new(&log).exists() {
        py::read_text(Path::new(&log)).map_err(|e| os_err(&e, &log))?
    } else {
        String::new()
    };
    let provenance_ok = match capture(ctx, PROVENANCE, 60, repo.unwrap_or(&ctx.repo)) {
        Ok(r) => r.code == 0 && r.stdout.contains("commit="),
        Err(CaptureError::Os(_)) => false,
        Err(e) => return Err(e.into()),
    };
    let checks = [
        (code == 1, "exit code 1"),
        (printed.contains("FAIL capture-ring"), "'FAIL capture-ring' printed"),
        (
            log_text.contains("No such file or directory"),
            "log shows the missing binary",
        ),
        (printed.contains("No such file or directory"), "failure tail printed"),
        (
            printed.contains("result: FAIL (0/1 local stages)"),
            "summary reports FAIL (0/1)",
        ),
        (provenance_ok, "provenance summary names the commit"),
    ];
    for (ok, detail) in checks {
        say(w, &format!("{} self-test: {detail}", pass(ok)));
    }
    let ok = checks.iter().all(|c| c.0);
    say(w, &format!("route-c-e2e --self-test: {} (logs under {out})", pass(ok)));
    Ok(if ok { 0 } else { 1 })
}

const USAGE: &str = "usage: cargo xtask route-c-e2e [-h] [--out OUT] [--list] [--real]
                               [--soak SECONDS] [--self-test] [--skip-build]
                               [--distro DISTRO] [--repo REPO]
";

const fn opt(long: &'static str, takes_value: bool) -> Opt {
    Opt { long, takes_value }
}

const CLI: Cli = Cli {
    usage: USAGE,
    help: "usage: cargo xtask route-c-e2e [-h] [--out OUT] [--list] [--real]
                               [--soak SECONDS] [--self-test] [--skip-build]
                               [--distro DISTRO] [--repo REPO]

Route C V1 end-to-end runner: local stage suites and the pending real-run
gates.

options:
  -h, --help       show this help message and exit
  --out OUT        directory for the logs and summary.txt (outside the
                   repository)
  --list           print the stage names and exit
  --real           print the capture-probe/capture-agent/capture-
                   presenter/capture-soak checklist and exit without booting
  --soak SECONDS   print the real-run soak checklist and exit nonzero (never
                   runs locally)
  --self-test      run one stage at a missing binary and assert FAIL, a
                   printed tail, exit 1
  --skip-build     skip the runner's build steps and use existing artifacts (a
                   stage may still build its own binaries)
  --distro DISTRO  WSL distribution for the Linux stages
  --repo REPO      WSL path of the repository root (default: derived from this
                   file; under Git Bash prefix the command with
                   MSYS_NO_PATHCONV=1 so a leading / is not rewritten)
",
    prog: "cargo xtask route-c-e2e",
    options: &[
        opt("--out", true),
        opt("--list", false),
        opt("--real", false),
        opt("--soak", true),
        opt("--self-test", false),
        opt("--skip-build", false),
        opt("--distro", true),
        opt("--repo", true),
    ],
    positional: "",
    many: false,
    required: &[],
    floats: &[],
    ints: &["--soak"],
};

fn usage_error(err: &mut dyn Write, msg: &str) -> i32 {
    let _ = writeln!(err, "{USAGE}{}: error: {msg}", CLI.prog);
    2
}

/// The command: `argv` without the program, `ctx` the repository's. SIGINT is caught for a run (the default mode)
/// when `catch_interrupt` is set, as `cargo xtask` does.
pub fn main(argv: &[String], ctx: &Ctx, catch_interrupt: bool, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(argv, out, err) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let flag = |name: &str| args.get(name).is_some();
    let ctx = &Ctx {
        distro: args.get("--distro").unwrap_or(DISTRO).into(),
        ..ctx.clone()
    };
    let out_dir = args.get("--out").filter(|o| !o.is_empty()).map(norm);
    let result = if let Some(soak) = args.get("--soak") {
        let seconds = match py::parse_int(soak, false) {
            Int::Ok(n) if n > 0 && n <= 86400 => n,
            _ => return usage_error(err, "--soak wants a positive number of seconds (<= 86400)"),
        };
        print_soak(ctx, seconds, out_dir.as_deref(), out)
    } else if flag("--list") {
        for s in &STAGES {
            say(out, s.name);
        }
        Ok(0)
    } else if flag("--real") {
        print_real(ctx, out_dir.as_deref(), out)
    } else if flag("--self-test") {
        self_test(ctx, out_dir.as_deref(), args.get("--repo"), out)
    } else {
        let Some(dir) = out_dir else {
            return usage_error(
                err,
                "--out is required for a run (or use --list / --real / --soak / --self-test)",
            );
        };
        if catch_interrupt {
            unsafe {
                libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t);
            }
        }
        let dir = resolve(Path::new(&dir)).to_string_lossy().into_owned();
        match run_local(ctx, &dir, flag("--skip-build"), &STAGES, args.get("--repo"), false, out) {
            Err(Stop::Interrupted) => {
                say(out, "route-c-e2e: interrupted");
                return 130;
            }
            r => r,
        }
    };
    match result {
        Ok(code) => code,
        Err(Stop::Error(msg)) => {
            let _ = out.flush();
            let _ = writeln!(err, "route-c-e2e: {msg}");
            1
        }
        Err(Stop::Interrupted) => 130,
    }
}
