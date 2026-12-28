// SPDX-License-Identifier: GPL-2.0-only
//! `beringia desktop [--stop]`: boot the hosted macOS to its desktop and show it, the entry for using it, not a test
//! (as root; moved from scripts/run/desktop.sh, migration step 5). It runs until the desktop's window is closed (or
//! Ctrl-C, or `beringia desktop --stop` from another terminal), then shuts macOS down and stops everything it started.
//!
//! What it boots: a snapshot of the golden image (a warm image, docs/adr/0013-warm-golden.md), on the GPU display path
//! (display.rs: the remote Metal device, presents through beringia-gpud), with the network up. Three things are written
//! into the snapshot, all parts of Beringia that macOS runs: this tree's CPU Metal bundle, its sound card (BeringiaAudio
//! .driver; played on this machine by beringia-audiod), and beringia-chand, macOS's end of the console channel, through
//! which the boot's phases are asked. Nothing of the tests goes in: no probe, no test window, no permission grant, no
//! sshd. The window is an ordinary Windows window: the desktop scaled to fit, its rate in the title; it takes the
//! keyboard and the pointer and plays the sound. The account is beringia, password beringia.
//!
//! DESKTOP_SECONDS=N ends the run N seconds after the desktop is reached; a boot that has not reached it after
//! DESKTOP_BOOT_TIMEOUT seconds (default 600) is ended as failed, with the phase it stopped before (phases.rs); where
//! the user sets macOS up (account mode own) that limit ends when WindowServer runs ([`phases_args`]).
//! BERINGIA_EMIT_PHASES=1 (`beringia start`) also prints the phase lines and "BERINGIA_RUN <id>" on stdout. The run's
//! evidence is in $BERINGIA_RUNS_DIR/<id>/, with macOS's logs harvested at the end; this entry's own logs in
//! $BERINGIA_WORK/desktop/<time>/.
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use beringia_core::Env;

use super::display::{self, Side};
use super::signals;
use crate::run::common::{log, num, owner, prep_mark, prep_times, stale_artifacts, var};
use crate::run::machine;
use crate::run::sys::Sys;

/// The effective display path chosen for a desktop start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPath {
    Gpu,
    Software { fallback_reason: Option<&'static str> },
}

impl DisplayPath {
    pub fn is_software(self) -> bool {
        matches!(self, DisplayPath::Software { .. })
    }
}

/// Choose GPU vs software display path: explicit `software` stays software; otherwise when `/dev/dxg`,
/// `dzn_icd.json`, or `beringia-gpud` is absent (e.g. a host without WSL GPU-PV / dGPU), fall back cleanly to the
/// software display path (`beringia_metal=0 beringia_present=0`).
pub fn resolve_display_path(
    configured: &str,
    dxg_exists: bool,
    dzn_icd_exists: bool,
    gpud_exists: bool,
) -> DisplayPath {
    if configured == "software" {
        return DisplayPath::Software { fallback_reason: None };
    }
    if !dxg_exists {
        return DisplayPath::Software {
            fallback_reason: Some("/dev/dxg is absent (no WSL GPU paravirtualization)"),
        };
    }
    if !dzn_icd_exists {
        return DisplayPath::Software {
            fallback_reason: Some("dzn_icd.json is absent"),
        };
    }
    if !gpud_exists {
        return DisplayPath::Software {
            fallback_reason: Some("beringia-gpud is absent"),
        };
    }
    DisplayPath::Gpu
}

/// What the snapshot gets: the CPU Metal bundle (when present), the sound card, the console channel's daemon,
/// optional Windows SMB share mount, and the displays agent (kept last because `experiment` appends `$MNT` to the
/// final command).
/// Detect all Windows `drvfs` mount letters from `/proc/mounts` (matching `crates/fsd/src/drives.rs`).
pub fn detect_windows_drives_from(mounts: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in mounts.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 {
            continue;
        }
        let opts = f[3];
        let Some(i) = opts.find("path=") else { continue };
        let p = &opts.as_bytes()[i + 5..];
        if !opts.contains("aname=drvfs") || p.len() < 2 || p[1] != b':' {
            continue;
        }
        let letter = (p[0] as char).to_ascii_uppercase().to_string();
        if !out.contains(&letter) {
            out.push(letter);
        }
    }
    out.sort();
    out
}

fn detect_windows_drives() -> Vec<String> {
    std::fs::read_to_string("/proc/mounts")
        .map(|s| detect_windows_drives_from(&s))
        .unwrap_or_default()
}

fn share_drives_enabled() -> bool {
    if let Ok(v) = std::env::var("BERINGIA_SHARE_DRIVES") {
        match v.as_str() {
            "0" | "false" => return false,
            "1" | "true" => return true,
            _ => {}
        }
    }
    beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("share.drives").ok().cloned())
        .is_none_or(|v| matches!(v, beringia_core::config::Value::Bool(true)))
}

pub fn image_patch_with_fs(
    bundle: &str,
    sound: &str,
    chand: &str,
    agent: &str,
    share_conf: Option<&str>,
    fs_mount: Option<(&str, &[String])>,
) -> String {
    let mut parts = Vec::new();
    if !bundle.is_empty() {
        parts.push(format!(
            "\"$BERINGIA_CLI\" image patch copy-into \"{bundle}\" /Library/GPUBundles/XnuCpuMetal.bundle \"$MNT\""
        ));
    }
    parts.push(format!(
        "\"$BERINGIA_CLI\" image patch copy-into \"{sound}\" /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver \"$MNT\""
    ));
    parts.push(format!(
        "\"$BERINGIA_CLI\" image patch chan-daemon \"{chand}\" \"$MNT\""
    ));
    if let Some((prog, drives)) = fs_mount.filter(|(p, d)| !p.is_empty() && !d.is_empty()) {
        let joined = drives.join(" ");
        parts.push(format!(
            "\"$BERINGIA_CLI\" image patch fs-mount --if-account \"{prog}\" {joined} \"$MNT\""
        ));
    } else {
        parts.push("rm -f \"$MNT/Library/LaunchDaemons/org.beringia.fs.plist\"".to_string());
    }
    if let Some(conf) = share_conf.filter(|c| !c.is_empty()) {
        parts.push(format!(
            "\"$BERINGIA_CLI\" image patch windows-share \"{conf}\" \"$MNT\""
        ));
    }
    parts.push(format!("\"$BERINGIA_CLI\" image patch displays-agent \"{agent}\""));
    parts.join(" && ")
}

/// Build the image-patch command line using the unified `beringia-agent` (`BeringiaAgent.app`, v0.3.0 / 6.2) when
/// present, falling back to legacy per-binary patches (`chan-daemon`, `fs-mount`, `displays-agent`) otherwise.
#[allow(dead_code, clippy::too_many_arguments)]
pub fn image_patch_unified(
    bundle: &str,
    sound: &str,
    unified_agent: Option<&str>,
    chand: &str,
    agent: &str,
    share_conf: Option<&str>,
    fs_mount: Option<(&str, &[String])>,
) -> String {
    image_patch_unified_ext(
        bundle,
        sound,
        unified_agent,
        chand,
        agent,
        share_conf,
        fs_mount,
        false,
        None,
    )
}

/// Extended unified image-patch builder supporting `v0.4.0` guest background trim (`--trim`) and host IANA timezone
/// sync (`--tz <IANA>`).
#[allow(clippy::too_many_arguments)]
pub fn image_patch_unified_ext(
    bundle: &str,
    sound: &str,
    unified_agent: Option<&str>,
    chand: &str,
    agent: &str,
    share_conf: Option<&str>,
    fs_mount: Option<(&str, &[String])>,
    trim: bool,
    tz: Option<&str>,
) -> String {
    let Some(ua) = unified_agent.filter(|s| !s.is_empty()) else {
        return image_patch_with_fs(bundle, sound, chand, agent, share_conf, fs_mount);
    };
    let mut parts = Vec::new();
    if !bundle.is_empty() {
        parts.push(format!(
            "\"$BERINGIA_CLI\" image patch copy-into \"{bundle}\" /Library/GPUBundles/XnuCpuMetal.bundle \"$MNT\""
        ));
    }
    parts.push(format!(
        "\"$BERINGIA_CLI\" image patch copy-into \"{sound}\" \"/Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver\" \"$MNT\""
    ));
    if let Some(conf) = share_conf.filter(|c| !c.is_empty()) {
        parts.push(format!(
            "\"$BERINGIA_CLI\" image patch windows-share \"{conf}\" \"$MNT\""
        ));
    }
    let drives_flag = fs_mount
        .filter(|(_, d)| !d.is_empty())
        .map(|(_, d)| format!(" --drives {}", d.join(",")))
        .unwrap_or_default();
    let trim_flag = if trim { " --trim" } else { "" };
    let tz_flag = tz
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b)))
        .map(|s| format!(" --tz {s}"))
        .unwrap_or_default();
    // Note: `beringia experiment --image-patch` appends the mount path to the final command, so omit `"$MNT"` here.
    parts.push(format!(
        "\"$BERINGIA_CLI\" image patch guest-agent{drives_flag}{trim_flag}{tz_flag} \"{ua}\""
    ));
    parts.join(" && ")
}

#[allow(dead_code)]
pub fn image_patch_with_share(bundle: &str, sound: &str, chand: &str, agent: &str, share_conf: Option<&str>) -> String {
    image_patch_with_fs(bundle, sound, chand, agent, share_conf, None)
}

#[allow(dead_code)]
pub fn image_patch(bundle: &str, sound: &str, chand: &str, agent: &str) -> String {
    image_patch_with_fs(bundle, sound, chand, agent, None, None)
}

/// Convert `share.windows_dir` (e.g. `C:\Users\me\Documents` or `/mnt/c/...`) into a `PATH=NAME` spec accepted by
/// `tools/net/beringia-share.sh`. Non-ASCII or root folder names fall back to share name `Windows`.
pub fn share_spec(windows_dir: &str) -> Option<String> {
    let trimmed = windows_dir.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    let clean = trimmed.trim_end_matches(['\\', '/']);
    let leaf = clean.rsplit(['\\', '/']).next().unwrap_or("");
    let ok = !leaf.is_empty()
        && leaf.len() <= 31
        && leaf.as_bytes()[0].is_ascii_alphanumeric()
        && leaf
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    let name = if ok { leaf } else { "Windows" };
    Some(format!("{trimmed}={name}"))
}

/// sound.output and sound.input from the caller's configuration (`beringia config`).
fn sound_devices() -> (String, String) {
    let c = beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus()).ok();
    let get = |key: &str, var: &str| {
        std::env::var(var)
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| c.as_ref().and_then(|c| c.get(key).ok().map(|v| v.to_string())))
            .unwrap_or_default()
    };
    (
        get("sound.output", "BERINGIA_SOUND_OUTPUT"),
        get("sound.input", "BERINGIA_SOUND_INPUT"),
    )
}

/// Extra window options for configured audio output/input devices.
pub fn sound_window_options(output: &str, input: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !output.is_empty() {
        out.push("--sound-output".into());
        out.push(output.into());
    }
    if !input.is_empty() {
        out.push("--sound-input".into());
        out.push(input.into());
    }
    out
}

/// display.mode, display.menubar and display.redock from the caller's configuration (`beringia config`);
/// BERINGIA_DISPLAY_MODE, BERINGIA_DISPLAY_MENUBAR and BERINGIA_DISPLAY_REDOCK in this process's environment win.
fn display_mode() -> (String, String, String) {
    let c = beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus()).ok();
    let get = |key: &str, var: &str, default: &str| {
        std::env::var(var)
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| c.as_ref().and_then(|c| c.get(key).ok().map(|v| v.to_string())))
            .unwrap_or_else(|| default.to_string())
    };
    (
        get("display.mode", "BERINGIA_DISPLAY_MODE", "desktop"),
        get("display.menubar", "BERINGIA_DISPLAY_MENUBAR", "shown"),
        get("display.redock", "BERINGIA_DISPLAY_REDOCK", "full"),
    )
}

/// Extra window options for the Hybrid mode re-dock policy (`display.redock`: `full` or `explicit`).
pub fn redock_window_options(redock: &str) -> Vec<String> {
    let val = match redock {
        "explicit" => "explicit",
        _ => "full",
    };
    vec!["--redock".into(), val.into()]
}

/// Target display refresh rate from `BERINGIA_DISPLAY_REFRESH` or `display.refresh` (`60`, `120`, or `144` Hz).
fn display_refresh() -> u32 {
    let c = beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus()).ok();
    let raw = std::env::var("BERINGIA_DISPLAY_REFRESH")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            c.as_ref()
                .and_then(|c| c.get("display.refresh").ok().map(|v| v.to_string()))
        })
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(60);
    match raw {
        120 | 144 => raw,
        _ => 60,
    }
}

/// Extra window options for high-refresh targets (`120` or `144` Hz); omitted at default `60` Hz.
pub fn refresh_window_options(refresh: u32) -> Vec<String> {
    match refresh {
        120 | 144 => vec!["--refresh".into(), refresh.to_string()],
        _ => Vec::new(),
    }
}

/// Read interop flags (`share.clipboard`, `share.clipboard_files`, and mutually exclusive `input.ime_mode`).
fn interop_settings() -> (bool, bool, bool) {
    let c = beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus()).ok();
    let flag = |key: &str| {
        c.as_ref()
            .and_then(|c| c.get(key).ok())
            .is_none_or(|v| matches!(v, beringia_core::config::Value::Bool(true)))
    };
    let win_ime = c
        .as_ref()
        .and_then(|c| c.get("input.ime_mode").ok())
        .is_some_and(|v| v.to_string() == "windows");
    (flag("share.clipboard"), flag("share.clipboard_files"), win_ime)
}

/// Extra window flags for clipboard and mutually exclusive IME mode (`macos` default vs `windows`).
pub fn interop_window_options(clipboard: bool, clipboard_files: bool, win_ime: bool) -> Vec<String> {
    let mut out = Vec::new();
    if !clipboard {
        out.push("--no-clipboard".into());
    }
    if !clipboard_files {
        out.push("--no-clipboard-files".into());
    }
    out.push("--ime-mode".into());
    out.push(if win_ime { "windows" } else { "macos" }.into());
    out
}

/// Read `guest.trim`, `guest.sync_timezone`, and `display.gpu` from user config.
fn guest_and_gpu_settings() -> (bool, bool, String) {
    let c = beringia_core::config::load(&beringia_core::env::config_path(), beringia_core::env::linux_cpus()).ok();
    let flag = |key: &str| {
        c.as_ref()
            .and_then(|c| c.get(key).ok())
            .is_none_or(|v| matches!(v, beringia_core::config::Value::Bool(true)))
    };
    let gpu = c
        .as_ref()
        .and_then(|c| c.get("display.gpu").ok().map(|v| v.to_string()))
        .unwrap_or_else(|| "auto".into());
    (flag("guest.trim"), flag("guest.sync_timezone"), gpu)
}

/// The window's options from the configuration (display.mode, display.menubar): always passes the agent connection
/// arguments even in `desktop` mode so the user can live-switch to `borderless` or `windows` without rebooting macOS.
pub fn window_options(mode: &str, menubar: &str, distro: &str, owner: &str, cli: &str, instance: u32) -> Vec<String> {
    let mode = if mode.is_empty() { "desktop" } else { mode };
    let n = instance.to_string();
    [
        "--mode",
        mode,
        "--menubar",
        menubar,
        "--distro",
        distro,
        "--agent-user",
        owner,
        "--agent-cli",
        cli,
        "--agent-instance",
        &n,
    ]
    .map(String::from)
    .to_vec()
}

/// `beringia desktop --window-args`: the window's mode options for this instance (display.mode, display.menubar), one
/// a line: what `beringia desktop` gives the window, for the control panel's reopened window. None in the desktop mode.
pub fn window_args(env: &Env) -> Result<i32, String> {
    let (mode, menubar, redock) = display_mode();
    let refresh = display_refresh();
    let (sound_out, sound_in) = sound_devices();
    let (clip, clip_files, ime) = interop_settings();
    let (_, _, owner) = owner(env);
    let bi: u32 = num(env, "bi", 0);
    let distro = machine::wsl_distro(&Sys::from_env());
    let mut args = window_options(&mode, &menubar, &distro, &owner, &exe().display().to_string(), bi);
    args.extend(redock_window_options(&redock));
    args.extend(refresh_window_options(refresh));
    args.extend(sound_window_options(&sound_out, &sound_in));
    args.extend(interop_window_options(clip, clip_files, ime));
    for a in args {
        println!("{a}");
    }
    Ok(0)
}

/// What a failed boot is called: the last `error:` line of the experiment's log (its own reason), with the log's
/// path; "the boot failed" when it left none.
pub fn boot_failure(exp_text: &str, exp_log: &Path) -> String {
    let why = exp_text
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("error: "))
        .unwrap_or("the boot failed");
    format!("{why} ({})", exp_log.display())
}

/// The serving processes of gpud that a signal ended, from its log (`beringia-gpud: ring N: process P died of signal
/// S; the ring is dead`): "ring N: process P died of signal S" each. One that exited is not among them.
pub fn renderer_deaths(gpud_log: &str) -> Vec<String> {
    gpud_log
        .lines()
        .filter_map(|l| l.strip_prefix("beringia-gpud: ")?.strip_suffix("; the ring is dead"))
        .filter(|l| l.contains(" died of signal "))
        .map(str::to_string)
        .collect()
}

/// `error` with the renderer that died before it, where gpud's log has one: the application that renderer drew for
/// could not draw again, and what the start then saw (macOS shut down, a phase never reached) may be what followed.
pub fn with_renderer_death(error: &str, gpud_log: &Path) -> String {
    let deaths = renderer_deaths(&std::fs::read_to_string(gpud_log).unwrap_or_default());
    let Some(last) = deaths.last() else {
        return error.to_string();
    };
    let more = if deaths.len() > 1 {
        format!(", {} in all", deaths.len())
    } else {
        String::new()
    };
    format!(
        "{error}; before that a renderer died ({last}{more}; {}): the application it drew for could not draw again",
        gpud_log.display()
    )
}

/// A line of the phases' watcher as the start passes it on: a failed phase's with [`with_renderer_death`].
pub fn phase_line_out(line: &str, gpud_log: &Path) -> String {
    let failed = line
        .strip_prefix("BERINGIA_PHASE ")
        .is_some_and(|rest| rest.split_whitespace().nth(1) == Some("failed"));
    if failed {
        with_renderer_death(line, gpud_log)
    } else {
        line.to_string()
    }
}

/// The phases watcher's arguments. Where the user sets macOS up (account mode `own`) the time limit ends when
/// WindowServer runs: macOS's own setup, and its login window after it, take as long as the person at them does, and
/// a boot ended for being slow there would end their setup. The ready-made account logs in by itself: its boot keeps
/// the limit to the desktop. `making_disk`: this start makes the system disk first (a copy of the golden image, as
/// long as the disk it is on takes), so the limit counts from the modules' load.
pub fn phases_args(timeout: &str, account_mode: &str, making_disk: bool) -> Vec<String> {
    let mut a = vec!["phases".to_string(), "--timeout".to_string(), timeout.to_string()];
    if account_mode == "own" {
        a.push("--wait-for-setup".into());
    }
    if making_disk {
        a.push("--limit-from-modules".into());
    }
    a
}

/// Whether this start makes the system disk first: the file mode, and no file yet.
pub fn makes_disk(disk: Option<&str>, exists: bool) -> bool {
    disk == Some("file") && !exists
}

/// The disk a desktop run boots (BERINGIA_DISK_MODE), None for the run's own snapshot of the golden image: a
/// configured system disk (`disk.uuid`) is the `device`; else an install whose user sets macOS up (account mode `own`)
/// boots its `file`, $BERINGIA_WORK/system/macos.img, so that what the user set up is there at the next start.
pub fn disk_mode(system_uuid: &str, account_mode: &str) -> Option<&'static str> {
    if !system_uuid.is_empty() {
        Some("device")
    } else if account_mode == "own" {
        Some("file")
    } else {
        None
    }
}

/// The desktop's boot arguments: the GPU display path's, without Metal and the GPU presents on the software path, and
/// without the verbose boot's words when BERINGIA_BOOT_VERBOSE=0.
pub fn boot_args(base: &str, software: bool, verbose: bool) -> String {
    let mut a = base.to_string();
    if software {
        a = a
            .replace("beringia_metal=2", "beringia_metal=0")
            .replace("beringia_present=2", "beringia_present=0");
    }
    if !verbose {
        a = a
            .split(' ')
            .filter(|w| !["-v", "debug=0x8", "serial=3", "startup_debug=1"].contains(w) && !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    a
}

/// Desktop boot arguments with optional strict AMFI enforcement (`BERINGIA_STRICT_AMFI=1`):
/// Static TrustCache (`trustcache.bin`) stays loaded in XNU by default, while `amfi_get_out_of_my_way=1`
/// is kept unless `strict_amfi` is explicitly opted in, because Apple's `WindowServer` enforces `CS_REQUIRE_LV`
/// and rejects non-Apple-Team-ID `XnuCpuMetal.bundle` plugins without library-validation bypass.
pub fn boot_args_with_trust_cache(base: &str, software: bool, verbose: bool, strict_amfi: bool) -> String {
    let a = boot_args(base, software, verbose);
    if !strict_amfi {
        return a;
    }
    a.split(' ')
        .filter(|w| *w != "amfi_get_out_of_my_way=1" && !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn collect_cdhashes(dir: &Path, out: &mut Vec<beringia_kc::trustcache::TrustCacheEntry>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else { continue };
        if meta.is_dir() {
            collect_cdhashes(&path, out);
        } else if meta.is_file() && meta.len() >= 64 && meta.len() <= 64 * 1024 * 1024 {
            if let Ok(bytes) = fs::read(&path) {
                let label = path.display().to_string();
                if let Ok(cdhash) = beringia_kc::trustcache::extract_macho_cdhash(&bytes, &label) {
                    out.push(beringia_kc::trustcache::TrustCacheEntry {
                        cdhash,
                        hash_type: 2,
                        flags: 0,
                    });
                }
            }
        }
    }
}

/// Stage Beringia's read-only guest runtime volume (`BeringiaRuntime`, mounted at `/Volumes/BeringiaRuntime:ro`
/// via `beringia-fsd`) and build the XNU Static TrustCache segment (`trustcache.bin`) containing exact 20-byte
/// SHA-256 CDHashes for all signed Mach-O guest plugins (`v1.1.0`).
pub fn stage_runtime_volume(
    state_dir: &Path,
    bundle: &str,
    sound: &str,
    unified_agent: Option<&str>,
) -> Result<(PathBuf, PathBuf, usize), String> {
    let rv = state_dir.join("runtime-vol");
    let _ = fs::remove_dir_all(&rv);
    fs::create_dir_all(&rv).map_err(|e| format!("create {}: {e}", rv.display()))?;

    let link_or_skip = |src: &str, name: &str| {
        if src.is_empty() {
            return;
        }
        let sp = Path::new(src);
        if sp.exists() {
            let dst = rv.join(name);
            let _ = std::os::unix::fs::symlink(sp, &dst);
        }
    };
    link_or_skip(bundle, "XnuCpuMetal.bundle");
    link_or_skip(sound, "BeringiaAudio.driver");
    if let Some(ua) = unified_agent.filter(|s| !s.is_empty()) {
        link_or_skip(ua, "beringia-agent");
    }

    let mut hashes = Vec::new();
    collect_cdhashes(&rv, &mut hashes);
    let tc_path = state_dir.join("trustcache.bin");
    if !hashes.is_empty() {
        let seg = beringia_kc::trustcache::build_dt_segment(&hashes);
        fs::write(&tc_path, seg).map_err(|e| format!("write {}: {e}", tc_path.display()))?;
    } else {
        let _ = fs::remove_file(&tc_path);
    }
    Ok((rv, tc_path, hashes.len()))
}

/// Inspect `Data`, `Preboot`, and `Update` volumes of `disk_path` read-only via `linux-apfs-rw` for an Apple-staged
/// macOS OTA Update Ramdisk (`Data/com.apple.installer/x86_64SURamDisk.dmg`, `Preboot/*/com.apple.installer/...`,
/// or `Update/...`). Returns `(staged_ramdisk_path, preboot_has_installer_boot_plist)`.
fn stage_update_ramdisk_from_disk(
    env: &Env,
    sys: &Sys,
    assets_path: &Path,
    disk_path: &Path,
) -> (Option<PathBuf>, bool) {
    if crate::run::mount::apfs_module(env, sys).is_err() {
        return (None, false);
    }
    let Ok(container) = beringia_image::apfs::read(disk_path) else {
        return (None, false);
    };
    let data_vol = container.volumes.iter().find(|v| v.role_name == "data").map(|v| v.slot);
    let preboot_vol = container
        .volumes
        .iter()
        .find(|v| v.role_name == "preboot")
        .map(|v| v.slot);
    let update_vol = container
        .volumes
        .iter()
        .find(|v| v.role_name == "update")
        .map(|v| v.slot);
    let dst_dir = assets_path.join("ota-ramdisk");
    let dst = dst_dir.join("x86_64SURamDisk.dmg");
    let bp_flag = dst_dir.join(".has-boot-plist");
    // Remove stale host staging before forking into `in_own_mounts` so parent can observe results on disk
    // (mutations to local Rust variables inside `in_own_mounts`'s forked child do not propagate back).
    let _ = fs::remove_file(&dst);
    let _ = fs::remove_file(&bp_flag);
    let _ = crate::install::warm::in_own_mounts(sys, || {
        let is_file = fs::metadata(disk_path).is_ok_and(|m| m.is_file());
        let dev = if is_file {
            sys.text("losetup", ["-f", "--show", "-r", &disk_path.display().to_string()])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "losetup failed".to_string())?
        } else {
            disk_path.display().to_string()
        };
        let mnt = std::env::temp_dir().join(format!("beringia-ota-rd-{}", std::process::id()));
        let _ = fs::create_dir_all(&mnt);

        // 1. Check Data/com.apple.installer/x86_64SURamDisk.dmg (Apple Tahoe 26.x primary OTA ramdisk location).
        if let Some(vol) = data_vol {
            let opt = format!("ro,vol={vol}");
            if sys
                .tool("mount")
                .args(["-t", "apfs", "-o", &opt, &dev, &mnt.display().to_string()])
                .status()
                .is_ok_and(|s| s.success())
            {
                for rel in [
                    "com.apple.installer/x86_64SURamDisk.dmg",
                    "com.apple.installer/BaseSystem.dmg",
                ] {
                    let p = mnt.join(rel);
                    if p.is_file() {
                        let _ = fs::create_dir_all(&dst_dir);
                        if fs::copy(&p, &dst).is_ok() {
                            break;
                        }
                    }
                }
                let _ = sys.tool("umount").arg(&mnt).status();
            }
        }

        // 2. Check Preboot/<UUID>/com.apple.installer/com.apple.Boot.plist (and fallback ramdisk inside Preboot).
        if let Some(vol) = preboot_vol {
            let opt = format!("ro,vol={vol}");
            if sys
                .tool("mount")
                .args(["-t", "apfs", "-o", &opt, &dev, &mnt.display().to_string()])
                .status()
                .is_ok_and(|s| s.success())
            {
                if let Ok(rd) = fs::read_dir(&mnt) {
                    for e in rd.flatten() {
                        let inst_dir = e.path().join("com.apple.installer");
                        let bp = inst_dir.join("com.apple.Boot.plist");
                        if bp.is_file() {
                            if let Ok(txt) = fs::read_to_string(&bp) {
                                if txt.contains("-rootdmg-ramdisk") || txt.contains("-restore") {
                                    let _ = fs::create_dir_all(&dst_dir);
                                    let _ = fs::write(&bp_flag, b"1");
                                }
                            }
                        }
                        if !dst.is_file() {
                            for name in ["x86_64SURamDisk.dmg", "BaseSystem.dmg"] {
                                let p = inst_dir.join(name);
                                if p.is_file() {
                                    let _ = fs::create_dir_all(&dst_dir);
                                    if fs::copy(&p, &dst).is_ok() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = sys.tool("umount").arg(&mnt).status();
            }
        }

        // 3. Fallback: search Update volume for staged ramdisk if not yet found.
        if !dst.is_file() {
            if let Some(vol) = update_vol {
                let opt = format!("ro,vol={vol}");
                if sys
                    .tool("mount")
                    .args(["-t", "apfs", "-o", &opt, &dev, &mnt.display().to_string()])
                    .status()
                    .is_ok_and(|s| s.success())
                {
                    let mut stack = vec![mnt.clone()];
                    'upd: while let Some(dir) = stack.pop() {
                        let Ok(rd) = fs::read_dir(&dir) else { continue };
                        for e in rd.flatten() {
                            let p = e.path();
                            let Ok(ft) = e.file_type() else { continue };
                            if ft.is_dir() && !ft.is_symlink() {
                                stack.push(p);
                            } else if ft.is_file() {
                                let ns = e.file_name().to_string_lossy().into_owned();
                                if ns == "x86_64SURamDisk.dmg" || ns == "BaseSystem.dmg" {
                                    let _ = fs::create_dir_all(&dst_dir);
                                    if fs::copy(&p, &dst).is_ok() {
                                        break 'upd;
                                    }
                                }
                            }
                        }
                    }
                    let _ = sys.tool("umount").arg(&mnt).status();
                }
            }
        }

        if is_file {
            let _ = sys.tool("losetup").args(["-d", &dev]).status();
        }
        let _ = fs::remove_dir(&mnt);
        Ok(())
    });
    let staged = dst.is_file().then_some(dst);
    let has_boot_plist = bp_flag.is_file();
    let _ = fs::remove_file(&bp_flag);
    (staged, has_boot_plist)
}

/// Before normal boot, inspect `System/Library/CoreServices/SystemVersion.plist` on `disk_path` (`vol=0` read-only).
/// If `ProductBuildVersion` changed compared to `ota-state.json` (e.g. after Apple's Software Update Ramdisk installed
/// a new macOS build), automatically run KDK-free `beringia kc ota-reconcile` against the newly installed System
/// volume and arm the first-boot health watchdog.
fn maybe_reconcile_post_ota_disk(env: &Env, sys: &Sys, assets_path: &Path, disk_path: &Path) {
    let sys_vol = beringia_image::apfs::read(disk_path)
        .ok()
        .and_then(|c| c.volumes.iter().position(|v| v.role == 1))
        .unwrap_or(0);
    // After Apple's `ramrod` seals a new macOS build and runs `macos_clear_root_snapshot`, `apfs_root_to_xid` is 0
    // until EFI boots with `/chosen/root-snapshot-name`. Point `apfs_root_to_xid` at the newly sealed
    // `com.apple.os.update-<HASH>` snapshot so APFS mounts it directly under CSR=0x86f with `Sealed: Yes`.
    let sealed_hash = match beringia_image::apfs_write::ensure_sealed_root_snapshot_xid(disk_path, sys_vol) {
        Ok(Some((sxid, hash, true))) => {
            log(&format!(
                "armed sealed APFS root snapshot on vol {sys_vol}: apfs_root_to_xid={sxid} ({hash})"
            ));
            Some(hash)
        }
        Ok(Some((_, hash, false))) => Some(hash),
        Ok(None) => None,
        Err(e) => {
            log(&format!("sealed root snapshot check skipped: {e}"));
            None
        }
    };
    let mut state = crate::run::ota::load_state(assets_path);
    if let Some(ref h) = sealed_hash {
        if state.active_root_hash.as_deref() != Some(h.as_str()) {
            state.active_root_hash = Some(h.clone());
            let _ = crate::run::ota::save_state(assets_path, &state);
        }
    }
    if state.active_build.is_empty() {
        return;
    }
    if crate::run::mount::apfs_module(env, sys).is_err() {
        return;
    }
    let _ = crate::install::warm::in_own_mounts(sys, || {
        let is_file = fs::metadata(disk_path).is_ok_and(|m| m.is_file());
        let dev = if is_file {
            sys.text("losetup", ["-f", "--show", "-r", &disk_path.display().to_string()])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "losetup failed".to_string())?
        } else {
            disk_path.display().to_string()
        };
        let mnt = std::env::temp_dir().join(format!("beringia-ota-chk-{}", std::process::id()));
        let _ = fs::create_dir_all(&mnt);
        let opt = format!("ro,vol={sys_vol}");
        let ok = sys
            .tool("mount")
            .args(["-t", "apfs", "-o", &opt, &dev, &mnt.display().to_string()])
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            if let Some(disk_build) = crate::run::ota::read_system_build(&mnt) {
                if disk_build != state.active_build {
                    log(&format!(
                        "macOS OTA build change detected ({} -> {disk_build}): running post-OTA KC relink + KPI ABI check",
                        state.active_build
                    ));
                    match crate::install::kc::ota_reconcile(env, &disk_build, &mnt, sealed_hash.as_deref()) {
                        Ok(code) if code == std::process::ExitCode::SUCCESS => {
                            log(&format!("post-OTA KC relink succeeded for build {disk_build}"));
                        }
                        Ok(_) => {
                            log(&format!(
                                "post-OTA KC relink rolled back incompatible build {disk_build}; keeping {}",
                                state.active_build
                            ));
                        }
                        Err(e) => {
                            log(&format!("post-OTA KC relink warning: {e}"));
                        }
                    }
                }
            }
            let _ = sys.tool("umount").arg(&mnt).status();
        }
        if is_file {
            let _ = sys.tool("losetup").args(["-d", &dev]).status();
        }
        let _ = fs::remove_dir(&mnt);
        Ok(())
    });
}

/// Build the `BERINGIA_FS_DRIVES` spec combining Windows drvfs letters with the read-only `BeringiaRuntime` volume.
pub fn fs_drives_spec(windows_drives: &[String], runtime_vol: Option<&Path>) -> String {
    let mut entries: Vec<String> = windows_drives
        .iter()
        .map(|d| format!("{d}=/mnt/{}", d.to_ascii_lowercase()))
        .collect();
    if let Some(rv) = runtime_vol {
        entries.push(format!("BeringiaRuntime={}:ro", rv.display()));
    }
    entries.join(";")
}

/// Why the desktop cannot boot with this DSMOS key file (BERINGIA_OSK_FILE, the configuration's paths.osk_file), or
/// None. Without the key XNU boots and WindowServer draws, and then every program of Apple's that is protected
/// (loginwindow first) waits in the pager that decrypts it: no login, and nothing that says why.
pub fn key_problem(osk: &str) -> Option<String> {
    if osk.is_empty() {
        return Some(
            "no DSMOS key: paths.osk_file is not set (beringia config set paths.osk_file FILE); without it macOS \
             cannot start its own programs and the desktop never appears"
                .into(),
        );
    }
    (!Path::new(osk).is_file())
        .then(|| format!("no DSMOS key file at {osk} (paths.osk_file): without it the desktop never appears"))
}

/// The run's id in the experiment's log: "experiment <YYYYMMDD-HHMMSS[-iN]>".
pub fn run_id_in(log: &str) -> Option<String> {
    for (i, _) in log.match_indices("experiment ") {
        let rest = &log[i + "experiment ".len()..];
        let id: String = rest.chars().take_while(|c| !c.is_whitespace() && *c != ':').collect();
        let b = id.as_bytes();
        if b.len() >= 15
            && b[..8].iter().all(u8::is_ascii_digit)
            && b[8] == b'-'
            && b[9..15].iter().all(u8::is_ascii_digit)
        {
            return Some(id);
        }
    }
    None
}

fn epoch() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{}.{:09}", d.as_secs(), d.subsec_nanos())
}

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| "beringia".into())
}

fn to_file(p: &Path) -> Stdio {
    std::fs::File::create(p).map(Stdio::from).unwrap_or(Stdio::null())
}

/// What the run started, for the one way out.
struct Run {
    root: PathBuf,
    log_dir: PathBuf,
    state: PathBuf,
    bi: u32,
    side: Option<Side>,
    phases: Option<Child>,
    run_dir: Option<PathBuf>,
    reached_desktop: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Done,
    Reboot,
}

/// Whether an in-guest halt should trigger an automatic host-side reboot cycle: only when XNU called
/// `BERINGIA_CALL_HALT` with `reason == 1` (`kPERestartCPU`, e.g. Apple Menu -> Restart, `sudo reboot`, or macOS OTA
/// update reboot) and did not panic.
fn should_reboot(halt_reason: Option<u32>, panicked: bool) -> bool {
    !panicked && halt_reason == Some(1)
}

pub fn desktop(env: &Env, sys: &Sys, stop: bool) -> Result<i32, String> {
    if !sys.is_root() {
        return Err("run as root (sudo, or wsl -u root)".into());
    }
    let state = PathBuf::from(var(env, "BERINGIA_STATE")).join("desktop.pid");
    if stop {
        if let Some(pid) = std::fs::read_to_string(&state)
            .ok()
            .and_then(|p| crate::run::stop::live_pid(&p, &crate::run::stop::started))
        {
            // SAFETY: a signal to the desktop run's process
            if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
                println!("asked the desktop run (pid {pid}) to end");
                return Ok(0);
            }
        }
        return Err("no desktop run of this instance is going".into());
    }
    let prep_t0 = epoch();
    let bi: u32 = num(env, "bi", 0);
    if machine::active(sys, bi) {
        return Err("a run is going: end it first (beringia desktop --stop, or beringia stop --run)".into());
    }
    let display_paths = display::Paths::of(env);
    let (_, _, gpu_cfg) = guest_and_gpu_settings();
    let configured_path = if gpu_cfg.eq_ignore_ascii_case("software") {
        "software"
    } else {
        var(env, "BERINGIA_DISPLAY_PATH")
    };
    let display_path = resolve_display_path(
        configured_path,
        Path::new("/dev/dxg").exists(),
        display_paths.dzn.join("dzn_icd.json").exists(),
        display_paths.gpud.is_file(),
    );
    let software = display_path.is_software();
    if let DisplayPath::Software {
        fallback_reason: Some(reason),
    } = display_path
    {
        log(&format!(
            "display fallback: {reason}; starting on software display path (beringia_metal=0 beringia_present=0)"
        ));
    }
    display::prereq_for(env, software)?;
    if let Some(e) = key_problem(var(env, "BERINGIA_OSK_FILE")) {
        return Err(e);
    }
    let root = env.root().to_path_buf();
    let (_, _, owner) = owner(env);
    let mut bundle = format!("{}/gpu/dzn/remote-client/XnuCpuMetal.bundle", var(env, "BERINGIA_WORK"));
    if !software {
        // a release's artifacts are its own commit's (xtask release built and checked them): there is nothing to compare
        if !stale_artifacts(env, "display-acceptance")?.is_empty() {
            return Err(format!(
                "the GPU artifacts are stale (as {owner}: cargo xtask artifacts build --gate display-acceptance)"
            ));
        }
        if !Path::new(&bundle).is_dir() {
            return Err(format!(
                "no {bundle} (cargo xtask artifacts build --gate display-acceptance)"
            ));
        }
    } else if !Path::new(&bundle).is_dir() {
        bundle.clear();
    }
    let chand = format!("{}/tools/beringia/beringia-chand", var(env, "BERINGIA_BUILD"));
    if !Path::new(&chand).is_file() {
        return Err(format!("no {chand} (as {owner}: cargo xtask macos chand)"));
    }
    let agent = format!("{}/macos/beringia-displays-agent", var(env, "BERINGIA_BUILD"));
    if !Path::new(&agent).is_file() {
        return Err(format!("no {agent} (as {owner}: cargo xtask macos)"));
    }
    let sound = format!("{}/tools/audio/BeringiaAudio.driver", var(env, "BERINGIA_BUILD"));
    if !Path::new(&sound).is_dir() {
        return Err(format!("no {sound} (as {owner}: cargo xtask macos audio-hal)"));
    }
    let prep_t1 = epoch();
    let stamp = sys.text("date", ["+%Y%m%d-%H%M%S"]).unwrap_or_default();
    let log_dir = PathBuf::from(var(env, "BERINGIA_WORK")).join("desktop").join(stamp);
    std::fs::create_dir_all(&log_dir).map_err(|e| format!("{}: {e}", log_dir.display()))?;
    let _ = std::fs::create_dir_all(var(env, "BERINGIA_STATE"));
    // each step of the preparation, until the modules are loaded (prep_mark)
    let prep_log = log_dir.join("prep.log");
    std::env::set_var("BERINGIA_PREP_LOG", &prep_log);
    let _ = std::fs::write(&prep_log, format!("{prep_t0} start\n{prep_t1} checks and artifacts\n"));
    // the pid with its start time: a pid alone would name another process once this one is gone (live_pid)
    let me = std::process::id();
    let _ = std::fs::write(&state, format!("{me} {}\n", crate::run::stop::started(me).unwrap_or(0)));
    signals::catch();
    let mut run = Run {
        root: root.clone(),
        log_dir: log_dir.clone(),
        state,
        bi,
        side: None,
        phases: None,
        run_dir: None,
        reached_desktop: false,
    };
    let mut reboots_without_desktop: u32 = 0;
    let r = loop {
        match go(env, sys, &mut run, &owner, &bundle, &sound, &chand, &agent, software) {
            Ok(Outcome::Reboot) if !signals::caught() => {
                let Some(next_count) = next_reboot_count(reboots_without_desktop, run.reached_desktop) else {
                    log("macOS rebooted more than 3 times without reaching the desktop; stopping reboot loop");
                    finish(sys, &mut run, false, true);
                    break Err("macOS reboot loop before reaching the desktop".into());
                };
                reboots_without_desktop = next_count;
                log("macOS requested restart (halt_reason=1); tearing down halted instance and rebooting...");
                finish(sys, &mut run, true, false);
                signals::catch();
                let next_stamp = sys.text("date", ["+%Y%m%d-%H%M%S"]).unwrap_or_default();
                let next_log_dir = PathBuf::from(var(env, "BERINGIA_WORK"))
                    .join("desktop")
                    .join(next_stamp);
                let _ = std::fs::create_dir_all(&next_log_dir);
                let next_prep = next_log_dir.join("prep.log");
                std::env::set_var("BERINGIA_PREP_LOG", &next_prep);
                let _ = std::fs::write(&next_prep, format!("{} reboot\n", epoch()));
                run.log_dir = next_log_dir;
                run.run_dir = None;
                run.reached_desktop = false;
                let _ = std::fs::write(
                    &run.state,
                    format!("{me} {}\n", crate::run::stop::started(me).unwrap_or(0)),
                );
                continue;
            }
            Ok(_) => {
                finish(sys, &mut run, false, false);
                break Ok(());
            }
            Err(e) => {
                finish(sys, &mut run, false, !signals::caught());
                break Err(e);
            }
        }
    };
    match r {
        Ok(()) if signals::caught() => Ok(130),
        Ok(()) => Ok(0),
        Err(e) if signals::caught() && e.is_empty() => Ok(130),
        Err(e) => Err(e),
    }
}

const MAX_REBOOTS_WITHOUT_DESKTOP: u32 = 3;

/// Advance the consecutive pre-desktop reboot counter; returns `None` when the loop breaker trips.
fn next_reboot_count(current: u32, reached_desktop: bool) -> Option<u32> {
    let next = if reached_desktop { 0 } else { current + 1 };
    (next <= MAX_REBOOTS_WITHOUT_DESKTOP).then_some(next)
}

#[allow(clippy::too_many_arguments)]
fn go(
    env: &Env,
    sys: &Sys,
    run: &mut Run,
    owner: &str,
    bundle: &str,
    sound: &str,
    chand: &str,
    agent: &str,
    software: bool,
) -> Result<Outcome, String> {
    let (root, log_dir) = (run.root.clone(), run.log_dir.clone());
    let emit = var(env, "BERINGIA_EMIT_PHASES") == "1";
    let base = match var(env, "BERINGIA_DESKTOP_BOOT_ARGS") {
        "" => display::DESKTOP_BOOT_ARGS,
        b => b,
    };
    let state_dir = PathBuf::from(var(env, "BERINGIA_STATE"));
    let unified_agent_pre = format!("{}/agent/beringia-agent", var(env, "BERINGIA_BUILD"));
    let has_unified_pre = Path::new(&unified_agent_pre).is_file();
    let runtime_stage = stage_runtime_volume(
        &state_dir,
        bundle,
        sound,
        has_unified_pre.then_some(unified_agent_pre.as_str()),
    )
    .ok();
    let trust_cache_path = runtime_stage
        .as_ref()
        .filter(|(_, _, n)| *n > 0 && var(env, "BERINGIA_DISABLE_TRUSTCACHE") != "1")
        .map(|(_, tc, _)| tc.clone());
    let strict_amfi = trust_cache_path.is_some() && var(env, "BERINGIA_STRICT_AMFI") == "1";
    let args = boot_args_with_trust_cache(base, software, var(env, "BERINGIA_BOOT_VERBOSE") != "0", strict_amfi);
    let mut exp = Command::new(exe());
    exp.env("BERINGIA_GATE", "display-acceptance")
        .env("BERINGIA_BOOT_ARGS", &args);
    if let Some(ref tc) = trust_cache_path {
        exp.env("BERINGIA_TRUST_CACHE", tc);
        log(&format!(
            "Static TrustCache armed ({} CDHash(es), strict_amfi={strict_amfi}): {}",
            runtime_stage.as_ref().map(|x| x.2).unwrap_or(0),
            tc.display()
        ));
    }
    // the user's own system, booted as it is and not as a snapshot: the disk the configuration names (beringia disk),
    // else, where the user sets macOS up, the file every start boots
    let disk = disk_mode(var(env, "BERINGIA_SYSTEM_UUID"), var(env, "BERINGIA_ACCOUNT_MODE"));
    if let Some(mode) = disk {
        exp.env("BERINGIA_DISK_MODE", mode);
    }
    let user_disk_path: Option<PathBuf> = match disk {
        Some("file") => {
            let p = crate::run::disk::system_path(env);
            p.is_file().then_some(p)
        }
        Some("device") => {
            let uuid = var(env, "BERINGIA_SYSTEM_UUID");
            crate::install::user_disk::lsblk()
                .ok()
                .and_then(|d| crate::install::user_disk::find(uuid, &d).ok().flatten())
                .map(PathBuf::from)
        }
        _ => None,
    };
    let mut ota_ramdisk_boot = false;
    let assets_dir = var(env, "BERINGIA_ASSETS");
    if !assets_dir.is_empty() {
        let assets_path = PathBuf::from(assets_dir);
        let nvram_path = assets_path.join("nvram.bin");
        exp.env("BERINGIA_NVRAM", &nvram_path);
        let nvram_boot_trigger = fs::read(&nvram_path)
            .ok()
            .and_then(|bank| crate::run::ota::nvram_requests_ota_ramdisk(&bank));
        let (disk_staged, has_installer_plist) = if let Some(ref dp) = user_disk_path {
            stage_update_ramdisk_from_disk(env, sys, &assets_path, dp)
        } else {
            (None, false)
        };
        // Only enter the Apple Update Ramdisk when macOS actively requested an installer boot via NVRAM
        // (`boot-image`, `efi-boot-next`, `efi-boot-device` -> `com.apple.installer`, or `boot-args`) OR via
        // `Preboot/<VG>/com.apple.installer/com.apple.Boot.plist`. Once `ramrod` succeeds, it deletes `boot-image`
        // and `Preboot/.../com.apple.installer` and restores `efi-boot-device` to `System\Library\CoreServices\boot.efi`
        // while leaving `Data/com.apple.installer/x86_64SURamDisk.dmg` for normal macOS post-update cleanup.
        let ota_action =
            if let Some(staged) = disk_staged.filter(|_| has_installer_plist || nvram_boot_trigger.is_some()) {
                let marker =
                    nvram_boot_trigger.unwrap_or_else(|| "Preboot/com.apple.installer/com.apple.Boot.plist".into());
                log(&format!("staged Apple Update Ramdisk from disk: {}", staged.display()));
                crate::run::ota::OtaAction::BootUpdateRamdisk {
                    ramdisk: staged,
                    marker,
                }
            } else if nvram_boot_trigger.is_some() {
                crate::run::ota::detect_pending_ota(&assets_path, &nvram_path)
            } else {
                let _ = fs::remove_dir_all(assets_path.join("ota-ramdisk"));
                crate::run::ota::OtaAction::NormalBoot
            };
        match ota_action {
            crate::run::ota::OtaAction::BootUpdateRamdisk { ramdisk, marker } => {
                ota_ramdisk_boot = true;
                // Update Ramdisk runs headless `ramrod` (no Metal/WindowServer); clear the desktop
                // `display-acceptance` gate so preflight does not require `beringia_metal=2`.
                exp.env_remove("BERINGIA_GATE");
                // Strip `rd=disk0` and GPU-present flags so boot.c's /chosen/beringia-ramdisk + BeringiaRamDisk
                // IOMedia mounts via its APFS volume UUID (boot-uuid) and Apple's `-restore -rootdmg-ramdisk`
                // runs `ramrod` cleanly with verbose serial logging and full Sandbox IOMedia support.
                let mut ramdisk_args: Vec<String> = args
                    .split_whitespace()
                    .filter(|t| {
                        !t.starts_with("rd=")
                            && !t.starts_with("beringia_metal=")
                            && !t.starts_with("beringia_present=")
                    })
                    .map(str::to_string)
                    .collect();
                ramdisk_args.extend(
                    [
                        "-v",
                        "-restore",
                        "-rootdmg-ramdisk",
                        "serial=3",
                        "beringia_metal=0",
                        "beringia_present=0",
                    ]
                    .map(str::to_string),
                );
                if let Ok(c) = beringia_image::apfs::read(&ramdisk) {
                    if let Some(v) = c.volumes.first() {
                        let rd_uuid = v.uuid.to_ascii_uppercase();
                        ramdisk_args.push(format!("beringia_rd_uuid={rd_uuid}"));
                        log(&format!("Update Ramdisk APFS volume UUID (root-matching): {rd_uuid}"));
                    }
                }
                if let Some(ref dp) = user_disk_path {
                    if let Ok(c) = beringia_image::apfs::read(dp) {
                        // Apple's Preboot/.../com.apple.installer/com.apple.Boot.plist sets `Root UUID` to the
                        // Data volume UUID (role 0x40, falling back to System role 1). `boot.efi` copies that
                        // volume UUID into `/chosen/boot-uuid` so `patchd` resolves the target APFS container.
                        if let Some(vol) = c
                            .volumes
                            .iter()
                            .find(|v| v.role == 0x40)
                            .or_else(|| c.volumes.iter().find(|v| v.role == 1))
                        {
                            let target_uuid = vol.uuid.to_ascii_uppercase();
                            exp.env("BERINGIA_BOOT_UUID", &target_uuid);
                            log(&format!("Update target APFS Root UUID (boot-uuid): {target_uuid}"));
                        }
                    }
                }
                exp.env("BERINGIA_BOOT_ARGS", ramdisk_args.join(" "));
                exp.env("BERINGIA_OTA_RAMDISK", "1");
                exp.env("BERINGIA_RAMDISK", &ramdisk);
                log(&format!(
                    "Apple OTA Update Ramdisk handoff armed ({marker}): {}",
                    ramdisk.display()
                ));
            }
            crate::run::ota::OtaAction::NormalBoot => {
                if let Some(ref dp) = user_disk_path {
                    maybe_reconcile_post_ota_disk(env, sys, &assets_path, dp);
                }
                // Note: Do NOT pass BERINGIA_ROOT_HASH / `/chosen/root-snapshot-name = com.apple.os.update-...`
                // on hosted x86_64 without an Apple T2 IM4M manifest: `apfs.kext`'s `_is_root_hash_authentication_required`
                // forces Image4 verification for `com.apple.os.update-*` (type 1) even under CSR=0x86f, whereas
                // letting APFS mount its blessed `com.apple.bless.*` sealed root snapshot (type 2) satisfies
                // CSR_ALLOW_UNAUTHENTICATED_ROOT (0x800) with `Sealed: Yes` and full native Software Update!
            }
        }
    }
    let system_disk = disk == Some("device");
    exp.args(["experiment", "--note", "desktop", "--keep-running", "--shots", ""]);
    if var(env, "BERINGIA_NETWORK_ENABLED") != "0" {
        exp.args(["--do", "3:\"$BERINGIA_CLI\" net up"]);
    }
    // Prepare optional Windows folder sharing (`share.windows_dir` -> `BERINGIA_SHARE_WINDOWS_DIR`) when networking is enabled.
    let share_script = env.root().join("tools/net/beringia-share.sh");
    let share_conf = if var(env, "BERINGIA_NETWORK_ENABLED") != "0" {
        if let Some(spec) = share_spec(var(env, "BERINGIA_SHARE_WINDOWS_DIR")) {
            let ok = share_script.is_file()
                && Command::new(&share_script)
                    .arg("prepare")
                    .env("BERINGIA_INSTANCE", run.bi.to_string())
                    .env("BERINGIA_SHARES", &spec)
                    .stdin(Stdio::null())
                    .stdout(to_file(&log_dir.join("share-prepare.log")))
                    .stderr(to_file(&log_dir.join("share-prepare.err")))
                    .status()
                    .is_ok_and(|s| s.success());
            if ok {
                let conf = format!("{}/share/client.conf", var(env, "BERINGIA_STATE"));
                log(&format!("Windows folder sharing enabled: {spec}"));
                Some(conf)
            } else {
                log(&format!(
                    "Windows folder sharing skipped (prepare failed for {spec}; see share-prepare.err)"
                ));
                None
            }
        } else {
            if share_script.is_file() {
                let _ = Command::new(&share_script)
                    .arg("down")
                    .env("BERINGIA_INSTANCE", run.bi.to_string())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            None
        }
    } else {
        None
    };
    // Native BeringiaFS all-drives auto-mount (ADR 0010 & ADR 0020): serves all Windows drvfs mounts as /Volumes/C, /Volumes/D...
    let fs_script = env.root().join("tools/fs/beringia-fs.sh");
    let fsmount_bin = format!("{}/fs/beringia-mount", var(env, "BERINGIA_BUILD"));
    let fsd_bin = var(env, "BERINGIA_FSD");
    let fs_drives = if share_drives_enabled() {
        detect_windows_drives()
    } else {
        Vec::new()
    };
    let unified_agent = format!("{}/agent/beringia-agent", var(env, "BERINGIA_BUILD"));
    let has_unified = Path::new(&unified_agent).is_file();
    let runtime_vol_dir = runtime_stage.as_ref().map(|(rv, _, _)| rv.as_path());
    let use_bfs = (!fs_drives.is_empty() || runtime_vol_dir.is_some())
        && fs_script.is_file()
        && (has_unified || Path::new(&fsmount_bin).is_file())
        && Path::new(fsd_bin).is_file();
    if use_bfs {
        let spec = fs_drives_spec(&fs_drives, runtime_vol_dir);
        if !spec.is_empty() {
            exp.env("BERINGIA_FS_DRIVES", &spec);
        }
        exp.args(["--do", &format!("3:\"{}\" up", fs_script.display())]);
        let mut vols = fs_drives.clone();
        if runtime_vol_dir.is_some() {
            vols.push("BeringiaRuntime:ro".to_string());
        }
        log(&format!(
            "BeringiaFS auto-mount enabled: /Volumes/{{{}}}",
            vols.join(",")
        ));
    } else if share_drives_enabled() && !fs_drives.is_empty() {
        log(&format!("BeringiaFS skipped (missing {} or {})", fsmount_bin, fsd_bin));
    }
    let (guest_trim, sync_tz, _) = guest_and_gpu_settings();
    let host_tz = if sync_tz {
        crate::diagnostics::detect_host_timezone()
    } else {
        None
    };
    if !ota_ramdisk_boot {
        exp.args([
            "--image-patch",
            &image_patch_unified_ext(
                bundle,
                sound,
                has_unified.then_some(unified_agent.as_str()),
                chand,
                agent,
                share_conf.as_deref(),
                use_bfs.then_some((fsmount_bin.as_str(), fs_drives.as_slice())),
                guest_trim,
                host_tz.as_deref(),
            ),
        ]);
    }
    log(&format!(
        "booting the desktop (golden {}); logs in {}",
        var(env, "BERINGIA_GOLDEN"),
        log_dir.display()
    ));
    let (mode, menubar, redock) = display_mode();
    let refresh = display_refresh();
    if refresh >= 120 && std::env::var_os("BERINGIA_DISPLAY_PENDING_MS").is_none() {
        // Keep gpud pending-frame hold strictly inside the 144 Hz (6.944 ms) frame budget.
        std::env::set_var("BERINGIA_DISPLAY_PENDING_MS", "4");
    }
    let (sound_out, sound_in) = sound_devices();
    let (clip, clip_files, ime) = interop_settings();
    let mut options = window_options(
        &mode,
        &menubar,
        &machine::wsl_distro(sys),
        owner,
        &exe().display().to_string(),
        run.bi,
    );
    options.extend(redock_window_options(&redock));
    options.extend(refresh_window_options(refresh));
    options.extend(sound_window_options(&sound_out, &sound_in));
    options.extend(interop_window_options(clip, clip_files, ime));
    run.side = Some(if software {
        Side::start_software(env, &log_dir, "desktop")?
    } else {
        Side::start(env, &log_dir, "desktop", &options)?
    });
    prep_mark("display side started");
    let phases_log = log_dir.join("phases.log");
    let mut tee = if ota_ramdisk_boot {
        // Apple's Update Ramdisk runs `ramrod` (no LoginWindow/Desktop) and exits via halt_reason=1 reboot;
        // do not arm the desktop login phases timeout or trip the pre-desktop reboot loop breaker.
        run.reached_desktop = true;
        None
    } else {
        // the watcher of the boot's phases: as the tree's owner, whose the console channel's device is (beringia boot)
        let pending_ota_boot = {
            let ad = var(env, "BERINGIA_ASSETS");
            !ad.is_empty() && crate::run::ota::load_state(Path::new(ad)).pending_first_boot
        };
        let timeout = match var(env, "DESKTOP_BOOT_TIMEOUT") {
            "" if pending_ota_boot => "120",
            "" => "600",
            t => t,
        };
        let mut p = [0i32; 2];
        // SAFETY: a pipe into an array of two, each end owned from here
        let (r, w) = unsafe {
            if libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
                return Err("pipe failed".into());
            }
            (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1]))
        };
        let w2 = w.try_clone().map_err(|e| e.to_string())?;
        let phases = Command::new("runuser")
            .args(["-u", owner, "--"])
            .arg(exe())
            .args(["-i", &run.bi.to_string()])
            .args(phases_args(
                timeout,
                var(env, "BERINGIA_ACCOUNT_MODE"),
                makes_disk(disk, crate::run::disk::system_path(env).is_file()),
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::from(w))
            .stderr(Stdio::from(w2))
            .spawn()
            .map_err(|e| format!("the phases' watcher did not start: {e}"))?;
        run.phases = Some(phases);
        let phases_log_c = phases_log.clone();
        let gpud_log = log_dir.join("gpud-desktop.log");
        Some(std::thread::spawn(move || {
            let mut f = std::fs::File::create(&phases_log_c).ok();
            for line in BufReader::new(std::fs::File::from(r)).lines().map_while(Result::ok) {
                let line = phase_line_out(&line, &gpud_log);
                if let Some(f) = f.as_mut() {
                    let _ = writeln!(f, "{line}");
                }
                if emit {
                    println!("{line}");
                }
            }
        }))
    };
    let exp_log = log_dir.join("experiment.log");
    let out = to_file(&exp_log);
    let err = std::fs::OpenOptions::new()
        .append(true)
        .open(&exp_log)
        .map(Stdio::from)
        .unwrap_or(Stdio::null());
    let booted = exp
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .status()
        .is_ok_and(|s| s.success());
    let exp_text = std::fs::read_to_string(&exp_log).unwrap_or_default();
    if !booted {
        let lines: Vec<&str> = exp_text.lines().collect();
        for l in &lines[lines.len().saturating_sub(5)..] {
            eprintln!("{l}");
        }
        return Err(boot_failure(&exp_text, &exp_log));
    }
    let run_id = run_id_in(&exp_text).ok_or_else(|| format!("no run id in {}", exp_log.display()))?;
    let run_dir = PathBuf::from(var(env, "BERINGIA_RUNS_DIR")).join(&run_id);
    run.run_dir = Some(run_dir.clone());
    if emit {
        println!("BERINGIA_RUN {run_id}");
    }
    let prep_log = log_dir.join("prep.log");
    let times = log_dir.join("prep-times.txt");
    let _ = std::fs::write(
        &times,
        prep_times(&std::fs::read_to_string(&prep_log).unwrap_or_default()),
    );
    let _ = std::fs::copy(&prep_log, run_dir.join("prep.log"));
    let _ = std::fs::copy(&times, run_dir.join("prep-times.txt"));
    log(&format!("macOS is booting (run {run_id})"));

    let prefix = var(env, "BERINGIA_LOG_PREFIX").to_string();
    let seconds: Option<u64> = var(env, "DESKTOP_SECONDS").parse().ok();
    let mut up: Option<Instant> = None;
    loop {
        if signals::caught() {
            return Err(String::new());
        }
        let dmesg_panicked = machine::panicked(&prefix, &sys.text("dmesg", [] as [&str; 0]).unwrap_or_default());
        if dmesg_panicked {
            log("XNU panicked");
            let assets_dir = var(env, "BERINGIA_ASSETS");
            if !assets_dir.is_empty() {
                let assets_path = PathBuf::from(assets_dir);
                let kc_path = PathBuf::from(var(env, "BERINGIA_BUILD")).join("kc/prelinkedkernel");
                if crate::run::ota::load_state(&assets_path).pending_first_boot {
                    if let Ok(rolled) = crate::run::ota::rollback_failed_first_boot(
                        &assets_path,
                        &kc_path,
                        "kernel panic on first boot",
                    ) {
                        log(&format!(
                            "OTA first-boot watchdog triggered rollback to {} — rebooting into previous known-good snapshot",
                            rolled.active_build
                        ));
                        return Ok(Outcome::Reboot);
                    }
                }
            }
            break;
        }
        // Check in-guest shutdown / restart BEFORE phases or window_open: an in-guest Restart (`halt_reason=1`, Apple
        // menu -> Restart, LoginWindow Restart, `sudo reboot`, or macOS OTA reboot) must reboot cleanly even if the
        // user has not logged in yet (`up.is_none()`) or if the old window closed on relay exit.
        let h_reason = machine::halt_reason(sys, run.bi);
        if should_reboot(h_reason, dmesg_panicked) {
            return Ok(Outcome::Reboot);
        }
        if let Some(reason) = h_reason {
            log(&format!("macOS shut down (halt_reason={reason})"));
            break;
        }
        if up.is_none() {
            // Confirm post-OTA first-boot health as soon as WindowServer is up (LoginWindow reached), so waiting on
            // the user to type their password never trips the post-OTA kernel/kext boot watchdog.
            let assets_dir = var(env, "BERINGIA_ASSETS");
            if !assets_dir.is_empty()
                && crate::run::ota::load_state(Path::new(assets_dir)).pending_first_boot
                && std::fs::read_to_string(&phases_log)
                    .is_ok_and(|t| t.contains("windowserver: done") || t.contains("loginwindow: done"))
            {
                let _ = crate::run::ota::confirm_first_boot_healthy(Path::new(assets_dir));
                log("OTA first-boot health confirmed (WindowServer reached)");
            }
            let ended = run.phases.as_mut().and_then(|p| p.try_wait().ok().flatten());
            if let Some(st) = ended {
                run.phases = None;
                if let Some(t) = tee.take() {
                    let _ = t.join();
                }
                let hr = machine::halt_reason(sys, run.bi);
                if st.code() == Some(3) || should_reboot(hr, dmesg_panicked) {
                    return Ok(Outcome::Reboot);
                }
                if hr == Some(0) && !dmesg_panicked {
                    log("macOS shut down cleanly (halt_reason=0)");
                    return Ok(Outcome::Done);
                }
                if !st.success() {
                    let text = std::fs::read_to_string(&phases_log).unwrap_or_default();
                    let last = text
                        .lines()
                        .last()
                        .and_then(|l| l.split_once(' '))
                        .map_or("", |(_, rest)| rest)
                        .to_string();
                    let assets_dir = var(env, "BERINGIA_ASSETS");
                    if !assets_dir.is_empty() {
                        let assets_path = PathBuf::from(assets_dir);
                        let kc_path = PathBuf::from(var(env, "BERINGIA_BUILD")).join("kc/prelinkedkernel");
                        if crate::run::ota::load_state(&assets_path).pending_first_boot {
                            if let Ok(rolled) = crate::run::ota::rollback_failed_first_boot(
                                &assets_path,
                                &kc_path,
                                &format!("boot phase failed: {last}"),
                            ) {
                                log(&format!(
                                    "OTA first-boot watchdog triggered rollback to {} — rebooting into previous known-good snapshot",
                                    rolled.active_build
                                ));
                                return Ok(Outcome::Reboot);
                            }
                        }
                    }
                    return Err(format!(
                        "macOS did not reach the desktop: {last} ({})",
                        phases_log.display()
                    ));
                }
                up = Some(Instant::now());
                run.reached_desktop = true;
                let assets_dir = var(env, "BERINGIA_ASSETS");
                if !assets_dir.is_empty() {
                    let _ = crate::run::ota::confirm_first_boot_healthy(Path::new(assets_dir));
                }
                let _ = std::fs::copy(&phases_log, run_dir.join("phases.log"));
                let shot = crate::run::fb::series_shot(sys, num(env, "bi", 0), &run_dir, "fb-desktop.png").is_ok();
                if !shot {
                    log("the screenshot of the desktop failed");
                }
                log(&format!("macOS is up (run {run_id}). Close its window, press Ctrl-C here or run beringia desktop --stop to end it."));
                // the user's own system reached the desktop: macOS's setup is behind it (beringia doctor says so)
                if disk == Some("file") {
                    crate::run::disk::mark_set_up(var(env, "BERINGIA_WORK"), &run_id);
                }
                // On first-ever Setup Assistant boot (`own` mode), TCC.db and the user account did not exist at
                // pre-boot image-patch time: grant Accessibility for beringia-displays-agent and enable spans-displays
                // live right now so hot-switching to Hybrid/Coherence works immediately without rebooting.
                if var(env, "BERINGIA_ACCOUNT_MODE") == "own" {
                    let script = r#"
DB="/Library/Application Support/com.apple.TCC/TCC.db"
if [ -f "$DB" ]; then
  NEED_KILL=0
  HAS_BID=$(/usr/bin/sqlite3 "$DB" "SELECT auth_value FROM access WHERE service='kTCCServiceAccessibility' AND client='org.beringia.agent' AND client_type=0 LIMIT 1;" 2>/dev/null || true)
  if [ "$HAS_BID" != "2" ]; then
    /usr/bin/sqlite3 "$DB" "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, csreq, flags) VALUES ('kTCCServiceAccessibility', 'org.beringia.agent', 0, 2, 4, 1, NULL, 0);" 2>/dev/null || true
    NEED_KILL=1
  fi
  for CLI in "/Library/Application Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent" "/usr/local/libexec/beringia/beringia-displays-agent"; do
    [ -e "$CLI" ] || continue
    [ -L "$CLI" ] && continue
    HAS=$(/usr/bin/sqlite3 "$DB" "SELECT auth_value FROM access WHERE service='kTCCServiceAccessibility' AND client='$CLI' LIMIT 1;" 2>/dev/null || true)
    if [ "$HAS" != "2" ]; then
      /usr/bin/sqlite3 "$DB" "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, csreq, flags) VALUES ('kTCCServiceAccessibility', '$CLI', 1, 2, 4, 1, NULL, 0);" 2>/dev/null || true
      NEED_KILL=1
    fi
  done
  if [ "$NEED_KILL" = "1" ]; then
    /usr/bin/killall tccd 2>/dev/null || true
  fi
fi
U=$(/usr/bin/stat -f %Su /dev/console 2>/dev/null || true)
if [ -n "$U" ] && [ "$U" != "root" ] && [ "$U" != "loginwindow" ] && [ -d "/Users/$U" ]; then
  UID_U=$(/usr/bin/id -u "$U" 2>/dev/null || true)
  SPANS=$(/usr/bin/su - "$U" -c "/usr/bin/defaults read com.apple.spaces spans-displays" 2>/dev/null || true)
  if [ "$SPANS" != "1" ]; then
    /usr/bin/su - "$U" -c "/usr/bin/defaults write com.apple.spaces spans-displays -bool true" 2>/dev/null || true
    NEED_KILL=1
  fi
  # Only restart org.beringia.agent.gui when TCC or spans-displays actually changed (e.g. first-ever Setup Assistant
  # boot). Never kill an already-healthy displays agent on normal logins, which breaks live resize & cursor handoff.
  if [ "$NEED_KILL" = "1" ] && [ -n "$UID_U" ]; then
    /bin/launchctl kickstart -k "gui/$UID_U/org.beringia.agent.gui" 2>/dev/null || /bin/launchctl kickstart -k "gui/$UID_U/org.beringia.displays" 2>/dev/null || true
  fi
fi
"#;
                    let _ = Command::new("runuser")
                        .args(["-u", owner, "--"])
                        .arg(exe())
                        .args(["-i", &run.bi.to_string(), "exec", "--", "/bin/sh", "-c", script])
                        .stdin(Stdio::null())
                        .stdout(to_file(&log_dir.join("live-tcc.log")))
                        .stderr(Stdio::null())
                        .spawn();
                }
                // the user's disk grew (or is larger than the image): macOS's container takes the space
                if system_disk {
                    let _ = Command::new("runuser")
                        .args(["-u", owner, "--"])
                        .arg(exe())
                        .args(["disk", "grow"])
                        .stdin(Stdio::null())
                        .stdout(to_file(&log_dir.join("grow.log")))
                        .stderr(Stdio::null())
                        .spawn();
                }
            }
        }
        if !run.side.as_mut().is_some_and(Side::window_open) {
            log("the window was closed");
            break;
        }
        if !machine::active(sys, run.bi) {
            log("the run ended by itself");
            break;
        }
        if let (Some(t0), Some(n)) = (up, seconds) {
            if t0.elapsed() >= Duration::from_secs(n) {
                log(&format!("DESKTOP_SECONDS={n} reached"));
                break;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(Outcome::Done)
}

/// Whether `finish()` should block on `beringia debug harvest` (which decodes macOS's entire unified log archive and
/// can take >120 s / >1 GiB on a mature system disk). Automatic harvest runs only on genuine boot failures or when
/// explicitly requested via `BERINGIA_HARVEST_ON_EXIT=1`; normal clean shutdowns (desktop or LoginWindow) finish fast.
fn should_harvest_on_exit(for_reboot: bool, boot_failed: bool, opt_in: bool) -> bool {
    !for_reboot && (boot_failed || opt_in)
}

/// The one way out: an orderly shutdown, the network, gpud, the relay and the window, the run's macOS logs. macOS shuts
/// down first, the network after: at the shutdown the Windows shares' daemon unmounts them (tools/net/share-mount.sh),
/// and smbfs waits on a server it can no longer reach (a shutdown stall, run 20261213-040812's report).
/// When `for_reboot` is true, keep `desktop.pid` intact and skip blocking log harvest so macOS reboots immediately.
fn finish(sys: &Sys, run: &mut Run, for_reboot: bool, boot_failed: bool) {
    signals::ignore_during_cleanup();
    if let Some(mut p) = run.phases.take() {
        let _ = p.kill();
        let _ = p.wait();
    }
    log(if for_reboot {
        "restarting the desktop run"
    } else {
        "ending the desktop run"
    });
    let t0 = Instant::now();
    let stop_log = run.log_dir.join("stop.log");
    let mut text = String::new();
    if machine::active(sys, run.bi) {
        if let Ok(o) = Command::new(exe())
            .args(["stop", "--run"])
            .stdin(Stdio::null())
            .output()
        {
            text = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            for l in text.lines() {
                println!("  {l}");
            }
        }
    }
    text += &format!("stopped in {} s\n", t0.elapsed().as_secs());
    let _ = std::fs::write(&stop_log, text);
    let _ = Command::new(exe())
        .args(["net", "down"])
        .stdout(to_file(&run.log_dir.join("net-down.log")))
        .stderr(Stdio::null())
        .status();
    if let Some(mut side) = run.side.take() {
        side.stop();
    }
    if !for_reboot {
        let harvest_opt_in = std::env::var_os("BERINGIA_HARVEST_ON_EXIT").is_some_and(|v| v == "1");
        if run.run_dir.is_some() && should_harvest_on_exit(for_reboot, boot_failed, harvest_opt_in) {
            let _ = Command::new(exe())
                .args(["debug", "harvest"])
                .stdout(to_file(&run.log_dir.join("harvest.log")))
                .stderr(Stdio::null())
                .status();
        }
        let _ = std::fs::remove_file(&run.state);
        if let Some(d) = &run.run_dir {
            log(&format!("the run's evidence: {}", d.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A serving process's death is read from gpud's own line (crates/gpud/src/supervisor.rs), the run of
    /// 2026-12-18 00:08 being the case: Setup Assistant's renderer died and the start said only "XNU halted".
    #[test]
    fn clean_shutdown_skips_slow_harvest_unless_failed_or_opted_in() {
        assert!(!should_harvest_on_exit(false, false, false));
        assert!(should_harvest_on_exit(false, true, false));
        assert!(should_harvest_on_exit(false, false, true));
        assert!(!should_harvest_on_exit(true, true, true));
    }

    #[test]
    fn a_death_is_read_from_gpuds_log() {
        let log = "x\nberingia-gpud: ring 7: process 6593 died of signal 11; the ring is dead\ny\n";
        assert_eq!(renderer_deaths(log), ["ring 7: process 6593 died of signal 11"]);
    }

    #[test]
    fn a_clean_exit_is_not_a_death() {
        let log = "beringia-gpud: ring 2: process 9 exited (0); the ring is dead\nberingia-gpud: ring 2 closed\n";
        assert!(renderer_deaths(log).is_empty());
    }

    #[test]
    fn several_deaths_name_the_last_and_count() {
        let d = std::env::temp_dir().join(format!("beringia-deaths-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("gpud-desktop.log");
        std::fs::write(
            &p,
            "beringia-gpud: ring 3: process 5 died of signal 6; the ring is dead\n\
             beringia-gpud: ring 7: process 8 died of signal 11; the ring is dead\n",
        )
        .unwrap();
        let e = with_renderer_death("login failed: XNU halted", &p);
        assert!(
            e.starts_with(
                "login failed: XNU halted; before that a renderer died (ring 7: process 8 died of signal 11, 2 in all; "
            ),
            "{e}"
        );
        assert!(
            e.ends_with("): the application it drew for could not draw again"),
            "{e}"
        );
        std::fs::write(
            &p,
            "beringia-gpud: ring 7: process 8 died of signal 11; the ring is dead\n",
        )
        .unwrap();
        let one = with_renderer_death("x", &p);
        assert!(
            one.starts_with("x; before that a renderer died (ring 7: process 8 died of signal 11; "),
            "{one}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_log_adds_nothing() {
        assert_eq!(
            with_renderer_death("login failed", Path::new("/nonexistent/gpud.log")),
            "login failed"
        );
    }

    /// Only a failed phase's line gets the note; the lines of phases reached pass as they are.
    #[test]
    fn only_a_failed_phase_line_is_given_the_death() {
        let d = std::env::temp_dir().join(format!("beringia-deaths-line-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("gpud-desktop.log");
        std::fs::write(
            &p,
            "beringia-gpud: ring 7: process 8 died of signal 11; the ring is dead\n",
        )
        .unwrap();
        assert_eq!(
            phase_line_out("BERINGIA_PHASE login done 12.0", &p),
            "BERINGIA_PHASE login done 12.0"
        );
        let f = phase_line_out("BERINGIA_PHASE login failed 99.0 XNU halted", &p);
        assert!(
            f.starts_with("BERINGIA_PHASE login failed 99.0 XNU halted; before that a renderer died ("),
            "{f}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What a failed boot is called: the experiment's own last error, not only where its log is (the start's JSON
    /// error and the panel show this line).
    #[test]
    fn a_failed_boot_is_named_by_the_experiments_last_error() {
        let log = Path::new("/w/desktop/1/experiment.log");
        assert_eq!(
            boot_failure(
                "==> experiment 1\nerror: the golden image /g is gone: make it again\n",
                log
            ),
            "the golden image /g is gone: make it again (/w/desktop/1/experiment.log)"
        );
        assert_eq!(
            boot_failure("==> experiment 1\nerror: first\nmore\nerror: the boot failed\n", log),
            "the boot failed (/w/desktop/1/experiment.log)"
        );
        assert_eq!(
            boot_failure("==> experiment 1\n", log),
            "the boot failed (/w/desktop/1/experiment.log)"
        );
    }

    #[test]
    fn the_boot_has_no_time_limit_at_macoss_setup_where_the_user_sets_it_up() {
        assert_eq!(
            phases_args("600", "own", false),
            ["phases", "--timeout", "600", "--wait-for-setup"]
        );
        assert_eq!(phases_args("600", "ready", false), ["phases", "--timeout", "600"]);
        assert_eq!(phases_args("45", "", false), ["phases", "--timeout", "45"]);
    }

    /// The first start copies the golden image into the system disk before any module is loaded; on a slow disk
    /// that alone can pass the limit, which is for the boot.
    #[test]
    fn the_time_limit_counts_from_the_modules_when_the_system_disk_is_being_made() {
        assert_eq!(
            phases_args("600", "own", true),
            ["phases", "--timeout", "600", "--wait-for-setup", "--limit-from-modules"]
        );
    }

    #[test]
    fn the_desktop_boots_the_users_own_system_where_there_is_one() {
        assert_eq!(disk_mode("6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f", "own"), Some("device"));
        assert_eq!(
            disk_mode("6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f", "ready"),
            Some("device")
        );
        assert_eq!(disk_mode("", "own"), Some("file"));
        // the start that makes that file: the one before it exists (the desktop entry's own mode, which no
        // BERINGIA_DISK_MODE in the settings says)
        assert!(makes_disk(disk_mode("", "own"), false));
        assert!(!makes_disk(disk_mode("", "own"), true));
        assert!(!makes_disk(
            disk_mode("6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f", "own"),
            false
        ));
        assert!(!makes_disk(disk_mode("", "ready"), false));
        // the ready-made account: every run a snapshot of the warmed image, as before
        assert_eq!(disk_mode("", "ready"), None);
        assert_eq!(disk_mode("", ""), None);
    }

    /// Moved from tests/tools/test_desktop_entry.py: nothing of the tests goes into the desktop's run.
    const TEST_ONLY: [&str; 10] = [
        "image patch probe-daemon",
        "image patch tcc-grant",
        "image patch remote-login",
        "image patch gui-user",
        "image patch hosted-settings",
        "redwindow",
        "capture-probe",
        "windowlist",
        "xm2v-read-whole",
        "org.beringia.probe",
    ];

    fn code() -> String {
        let src = include_str!("desktop.rs");
        let end = src.find("#[cfg(test)]").unwrap();
        src[..end]
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn nothing_of_the_tests_is_named() {
        let c = code();
        for w in TEST_ONLY {
            assert!(!c.contains(w), "{w} belongs to the tests, not to the desktop entry");
        }
        let d = include_str!("display.rs");
        let d: String = d
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!d.contains("\"--fps\""), "no option of a test's in the display side");
    }

    #[test]
    fn the_window_takes_the_mode_and_reaches_the_agent_as_the_owner() {
        assert_eq!(
            window_options("desktop", "shown", "U", "u", "/b/beringia", 0).join(" "),
            "--mode desktop --menubar shown --distro U --agent-user u --agent-cli /b/beringia --agent-instance 0"
        );
        assert_eq!(
            window_options("", "shown", "U", "u", "/b/beringia", 0).join(" "),
            "--mode desktop --menubar shown --distro U --agent-user u --agent-cli /b/beringia --agent-instance 0"
        );
        assert_eq!(
            window_options("borderless", "hidden", "Ubuntu-24.04", "u", "/b/beringia", 1).join(" "),
            "--mode borderless --menubar hidden --distro Ubuntu-24.04 --agent-user u --agent-cli /b/beringia \
             --agent-instance 1"
        );
    }

    #[test]
    fn detect_windows_drives_parses_drvfs_mounts() {
        let mounts = r#"
none /mnt/wsl tmpfs rw 0 0
C:\ /mnt/c 9p rw,noatime,aname=drvfs;path=C:\;uid=1000 0 0
D:\ /mnt/d 9p rw,noatime,aname=drvfs;path=D:\;uid=1000 0 0
"#;
        assert_eq!(detect_windows_drives_from(mounts), vec!["C", "D"]);
    }

    #[test]
    fn image_patch_with_fs_includes_fs_mount_or_clears_plist() {
        let drives = vec!["C".to_string(), "D".to_string()];
        let on = image_patch_with_fs("/b", "/s", "/c", "/a", None, Some(("/m/beringia-mount", &drives)));
        assert!(on.contains(r#"image patch fs-mount --if-account "/m/beringia-mount" C D "$MNT""#));
        let off = image_patch_with_fs("/b", "/s", "/c", "/a", None, None);
        assert!(off.contains(r#"rm -f "$MNT/Library/LaunchDaemons/org.beringia.fs.plist""#));
    }

    #[test]
    fn share_spec_sanitizes_folder_names() {
        assert_eq!(share_spec(""), None);
        assert_eq!(share_spec("none"), None);
        assert_eq!(
            share_spec(r"C:\Users\solar\Documents"),
            Some(r"C:\Users\solar\Documents=Documents".into())
        );
        assert_eq!(share_spec(r"D:\我的文档\"), Some(r"D:\我的文档\=Windows".into()));
    }

    /// Under sudo WSL_DISTRO_NAME is gone (env_reset), and a window told no distribution asked the default one for the
    /// displays agent: "getpwnam(beringia) failed", run 20261218-153244, started from the distribution BeringiaFirstRun.
    #[test]
    fn the_window_is_told_the_distribution_also_under_sudo() {
        let c = include_str!("desktop.rs");
        let code = &c[..c.find("#[cfg(test)]").unwrap()];
        assert!(!code.contains("WSL_DISTRO_NAME"));
        assert_eq!(code.matches("machine::wsl_distro(").count(), 2);
    }

    #[test]
    fn the_image_patch_is_the_bundle_the_sound_card_the_channel_daemon_and_the_displays_agent() {
        let dir = std::env::temp_dir().join(format!("beringia-desktop-patch-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let log = dir.join("steps.log");
        let py = dir.join("bin/beringia");
        std::fs::write(
            &py,
            format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n", log.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o755)).unwrap();
        // as the experiment runs it: the mount point appended to the last command
        let patch = image_patch(
            "/b/XnuCpuMetal.bundle",
            "/s/BeringiaAudio.driver",
            "/c/beringia-chand",
            "/a/beringia-displays-agent",
        );
        let ok = Command::new("bash")
            .args(["-c", &format!("{patch} \"$MNT\"")])
            .env("BERINGIA_CLI", &py)
            .env("MNT", "/mnt/x")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let steps = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            steps.lines().collect::<Vec<_>>(),
            [
                "image patch copy-into /b/XnuCpuMetal.bundle /Library/GPUBundles/XnuCpuMetal.bundle /mnt/x",
                "image patch copy-into /s/BeringiaAudio.driver /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver /mnt/x",
                "image patch chan-daemon /c/beringia-chand /mnt/x",
                "image patch displays-agent /a/beringia-displays-agent /mnt/x",
            ]
        );
    }

    #[test]
    fn it_is_gated_like_the_acceptance_test_and_ends_what_it_started() {
        let c = code();
        assert!(c.contains("\"BERINGIA_GATE\", \"display-acceptance\""));
        assert!(c.contains("stale_artifacts(env, \"display-acceptance\")"));
        assert!(c.contains("display::prereq"));
        let fin = &c[c.find("fn finish(").unwrap()..];
        for must in [
            "\"stop\", \"--run\"",
            "\"net\", \"down\"",
            "side.stop()",
            "\"debug\", \"harvest\"",
        ] {
            assert!(fin.contains(must), "{must} in finish");
        }
        // stop before the network goes down (tests/tools/test_desktop_shutdown_order.py)
        assert!(fin.find("\"stop\", \"--run\"").unwrap() < fin.find("\"net\", \"down\"").unwrap());
    }

    #[test]
    fn boot_args_and_the_run_id() {
        let b = display::DESKTOP_BOOT_ARGS;
        assert_eq!(boot_args(b, false, true), b);
        let s = boot_args(b, true, false);
        assert!(s.contains("beringia_metal=0") && s.contains("beringia_present=0"));
        assert!(
            !s.split(' ')
                .any(|w| ["-v", "debug=0x8", "serial=3", "startup_debug=1", ""].contains(&w)),
            "{s}"
        );
        assert_eq!(
            run_id_in("==> experiment 20261214-120000: desktop\n"),
            Some("20261214-120000".into())
        );
        assert_eq!(
            run_id_in("==> experiment 20261214-120000-i1\n"),
            Some("20261214-120000-i1".into())
        );
        assert_eq!(run_id_in("experiment lock\n"), None);
    }
    /// Without the DSMOS key the pager that decrypts Apple's protected programs waits for good: loginwindow never
    /// runs, and the desktop stops after WindowServer with no message (the fresh install of 2026-12-17, run
    /// 20261217-091956; with the key, 20261217-093734 logs in at 12 s).
    #[test]
    fn a_desktop_without_a_key_is_refused() {
        let none = key_problem("").unwrap();
        assert!(none.contains("paths.osk_file"), "{none}");
        let gone = key_problem("/nonexistent/beringia-key").unwrap();
        assert!(gone.contains("/nonexistent/beringia-key"), "{gone}");
        let f = std::env::temp_dir().join(format!("beringia-desktop-key-{}", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        assert_eq!(key_problem(&f.display().to_string()), None);
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn no_dgpu_falls_back_to_software_display_path() {
        assert_eq!(resolve_display_path("gpu", true, true, true), DisplayPath::Gpu);
        assert_eq!(
            resolve_display_path("software", true, true, true),
            DisplayPath::Software { fallback_reason: None }
        );
        assert!(matches!(
            resolve_display_path("gpu", false, true, true),
            DisplayPath::Software {
                fallback_reason: Some(r)
            } if r.contains("/dev/dxg")
        ));
        assert!(matches!(
            resolve_display_path("gpu", true, false, true),
            DisplayPath::Software {
                fallback_reason: Some(r)
            } if r.contains("dzn_icd.json")
        ));
        assert!(matches!(
            resolve_display_path("gpu", true, true, false),
            DisplayPath::Software {
                fallback_reason: Some(r)
            } if r.contains("beringia-gpud")
        ));
    }

    #[test]
    fn sound_options_only_include_non_empty_devices() {
        assert!(sound_window_options("", "").is_empty());
        assert_eq!(
            sound_window_options("Speakers", "USB Mic"),
            ["--sound-output", "Speakers", "--sound-input", "USB Mic"]
        );
        assert_eq!(sound_window_options("", "USB Mic"), ["--sound-input", "USB Mic"]);
    }

    #[test]
    fn software_image_patch_omits_missing_gpu_bundle() {
        let patch = image_patch("", "/s/BeringiaAudio.driver", "/c/beringia-chand", "/a/agent");
        assert!(!patch.contains("XnuCpuMetal.bundle"));
        assert!(patch.contains("BeringiaAudio.driver"));
        assert!(patch.contains("chan-daemon"));
        assert!(patch.contains("displays-agent"));
    }

    #[test]
    fn unified_image_patch_omits_trailing_mnt_for_experiment_append() {
        let drives = vec!["C".to_string(), "D".to_string()];
        let patch = image_patch_unified(
            "/b/XnuCpuMetal.bundle",
            "/s/BeringiaAudio.driver",
            Some("/a/beringia-agent"),
            "/c/beringia-chand",
            "/d/beringia-displays-agent",
            None,
            Some(("/m/beringia-mount", drives.as_slice())),
        );
        assert!(patch.contains(r#"image patch guest-agent --drives C,D "/a/beringia-agent""#));
        assert!(
            !patch.ends_with(r#""$MNT""#),
            "experiment --image-patch appends the mount path to the final command: {patch}"
        );
    }

    #[test]
    fn unified_image_patch_ext_wires_trim_and_timezone() {
        let patch = image_patch_unified_ext(
            "/b/XnuCpuMetal.bundle",
            "/s/BeringiaAudio.driver",
            Some("/a/beringia-agent"),
            "/c/beringia-chand",
            "/d/beringia-displays-agent",
            None,
            None,
            true,
            Some("Asia/Shanghai"),
        );
        assert!(patch.contains(r#"image patch guest-agent --trim --tz Asia/Shanghai "/a/beringia-agent""#));
        assert_eq!(interop_window_options(true, true, true), ["--ime-mode", "windows"]);
        assert_eq!(
            interop_window_options(false, false, false),
            ["--no-clipboard", "--no-clipboard-files", "--ime-mode", "macos"]
        );
    }

    #[test]
    fn boot_args_strips_amfi_bypass_when_trust_cache_active() {
        let base = "-v rd=disk0 amfi_get_out_of_my_way=1 beringia_metal=2";
        let with_tc = boot_args_with_trust_cache(base, false, true, true);
        assert!(!with_tc.contains("amfi_get_out_of_my_way=1"), "{with_tc}");
        assert!(with_tc.contains("beringia_metal=2"), "{with_tc}");
        let without_tc = boot_args_with_trust_cache(base, false, true, false);
        assert!(without_tc.contains("amfi_get_out_of_my_way=1"), "{without_tc}");
    }

    #[test]
    fn fs_drives_spec_appends_read_only_runtime_volume() {
        let drives = vec!["C".to_string(), "D".to_string()];
        let spec = fs_drives_spec(&drives, Some(Path::new("/run/beringia/runtime-vol")));
        assert_eq!(spec, "C=/mnt/c;D=/mnt/d;BeringiaRuntime=/run/beringia/runtime-vol:ro");
    }

    #[test]
    fn in_guest_restart_triggers_reboot_only_for_clean_halt_reason_1() {
        assert!(should_reboot(Some(1), false));
        assert!(!should_reboot(Some(0), false), "normal shutdown must not reboot");
        assert!(!should_reboot(Some(2), false), "panic halt_reason must not reboot");
        assert!(!should_reboot(Some(1), true), "panicked XNU must not reboot");
        assert!(!should_reboot(None, false), "still running must not reboot");
    }

    #[test]
    fn reboot_loop_breaker_resets_after_desktop_and_trips_after_three_pre_desktop_reboots() {
        let mut c = 0;
        for expected in 1..=3 {
            c = next_reboot_count(c, false).expect("pre-desktop reboot within budget");
            assert_eq!(c, expected);
        }
        assert_eq!(
            next_reboot_count(c, false),
            None,
            "4th consecutive pre-desktop reboot must trip"
        );
        // Reaching the desktop resets the counter so normal interactive restarts never trip.
        assert_eq!(next_reboot_count(3, true), Some(0));
    }

    #[test]
    fn unified_image_patch_installs_metal_bundle_in_gpubundles() {
        let patch = image_patch_unified_ext(
            "/b/XnuCpuMetal.bundle",
            "/s/BeringiaAudio.driver",
            Some("/a/beringia-agent"),
            "/c/beringia-chand",
            "/d/beringia-displays-agent",
            None,
            None,
            false,
            None,
        );
        assert!(
            patch.contains("/Library/GPUBundles/XnuCpuMetal.bundle"),
            "unified path must stage XnuCpuMetal in /Library/GPUBundles where Metal.framework loads it: {patch}"
        );
        assert!(
            !patch.contains("/Library/Application Support/Beringia/XnuCpuMetal.bundle"),
            "must not stage stale duplicate in Application Support: {patch}"
        );
        assert!(patch.contains("BeringiaAudio.driver"), "{patch}");
        assert!(patch.contains("image patch guest-agent"), "{patch}");
    }
}
