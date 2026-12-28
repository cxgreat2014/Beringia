// SPDX-License-Identifier: GPL-2.0-only
//! `beringia-agent`: unified macOS guest agent packaged in `BeringiaAgent.app`.
//!
//! Mirrors VMware Tools' split-privilege `vmtoolsd` (`vmsvc` LaunchDaemon + `vmusr` LaunchAgent) so macOS Login
//! Items & Background Activity stays clean instead of listing five separate unsigned `exec` utilities:
//!   - `beringia-agent --daemon [-u USER] [--drives D1,D2,...] [--no-awake]` (LaunchDaemon, root):
//!     runs `pmset` once to prevent display/system/disk sleep, mounts BeringiaFS Windows drives in a background
//!     thread (cleanly unmounting on SIGTERM), and serves `/dev/beringia-chan` on the main thread.
//!   - `beringia-agent --gui [--no-nosaver]` (LaunchAgent, Aqua user session):
//!     disables screensaver idle timeout once, then runs the virtual-display & window integration agent.
//!   - `beringia-agent --ctl`:
//!     client bridge connecting stdin/stdout to the running `--gui` Unix socket (used by `beringia exec`).
#[cfg(target_os = "macos")]
use std::process::Command;
use std::process::ExitCode;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

const USAGE: &str = "usage: beringia-agent (--daemon [-u USER] [--drives D1,D2,...] [--no-awake] [--trim] [--tz IANA] | --gui [--no-nosaver] | --ctl | --apply-mode W H | --list-apps | --app-icons | --launch APP | --install-app PATH)";

/// Current `beringia-trim` profile version (bumped whenever the trimmed daemon list changes).
#[cfg(target_os = "macos")]
const TRIM_VERSION: &str = "1";

/// Non-essential background daemons safely disabled in `beringia-trim` mode (apps' dependencies such as
/// accountsd, cloudd, quicklook, talagent, coreaudiod, and WindowServer are explicitly preserved).
#[cfg(target_os = "macos")]
const TRIM_SYSTEM_DAEMONS: &[&str] = &[
    "com.apple.photoanalysisd",
    "com.apple.mediaanalysisd",
    "com.apple.suggestd",
    "com.apple.parsec-fbf",
    "com.apple.gamed",
    "com.apple.diagnosticd",
    "com.apple.analyticsd",
];

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Daemon {
        user: String,
        drives: Vec<String>,
        awake: bool,
        trim: bool,
        tz: Option<String>,
    },
    Gui {
        nosaver: bool,
    },
    Ctl,
    ApplyDisplay {
        w: u32,
        h: u32,
    },
    ListApps,
    AppIcons,
    Launch {
        target: String,
    },
    InstallApp {
        path: String,
    },
    Help,
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<Mode, String> {
    let Some(first) = args.next() else {
        return Err(USAGE.into());
    };
    match first.as_str() {
        "-h" | "--help" => Ok(Mode::Help),
        "--ctl" => {
            if let Some(extra) = args.next() {
                return Err(format!("unexpected argument {extra:?} after --ctl"));
            }
            Ok(Mode::Ctl)
        }
        "--apply-mode" => {
            let w: u32 = args
                .next()
                .ok_or("--apply-mode requires W H")?
                .parse()
                .map_err(|_| "--apply-mode width must be a positive integer")?;
            let h: u32 = args
                .next()
                .ok_or("--apply-mode requires W H")?
                .parse()
                .map_err(|_| "--apply-mode height must be a positive integer")?;
            Ok(Mode::ApplyDisplay { w, h })
        }
        "--list-apps" => Ok(Mode::ListApps),
        "--app-icons" => Ok(Mode::AppIcons),
        "--launch" => {
            let target = args.next().ok_or("--launch requires an app name or bundle id")?;
            Ok(Mode::Launch { target })
        }
        "--install-app" => {
            let path = args.next().ok_or("--install-app requires a .dmg, .pkg, or .app path")?;
            Ok(Mode::InstallApp { path })
        }
        "--gui" => {
            let mut nosaver = true;
            for a in args.by_ref() {
                match a.as_str() {
                    "--no-nosaver" => nosaver = false,
                    other => return Err(format!("unknown --gui option: {other}")),
                }
            }
            Ok(Mode::Gui { nosaver })
        }
        "--daemon" => {
            let mut user = "root".to_string();
            let mut drives = Vec::new();
            let mut awake = true;
            let mut trim = false;
            let mut tz = None;
            while let Some(a) = args.next() {
                match a.as_str() {
                    "-u" | "--user" => {
                        user = args.next().ok_or("-u requires a user name")?;
                    }
                    "--drives" => {
                        let list = args.next().ok_or("--drives requires a comma-separated list")?;
                        for d in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            drives.push(d.to_string());
                        }
                    }
                    "--no-awake" => awake = false,
                    "--trim" => trim = true,
                    "--tz" => {
                        let z = args.next().ok_or("--tz requires an IANA timezone")?;
                        if !z.is_empty() && !z.contains("..") && !z.starts_with('/') {
                            tz = Some(z);
                        }
                    }
                    other => return Err(format!("unknown --daemon option: {other}")),
                }
            }
            Ok(Mode::Daemon {
                user,
                drives,
                awake,
                trim,
                tz,
            })
        }
        other => Err(format!("unknown mode {other:?}\n{USAGE}")),
    }
}

fn apply_awake_once() {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/pmset")
            .args(["-a", "displaysleep", "0", "sleep", "0", "disksleep", "0"])
            .status();
    }
}

#[cfg(target_os = "macos")]
fn apply_nosaver_once() {
    let _ = Command::new("/usr/bin/defaults")
        .args([
            "-currentHost",
            "write",
            "com.apple.screensaver",
            "idleTime",
            "-int",
            "0",
        ])
        .status();
}

fn apply_trim_once(drives: &[String]) {
    #[cfg(target_os = "macos")]
    {
        const STAMP: &str = "/Library/Application Support/Beringia/trim-version";
        // Exclude mounted Windows BeringiaFS drives from Spotlight indexing.
        for d in drives {
            let marker = format!("/Volumes/{d}/.metadata_never_index");
            if std::path::Path::new(&format!("/Volumes/{d}")).is_dir() && !std::path::Path::new(&marker).exists() {
                let _ = std::fs::write(&marker, b"");
            }
        }
        if std::fs::read_to_string(STAMP).ok().as_deref().map(str::trim) == Some(TRIM_VERSION) {
            return;
        }
        for label in TRIM_SYSTEM_DAEMONS {
            let target = format!("system/{label}");
            let _ = Command::new("/bin/launchctl").args(["disable", &target]).status();
            let _ = Command::new("/bin/launchctl").args(["bootout", &target]).status();
        }
        let _ = std::fs::create_dir_all("/Library/Application Support/Beringia");
        let _ = std::fs::write(STAMP, format!("{TRIM_VERSION}\n"));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = drives;
}

fn apply_timezone_once(tz: &str) {
    #[cfg(target_os = "macos")]
    {
        let zone_path = format!("/var/db/timezone/zoneinfo/{tz}");
        if std::path::Path::new(&zone_path).is_file() {
            let cur = std::fs::read_link("/etc/localtime").ok();
            if cur.as_deref() != Some(std::path::Path::new(&zone_path)) {
                let _ = std::fs::remove_file("/etc/localtime");
                let _ = std::os::unix::fs::symlink(&zone_path, "/etc/localtime");
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = tz;
}

fn run_daemon(user: String, drives: Vec<String>, awake: bool, trim: bool, tz: Option<String>) -> ExitCode {
    if awake {
        std::thread::spawn(apply_awake_once);
    }
    if let Some(z) = tz {
        std::thread::spawn(move || apply_timezone_once(&z));
    }
    if trim {
        let d = drives.clone();
        std::thread::spawn(move || {
            // Give BeringiaFS mount thread a moment so /Volumes/<Drive> exists before dropping .metadata_never_index.
            std::thread::sleep(std::time::Duration::from_secs(3));
            apply_trim_once(&d);
        });
    }
    let mount_stop = Arc::new(AtomicI32::new(0));
    let mount_thread = if !drives.is_empty() {
        let stop = mount_stop.clone();
        let u = user.clone();
        Some(std::thread::spawn(move || {
            beringia_guest_mount::run_with_stop(&u, &drives, &stop);
        }))
    } else {
        None
    };

    let code = beringia_guest_chand::run_args(["-u".to_string(), user].into_iter());
    mount_stop.store(1, Ordering::Relaxed);
    if let Some(t) = mount_thread {
        let _ = t.join();
    }
    ExitCode::from(code as u8)
}

#[cfg(target_os = "macos")]
fn run_gui(nosaver: bool) -> ExitCode {
    if nosaver {
        std::thread::spawn(apply_nosaver_once);
    }
    beringia_displays_agent::mac::run()
}

#[cfg(not(target_os = "macos"))]
fn run_gui(_nosaver: bool) -> ExitCode {
    eprintln!("beringia-agent --gui: runs in macOS");
    ExitCode::from(2)
}

#[cfg(unix)]
fn run_ctl() -> ExitCode {
    let path = std::path::Path::new(beringia_displays_agent::SOCKET);
    match beringia_displays_agent::ctl::run(path, std::io::stdin(), &mut std::io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("beringia-agent --ctl: {}: {e}", path.display());
            ExitCode::from(1)
        }
    }
}

#[cfg(not(unix))]
fn run_ctl() -> ExitCode {
    eprintln!("beringia-agent --ctl: unix only");
    ExitCode::from(2)
}

#[cfg(target_os = "macos")]
fn run_apply_mode(w: u32, h: u32) -> ExitCode {
    match beringia_displays_agent::mac::apply_display1_mode(w, h) {
        Ok((nw, nh)) => {
            println!("{nw} {nh}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn run_apply_mode(_w: u32, _h: u32) -> ExitCode {
    eprintln!("beringia-agent --apply-mode: runs in macOS");
    ExitCode::from(2)
}

/// Minimal JSON string escaper so `beringia-agent` stays dependency-free on macOS (zero Python!).
fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Extract a `<key>NAME</key>\n<string>VALUE</string>` entry from an XML plist string (pure Rust, zero Python).
fn xml_plist_string(xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let idx = xml.find(&needle)?;
    let rest = &xml[idx + needle.len()..];
    let s_start = rest.find("<string>")?;
    // Ensure we didn't skip past another <key>
    if let Some(next_key) = rest.find("<key>") {
        if next_key < s_start {
            return None;
        }
    }
    let after = &rest[s_start + "<string>".len()..];
    let s_end = after.find("</string>")?;
    Some(
        after[..s_end]
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'"),
    )
}

/// Expand macOS `AppleLanguages` BCP-47 tags (e.g. `"zh-Hans-CN"`, `"zh-Hant-TW"`, `"ja-JP"`) into ordered
/// `InfoPlist.loctable` / `.lproj` lookup keys matching macOS bundle localization rules.
fn expand_locale_candidates(langs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        if !s.is_empty() && !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    };
    for raw in langs {
        let lang = raw.trim();
        if lang.is_empty() {
            continue;
        }
        let lower = lang.to_ascii_lowercase();
        if lower.starts_with("zh-hans") || lower.starts_with("zh_hans") || lower == "zh-cn" || lower == "zh_cn" {
            for k in ["zh_CN", "zh-Hans", "zh_Hans", "zh-Hans-CN", "zh-CN", "zh"] {
                push(k);
            }
        } else if lower.starts_with("zh-hant") || lower.starts_with("zh_hant") {
            if lower.ends_with("-hk") || lower.ends_with("_hk") {
                for k in ["zh_HK", "zh-HK", "zh_TW", "zh-Hant", "zh_Hant", "zh"] {
                    push(k);
                }
            } else {
                for k in ["zh_TW", "zh-Hant", "zh_Hant", "zh-TW", "zh_HK", "zh"] {
                    push(k);
                }
            }
        } else {
            push(lang);
            let underscored = lang.replace('-', "_");
            push(&underscored);
            if let Some((base, _)) = lang.split_once(['-', '_']) {
                push(base);
            }
        }
    }
    out
}

struct DiscoveredApp {
    name: String,
    bundle_id: String,
    version: String,
    path: String,
    icon_path: String,
    icon_name: String,
}

fn discover_apps() -> Vec<DiscoveredApp> {
    let mut roots: Vec<std::path::PathBuf> = vec![
        std::path::PathBuf::from("/Applications"),
        std::path::PathBuf::from("/System/Applications"),
        std::path::PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        let user_apps = std::path::PathBuf::from(home).join("Applications");
        if user_apps.is_dir() {
            roots.push(user_apps);
        }
    }

    #[cfg(target_os = "macos")]
    let locale_candidates = expand_locale_candidates(&beringia_displays_agent::mac::console_user_languages());
    #[cfg(not(target_os = "macos"))]
    let locale_candidates: Vec<String> = Vec::new();
    let _ = &locale_candidates;

    let mut items: Vec<DiscoveredApp> = Vec::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("app") || !p.is_dir() {
                continue;
            }
            let plist_path = p.join("Contents/Info.plist");
            let xml = read_plist_as_xml(&plist_path).unwrap_or_default();
            let fallback_name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("App").to_string();
            let path_str = p.display().to_string();
            #[cfg(target_os = "macos")]
            let localized = beringia_displays_agent::mac::localized_app_name(&path_str, &locale_candidates);
            #[cfg(not(target_os = "macos"))]
            let localized: Option<String> = None;
            let name = localized
                .or_else(|| xml_plist_string(&xml, "CFBundleDisplayName"))
                .or_else(|| xml_plist_string(&xml, "CFBundleName"))
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback_name);
            let bundle_id = xml_plist_string(&xml, "CFBundleIdentifier").unwrap_or_default();
            if bundle_id.is_empty() {
                continue;
            }
            let version = xml_plist_string(&xml, "CFBundleShortVersionString").unwrap_or_default();
            let icon_name = xml_plist_string(&xml, "CFBundleIconName").unwrap_or_else(|| "AppIcon".into());
            let icon_path =
                resolve_icns_path(&p, xml_plist_string(&xml, "CFBundleIconFile").as_deref()).unwrap_or_default();
            if !items.iter().any(|a| a.bundle_id == bundle_id) {
                items.push(DiscoveredApp {
                    name,
                    bundle_id,
                    version,
                    path: path_str,
                    icon_path,
                    icon_name,
                });
            }
        }
    }
    items.sort_by_key(|a| a.name.to_lowercase());
    items
}

/// Scan macOS application directories (`/Applications`, `/System/Applications`, `/System/Applications/Utilities`,
/// `~/Applications`) and emit JSON array of `{name, bundle_id, version, path, icon_path}`. Uses
/// `/usr/bin/plutil -convert xml1` only when a plist is binary — never invokes Python!
fn run_list_apps() -> ExitCode {
    let items = discover_apps();
    print!("[");
    for (i, a) in items.iter().enumerate() {
        if i > 0 {
            print!(",");
        }
        print!(
            "{{\"name\":{},\"bundle_id\":{},\"version\":{},\"path\":{},\"icon_path\":{}}}",
            json_str(&a.name),
            json_str(&a.bundle_id),
            json_str(&a.version),
            json_str(&a.path),
            json_str(&a.icon_path)
        );
    }
    println!("]");
    ExitCode::SUCCESS
}

/// Extract the best-sized embedded PNG (preferring 64..=128 px) from an Apple `.icns` file.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn extract_best_icns_png(icns: &[u8]) -> Option<Vec<u8>> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if icns.len() < 8 || &icns[..4] != b"icns" {
        return None;
    }
    let declared = u32::from_be_bytes(icns[4..8].try_into().ok()?) as usize;
    let end = declared.min(icns.len());
    let mut pos = 8usize;
    let mut pngs: Vec<(u32, &[u8])> = Vec::new();
    while pos + 8 <= end {
        let len = u32::from_be_bytes(icns[pos + 4..pos + 8].try_into().ok()?) as usize;
        if len < 8 || pos + len > end {
            break;
        }
        let payload = &icns[pos + 8..pos + len];
        if payload.len() >= 24 && &payload[..8] == PNG_SIG && &payload[12..16] == b"IHDR" {
            let w = u32::from_be_bytes(payload[16..20].try_into().ok()?);
            if w > 0 {
                pngs.push((w, payload));
            }
        }
        pos += len;
    }
    if pngs.is_empty() {
        return None;
    }
    pngs.sort_by_key(|(w, _)| *w);
    // Prefer 64..=128 px (crisp at 32px@2x without bloating transfer), else smallest >= 64, else largest available.
    let chosen = pngs
        .iter()
        .find(|(w, _)| (64..=128).contains(w))
        .or_else(|| pngs.iter().find(|(w, _)| *w >= 64))
        .or_else(|| pngs.last())?;
    Some(chosen.1.to_vec())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Export real PNG icons for all discovered macOS `.app` bundles as `<bundle_id> <base64_png>` lines.
/// Reads embedded PNG chunks directly from each app's `.icns`, verifies the extracted PNG actually has visible
/// non-transparent pixels (rejecting macOS Tahoe dummy transparent `.icns` stubs such as `Books.app`), and falls
/// back cleanly to `Assets.car` (`CoreUI` `CUICatalog`), `sips`, and `NSWorkspace`.
#[cfg(target_os = "macos")]
fn run_app_icons() -> ExitCode {
    let items = discover_apps();
    for app in items {
        let mut png = if !app.icon_path.is_empty() {
            std::fs::read(&app.icon_path)
                .ok()
                .and_then(|raw| extract_best_icns_png(&raw))
                .filter(|b| beringia_displays_agent::mac::png_has_visible_pixels(b))
                .or_else(|| {
                    let tmp = format!("/tmp/beringia-icon-{}.png", std::process::id());
                    let ok = Command::new("/usr/bin/sips")
                        .args(["-s", "format", "png", "-z", "64", "64", &app.icon_path, "--out", &tmp])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status()
                        .is_ok_and(|s| s.success());
                    let data = if ok { std::fs::read(&tmp).ok() } else { None };
                    let _ = std::fs::remove_file(&tmp);
                    data.filter(|b| beringia_displays_agent::mac::png_has_visible_pixels(b))
                })
        } else {
            None
        };
        if png.is_none() {
            png = beringia_displays_agent::mac::extract_assets_car_icon_png(&app.path, &app.icon_name, 64);
        }
        if let Some(bytes) = png {
            println!("{} {}", app.bundle_id, b64_encode(&bytes));
        } else if let Some(b64) = beringia_displays_agent::mac::app_icon_png_b64(&app.path, 64) {
            println!("{} {b64}", app.bundle_id);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(not(target_os = "macos"))]
fn run_app_icons() -> ExitCode {
    eprintln!("beringia-agent --app-icons: runs in macOS");
    ExitCode::from(2)
}

fn read_plist_as_xml(path: &std::path::Path) -> Option<String> {
    let raw = std::fs::read(path).ok()?;
    if raw.starts_with(b"<?xml") || raw.starts_with(b"<!DOCTYPE") {
        return String::from_utf8(raw).ok();
    }
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/bin/plutil")
            .args(["-convert", "xml1", "-o", "-"])
            .arg(path)
            .output()
            .ok()?;
        if out.status.success() {
            return String::from_utf8(out.stdout).ok();
        }
    }
    None
}

fn resolve_icns_path(bundle: &std::path::Path, icon_file: Option<&str>) -> Option<String> {
    let res = bundle.join("Contents/Resources");
    if let Some(name) = icon_file.filter(|s| !s.is_empty()) {
        let cand = if name.ends_with(".icns") {
            res.join(name)
        } else {
            res.join(format!("{name}.icns"))
        };
        if cand.is_file() {
            return Some(cand.display().to_string());
        }
    }
    let rd = std::fs::read_dir(&res).ok()?;
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("icns") && p.is_file() {
            return Some(p.display().to_string());
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn run_launch(target: &str) -> ExitCode {
    let mut cmd = Command::new("/usr/bin/open");
    if target.starts_with('/') || target.ends_with(".app") {
        cmd.arg(target);
    } else if target.contains('.') && !target.contains(' ') {
        cmd.args(["-b", target]);
    } else {
        cmd.args(["-a", target]);
    }
    match cmd.status() {
        Ok(st) if st.success() => ExitCode::SUCCESS,
        Ok(st) => ExitCode::from(st.code().unwrap_or(1) as u8),
        Err(e) => {
            eprintln!("beringia-agent --launch: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn run_launch(_target: &str) -> ExitCode {
    eprintln!("beringia-agent --launch: runs in macOS");
    ExitCode::from(2)
}

#[cfg(target_os = "macos")]
fn run_install_app(path: &str) -> ExitCode {
    let src = std::path::Path::new(path);
    if !src.exists() {
        eprintln!("beringia-agent --install-app: not found: {path}");
        return ExitCode::from(1);
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pkg" => {
            let st = Command::new("/usr/sbin/installer")
                .args(["-pkg", path, "-target", "/"])
                .status();
            match st {
                Ok(s) if s.success() => {
                    println!("installed pkg {path}");
                    ExitCode::SUCCESS
                }
                _ => {
                    eprintln!("installer failed for {path}");
                    ExitCode::from(1)
                }
            }
        }
        "app" => {
            let name = src.file_name().unwrap_or_default().to_string_lossy();
            let dst = format!("/Applications/{name}");
            let _ = std::fs::remove_dir_all(&dst);
            let ok = Command::new("/bin/cp")
                .args(["-R", path, &dst])
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                println!("installed {dst}");
                ExitCode::SUCCESS
            } else {
                eprintln!("copy failed for {path}");
                ExitCode::from(1)
            }
        }
        "dmg" => {
            let mount_dir = format!("/tmp/beringia-dmg-{}", std::process::id());
            let _ = std::fs::create_dir_all(&mount_dir);
            let attach = Command::new("/usr/bin/hdiutil")
                .args(["attach", "-nobrowse", "-readonly", "-mountpoint", &mount_dir, path])
                .status();
            if !attach.is_ok_and(|s| s.success()) {
                let _ = std::fs::remove_dir_all(&mount_dir);
                eprintln!("hdiutil attach failed for {path}");
                return ExitCode::from(1);
            }
            let mut installed = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&mount_dir) {
                for ent in rd.flatten() {
                    let p = ent.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("app") && p.is_dir() {
                        let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
                        let dst = format!("/Applications/{name}");
                        let _ = std::fs::remove_dir_all(&dst);
                        if Command::new("/bin/cp")
                            .args(["-R", &p.display().to_string(), &dst])
                            .status()
                            .is_ok_and(|s| s.success())
                        {
                            installed.push(dst);
                        }
                    }
                }
            }
            let _ = Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force", &mount_dir])
                .status();
            let _ = std::fs::remove_dir_all(&mount_dir);
            if installed.is_empty() {
                eprintln!("no .app bundle found inside {path}");
                ExitCode::from(1)
            } else {
                println!("installed {}", installed.join(", "));
                ExitCode::SUCCESS
            }
        }
        _ => {
            eprintln!("unsupported installer format (want .dmg, .pkg, or .app): {path}");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn run_install_app(_path: &str) -> ExitCode {
    eprintln!("beringia-agent --install-app: runs in macOS");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Mode::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Mode::Daemon {
            user,
            drives,
            awake,
            trim,
            tz,
        }) => run_daemon(user, drives, awake, trim, tz),
        Ok(Mode::Gui { nosaver }) => run_gui(nosaver),
        Ok(Mode::Ctl) => run_ctl(),
        Ok(Mode::ApplyDisplay { w, h }) => run_apply_mode(w, h),
        Ok(Mode::ListApps) => run_list_apps(),
        Ok(Mode::AppIcons) => run_app_icons(),
        Ok(Mode::Launch { target }) => run_launch(&target),
        Ok(Mode::InstallApp { path }) => run_install_app(&path),
        Err(e) => {
            eprintln!("beringia-agent: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> impl Iterator<Item = String> {
        v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn parses_daemon_gui_and_ctl_modes() {
        assert_eq!(
            parse_args(s(&[
                "--daemon",
                "-u",
                "beringia",
                "--drives",
                "C,D,E",
                "--trim",
                "--tz",
                "Asia/Shanghai"
            ]))
            .unwrap(),
            Mode::Daemon {
                user: "beringia".into(),
                drives: vec!["C".into(), "D".into(), "E".into()],
                awake: true,
                trim: true,
                tz: Some("Asia/Shanghai".into()),
            }
        );
        assert_eq!(
            parse_args(s(&["--daemon", "--no-awake"])).unwrap(),
            Mode::Daemon {
                user: "root".into(),
                drives: vec![],
                awake: false,
                trim: false,
                tz: None,
            }
        );
        assert_eq!(parse_args(s(&["--gui"])).unwrap(), Mode::Gui { nosaver: true });
        assert_eq!(
            parse_args(s(&["--gui", "--no-nosaver"])).unwrap(),
            Mode::Gui { nosaver: false }
        );
        assert_eq!(parse_args(s(&["--ctl"])).unwrap(), Mode::Ctl);
        assert_eq!(parse_args(s(&["--list-apps"])).unwrap(), Mode::ListApps);
        assert_eq!(parse_args(s(&["--app-icons"])).unwrap(), Mode::AppIcons);
        assert_eq!(
            parse_args(s(&["--launch", "com.apple.Safari"])).unwrap(),
            Mode::Launch {
                target: "com.apple.Safari".into()
            }
        );
        assert_eq!(
            parse_args(s(&["--install-app", "/Volumes/C/Downloads/App.dmg"])).unwrap(),
            Mode::InstallApp {
                path: "/Volumes/C/Downloads/App.dmg".into()
            }
        );
        assert!(parse_args(s(&[])).is_err());
        assert!(parse_args(s(&["--unknown"])).is_err());
    }

    #[test]
    fn parses_xml_plist_keys_without_python() {
        let xml = r#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Safari &amp; Web</string>
  <key>CFBundleIdentifier</key><string>com.apple.Safari</string>
  <key>CFBundleShortVersionString</key><string>18.5</string>
</dict></plist>"#;
        assert_eq!(xml_plist_string(xml, "CFBundleName").as_deref(), Some("Safari & Web"));
        assert_eq!(
            xml_plist_string(xml, "CFBundleIdentifier").as_deref(),
            Some("com.apple.Safari")
        );
        assert_eq!(
            xml_plist_string(xml, "CFBundleShortVersionString").as_deref(),
            Some("18.5")
        );
        assert_eq!(xml_plist_string(xml, "Missing"), None);
    }

    #[test]
    fn extracts_64_to_128_png_chunk_from_icns() {
        let mk_png = |w: u32| -> Vec<u8> {
            let mut p = Vec::new();
            p.extend_from_slice(b"\x89PNG\r\n\x1a\n");
            p.extend_from_slice(&13u32.to_be_bytes());
            p.extend_from_slice(b"IHDR");
            p.extend_from_slice(&w.to_be_bytes());
            p.extend_from_slice(&w.to_be_bytes());
            p.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
            p
        };
        let p32 = mk_png(32);
        let p128 = mk_png(128);
        let p512 = mk_png(512);
        let mut body = Vec::new();
        for (tag, data) in [(b"icp5", &p32), (b"ic09", &p512), (b"ic07", &p128)] {
            body.extend_from_slice(tag);
            body.extend_from_slice(&((8 + data.len()) as u32).to_be_bytes());
            body.extend_from_slice(data);
        }
        let mut icns = Vec::new();
        icns.extend_from_slice(b"icns");
        icns.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        icns.extend_from_slice(&body);

        let chosen = extract_best_icns_png(&icns).unwrap();
        assert_eq!(chosen, p128);
        assert!(!b64_encode(&chosen).is_empty());
    }

    #[test]
    fn expands_macos_bcp47_locale_tags_to_loctable_keys() {
        let zh = expand_locale_candidates(&["zh-Hans-CN".into(), "en-US".into()]);
        assert_eq!(zh[0], "zh_CN");
        assert!(zh.contains(&"zh-Hans".to_string()));
        assert!(zh.contains(&"en".to_string()));

        let tw = expand_locale_candidates(&["zh-Hant-TW".into()]);
        assert_eq!(tw[0], "zh_TW");
        assert!(tw.contains(&"zh-Hant".to_string()));
    }
}
