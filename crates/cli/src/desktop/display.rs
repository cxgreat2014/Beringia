// SPDX-License-Identifier: GPL-2.0-only
//! The display side of a run on the GPU display path (moved from scripts/lib/display.sh, migration step 5): the window
//! (beringia-windows.exe, copied to a Windows directory: Windows programs run from a Windows disk), which waits for
//! macOS's first frame and plays the sound; beringia-gpud (as soon as the loader's /dev/beringia-gpu is there), which
//! publishes the frames on viewer link v2 and writes the window's input to the input device; beringia-relay in WSLg's
//! system distribution (as soon as gpud's socket is there), which copies them into the section the window maps; and the
//! sound's Linux end, beringia-audiod (as soon as /dev/beringia-audio is there), which the window connects to. The boot is
//! never headless. Logs DIR/windows-TAG.log, gpud-TAG.log, relay-TAG.log, audiod-TAG.log.
//!
//! `beringia display prereq` says whether a run can show its desktop; `beringia display side DIR TAG [WINDOW-OPTION...]`
//! (--view-only, --fps: crates/windows/README.md) runs the side until it is sent SIGTERM or SIGINT, then ends it in
//! order (the tests' entries run it in the background; `beringia desktop` uses the same code in its own process).
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use beringia_core::Env;

/// The boot-args of the GPU display path (the remote Metal device first, presents through the display ring), the ones
/// tests/acceptance/display-acceptance.sh has run with since 2026-12-05; BERINGIA_DESKTOP_BOOT_ARGS replaces them.
pub const DESKTOP_BOOT_ARGS: &str = "-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 \
     beringia_no_coredump=1 beringia_pci=1 beringia_accel=1 amfi_get_out_of_my_way=1 beringia_probe=1 beringia_metal=2 \
     beringia_present=2";

fn var<'a>(env: &'a Env, name: &str) -> &'a str {
    env.get(name).unwrap_or("")
}

/// The programs and places of the display side.
pub struct Paths {
    pub gpud: PathBuf,
    pub dzn: PathBuf,
    pub audiod: PathBuf,
    pub windows: PathBuf,
    pub relay: PathBuf,
    pub instance: u32,
    pub sfx: String,
}

impl Paths {
    pub fn of(env: &Env) -> Paths {
        let build = var(env, "BERINGIA_BUILD");
        Paths {
            gpud: Path::new(var(env, "BERINGIA_GPUD_OUT")).join("beringia-gpud"),
            dzn: Path::new(var(env, "BERINGIA_WORK")).join("gpu/dzn"),
            audiod: PathBuf::from(var(env, "BERINGIA_AUDIOD")),
            windows: Path::new(build).join("windows/beringia-windows.exe"),
            relay: Path::new(build).join("windows/beringia-relay"),
            instance: var(env, "BERINGIA_INSTANCE").parse().unwrap_or(0),
            sfx: var(env, "BERINGIA_SFX").to_string(),
        }
    }
}

fn text(cmd: &mut Command) -> Option<String> {
    let o = cmd.stderr(Stdio::null()).output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().replace('\r', ""))
}

/// The Windows directory the window's program runs from: BERINGIA_WIN_DIR (a development machine's local.env), else the
/// control panel's own %LOCALAPPDATA%\Beringia (docs/control-panel.md), asked of Windows (a user's machine has no
/// local.env); made if missing.
pub fn win_dir(env: &Env) -> Option<PathBuf> {
    win_dir_from(
        var(env, "BERINGIA_WIN_DIR"),
        // from a Windows directory: cmd.exe refuses a WSL one as its current directory
        || {
            text(
                Command::new("cmd.exe")
                    .args(["/d", "/c", "echo %LOCALAPPDATA%"])
                    .current_dir("/mnt/c"),
            )
        },
        |local| text(Command::new("wslpath").args(["-u", local])),
    )
}

/// [`win_dir`], with Windows asked through `local` (%LOCALAPPDATA%) and `wslpath`.
fn win_dir_from(
    set: &str,
    local: impl FnOnce() -> Option<String>,
    wslpath: impl FnOnce(&str) -> Option<String>,
) -> Option<PathBuf> {
    let d = match set {
        "" => {
            let local = local()?;
            if local.is_empty() || local.starts_with('%') {
                return None;
            }
            let u = wslpath(&local)?;
            if u.is_empty() {
                return None;
            }
            Path::new(&u).join("Beringia")
        }
        d => PathBuf::from(d),
    };
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// Whether a run can show its desktop: Ok, or why not.
pub fn prereq(env: &Env) -> Result<(), String> {
    let p = Paths::of(env);
    for f in [p.gpud.clone(), p.dzn.join("dzn_icd.json")] {
        if !f.exists() {
            return Err(format!(
                "missing GPU prerequisite: {} (cargo xtask artifacts build --gate display-acceptance)",
                f.display()
            ));
        }
    }
    for f in [&p.windows, &p.relay] {
        if !f.exists() {
            return Err(format!(
                "missing: {} (as the tree's owner: cargo xtask windows)",
                f.display()
            ));
        }
    }
    let interop = std::fs::read_dir("/proc/sys/fs/binfmt_misc").ok().is_some_and(|d| {
        d.flatten().any(|e| {
            e.file_name().to_string_lossy().starts_with("WSLInterop")
                && std::fs::read_to_string(e.path()).is_ok_and(|t| t.starts_with("enabled"))
        })
    });
    if !(interop && on_path("wslinfo") && on_path("wsl.exe")) {
        return Err(
            "WSL cannot start Windows programs here (interop, wslinfo, wsl.exe): the desktop's window is one".into(),
        );
    }
    if win_dir(env).is_none() {
        return Err(
            "no Windows directory for the window's program (BERINGIA_WIN_DIR, else %LOCALAPPDATA%\\Beringia)".into(),
        );
    }
    if !Path::new("/mnt/wslg").is_dir() {
        return Err("no /mnt/wslg: the relay runs in WSLg's system distribution".into());
    }
    Ok(())
}

fn log_to(path: &Path) -> Stdio {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map(Stdio::from)
        .unwrap_or(Stdio::null())
}

fn note(path: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let stamp = text(Command::new("date").arg("+%T")).unwrap_or_default();
        let _ = writeln!(f, "{stamp} {line}");
    }
}

fn owner_of(p: &Path) -> String {
    text(Command::new("stat").args(["-c", "%U"]).arg(p)).unwrap_or_default()
}

/// The Linux CPUs no hosted CPU of the run runs on, as taskset takes them, and the hosted ones ("first-last").
fn other_cpus(xnu: &str) -> Option<(String, String)> {
    let read = |p: &str| {
        std::fs::read_to_string(format!("/sys/module/{xnu}/parameters/{p}"))
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
    };
    let (first, count) = (read("linux_cpu")?, read("ncpus")?);
    let n: u32 = text(&mut Command::new("nproc"))?.parse().ok()?;
    let last = first + count.max(1) - 1;
    let others: Vec<String> = (0..n)
        .filter(|c| *c < first || *c > last)
        .map(|c| c.to_string())
        .collect();
    Some((others.join(","), format!("{first}-{last}")))
}

/// The tree's owner, as gpud and audiod run.
#[derive(Clone)]
struct Owner {
    name: String,
    gid: String,
    home: String,
}

impl Owner {
    /// program as the owner, on the Linux CPUs cpus, with HOME, USER and extra in its environment.
    fn command(&self, cpus: &str, program: &Path, extra: &[(&str, &str)]) -> Command {
        let mut c = Command::new("taskset");
        c.args([
            "-c",
            cpus,
            "setpriv",
            &format!("--reuid={}", self.name),
            &format!("--regid={}", self.gid),
            "--init-groups",
            "env",
        ])
        .arg(format!("HOME={}", self.home))
        .arg(format!("USER={}", self.name));
        for (k, v) in extra {
            c.arg(format!("{k}={v}"));
        }
        c.arg(program);
        c
    }
}

fn module_loaded(xnu: &str) -> bool {
    Path::new(&format!("/sys/module/{xnu}")).is_dir()
}

/// The run's device is there, its module loaded, and the device the owner's.
fn device_ready(dev: &str, xnu: &str, owner: &str) -> bool {
    Path::new(dev).exists() && module_loaded(xnu) && owner_of(Path::new(dev)) == owner
}

/// Note a process the side started in `state`/side.pids, as `name pid start-time`: what `beringia stop --run` ends when
/// this process died before it could (run::stop::end_side).
pub fn record(state: &Path, name: &str, pid: u32) {
    use std::io::Write;
    let Some(start) = crate::run::stop::started(pid) else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("side.pids"))
    {
        let _ = writeln!(f, "{name} {pid} {start}");
    }
}

/// Start side.pids anew with this process as the side's owner: while it lives, `beringia stop --run` leaves the side to
/// it. A side whose owner died is ended first.
pub fn record_owner(state: &Path) {
    // what an owner that died left (a desktop run killed before its boot has no run for `stop` to end)
    crate::run::stop::end_side(state, std::time::Duration::from_secs(5));
    let _ = std::fs::remove_file(state.join("side.pids"));
    record(state, crate::run::stop::OWNER, std::process::id());
}

/// The display side, started: its processes, and the waiters that start them.
pub struct Side {
    pub window: Option<Child>,
    window_exe: String,
    relay: Arc<Mutex<Option<Child>>>,
    gpud: Arc<Mutex<Option<Child>>>,
    audiod: Arc<Mutex<Option<Child>>>,
    stop: Arc<AtomicBool>,
    waiters: Vec<JoinHandle<()>>,
    paths: Paths,
    state: PathBuf,
}

/// Wait (up to 10 minutes, every 0.5 s) for ready; false when the side is being stopped or it never came.
fn wait_for(stop: &AtomicBool, ready: impl Fn() -> bool) -> bool {
    for _ in 0..1200 {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    ready()
}

impl Side {
    /// The window and the relay alone (an entry that runs gpud itself); BERINGIA_WINDOWS_DUMP (a directory here) and
    /// BERINGIA_WINDOWS_DUMP_MS go to the window (WSLENV: the directory as a Windows path).
    pub fn window(env: &Env, dir: &Path, tag: &str, options: &[String]) -> Result<Side, String> {
        let paths = Paths::of(env);
        let inst = paths.instance;
        let vm = text(Command::new("wslinfo").args(["--vm-id", "-n"])).unwrap_or_default();
        let wdir = win_dir(env).ok_or("no Windows directory for the window's program")?;
        let exe = wdir.join(format!("beringia-windows{}.exe", paths.sfx));
        // the window first: it shows that macOS is starting, then its desktop
        if std::fs::read(&paths.windows).ok() != std::fs::read(&exe).ok() {
            std::fs::copy(&paths.windows, &exe)
                .map_err(|e| format!("cannot copy the window's program to {}: {e}", exe.display()))?;
        }
        let mut c = Command::new(&exe);
        c.current_dir(&wdir)
            .args(["--instance", &inst.to_string(), "--vm", &vm])
            .args(options);
        if std::env::var("BERINGIA_WINDOWS_DUMP").is_ok_and(|d| !d.is_empty()) {
            let w = std::env::var("WSLENV").unwrap_or_default();
            let add = "BERINGIA_WINDOWS_DUMP/p:BERINGIA_WINDOWS_DUMP_MS";
            c.env(
                "WSLENV",
                if w.is_empty() {
                    add.to_string()
                } else {
                    format!("{w}:{add}")
                },
            );
        }
        let log = dir.join(format!("windows-{tag}.log"));
        let window = c
            .stdin(Stdio::null())
            .stdout(log_to(&log))
            .stderr(log_to(&log))
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        let state = PathBuf::from(var(env, "BERINGIA_STATE"));
        let _ = std::fs::create_dir_all(&state);
        // a new side: what an earlier one recorded is not this one's
        record_owner(&state);
        record(&state, "beringia-windows", window.id());
        let stop = Arc::new(AtomicBool::new(false));
        let relay: Arc<Mutex<Option<Child>>> = Arc::default();
        // the relay, in the distribution that has the DAX mount Windows maps, once a gpud listens (its socket is in
        // /mnt/wslg, which both distributions see; crates/gpud/src/display/link2.rs). It ends when gpud does.
        let waiter = {
            let (stop, relay, rlog) = (stop.clone(), relay.clone(), dir.join(format!("relay-{tag}.log")));
            let state = state.clone();
            let relay_bin = std::fs::canonicalize(&paths.relay).unwrap_or(paths.relay.clone());
            let distro = super::super::run::machine::wsl_distro(&super::super::run::sys::Sys::from_env());
            std::thread::spawn(move || {
                let sock = if inst > 0 {
                    format!("/mnt/wslg/beringia-vail2-{inst}.sock")
                } else {
                    "/mnt/wslg/beringia-vail2.sock".into()
                };
                let pat = format!("beringia-gpud -i {inst} ");
                let listening = || {
                    use std::os::unix::fs::FileTypeExt;
                    std::fs::metadata(&sock).is_ok_and(|m| m.file_type().is_socket())
                        && Command::new("pgrep")
                            .args(["-f", &pat])
                            .stdout(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success())
                };
                if !wait_for(&stop, listening) {
                    if !stop.load(Ordering::SeqCst) {
                        note(&rlog, &format!("relay: gpud never listened on {sock}"));
                    }
                    return;
                }
                note(&rlog, &format!("beringia-relay --instance {inst}"));
                let ch = Command::new("wsl.exe")
                    .args(["-d", &distro, "--system", "-u", "wslg", "--"])
                    .arg(format!("/mnt/wslg/distro{}", relay_bin.display()))
                    .args(["--instance", &inst.to_string(), "--vm", &vm, "--connect-timeout", "60"])
                    .stdin(Stdio::null())
                    .stdout(log_to(&rlog))
                    .stderr(log_to(&rlog))
                    .spawn();
                if let Ok(ch) = ch {
                    record(&state, "beringia-relay", ch.id());
                    *relay.lock().unwrap() = Some(ch);
                }
            })
        };
        let window_exe = exe
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Side {
            window: Some(window),
            window_exe,
            relay,
            gpud: Arc::default(),
            audiod: Arc::default(),
            stop,
            waiters: vec![waiter],
            paths,
            state,
        })
    }

    /// The whole side: the window and the relay, then gpud and audiod as the tree's owner on the Linux CPUs no hosted
    /// CPU runs on, each once its device is there and the owner's (`beringia boot` gives them). Start it before the
    /// boot loads the modules.
    pub fn start(env: &Env, dir: &Path, tag: &str, options: &[String]) -> Result<Side, String> {
        let mut side = Side::window(env, dir, tag, options)?;
        let owner = owner_of(env.root());
        let gid = text(Command::new("id").args(["-g", &owner])).unwrap_or_default();
        let home = text(Command::new("getent").args(["passwd", &owner]))
            .and_then(|l| l.split(':').nth(5).map(str::to_string))
            .unwrap_or_default();
        let who = Owner {
            name: owner.clone(),
            gid: gid.clone(),
            home,
        };
        // gpud's shader cache, the tree owner's, as gpud runs: a gpud that ran as root (a runtime whose /opt/beringia was
        // root's, before 13e09a0) left it root's, and the owner's gpud then failed every device open on it
        if let Err(e) = gpud_cache(&side.paths.dzn, &owner, &gid) {
            eprintln!(
                "warning: gpud's cache {}/cache is not {owner}'s ({e})",
                side.paths.dzn.display()
            );
        }
        let inst = side.paths.instance;
        let xnu = var(env, "BERINGIA_XNU_MOD").to_string();
        // gpud
        {
            let (stop, slot, log) = (
                side.stop.clone(),
                side.gpud.clone(),
                dir.join(format!("gpud-{tag}.log")),
            );
            let (dev, xnu, who) = (var(env, "BERINGIA_GPU_DEV").to_string(), xnu.clone(), who.clone());
            let (gpud, dzn) = (side.paths.gpud.clone(), side.paths.dzn.clone());
            let state = side.state.clone();
            side.waiters.push(std::thread::spawn(move || {
                if !wait_for(&stop, || device_ready(&dev, &xnu, &who.name)) && !module_loaded(&xnu) {
                    if !stop.load(Ordering::SeqCst) {
                        note(&log, "gpud: no run to serve");
                    }
                    return;
                }
                let Some((others, hosted)) = other_cpus(&xnu) else {
                    return;
                };
                note(
                    &log,
                    &format!("beringia-gpud -i {inst} on Linux CPUs {others} (hosted: {hosted})"),
                );
                let mut c = who.command(&others, &gpud, &[("XM2V_STATS", "1")]);
                c.args(["-i", &inst.to_string(), "/usr/lib/x86_64-linux-gnu/libvulkan.so.1"]);
                c.arg(dzn.join("dzn_icd.json")).arg(dzn.join("cache/m2v"));
                if let Ok(ch) = c.stdin(Stdio::null()).stdout(log_to(&log)).stderr(log_to(&log)).spawn() {
                    record(&state, "beringia-gpud", ch.id());
                    *slot.lock().unwrap() = Some(ch);
                }
            }));
        }
        // audiod: listening on an AF_VSOCK port of the instance's (47851 + N), which the window connects to
        {
            let (stop, slot, log) = (
                side.stop.clone(),
                side.audiod.clone(),
                dir.join(format!("audiod-{tag}.log")),
            );
            let (dev, xnu, who) = (var(env, "BERINGIA_AUDIO_DEV").to_string(), xnu.clone(), who.clone());
            let audiod = side.paths.audiod.clone();
            let state = side.state.clone();
            side.waiters.push(std::thread::spawn(move || {
                use std::os::unix::fs::PermissionsExt;
                if !std::fs::metadata(&audiod).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
                    note(&log, "audiod: not built, no sound (cargo xtask build --release)");
                    return;
                }
                if !wait_for(&stop, || device_ready(&dev, &xnu, &who.name)) && !module_loaded(&xnu) {
                    if !stop.load(Ordering::SeqCst) {
                        note(&log, "audiod: no run to play");
                    }
                    return;
                }
                let Some((others, _)) = other_cpus(&xnu) else { return };
                let mut c = who.command(&others, &audiod, &[]);
                c.args([
                    "--instance",
                    &inst.to_string(),
                    "--listen-vsock",
                    &(47851 + inst).to_string(),
                ]);
                if let Ok(ch) = c.stdin(Stdio::null()).stdout(log_to(&log)).stderr(log_to(&log)).spawn() {
                    record(&state, "beringia-audiod", ch.id());
                    *slot.lock().unwrap() = Some(ch);
                }
            }));
        }
        Ok(side)
    }

    /// Whether the window is still open (its WSL interop end ends when it is closed).
    pub fn window_open(&mut self) -> bool {
        self.window
            .as_mut()
            .is_some_and(|w| w.try_wait().ok().flatten().is_none())
    }

    /// End the side (after the run's stop): gpud and audiod, the relay (it ends when gpud goes; its waiter may still be
    /// waiting), then the window, asked to close (WM_CLOSE) so that it writes its last line (its frame count,
    /// beringia perf rates), forced after 5 s.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let inst = self.paths.instance;
        let kill = |slot: &Arc<Mutex<Option<Child>>>| {
            if let Some(mut c) = slot.lock().unwrap().take() {
                // SAFETY: a signal to our own child
                unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
                let _ = c.wait();
            }
        };
        kill(&self.gpud);
        let _ = Command::new("pkill")
            .args(["-f", &format!("^{} -i {inst} ", self.paths.gpud.display())])
            .status();
        kill(&self.audiod);
        let _ = Command::new("pkill")
            .args([
                "-f",
                &format!("^{} --instance {inst}( |$)", self.paths.audiod.display()),
            ])
            .status();
        kill(&self.relay);
        for w in self.waiters.drain(..) {
            let _ = w.join();
        }
        kill(&self.relay);
        if self.window_open() {
            let _ = Command::new("taskkill.exe")
                .args(["/IM", &self.window_exe])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            for _ in 0..50 {
                if !self.window_open() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if self.window_open() {
                let _ = Command::new("taskkill.exe")
                    .args(["/F", "/IM", &self.window_exe])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        if let Some(mut w) = self.window.take() {
            let _ = w.wait();
        } // all ended here: nothing is left for stop --run to end
        let _ = std::fs::remove_file(self.state.join("side.pids"));
    }
}

/// gpud's cache directory made the owner's (0700), and anything in it another's handed back.
pub fn gpud_cache(dzn: &Path, owner: &str, gid: &str) -> Result<(), String> {
    let c = dzn.join("cache");
    let ok = Command::new("install")
        .args(["-d", "-o", owner, "-g", gid, "-m", "0700"])
        .arg(&c)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err(format!("install -d {}", c.display()));
    }
    let other = Command::new("find")
        .arg(&c)
        .args(["!", "-user", owner, "-print", "-quit"])
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false);
    if other {
        let _ = Command::new("chown")
            .args(["-R", &format!("{owner}:{gid}")])
            .arg(&c)
            .status();
    }
    Ok(())
}

/// The boot arguments of a desktop run: BERINGIA_DESKTOP_BOOT_ARGS, else [`DESKTOP_BOOT_ARGS`].
pub fn boot_args(env: &Env) -> String {
    match env.get("BERINGIA_DESKTOP_BOOT_ARGS") {
        Some(a) if !a.is_empty() => a.to_string(),
        _ => DESKTOP_BOOT_ARGS.to_string(),
    }
}

/// `beringia display side DIR TAG [--window-only] [WINDOW-OPTION...]`: the side (with --window-only the window and the
/// relay alone, for an entry that runs gpud itself) until SIGTERM or SIGINT, then ended in order. Prints
/// `window pid=N` once the window started.
pub fn run_side(env: &Env, dir: &Path, tag: &str, options: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let ended = super::signals::catch();
    let mut side = match options.split_first() {
        Some((first, rest)) if first == "--window-only" => Side::window(env, dir, tag, rest)?,
        _ => Side::start(env, dir, tag, options)?,
    };
    println!("window pid={}", side.window.as_ref().map_or(0, Child::id));
    while !ended.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(200));
    }
    side.stop();
    Ok(())
}

#[cfg(test)]
mod side_tests {
    use super::*;

    #[test]
    fn a_users_machine_runs_the_window_from_the_panels_directory_a_developers_from_its_own() {
        // a user's machine has no local.env: image.warm refused there once ("BERINGIA_WIN_DIR (local.env) is not a
        // directory", job g5c3-newmachine)
        let t = std::env::temp_dir().join(format!("beringia-windir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let local = t.join("c/Local");
        let asked = std::cell::Cell::new(false);
        let d = win_dir_from(
            "",
            || {
                asked.set(true);
                Some(r"C:\Users\u\AppData\Local".into())
            },
            |w| (w == r"C:\Users\u\AppData\Local").then(|| local.display().to_string()),
        )
        .unwrap();
        assert_eq!(d, local.join("Beringia"));
        assert!(d.is_dir() && asked.get());
        let mine = t.join("w");
        let d = win_dir_from(
            mine.to_str().unwrap(),
            || panic!("Windows asked"),
            |_| panic!("Windows asked"),
        )
        .unwrap();
        assert_eq!(d, mine);
        assert_eq!(win_dir_from("", || Some("%LOCALAPPDATA%".into()), |_| None), None);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn gpud_s_cache_is_made_the_owners() {
        // a gpud that ran as root left it root's, and the owner's gpud then failed every device open on it (job
        // g5c3-start: "ShaderCache ... PermissionDenied", no login)
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let t = std::env::temp_dir().join(format!("beringia-gpudcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        let id = |a: &str| {
            String::from_utf8_lossy(&Command::new("id").arg(a).output().unwrap().stdout)
                .trim()
                .to_string()
        };
        gpud_cache(&t, &id("-un"), &id("-gn")).unwrap();
        let m = std::fs::metadata(t.join("cache")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o700);
        // SAFETY: no arguments
        assert_eq!(m.uid(), unsafe { libc::getuid() });
        let _ = std::fs::remove_dir_all(&t);
    }
}
