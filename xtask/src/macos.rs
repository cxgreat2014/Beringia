// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask macos [NAME...]`: the Rust programs that run in macOS, cross-compiled for `x86_64-apple-darwin`
//! (ADR 0015 step 7) and linked by `gpu/cpu-metal/scripts/darwin-cc` (host clang, `BERINGIA_SDK`, LLVM's Mach-O
//! linker, which ad-hoc signs every link):
//!
//! - `displays-agent`: `beringia-displays-agent` -> `$BERINGIA_BUILD/macos/`
//! - `chand`: `beringia-chand` -> `${BERINGIA_CHAND_OUT:-$BERINGIA_BUILD/tools/beringia}/`
//! - `fs-mount`: `beringia-mount` -> `${BERINGIA_FSD_OUT:-$BERINGIA_BUILD/fs}/`
//! - `audio-hal`: `BeringiaAudio.driver` (`MH_BUNDLE`) -> `${BERINGIA_AUDIO_OUT:-$BERINGIA_BUILD/tools/audio}/`
//! - `macos` (or individual names): `capture-probe`, `beringia-capture`, `redwindow`, `windowlist`, `cgprobe`,
//!   `rawimgpatch`, `metaltest`, `gpuring`, `hcbench`, `fbpaint` -> `${BERINGIA_MACOS_OUT:-$BERINGIA_BUILD/tools/macos}/`
//!
//! With no arguments, builds and installs all of the above.
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use beringia_core::Env;

const DARWIN: &str = "x86_64-apple-darwin";

const CAPTURE_BINS: &[&str] = &["capture-probe", "beringia-capture"];
const PROBE_BINS: &[&str] = &[
    "redwindow",
    "windowlist",
    "cgprobe",
    "rawimgpatch",
    "metaltest",
    "gpuring",
    "hcbench",
    "fbpaint",
    "e2e-metal-selftest",
    "e2e-cursor-bench",
    "e2e-apps-verify",
];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Item {
    DisplaysAgent,
    GuestAgent,
    Chand,
    FsMount,
    AudioHal,
    Capture(&'static str),
    Probe(&'static str),
}

fn select_all(set: &mut BTreeSet<Item>) {
    set.insert(Item::DisplaysAgent);
    set.insert(Item::GuestAgent);
    set.insert(Item::Chand);
    set.insert(Item::FsMount);
    set.insert(Item::AudioHal);
    select_macos_tools(set);
}

fn select_macos_tools(set: &mut BTreeSet<Item>) {
    for &b in CAPTURE_BINS {
        set.insert(Item::Capture(b));
    }
    for &b in PROBE_BINS {
        set.insert(Item::Probe(b));
    }
}

fn parse_targets(args: &[String]) -> Result<BTreeSet<Item>, String> {
    let mut set = BTreeSet::new();
    if args.is_empty() {
        select_all(&mut set);
        return Ok(set);
    }
    for raw in args {
        match raw.as_str() {
            "all" => select_all(&mut set),
            "displays-agent" | "beringia-displays-agent" => {
                set.insert(Item::DisplaysAgent);
            }
            "guest-agent" | "beringia-agent" => {
                set.insert(Item::GuestAgent);
            }
            "chand" | "beringia-chand" => {
                set.insert(Item::Chand);
            }
            "fs-mount" | "beringia-mount" => {
                set.insert(Item::FsMount);
            }
            "audio-hal" | "BeringiaAudio.driver" => {
                set.insert(Item::AudioHal);
            }
            "macos" => select_macos_tools(&mut set),
            other => {
                if let Some(&b) = CAPTURE_BINS.iter().find(|&&b| b == other) {
                    set.insert(Item::Capture(b));
                } else if let Some(&b) = PROBE_BINS.iter().find(|&&b| b == other) {
                    set.insert(Item::Probe(b));
                } else {
                    return Err(format!(
                        "unknown macos target: {other} (known: all, displays-agent, chand, fs-mount, audio-hal, \
                         macos, {}, {})",
                        CAPTURE_BINS.join(", "),
                        PROBE_BINS.join(", ")
                    ));
                }
            }
        }
    }
    Ok(set)
}

pub fn build(root: &Path, args: &[String]) -> i32 {
    match try_build(root, args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("xtask macos: {e}");
            1
        }
    }
}

fn env_override(key: &str, default: PathBuf) -> PathBuf {
    match std::env::var_os(key) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => default,
    }
}

fn copy_exec(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let _ = std::fs::remove_file(to);
    std::fs::copy(from, to).map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))?;
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod {}: {e}", to.display()))?;
    println!("{}", to.display());
    Ok(())
}

fn try_build(root: &Path, args: &[String]) -> Result<(), String> {
    let items = parse_targets(args)?;
    let e = Env::load(root).map_err(|e| e.to_string())?;
    let get = |k: &str| {
        e.get(k)
            .map(str::to_string)
            .ok_or_else(|| format!("{k} is not set (scripts/lib/env.sh)"))
    };
    let build = PathBuf::from(get("BERINGIA_BUILD")?);
    let sdk = get("BERINGIA_SDK")?;
    if !Path::new(&sdk).is_dir() {
        return Err(format!("no macOS SDK at {sdk} (BERINGIA_SDK)"));
    }
    let target = build.join("target");
    let cc = root.join("gpu/cpu-metal/scripts/darwin-cc");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());

    // Collect the exact cargo build arguments for the requested items.
    let mut packages: BTreeSet<&'static str> = BTreeSet::new();
    let mut capture_bins: Vec<&'static str> = Vec::new();
    let mut probe_bins: Vec<&'static str> = Vec::new();
    let mut need_audio = false;
    for &item in &items {
        match item {
            Item::DisplaysAgent => {
                packages.insert("beringia-displays-agent");
            }
            Item::GuestAgent => {
                packages.insert("beringia-guest-agent");
            }
            Item::Chand => {
                packages.insert("beringia-guest-chand");
            }
            Item::FsMount => {
                packages.insert("beringia-guest-mount");
            }
            Item::AudioHal => {
                need_audio = true;
            }
            Item::Capture(b) => {
                capture_bins.push(b);
            }
            Item::Probe(b) => {
                probe_bins.push(b);
            }
        }
    }

    let run_cargo = |extra: &[&str]| -> Result<(), String> {
        let s = Command::new(&cargo)
            .args(["build", "--locked", "--release", "--target", DARWIN])
            .args(extra)
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER", &cc)
            .env("BERINGIA_SDK", &sdk)
            .env("SDKROOT", &sdk)
            .env("MACOSX_DEPLOYMENT_TARGET", "26.0")
            .current_dir(root)
            .status()
            .map_err(|e| format!("cargo: {e}"))?;
        if !s.success() {
            return Err(format!("cargo build --target {DARWIN} {}: {s}", extra.join(" ")));
        }
        Ok(())
    };

    // Build simple single-bin packages together in one cargo invocation.
    if !packages.is_empty() {
        let mut extra: Vec<&str> = Vec::new();
        for pkg in &packages {
            extra.push("-p");
            extra.push(pkg);
        }
        run_cargo(&extra)?;
    }
    if need_audio {
        run_cargo(&["-p", "beringia-guest-audio", "--lib"])?;
    }
    if !capture_bins.is_empty() {
        let mut extra = vec!["-p", "beringia-guest-capture"];
        for b in &capture_bins {
            extra.push("--bin");
            extra.push(b);
        }
        run_cargo(&extra)?;
    }
    if !probe_bins.is_empty() {
        let mut extra = vec!["-p", "beringia-guest-probes"];
        for b in &probe_bins {
            extra.push("--bin");
            extra.push(b);
        }
        run_cargo(&extra)?;
    }

    let release = target.join(DARWIN).join("release");
    let macos_out = env_override("BERINGIA_MACOS_OUT", build.join("tools/macos"));
    let chand_out = env_override("BERINGIA_CHAND_OUT", build.join("tools/beringia"));
    let fs_out = env_override("BERINGIA_FSD_OUT", build.join("fs"));
    let audio_out = env_override("BERINGIA_AUDIO_OUT", build.join("tools/audio"));

    for &item in &items {
        match item {
            Item::DisplaysAgent => {
                copy_exec(
                    &release.join("beringia-displays-agent"),
                    &build.join("macos/beringia-displays-agent"),
                )?;
            }
            Item::GuestAgent => {
                copy_exec(&release.join("beringia-agent"), &build.join("agent/beringia-agent"))?;
            }
            Item::Chand => {
                copy_exec(&release.join("beringia-chand"), &chand_out.join("beringia-chand"))?;
            }
            Item::FsMount => {
                copy_exec(&release.join("beringia-mount"), &fs_out.join("beringia-mount"))?;
            }
            Item::AudioHal => {
                link_audio_bundle(root, &cc, &sdk, &release.join("libberingia_guest_audio.a"), &audio_out)?;
            }
            Item::Capture(b) | Item::Probe(b) => {
                copy_exec(&release.join(b), &macos_out.join(b))?;
            }
        }
    }

    Ok(())
}

fn link_audio_bundle(root: &Path, cc: &Path, sdk: &str, archive: &Path, audio_out: &Path) -> Result<(), String> {
    let bundle = audio_out.join("BeringiaAudio.driver");
    let contents = bundle.join("Contents");
    let macos = contents.join("MacOS");
    if bundle.exists() {
        std::fs::remove_dir_all(&bundle).map_err(|e| format!("rm {}: {e}", bundle.display()))?;
    }
    std::fs::create_dir_all(&macos).map_err(|e| format!("{}: {e}", macos.display()))?;
    let exe = macos.join("BeringiaAudio");
    let s = Command::new(cc)
        .args([
            "-bundle",
            "-Wl,-exported_symbol,_BeringiaAudio_Create",
            "-framework",
            "CoreFoundation",
            "-framework",
            "IOKit",
            "-o",
        ])
        .arg(&exe)
        .arg(archive)
        .env("BERINGIA_SDK", sdk)
        .env("SDKROOT", sdk)
        .env("MACOSX_DEPLOYMENT_TARGET", "26.0")
        .current_dir(root)
        .status()
        .map_err(|e| format!("darwin-cc: {e}"))?;
    if !s.success() {
        return Err(format!("darwin-cc -bundle BeringiaAudio: {s}"));
    }
    let plist_src = root.join("crates/guest-audio/Info.plist");
    let plist_dst = contents.join("Info.plist");
    std::fs::copy(&plist_src, &plist_dst)
        .map_err(|e| format!("{} -> {}: {e}", plist_src.display(), plist_dst.display()))?;
    std::fs::set_permissions(&plist_dst, std::fs::Permissions::from_mode(0o644))
        .map_err(|e| format!("chmod {}: {e}", plist_dst.display()))?;
    plist::Value::from_file(&plist_dst).map_err(|e| format!("invalid {}: {e}", plist_dst.display()))?;
    println!("{}", bundle.display());
    Ok(())
}
