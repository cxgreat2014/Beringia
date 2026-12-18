// SPDX-License-Identifier: GPL-2.0-only
//! `beringia doctor [--json]`: the machine and the materials, before a run. A JSON array of items
//! {"id", "state": "ok"|"warn"|"fail", "detail", "fix"}; exit 1 when any item failed. Never prints the contents of
//! paths.osk_file.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::kcrc;

pub const MIN_FREE_GIB: f64 = 50.0;

/// What the checks read of the machine; a test sets what it needs, the rest is read from the machine.
#[derive(Default)]
pub struct Probes {
    pub proc_version: Option<String>,
    pub uname_release: Option<String>,
    pub proc_cmdline: Option<String>,
    pub proc_mounts: Option<String>,
    pub module_path: Option<PathBuf>,
    pub module_facts: Option<(String, BTreeMap<String, u32>)>,
    pub kernel_crcs: Option<(Option<BTreeMap<String, u32>>, String)>,
    pub dxg_path: Option<PathBuf>,
    pub wayland_socket: Option<PathBuf>,
    pub free_bytes: Option<u64>,
    pub warm_check: Option<(bool, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: &'static str,
    pub state: &'static str,
    pub detail: String,
    pub fix: &'static str,
}

fn item(id: &'static str, state: &'static str, detail: impl Into<String>, fix: &'static str) -> Item {
    Item {
        id,
        state,
        detail: detail.into(),
        fix,
    }
}

fn read(p: &str) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn release() -> String {
    // SAFETY: uname into a struct of its own
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        libc::uname(&mut u);
        std::ffi::CStr::from_ptr(u.release.as_ptr())
            .to_string_lossy()
            .into_owned()
    }
}

/// The settings a check reads: the ones a run uses (`beringia env`: the caller's environment, local.env, then the
/// configuration file), with the configuration's display path.
pub struct Settings {
    pub vars: BTreeMap<String, String>,
    pub display_path: String,
    pub repo: PathBuf,
}

impl Settings {
    fn get(&self, k: &str) -> &str {
        self.vars.get(k).map_or("", String::as_str)
    }
}

fn check_wsl2(p: &Probes) -> Item {
    let ver = p.proc_version.clone().unwrap_or_else(|| read("/proc/version"));
    let low = ver.to_lowercase();
    if low.contains("microsoft") && low.contains("wsl2") {
        return item(
            "wsl2",
            "ok",
            format!("WSL2 kernel {}", p.uname_release.clone().unwrap_or_else(release)),
            "",
        );
    }
    let shown: String = ver.trim().chars().take(80).collect();
    let shown = if shown.is_empty() {
        "unreadable /proc/version".to_string()
    } else {
        shown
    };
    item(
        "wsl2",
        "fail",
        format!("Not running on WSL2 ({shown})"),
        "host.setup_wsl2",
    )
}

/// The modules a run loads, the host module first: the tree's own builds, else an installed runtime's; and
/// linux-apfs-rw's, when the settings name one.
fn find_modules(p: &Probes, s: &Settings) -> Vec<PathBuf> {
    if let Some(m) = &p.module_path {
        return if m.is_file() { vec![m.clone()] } else { Vec::new() };
    }
    let mut out = Vec::new();
    for (name, sub) in [
        ("beringia_host.ko", "native/linux/host"),
        ("beringia_xnu.ko", "native/linux/loader"),
    ] {
        match [
            s.repo.join(sub).join(name),
            Path::new("/opt/beringia/modules").join(name),
        ]
        .into_iter()
        .find(|c| c.is_file())
        {
            Some(c) => out.push(c),
            None if name == "beringia_host.ko" => return Vec::new(),
            None => {}
        }
    }
    let apfs = s.get("BERINGIA_APFS_KO");
    if !apfs.is_empty() && Path::new(apfs).is_file() {
        out.push(PathBuf::from(apfs));
    }
    out
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Would the modules load? The release in vermagic must be the running kernel's, and every kernel symbol a module
/// imports must have the CRC the module was built with: a module built against another configuration of the same
/// release passes the first test and fails to load (docs/research/2026-12-09-launcher-phase0.md, I1).
fn check_kernel_modules(p: &Probes, s: &Settings) -> Item {
    let rel = p.uname_release.clone().unwrap_or_else(release);
    let mods = find_modules(p, s);
    if mods.is_empty() {
        return item(
            "kernel_modules",
            "fail",
            "beringia_host.ko not found",
            "runtime.update_modules",
        );
    }
    let mut facts = Vec::new();
    for m in &mods {
        let (vermagic, versions) = match &p.module_facts {
            Some(f) => f.clone(),
            None => std::fs::read(m)
                .ok()
                .and_then(|b| kcrc::module_info(&b).ok())
                .unwrap_or_default(),
        };
        if vermagic.is_empty() {
            return item(
                "kernel_modules",
                "fail",
                format!("could not read vermagic from {}", m.display()),
                "runtime.update_modules",
            );
        }
        let mod_rel = vermagic.split_whitespace().next().unwrap_or("");
        if mod_rel != rel {
            return item(
                "kernel_modules",
                "fail",
                format!("kernel mismatch: running {rel}, {} built for {mod_rel}", file_name(m)),
                "runtime.update_modules",
            );
        }
        facts.push((file_name(m), versions));
    }
    let names = facts.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
    let (crcs, where_) = match &p.kernel_crcs {
        Some(k) => k.clone(),
        None => kcrc::running_kernel_crcs(
            &p.proc_version.clone().unwrap_or_else(|| read("/proc/version")),
            &p.proc_mounts.clone().unwrap_or_else(|| read("/proc/mounts")),
        ),
    };
    let Some(crcs) = crcs else {
        return item(
            "kernel_modules",
            "warn",
            format!(
                "{names}: built for {rel}; symbol versions not compared ({where_}): a module built against another configuration of this release would not load"
            ),
            "",
        );
    };
    let mut checked = 0;
    for (name, versions) in &facts {
        // the rest come from other modules
        let known: Vec<(&String, &u32)> = versions.iter().filter(|(s, _)| crcs.contains_key(*s)).collect();
        if known.is_empty() {
            return item(
                "kernel_modules",
                "warn",
                format!("{name}: built for {rel}, but it carries no symbol versions to compare"),
                "",
            );
        }
        let bad: Vec<&str> = known
            .iter()
            .filter(|(s, c)| crcs.get(*s) != Some(c))
            .map(|(s, _)| s.as_str())
            .collect();
        if !bad.is_empty() {
            let more = if bad.len() > 3 { ", ..." } else { "" };
            return item(
                "kernel_modules",
                "fail",
                format!(
                    "{name}: {} of the {} kernel symbols it imports have another version in the running kernel ({}{more}): it was built against another configuration of {rel} and would not load",
                    bad.len(),
                    known.len(),
                    bad[..bad.len().min(3)].join(", ")
                ),
                "runtime.update_modules",
            );
        }
        checked += known.len();
    }
    item(
        "kernel_modules",
        "ok",
        format!("{names}: release and all {checked} imported symbol versions match the running kernel"),
        "",
    )
}

/// The kernel's memparse: a number (0x for hex) and an optional K, M, G or T.
pub fn memparse(text: &str) -> Option<u64> {
    let t = text.trim();
    let (num, shift) = match t.chars().last()?.to_ascii_uppercase() {
        'K' => (&t[..t.len() - 1], 10),
        'M' => (&t[..t.len() - 1], 20),
        'G' => (&t[..t.len() - 1], 30),
        'T' => (&t[..t.len() - 1], 40),
        _ => (t, 0),
    };
    let n = match num.strip_prefix("0x").or_else(|| num.strip_prefix("0X")) {
        Some(h) if !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()) => u64::from_str_radix(h, 16).ok()?,
        Some(_) => return None,
        None if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) => num.parse().ok()?,
        None => return None,
    };
    n.checked_shl(shift)
}

/// The [base, end) ranges the command line's memmap=SIZE$BASE parameters reserve (a comma-separated list in one
/// parameter too, as arch/x86/kernel/e820.c parse_memmap_opt reads it); memmap's other kinds reserve nothing for a run.
pub fn memmap_reserved(cmdline: &str) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for tok in cmdline.split_whitespace() {
        let Some(list) = tok.strip_prefix("memmap=") else {
            continue;
        };
        for one in list.split(',') {
            let Some((size, base)) = one.split_once('$') else {
                continue;
            };
            if let (Some(n), Some(b)) = (memparse(size), memparse(base)) {
                if n > 0 {
                    out.push((b, b + n));
                }
            }
        }
    }
    out
}

/// "8" for 8.0, "3.5" for 3.5, as %g wrote them.
fn g(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

/// What a run reads: BERINGIA_CARVE, BASE:SIZE,... Each range must lie inside one that the WSL kernel's command line
/// reserves (.wslconfig kernelCommandLine memmap=SIZE$BASE), or Linux uses that memory.
fn check_memory_reservation(s: &Settings, p: &Probes) -> Item {
    let cmdline = p.proc_cmdline.clone().unwrap_or_else(|| read("/proc/cmdline"));
    let carve = s.get("BERINGIA_CARVE").trim();
    if carve.is_empty() {
        return item(
            "memory_reservation",
            "fail",
            "BERINGIA_CARVE is not set: no memory for macOS",
            "host.configure_wslconfig",
        );
    }
    let reserved = memmap_reserved(&cmdline);
    let (mut total, mut missing) = (0u64, Vec::new());
    for r in carve.replace(',', " ").split_whitespace() {
        let (base, size) = r.split_once(':').unwrap_or((r, ""));
        let (Some(b), Some(n)) = (memparse(base), memparse(size).filter(|n| *n > 0)) else {
            return item(
                "memory_reservation",
                "fail",
                format!("BERINGIA_CARVE range '{r}' is not BASE:SIZE"),
                "host.configure_wslconfig",
            );
        };
        total += n;
        if !reserved.iter().any(|(lo, hi)| *lo <= b && b + n <= *hi) {
            missing.push(format!("{b:#x}+{} MiB", n >> 20));
        }
    }
    if !missing.is_empty() {
        return item(
            "memory_reservation",
            "fail",
            format!(
                "not reserved by the kernel's command line (memmap=SIZE$BASE): {}",
                missing.join(", ")
            ),
            "host.configure_wslconfig",
        );
    }
    item(
        "memory_reservation",
        "ok",
        format!(
            "BERINGIA_CARVE reserved: {} GiB in {} range(s)",
            g(total as f64 / (1u64 << 30) as f64),
            carve.split(',').count()
        ),
        "",
    )
}

fn check_gpu_dxg(s: &Settings, p: &Probes) -> Item {
    let dxg = p.dxg_path.clone().unwrap_or_else(|| "/dev/dxg".into());
    if dxg.exists() {
        return item("gpu_dxg", "ok", format!("{} available", dxg.display()), "");
    }
    if s.display_path == "software" {
        return item(
            "gpu_dxg",
            "warn",
            format!("{} not present (software display selected)", dxg.display()),
            "",
        );
    }
    item(
        "gpu_dxg",
        "fail",
        format!(
            "{} not found (GPU display requires D3D12 paravirtualization)",
            dxg.display()
        ),
        "host.check_gpu_driver",
    )
}

fn check_wslg(p: &Probes) -> Item {
    let w = p
        .wayland_socket
        .clone()
        .unwrap_or_else(|| "/mnt/wslg/runtime-dir/wayland-0".into());
    if w.exists() {
        return item(
            "wslg",
            "ok",
            format!("WSLg Wayland socket available ({})", w.display()),
            "",
        );
    }
    item(
        "wslg",
        "fail",
        format!("WSLg Wayland socket not found at {}", w.display()),
        "host.enable_wslg",
    )
}

fn free_bytes(path: &Path) -> u64 {
    let mut t = path.to_path_buf();
    while !t.exists() {
        match t.parent() {
            Some(p) if p != t => t = p.to_path_buf(),
            _ => break,
        }
    }
    let c = std::ffi::CString::new(t.display().to_string()).unwrap_or_default();
    // SAFETY: statvfs into a struct of its own, of a path given as a C string
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return 0;
        }
        st.f_bavail * st.f_frsize
    }
}

fn check_disk_space(s: &Settings, p: &Probes) -> Item {
    let free = p.free_bytes.unwrap_or_else(|| {
        let target = match s.get("BERINGIA_ASSETS") {
            "" => std::env::var("HOME").unwrap_or_else(|_| "/".into()),
            a => a.to_string(),
        };
        free_bytes(Path::new(&target))
    });
    let gib = free as f64 / (1u64 << 30) as f64;
    if gib >= MIN_FREE_GIB {
        return item(
            "disk_space",
            "ok",
            format!("{gib:.1} GiB free (>= {} GiB required)", MIN_FREE_GIB as u64),
            "",
        );
    }
    item(
        "disk_space",
        "fail",
        format!("only {gib:.1} GiB free ({} GiB required)", MIN_FREE_GIB as u64),
        "host.free_disk_space",
    )
}

fn check_macos_assets(s: &Settings, build: &str) -> Item {
    let a = PathBuf::from(s.get("BERINGIA_ASSETS"));
    if !a.is_dir() {
        return item(
            "macos_assets",
            "fail",
            format!("assets directory not found: {}", a.display()),
            "setup.update.unpack",
        );
    }
    if [
        a.join("ota/AssetData/payloadv2"),
        a.join("system.warm.img"),
        a.join("system.own.img"),
        a.join("system.container.img"),
    ]
    .iter()
    .any(|m| m.exists())
    {
        return item(
            "macos_assets",
            "ok",
            format!("macOS {build} assets present at {}", a.display()),
            "",
        );
    }
    item(
        "macos_assets",
        "fail",
        format!("assets directory {} is empty/incomplete", a.display()),
        "setup.update.unpack",
    )
}

/// The KDK's build from its plists (an XML plist's string value of one of the keys), else from its path.
pub fn detect_kdk_build(kdk: &Path, build: &str) -> String {
    for cand in [
        kdk.join("Info.plist"),
        kdk.join("System/Library/CoreServices/SystemVersion.plist"),
    ] {
        let Ok(text) = std::fs::read_to_string(&cand) else {
            continue;
        };
        for key in ["CFBundleVersion", "ProductBuildVersion", "BuildVersion"] {
            let k = format!("<key>{key}</key>");
            if let Some(i) = text.find(&k) {
                let rest = text[i + k.len()..].trim_start();
                if let Some(v) = rest
                    .strip_prefix("<string>")
                    .and_then(|r| r.split_once("</string>"))
                    .map(|(v, _)| v)
                {
                    return v.to_string();
                }
            }
        }
    }
    if !build.is_empty() && kdk.display().to_string().contains(build) {
        build.to_string()
    } else {
        String::new()
    }
}

fn check_kdk(s: &Settings, build: &str) -> Item {
    let kdk = PathBuf::from(s.get("BERINGIA_KDK"));
    // the KDK's kexts, which may live apart from its headers
    let ext = PathBuf::from(s.get("BERINGIA_KDK_EXTENSIONS"));
    if !ext.is_dir() {
        return item(
            "kdk",
            "fail",
            format!("KDK extensions not found at {}", ext.display()),
            "setup.kdk.import",
        );
    }
    let found = detect_kdk_build(&kdk, build);
    if !found.is_empty() && found != build {
        return item(
            "kdk",
            "fail",
            format!("KDK build is {found}, expected {build}"),
            "setup.kdk.import",
        );
    }
    let shown = if found.is_empty() { build } else { &found };
    item(
        "kdk",
        "ok",
        format!("KDK {shown} present at {} (kexts: {})", kdk.display(), ext.display()),
        "",
    )
}

fn check_osk_key(s: &Settings) -> Item {
    let path = s.get("BERINGIA_OSK_FILE");
    if path.is_empty() {
        return item(
            "osk_key",
            "fail",
            "DSMOS key path not configured (paths.osk_file)",
            "setup.key.check",
        );
    }
    let p = Path::new(path);
    if !p.is_file() {
        return item(
            "osk_key",
            "fail",
            format!("DSMOS key file not found at {}", p.display()),
            "setup.key.check",
        );
    }
    let raw = match std::fs::read(p) {
        Ok(r) => r,
        Err(e) => {
            return item(
                "osk_key",
                "fail",
                format!("DSMOS key file unreadable: {}", crate::chan::mux::errtext(&e)),
                "setup.key.check",
            )
        }
    };
    let mut raw = raw.as_slice();
    while let [rest @ .., b'\r' | b'\n'] = raw {
        raw = rest;
    }
    // its format only (64 printable ASCII bytes); never its content
    if raw.len() != 64 || !raw.iter().all(|b| (0x20..=0x7e).contains(b)) {
        return item(
            "osk_key",
            "fail",
            format!(
                "DSMOS key format invalid (expected 64 ASCII characters, got {} bytes)",
                raw.len()
            ),
            "setup.key.check",
        );
    }
    item(
        "osk_key",
        "ok",
        format!("DSMOS key file valid (64 ASCII characters) at {}", p.display()),
        "",
    )
}

/// The golden image of the account mode (docs/adr/0018-the-user-sets-macos-up.md): system.own.img, sealed by
/// beringia image prepare, where the user sets macOS up, and then also where their system disk stands;
/// system.warm.img, sealed by beringia image warm, for the ready-made account.
fn check_golden_image(s: &Settings, p: &Probes) -> Item {
    let own = s.get("BERINGIA_ACCOUNT_MODE") == "own";
    let (fix, name, tool) = if own {
        ("setup.image.prepare", "golden image", "beringia image prepare")
    } else {
        ("setup.image.warm", "warm golden image", "beringia image warm")
    };
    let golden = s.get("BERINGIA_GOLDEN");
    if golden.is_empty() {
        return item(
            "golden_image",
            "fail",
            "no golden image is configured (BERINGIA_GOLDEN is empty)",
            fix,
        );
    }
    let img = Path::new(golden);
    if !img.is_file() {
        return item(
            "golden_image",
            "fail",
            format!("{name} not found at {}", img.display()),
            fix,
        );
    }
    let (ok, mut detail) = p.warm_check.clone().unwrap_or_else(|| {
        let prov = PathBuf::from(format!("{golden}.provenance"));
        if !std::fs::metadata(&prov).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return (
                false,
                format!("missing provenance file beside {} (run {tool})", img.display()),
            );
        }
        match (own, crate::run::disk::kind(golden).as_deref() == Some("own")) {
            (true, false) => (
                false,
                format!(
                    "{} is a warmed image (the ready-made account), and this install's user sets macOS up (run {tool}, or set setup.account to ready)",
                    img.display()
                ),
            ),
            (false, true) => (
                false,
                format!(
                    "{} is an image whose user sets macOS up, and this install has the ready-made account (run {tool}, or set setup.account to own)",
                    img.display()
                ),
            ),
            _ => (true, format!("{name} and provenance present ({})", img.display())),
        }
    });
    let uuid = s.get("BERINGIA_SYSTEM_UUID");
    if ok && own && !uuid.is_empty() {
        detail += &format!("; the system disk: the configured one (disk.uuid {uuid})");
    } else if ok && own {
        detail += match crate::run::disk::system_state(s.get("BERINGIA_WORK")) {
            "set up" => "; the system disk: set up",
            "being set up" => "; the system disk: being set up (macOS's setup is not finished)",
            _ => "; the system disk: not made yet (the first start makes it)",
        };
    }
    item(
        "golden_image",
        if ok { "ok" } else { "fail" },
        detail,
        if ok { "" } else { fix },
    )
}

pub fn run_doctor(s: &Settings, p: &Probes) -> Vec<Item> {
    let build = s.get("MACOS_BUILD").to_string();
    vec![
        check_wsl2(p),
        check_kernel_modules(p, s),
        check_memory_reservation(s, p),
        check_gpu_dxg(s, p),
        check_wslg(p),
        check_disk_space(s, p),
        check_macos_assets(s, &build),
        check_kdk(s, &build),
        check_osk_key(s),
        check_golden_image(s, p),
    ]
}

/// The items as json.dumps(items, indent=2) wrote them.
pub fn to_json(items: &[Item]) -> String {
    let objs: Vec<String> = items
        .iter()
        .map(|i| {
            let fields = [
                ("id", json!(i.id)),
                ("state", json!(i.state)),
                ("detail", json!(i.detail)),
                ("fix", json!(i.fix)),
            ];
            let body: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("    {}: {}", Value::from(*k), v))
                .collect();
            format!("  {{\n{}\n  }}", body.join(",\n"))
        })
        .collect();
    if objs.is_empty() {
        "[]".into()
    } else {
        format!("[\n{}\n]", objs.join(",\n"))
    }
}

/// The settings of this machine: `beringia env`'s (with --config's file), the configuration's display path.
pub fn settings(config: Option<&Path>) -> Settings {
    if let Some(f) = config {
        std::env::set_var("BERINGIA_CONFIG", f);
    }
    let repo = crate::settings::repo_root();
    let vars: BTreeMap<String, String> = beringia_core::Env::load(&repo)
        .map(|e| {
            [
                "BERINGIA_WORK",
                "BERINGIA_ASSETS",
                "BERINGIA_KDK",
                "BERINGIA_KDK_EXTENSIONS",
                "BERINGIA_OSK_FILE",
                "BERINGIA_GOLDEN",
                "BERINGIA_ACCOUNT_MODE",
                "BERINGIA_SYSTEM_UUID",
                "BERINGIA_APFS_KO",
                "LINUX_KDIR",
                "BERINGIA_CARVE",
                "MACOS_BUILD",
            ]
            .iter()
            .map(|k| (k.to_string(), e.get(k).unwrap_or("").to_string()))
            .collect()
        })
        .unwrap_or_default();
    let cfg_path = config.map_or_else(beringia_core::env::config_path, Path::to_path_buf);
    let display_path = beringia_core::config::load(&cfg_path, beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("display.path").ok().map(|v| v.to_string()))
        .unwrap_or_else(|| "gpu".into());
    Settings {
        vars,
        display_path,
        repo,
    }
}

pub fn cmd_doctor(config: Option<&Path>, as_json: bool) -> i32 {
    let items = run_doctor(&settings(config), &Probes::default());
    if as_json {
        println!("{}", to_json(&items));
    } else {
        for i in &items {
            let fix = if i.fix.is_empty() {
                String::new()
            } else {
                format!(" [fix: {}]", i.fix)
            };
            println!("[{:<4}] {}: {}{fix}", i.state.to_uppercase(), i.id, i.detail);
        }
    }
    i32::from(items.iter().any(|i| i.state == "fail"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 10] = [
        "wsl2",
        "kernel_modules",
        "memory_reservation",
        "gpu_dxg",
        "wslg",
        "disk_space",
        "macos_assets",
        "kdk",
        "osk_key",
        "golden_image",
    ];

    fn settings(carve: &str) -> Settings {
        let vars = [("BERINGIA_CARVE", carve)]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Settings {
            vars,
            display_path: "gpu".into(),
            repo: PathBuf::from("/nonexistent"),
        }
    }

    fn reservation(carve: &str, cmdline: &str) -> Item {
        check_memory_reservation(
            &settings(carve),
            &Probes {
                proc_cmdline: Some(cmdline.into()),
                ..Default::default()
            },
        )
    }

    #[test]
    fn the_carve_must_lie_in_what_the_kernel_reserves() {
        let two = "0x20000000:0xc0000000,0x200000000:0x140000000";
        let r = reservation(
            two,
            "initrd=/initrd.img memmap=3G$0x20000000 memmap=5G$0x200000000 ibt=off",
        );
        assert_eq!(
            (r.state, r.detail.as_str()),
            ("ok", "BERINGIA_CARVE reserved: 8 GiB in 2 range(s)")
        );
        assert_eq!(
            reservation(two, "memmap=0xc0000000$0x20000000,5G$0x200000000").state,
            "ok"
        );
        let r = reservation(two, "memmap=3G$0x20000000");
        assert!(r.state == "fail" && r.detail.contains("0x200000000"), "{r:?}");
        assert_eq!(
            reservation("0x20000000:0xc0000000", "memmap=2G$0x20000000").state,
            "fail"
        );
        assert_eq!(
            reservation("0x20000000:0xc0000000", "memmap=3G!0x20000000").state,
            "fail"
        );
        let r = reservation("", "memmap=3G$0x20000000");
        assert!(r.state == "fail" && r.detail.contains("BERINGIA_CARVE"));
    }

    /// A machine where every check passes, under root.
    fn healthy(root: &Path) -> (Settings, Probes) {
        let p = |r: &str| root.join(r);
        for d in [
            "assets/ota/AssetData/payloadv2",
            "kdk/System/Library/Extensions",
            "native/linux/host",
        ] {
            std::fs::create_dir_all(p(d)).unwrap();
        }
        std::fs::write(p("key"), "a".repeat(64) + "\n").unwrap();
        std::fs::write(p("assets/system.warm.img"), "x").unwrap();
        std::fs::write(p("dxg"), "").unwrap();
        std::fs::write(p("wayland-0"), "").unwrap();
        std::fs::write(p("native/linux/host/beringia_host.ko"), "").unwrap();
        let vars: BTreeMap<String, String> = [
            ("BERINGIA_ASSETS", p("assets")),
            ("BERINGIA_KDK", p("kdk")),
            ("BERINGIA_KDK_EXTENSIONS", p("kdk/System/Library/Extensions")),
            ("BERINGIA_OSK_FILE", p("key")),
            ("BERINGIA_GOLDEN", p("assets/system.warm.img")),
            ("BERINGIA_CARVE", PathBuf::from("0x20000000:0xc0000000")),
            ("MACOS_BUILD", PathBuf::from("25F80")),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.display().to_string()))
        .collect();
        let s = Settings {
            vars,
            display_path: "gpu".into(),
            repo: root.to_path_buf(),
        };
        let probes = Probes {
            proc_version: Some("Linux version 6.6.87.2-microsoft-standard-WSL2".into()),
            uname_release: Some("6.6.87.2-microsoft-standard-WSL2".into()),
            proc_cmdline: Some("memmap=3G$0x20000000".into()),
            module_path: Some(p("native/linux/host/beringia_host.ko")),
            module_facts: Some((
                "6.6.87.2-microsoft-standard-WSL2 SMP".into(),
                [("printk".to_string(), 0x2222u32)].into_iter().collect(),
            )),
            kernel_crcs: Some((
                Some([("printk".to_string(), 0x2222u32)].into_iter().collect()),
                "probe".into(),
            )),
            dxg_path: Some(p("dxg")),
            wayland_socket: Some(p("wayland-0")),
            free_bytes: Some(100 << 30),
            warm_check: Some((true, "warm".into())),
            ..Default::default()
        };
        (s, probes)
    }

    #[test]
    fn all_ok_and_each_check_can_fail_on_its_own() {
        let root = std::env::temp_dir().join(format!("beringia-doctor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (s, p) = healthy(&root);
        let items = run_doctor(&s, &p);
        assert_eq!(items.iter().map(|i| i.id).collect::<Vec<_>>(), IDS);
        assert!(items.iter().all(|i| i.state == "ok"), "{items:?}");
        assert!(
            !to_json(&items).contains(&"a".repeat(64)),
            "the key's content is never printed"
        );
        let fails = |s: &Settings, p: &Probes| {
            run_doctor(s, p)
                .into_iter()
                .filter(|i| i.state == "fail")
                .map(|i| i.id)
                .collect::<Vec<_>>()
        };
        let (s1, mut p1) = healthy(&root);
        p1.proc_version = Some("Linux version 6.8.0-generic (ubuntu)".into());
        assert_eq!(fails(&s1, &p1), ["wsl2"]);
        let (s1, mut p1) = healthy(&root);
        p1.module_facts = Some(("6.1.0-other SMP".into(), BTreeMap::new()));
        assert_eq!(fails(&s1, &p1), ["kernel_modules"]);
        let (s1, mut p1) = healthy(&root);
        p1.free_bytes = Some(1 << 30);
        assert_eq!(fails(&s1, &p1), ["disk_space"]);
        let (mut s1, p1) = healthy(&root);
        s1.vars
            .insert("BERINGIA_OSK_FILE".into(), root.join("nokey").display().to_string());
        assert_eq!(fails(&s1, &p1), ["osk_key"]);
        let (s1, mut p1) = healthy(&root);
        p1.warm_check = Some((false, "missing provenance".into()));
        assert_eq!(fails(&s1, &p1), ["golden_image"]);
        let (mut s1, mut p1) = healthy(&root);
        p1.dxg_path = Some(root.join("nodxg"));
        assert_eq!(fails(&s1, &p1), ["gpu_dxg"]);
        s1.display_path = "software".into();
        assert!(fails(&s1, &p1).is_empty(), "software display: a warning");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The golden image check of a machine in account mode `mode`, whose image is `name` with the provenance `prov`.
    fn golden(root: &Path, mode: &str, name: &str, prov: Option<&str>) -> Item {
        let _ = std::fs::remove_dir_all(root);
        let (mut s, mut p) = healthy(root);
        p.warm_check = None;
        let img = root.join("assets").join(name);
        std::fs::write(&img, "x").unwrap();
        if let Some(t) = prov {
            std::fs::write(format!("{}.provenance", img.display()), t).unwrap();
        }
        s.vars.insert("BERINGIA_GOLDEN".into(), img.display().to_string());
        s.vars.insert("BERINGIA_ACCOUNT_MODE".into(), mode.into());
        s.vars
            .insert("BERINGIA_WORK".into(), root.join("work").display().to_string());
        check_golden_image(&s, &p)
    }

    #[test]
    fn doctor_wants_the_modes_image() {
        let root = std::env::temp_dir().join(format!("beringia-doctor-m-{}", std::process::id()));
        let i = golden(&root, "own", "system.own.img", Some("kind=own\nmade=x\n"));
        assert_eq!((i.state, i.fix), ("ok", ""), "{i:?}");
        assert!(
            i.detail.contains("system.own.img") && !i.detail.contains("warm"),
            "{i:?}"
        );
        // no image, no provenance, or a warmed image where the user sets macOS up: image.prepare makes the one wanted
        let i = golden(&root, "own", "system.own.img", None);
        assert_eq!((i.state, i.fix), ("fail", "setup.image.prepare"), "{i:?}");
        assert!(i.detail.contains("beringia image prepare"), "{i:?}");
        let i = golden(&root, "own", "system.own.img", Some("made=x\n"));
        assert_eq!((i.state, i.fix), ("fail", "setup.image.prepare"), "{i:?}");
        assert!(i.detail.contains("a warmed image"), "{i:?}");
        let (mut s, mut p) = healthy(&root);
        p.warm_check = None;
        s.vars.insert("BERINGIA_ACCOUNT_MODE".into(), "own".into());
        s.vars.insert(
            "BERINGIA_GOLDEN".into(),
            root.join("assets/none.img").display().to_string(),
        );
        assert_eq!(check_golden_image(&s, &p).fix, "setup.image.prepare");
        s.vars.insert("BERINGIA_GOLDEN".into(), String::new());
        assert_eq!(check_golden_image(&s, &p).fix, "setup.image.prepare");
        // the ready-made account: the warmed image, as before
        let i = golden(&root, "ready", "system.warm.img", Some("made=x\n"));
        assert_eq!((i.state, i.fix), ("ok", ""), "{i:?}");
        assert!(
            i.detail.starts_with("warm golden image and provenance present"),
            "{i:?}"
        );
        let i = golden(&root, "ready", "system.warm.img", None);
        assert_eq!((i.state, i.fix), ("fail", "setup.image.warm"), "{i:?}");
        let i = golden(&root, "ready", "system.warm.img", Some("kind=own\n"));
        assert_eq!((i.state, i.fix), ("fail", "setup.image.warm"), "{i:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn doctor_says_where_the_users_setup_stands() {
        let root = std::env::temp_dir().join(format!("beringia-doctor-u-{}", std::process::id()));
        let own = |root: &Path| golden(root, "own", "system.own.img", Some("kind=own\n"));
        let i = own(&root);
        assert!(
            i.state == "ok"
                && i.detail
                    .ends_with("the system disk: not made yet (the first start makes it)"),
            "{i:?}"
        );
        let sys = root.join("work/system");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::write(sys.join("macos.img"), "x").unwrap();
        let (mut s, mut p) = healthy(&root);
        p.warm_check = None;
        std::fs::write(root.join("assets/system.own.img"), "x").unwrap();
        std::fs::write(root.join("assets/system.own.img.provenance"), "kind=own\n").unwrap();
        s.vars.insert(
            "BERINGIA_GOLDEN".into(),
            root.join("assets/system.own.img").display().to_string(),
        );
        s.vars.insert("BERINGIA_ACCOUNT_MODE".into(), "own".into());
        s.vars
            .insert("BERINGIA_WORK".into(), root.join("work").display().to_string());
        let i = check_golden_image(&s, &p);
        assert!(
            i.state == "ok"
                && i.detail
                    .ends_with("the system disk: being set up (macOS's setup is not finished)"),
            "{i:?}"
        );
        std::fs::write(sys.join(crate::run::disk::SET_UP_MARK), "20261217-162339\n").unwrap();
        let i = check_golden_image(&s, &p);
        assert!(
            i.state == "ok" && i.detail.ends_with("the system disk: set up"),
            "{i:?}"
        );
        // a configured system disk (disk.uuid) is the one booted: the file's state is not it
        s.vars.insert("BERINGIA_SYSTEM_UUID".into(), "0A0B".into());
        let i = check_golden_image(&s, &p);
        assert!(
            i.state == "ok"
                && i.detail
                    .ends_with("the system disk: the configured one (disk.uuid 0A0B)"),
            "{i:?}"
        );
        // the ready-made account has no such disk: nothing is said of one
        let i = golden(&root, "ready", "system.warm.img", Some("made=x\n"));
        assert!(!i.detail.contains("system disk"), "{i:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn kernel_modules_compares_symbol_versions_not_only_the_release() {
        let root = std::env::temp_dir().join(format!("beringia-doctor-k-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (s, mut p) = healthy(&root);
        p.module_facts = Some((
            "6.6.87.2-microsoft-standard-WSL2 SMP".into(),
            [
                ("module_layout".to_string(), 0x1111u32),
                ("printk".to_string(), 0x2222),
                ("bh_x".to_string(), 7),
            ]
            .into_iter()
            .collect(),
        ));
        p.kernel_crcs = Some((
            Some(
                [("module_layout".to_string(), 0x9999u32), ("printk".to_string(), 0x2222)]
                    .into_iter()
                    .collect(),
            ),
            "probe".into(),
        ));
        let k = check_kernel_modules(&p, &s);
        assert_eq!(k.state, "fail");
        assert!(
            k.detail.contains("1 of the 2 kernel symbols") && k.detail.contains("module_layout"),
            "{}",
            k.detail
        );
        p.kernel_crcs = Some((None, "no image".into()));
        assert_eq!(check_kernel_modules(&p, &s).state, "warn");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_json_is_python_s_indented_array() {
        let items = vec![item("wsl2", "ok", "WSL2 kernel x", "")];
        assert_eq!(to_json(&items), "[\n  {\n    \"id\": \"wsl2\",\n    \"state\": \"ok\",\n    \"detail\": \"WSL2 kernel x\",\n    \"fix\": \"\"\n  }\n]");
    }
}
