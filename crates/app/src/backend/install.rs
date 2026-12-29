// SPDX-License-Identifier: GPL-2.0-only
//! The first-run install, done: Beringia's runtime fetched and imported into WSL, the memory macOS needs reserved,
//! the user's key stored, Apple's update package and the KDK downloaded, `beringia setup` run. [`run`] is the order
//! and the ends of the stages, over a [`Host`] (the machine: [`Windows`], or a test's script); each stage reports
//! lines of `beringia setup --json`'s shape. A stage whose work is there is skipped, so a second run goes on from
//! where the first stopped.
use std::path::{Path, PathBuf};

use crate::install::{enough, gb, package_kernel, Key, NEED_FREE};
use crate::model::install::Line;

/// What macOS gets (wslconfig.rs's layout: 3 GiB below 4 GiB, the rest above).
pub const RESERVE_GIB: u32 = 8;

/// A download's "error" when the user stopped it for now.
pub const PAUSED: &str = "paused";

pub const NO_WSL: &str = "WSL is not installed, or is too old to say its version: run \"wsl --install\" (or \"wsl \
                          --update\") in an administrator terminal, restart Windows, then open Beringia again";
pub const NO_KEY: &str = "the key is missing: paste it again";

pub struct Request {
    /// VM & data directory: `wsl\`, `macos.vhdx`, and `downloads\`
    pub dir: PathBuf,
    /// Program installation directory (default `C:\Program Files\Beringia`, ADR 0020); None skips program placement
    pub program_dir: Option<PathBuf>,
    /// Register `program_dir` in Windows PATH and create Start Menu shortcut
    pub add_to_path: bool,
    pub distro: String,
    /// None: a try before this one stored it
    pub key: Option<Key>,
    /// a runtime package on this PC, instead of the release's
    pub package: Option<PathBuf>,
    /// the user agreed that .wslconfig is changed and WSL restarted, if the memory is not reserved yet
    pub reserve: bool,
}

/// The memory stage's failure when the reservation is missing and nobody agreed to make it.
pub const NO_CONSENT: &str = "Beringia needs 8 GB reserved for macOS in .wslconfig, and WSL restarted: agree to it \
                              first (--reserve-memory)";

/// What a stage does to the machine.
pub trait Host {
    /// WSL's kernel as `uname -r` names it; None: no WSL (or one too old to say)
    fn kernel(&self) -> Option<String>;
    fn has_distro(&self, name: &str) -> bool;
    /// bytes free on the drive `dir` is (or will be) on
    fn free(&self, dir: &Path) -> Result<u64, String>;
    /// the release's runtime package for `kernel`, fetched into `to` and checked
    fn fetch_runtime(&self, kernel: &str, to: &Path, progress: &mut dyn FnMut(f32, String)) -> Result<PathBuf, String>;
    fn import(&self, name: &str, dir: &Path, package: &Path) -> Result<(), String>;
    /// what .wslconfig reserves for macOS now, in GiB
    fn reserved_gib(&self) -> u32;
    /// reserve `gib` (the user agreed: WSL restarts) and tell the distribution's configuration
    fn reserve(&self, distro: &str, gib: u32) -> Result<(), String>;
    /// the KDK and Apple's update package in `dir`, fetched and checked: (kdk, update). Err([`PAUSED`]): stopped
    fn download(&self, dir: &Path, progress: &mut dyn FnMut(f32, String)) -> Result<(PathBuf, PathBuf), String>;
    fn store_key(&self, distro: &str, key: &Key) -> Result<(), String>;
    fn has_key(&self, distro: &str) -> bool;
    /// `beringia setup` with the two downloads; its steps as lines of the stage "setup"
    fn setup(&self, distro: &str, kdk: &Path, update: &Path, line: &mut dyn FnMut(Line)) -> Result<(), String>;
    /// Install the three-binary suite (`beringia-ui.exe`, `beringia.exe`, `beringiad.exe`) into `program_dir`
    /// (default `C:\Program Files\Beringia\`), register PATH, Start Menu shortcut, and Uninstall entry (ADR 0020).
    fn install_program(
        &self,
        _distro: &str,
        _dir: &Path,
        _program_dir: &Path,
        _add_to_path: bool,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Create the default dynamic sparse Windows VHDX system disk (`<dir>\macos.vhdx`, 256 GiB cap) after `setup`
    /// finishes so every install unifies on Windows `.vhdx` (Storage / Move / Grow / Compact / Snapshots always work).
    fn ensure_system_disk(&self, _distro: &str, _dir: &Path) -> Result<(), String> {
        Ok(())
    }
}

/// What a stage came to.
enum End {
    Done,
    Skipped(&'static str),
}

/// How a stage says how far it is: 0..1 and a few words.
type Progress<'a> = &'a mut dyn FnMut(f32, String);

/// One stage: its first line, its work (which reports how far it is), its last line. False: it failed or was paused.
fn stage(name: &str, emit: &mut dyn FnMut(Line), work: &mut dyn FnMut(Progress) -> Result<End, String>) -> bool {
    emit(Line::new(name, "running", 0.0, ""));
    // a download reports twice a second: a line when its words change
    let mut said = String::new();
    let end = work(&mut |p, m| {
        if m != said {
            said.clone_from(&m);
            emit(Line::new(name, "running", p, m))
        }
    });
    match end {
        Ok(End::Done) => emit(Line::new(name, "done", 1.0, "")),
        Ok(End::Skipped(why)) => emit(Line::new(name, "skipped", 1.0, why)),
        Err(e) if e == PAUSED => {
            emit(Line::new(name, "paused", 0.0, ""));
            return false;
        }
        Err(e) => {
            emit(Line::new(name, "failed", 0.0, e));
            return false;
        }
    }
    true
}

/// The stages in order (model::install::STAGES). True: macOS is set up. False: the last line says which stage
/// failed (or was paused) and why.
pub fn run(req: &Request, host: &dyn Host, emit: &mut dyn FnMut(Line)) -> bool {
    let downloads = req.dir.join("downloads");
    let there = host.has_distro(&req.distro);
    let mut package: Option<PathBuf> = req.package.clone();

    if !stage("runtime.fetch", emit, &mut |progress| {
        if there {
            return Ok(End::Skipped("Beringia is in WSL already"));
        }
        let kernel = host.kernel().ok_or(NO_WSL)?;
        let free = host.free(&req.dir)?;
        if enough(free).is_err() {
            return Err(format!(
                "drive {} has {} GB free; Beringia needs {} GB",
                drive(&req.dir),
                gb(free),
                gb(NEED_FREE)
            ));
        }
        match &package {
            Some(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match package_kernel(&name) {
                    Some(k) if k == kernel => Ok(End::Skipped("a package from this PC")),
                    Some(_) => Ok(End::Skipped(
                        "a package from this PC (will build kernel tree for this WSL)",
                    )),
                    None => Err(format!(
                        "{name} is not a Beringia runtime package (beringia-runtime-….tar.zst)"
                    )),
                }
            }
            None => {
                package = Some(host.fetch_runtime(&kernel, &downloads, progress)?);
                Ok(End::Done)
            }
        }
    }) {
        return false;
    }

    if !stage("runtime.import", emit, &mut |_| {
        if !there {
            let p = package.as_deref().ok_or("no runtime package")?;
            host.import(&req.distro, &req.dir, p)?;
        }
        if let Some(pdir) = req.program_dir.as_deref().filter(|p| !p.as_os_str().is_empty()) {
            host.install_program(&req.distro, &req.dir, pdir, req.add_to_path)?;
        }
        if there {
            Ok(End::Skipped("Beringia is in WSL already"))
        } else {
            Ok(End::Done)
        }
    }) {
        return false;
    }

    if !stage("memory", emit, &mut |_| {
        if host.reserved_gib() >= RESERVE_GIB {
            return Ok(End::Skipped("the memory is reserved already"));
        }
        if !req.reserve {
            return Err(NO_CONSENT.into());
        }
        host.reserve(&req.distro, RESERVE_GIB)?;
        Ok(End::Done)
    }) {
        return false;
    }

    // before the long stages: a panel closed during them goes on without asking for the key again
    if !stage("key", emit, &mut |_| match &req.key {
        Some(k) => {
            host.store_key(&req.distro, k)?;
            Ok(End::Done)
        }
        None if host.has_key(&req.distro) => Ok(End::Skipped("the key is stored already")),
        None => Err(NO_KEY.to_string()),
    }) {
        return false;
    }

    let mut files: Option<(PathBuf, PathBuf)> = None;
    if !stage("downloads", emit, &mut |progress| {
        files = Some(host.download(&downloads, progress)?);
        Ok(End::Done)
    }) {
        return false;
    }
    let Some((kdk, update)) = files else { return false };

    emit(Line::new("setup", "running", 0.0, ""));
    let mut ended: Option<String> = None;
    let r = host.setup(&req.distro, &kdk, &update, &mut |l: Line| {
        if l.state != "running" {
            ended = Some(l.state.clone());
        }
        emit(l)
    });
    match (r, ended.as_deref()) {
        (_, Some("failed")) => false,
        (Ok(()), Some("done")) => match host.ensure_system_disk(&req.distro, &req.dir) {
            Ok(()) => true,
            Err(e) => {
                emit(Line::new("setup", "failed", 0.0, format!("system disk: {e}")));
                false
            }
        },
        (Ok(()), _) => match host.ensure_system_disk(&req.distro, &req.dir) {
            Ok(()) => {
                emit(Line::new("setup", "done", 1.0, ""));
                true
            }
            Err(e) => {
                emit(Line::new("setup", "failed", 0.0, format!("system disk: {e}")));
                false
            }
        },
        (Err(e), _) => {
            emit(Line::new("setup", "failed", 0.0, e));
            false
        }
    }
}

/// The drive a path is on, as a message names it ("D:"); the path itself when it has none.
pub fn drive(dir: &Path) -> String {
    let s = dir.to_string_lossy();
    match s.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => format!("{}:", (*d as char).to_ascii_uppercase()),
        _ => s.into_owned(),
    }
}

/// How much of the downloads is there, as the page says it: "7.4 / 19.5 GB" (10^9, as the download pages count).
pub fn of_gb(done: u64, total: u64) -> String {
    format!("{:.1} / {:.1} GB", done as f64 / 1e9, total as f64 / 1e9)
}

/// Format live download telemetry: transferred/total, optional speed (MB/s or KB/s), and optional ETA.
pub fn transfer_summary(done: u64, total: u64, speed_bps: Option<f64>) -> String {
    let base = of_gb(done, total);
    let Some(bps) = speed_bps.filter(|v| *v >= 1024.0) else {
        return base;
    };
    let speed = if bps >= 1_000_000.0 {
        format!("{:.1} MB/s", bps / 1_000_000.0)
    } else {
        format!("{:.0} KB/s", bps / 1_000.0)
    };
    let rem = total.saturating_sub(done) as f64;
    let secs = (rem / bps).ceil() as u64;
    let eta = if secs < 60 {
        "< 1 min".to_string()
    } else {
        format!("~{} min", secs.div_ceil(60))
    };
    format!("{base} · {speed} · {eta}")
}

#[cfg(windows)]
pub use win::{remove, unregister, Windows};

#[cfg(windows)]
mod win {
    use super::*;
    use crate::backend::wsl::{key_script, setup_lines, wsl_path, WslCommand};
    use crate::download::{Fetch, Item, State};
    use crate::install::{kernel_of, reserved_gib, wsl_text};
    use crate::selfupdate;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    const NO_WINDOW: u32 = 0x0800_0000;

    /// This PC.
    pub struct Windows {
        /// set to stop the downloads for now
        pub pause: Arc<AtomicBool>,
        /// beringia's name in the distribution
        pub cli: String,
    }

    pub(super) fn wsl(args: &[&str]) -> Command {
        let mut c = Command::new("wsl.exe");
        c.args(args).env("WSL_UTF8", "1").creation_flags(NO_WINDOW);
        c
    }

    /// A command's output as text and whether it succeeded; None: it could not run.
    pub(super) fn text_of(mut c: Command) -> Option<(bool, String)> {
        let o = c.stdin(Stdio::null()).output().ok()?;
        let mut t = wsl_text(&o.stdout);
        t.push_str(&wsl_text(&o.stderr));
        Some((o.status.success(), t))
    }

    /// How long a question to wsl.exe (its version, its list) may take: a WSL that hangs must not hang the asker.
    const PROBE: std::time::Duration = std::time::Duration::from_secs(30);

    /// [`text_of`] for a command that says little, given up (and killed) after `limit`.
    fn text_within(mut c: Command, limit: std::time::Duration) -> Option<(bool, String)> {
        let mut child = c
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        let end = std::time::Instant::now() + limit;
        while child.try_wait().ok()?.is_none() {
            if std::time::Instant::now() >= end {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let o = child.wait_with_output().ok()?;
        let mut t = wsl_text(&o.stdout);
        t.push_str(&wsl_text(&o.stderr));
        Some((o.status.success(), t))
    }

    /// The distribution removed, if it is the one this panel imported into `dir`.
    pub fn remove(dir: &Path, name: &str) -> Result<(), String> {
        if !crate::install::made_here(dir, name) {
            return Err(format!(
                "{name} was not installed by this panel into {}: it is left alone (wsl --unregister {name} removes it)",
                dir.display()
            ));
        }
        unregister(name)
    }

    pub(super) fn last_line(t: &str) -> String {
        t.lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("")
            .to_string()
    }

    fn curl_text(url: &str) -> Result<String, String> {
        let o = Command::new("curl.exe")
            .args([
                "-s",
                "-L",
                "--max-time",
                "60",
                "-H",
                "Accept: application/vnd.github+json",
            ])
            .arg("-H")
            .arg(format!("User-Agent: beringia/{}", env!("CARGO_PKG_VERSION")))
            .arg(url)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| format!("curl.exe: {e}"))?;
        if !o.status.success() {
            return Err(format!(
                "no answer from {url} (curl.exe: exit {}): check the network",
                o.status.code().unwrap_or(-1)
            ));
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// The distribution and everything in it removed from WSL (its disk file with it).
    pub fn unregister(name: &str) -> Result<(), String> {
        match text_of(wsl(&["--unregister", name])) {
            Some((true, _)) => Ok(()),
            Some((false, t)) => Err(format!("wsl --unregister {name}: {}", last_line(&t))),
            None => Err(NO_WSL.into()),
        }
    }

    impl Windows {
        pub(super) fn cmd(&self, distro: &str) -> WslCommand {
            WslCommand {
                distro: Some(distro.to_string()),
                cli: self.cli.clone(),
            }
        }

        /// The items into `dir`, one after the other, each going on from what is there and checked; progress over
        /// all of them.
        fn fetch_all(
            &self,
            items: Vec<Item>,
            dir: &Path,
            progress: &mut dyn FnMut(f32, String),
        ) -> Result<Vec<PathBuf>, String> {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let total: u64 = items.iter().map(|i| i.size).sum();
            let have = |i: &Item| std::fs::metadata(dir.join(&i.file)).map(|m| m.len()).unwrap_or(0);
            let missing: u64 = items.iter().map(|i| i.size.saturating_sub(have(i))).sum();
            let free = self.free(dir)?;
            // a little over: the drive is not filled to its last byte
            let want = missing + (1 << 30);
            if missing > 0 && free < want {
                return Err(format!(
                    "drive {} has {} GB free; the downloads need {} GB more",
                    drive(dir),
                    gb(free),
                    gb(want - free) + 1
                ));
            }
            let mut before = 0u64;
            let mut paths = Vec::new();
            let mut ema_bps: Option<f64> = None;
            for item in items {
                let size = item.size;
                let path = dir.join(&item.file);
                let mut whole = false;
                if have(&item) == size {
                    // whole already: only checked. A whole file with the wrong digest is not resumable: it goes,
                    // and is fetched again
                    match crate::download::verify(&item, &path, &mut |_| {}) {
                        Ok(()) => whole = true,
                        Err(_) => std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?,
                    }
                }
                let mut last_at = std::time::Instant::now();
                let mut last_all = before + have(&item).min(size);
                let mut say = |done: u64, measure: bool| {
                    let all = before + done.min(size);
                    if measure {
                        let now = std::time::Instant::now();
                        let dt = now.duration_since(last_at).as_secs_f64();
                        if dt >= 0.35 {
                            let delta = all.saturating_sub(last_all) as f64;
                            let inst = delta / dt;
                            ema_bps = Some(match ema_bps {
                                Some(prev) if inst > 0.0 => prev * 0.65 + inst * 0.35,
                                Some(prev) => prev * 0.5,
                                None => inst,
                            });
                            last_at = now;
                            last_all = all;
                        }
                    }
                    progress(all as f32 / total.max(1) as f32, transfer_summary(all, total, ema_bps))
                };
                if !whole {
                    let mut f = Fetch::new(item, dir);
                    f.start()?;
                    loop {
                        if self.pause.load(Ordering::SeqCst) {
                            f.pause();
                            return Err(PAUSED.into());
                        }
                        match f.poll() {
                            State::Done => break,
                            State::Failed(e) => return Err(e),
                            State::Running { done, .. } => say(done, true),
                            State::Idle | State::Paused { .. } => f.start()?,
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
                say(size, false);
                before += size;
                paths.push(path);
            }
            Ok(paths)
        }
    }

    impl Host for Windows {
        fn kernel(&self) -> Option<String> {
            text_within(wsl(&["--version"]), PROBE).and_then(|(_, t)| kernel_of(&t))
        }

        fn has_distro(&self, name: &str) -> bool {
            text_within(wsl(&["-l", "-q"]), PROBE).is_some_and(|(_, t)| t.lines().any(|l| l.trim() == name))
        }

        fn free(&self, dir: &Path) -> Result<u64, String> {
            // the folder may still be to make: the nearest one that is there
            let mut d = dir;
            while !d.is_dir() {
                d = d.parent().ok_or_else(|| format!("{}: no such drive", dir.display()))?;
            }
            crate::disk::location(d).map(|l| l.free)
        }

        fn fetch_runtime(
            &self,
            kernel: &str,
            to: &Path,
            progress: &mut dyn FnMut(f32, String),
        ) -> Result<PathBuf, String> {
            let version = env!("CARGO_PKG_VERSION");
            let json = curl_text(&selfupdate::release_url(version))?;
            let Some((name, url, size, _exact)) = selfupdate::runtime_asset_or_fallback(&json, version, kernel) else {
                return Err(if selfupdate::asset(&json, selfupdate::SUMS).is_some() {
                    format!(
                        "this release has no runtime package for WSL's kernel {kernel}: update WSL (wsl --update) and \
                         open Beringia again"
                    )
                } else {
                    format!("Beringia {version} has no release to download yet: use a runtime package from a file")
                });
            };
            let (sums_url, _) = selfupdate::asset(&json, selfupdate::SUMS)
                .ok_or_else(|| format!("the release has no {}", selfupdate::SUMS))?;
            let sums = curl_text(&sums_url)?;
            let sum =
                selfupdate::sum_for(&sums, &name).ok_or_else(|| format!("{} names no {name}", selfupdate::SUMS))?;
            let item = Item {
                name: "Beringia's runtime".into(),
                url,
                size,
                digest: format!("sha256:{sum}"),
                file: name,
                agent: String::new(),
            };
            let mut p = self.fetch_all(vec![item], to, progress)?;
            Ok(p.remove(0))
        }

        fn import(&self, name: &str, dir: &Path, package: &Path) -> Result<(), String> {
            let disk = dir.join("wsl");
            std::fs::create_dir_all(&disk).map_err(|e| format!("{}: {e}", disk.display()))?;
            let mut c = wsl(&["--import", name]);
            c.arg(&disk).arg(package).args(["--version", "2"]);
            match text_of(c) {
                // without the mark the panel will not remove it: not a reason to fail the install
                Some((true, _)) => {
                    let _ = crate::install::mark(dir, name);
                    Ok(())
                }
                Some((false, t)) => Err(format!("wsl --import: {}", last_line(&t))),
                None => Err(NO_WSL.into()),
            }
        }

        fn reserved_gib(&self) -> u32 {
            crate::wslconfig::path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map_or(0, |t| reserved_gib(&t))
        }

        fn reserve(&self, distro: &str, gib: u32) -> Result<(), String> {
            crate::wslconfig::apply(gib).map_err(|e| format!(".wslconfig: {e}"))?;
            // WSL reads .wslconfig at its start
            if !text_of(wsl(&["--shutdown"])).is_some_and(|(ok, _)| ok) {
                return Err("wsl --shutdown failed: restart WSL, then try again".into());
            }
            let c = self.cmd(distro);
            let low = gib.min(3);
            for (k, v) in [("memory.low_gib", low), ("memory.high_gib", gib - low)] {
                if !text_of(c.command(&["config", "set", k, &v.to_string()])).is_some_and(|(ok, _)| ok) {
                    return Err(format!("beringia config set {k} {v} failed"));
                }
            }
            Ok(())
        }

        fn download(&self, dir: &Path, progress: &mut dyn FnMut(f32, String)) -> Result<(PathBuf, PathBuf), String> {
            let mut p = self.fetch_all(
                vec![crate::manifest::kdk(), crate::manifest::macos_update()],
                dir,
                progress,
            )?;
            let update = p.remove(1);
            Ok((p.remove(0), update))
        }

        fn store_key(&self, distro: &str, key: &Key) -> Result<(), String> {
            use std::io::Write;
            let c = self.cmd(distro);
            // the key goes in on standard input: it is in no command line
            let mut child = c
                .program("sh", &["-c", key_script()])
                .env("WSL_UTF8", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("wsl.exe: {e}"))?;
            if let Some(mut i) = child.stdin.take() {
                i.write_all(key.expose().as_bytes())
                    .map_err(|e| format!("the key was not stored: {e}"))?;
            }
            let o = child.wait_with_output().map_err(|e| format!("wsl.exe: {e}"))?;
            let path = wsl_text(&o.stdout).trim().to_string();
            if !o.status.success() || path.is_empty() {
                return Err(format!("the key was not stored: {}", last_line(&wsl_text(&o.stderr))));
            }
            match text_of(c.command(&["config", "set", "paths.osk_file", &path])) {
                Some((true, _)) => Ok(()),
                Some((false, t)) => Err(format!("beringia config set paths.osk_file: {}", last_line(&t))),
                None => Err(NO_WSL.into()),
            }
        }

        fn has_key(&self, distro: &str) -> bool {
            let c = self.cmd(distro);
            let Some((true, path)) = text_of(c.command(&["config", "get", "paths.osk_file"])) else {
                return false;
            };
            let path = path.trim();
            !path.is_empty() && text_of(c.program("test", &["-s", path])).is_some_and(|(ok, _)| ok)
        }

        fn setup(&self, distro: &str, kdk: &Path, update: &Path, line: &mut dyn FnMut(Line)) -> Result<(), String> {
            let c = self.cmd(distro);
            let at = |p: &Path| {
                let w = p.to_string_lossy().into_owned();
                wsl_path(&w).ok_or_else(|| format!("{w} is not on a drive WSL sees"))
            };
            let (kdk, update) = (at(kdk)?, at(update)?);
            // wsl.exe hands the line to the distribution's shell: the paths quoted for it, and given as they are
            // (std's own quoting is Windows'). Pass --no-disk so the GUI creates <req.dir>\macos.vhdx directly below.
            let mut cmd = c.command(&["setup", "--json", "--no-disk"]);
            {
                use std::os::windows::process::CommandExt;
                cmd.raw_arg(format!(
                    "--kdk-file {} --update-file {}",
                    crate::install::sh_quote(&kdk),
                    crate::install::sh_quote(&update)
                ));
            }
            setup_lines(cmd, line)
        }

        fn ensure_system_disk(&self, distro: &str, dir: &Path) -> Result<(), String> {
            let c = self.cmd(distro);
            if text_of(c.command(&["config", "get", "disk.vhdx"])).is_some_and(|(ok, out)| ok && !out.trim().is_empty())
            {
                return Ok(());
            }
            const DEFAULT_VHDX_BYTES: u64 = 256 << 30;
            const GOLDEN_BYTES: u64 = 37 << 30;
            let loc = crate::disk::location(dir)?;
            crate::disk::check_location(&loc, DEFAULT_VHDX_BYTES, true, GOLDEN_BYTES).map_err(|e| format!("{e:?}"))?;
            let vhdx_path = dir.join("macos.vhdx");
            crate::disk::create_system_disk(&c, &vhdx_path, DEFAULT_VHDX_BYTES, true, &mut |_| {}, &mut |_, _| {})
        }

        fn install_program(
            &self,
            distro: &str,
            dir: &Path,
            program_dir: &Path,
            add_to_path: bool,
        ) -> Result<(), String> {
            let ui_src = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
            let bin_stage = dir.join("downloads").join("bin");
            let _ = std::fs::create_dir_all(&bin_stage);
            let extract = |name: &str| -> Option<PathBuf> {
                let linux_path = format!("/opt/beringia/prebuilt/build/windows/{name}");
                let out = wsl(&["-d", distro, "--", "cat", &linux_path])
                    .stdin(Stdio::null())
                    .output()
                    .ok()?;
                if !out.status.success() || out.stdout.is_empty() {
                    return None;
                }
                let dst = bin_stage.join(name);
                std::fs::write(&dst, &out.stdout).ok()?;
                Some(dst)
            };
            let cli_src = extract("beringia.exe");
            let daemon_src = extract("beringiad.exe");
            let args = crate::program::InstallProgramArgs {
                program_dir: program_dir.to_path_buf(),
                ui_src,
                cli_src,
                daemon_src,
                add_path: add_to_path,
                machine: crate::program::is_protected_dir(program_dir),
            };
            crate::program::install_maybe_elevated(&args)
        }
    }
}
