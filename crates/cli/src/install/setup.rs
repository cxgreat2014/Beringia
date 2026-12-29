// SPDX-License-Identifier: GPL-2.0-only
//! `beringia setup [--json] [--only STEP]`: a new machine, from what the control panel downloaded (the KDK's .dmg,
//! Apple's full update package) to the warm golden image every run boots: the runtime's artifacts linked; the KDK
//! imported (Apple's signature checked); the DSMOS key checked; the Darwin toolchain, XNU and the kernel collection
//! built here (ADR 0014: nothing built from the KDK is shipped); the update unpacked; its cryptexes restored; the
//! native image built and warmed. The last three are root's (through sudo).
//!
//! Each step that finished writes a stamp (its inputs' hash, its output and the output's hash) in
//! BERINGIA_SETUP_STATE_DIR, else BERINGIA_WORK/setup-stamps; a step whose inputs and output did not change is skipped.
//! The hashes are tools/beringia/setup.py's, so the stamps it wrote stay good.
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{run_lines, sudo_argv, Event};

pub use beringia_core::rules::{account, Account};

/// What every install does before its image is made ready.
const COMMON: [&str; 9] = [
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

/// The steps of an account mode: the last one makes the mode's golden image. `Own`: image.prepare, the image the user
/// sets up in macOS's own Setup Assistant; `Ready`: image.warm, the boots that make the account beringia.
pub fn steps(a: Account) -> [&'static str; 10] {
    let mut all = [""; 10];
    all[..9].copy_from_slice(&COMMON);
    all[9] = match a {
        Account::Own => "image.prepare",
        Account::Ready => "image.warm",
    };
    all
}

/// Every step there is (`--only` takes the other mode's image step too).
fn known(step: &str) -> bool {
    steps(Account::Own).contains(&step) || step == "image.warm"
}

/// Where setup reads and writes: the settings a run reads (`beringia env`).
#[derive(Debug, Clone)]
pub struct Paths {
    pub repo: PathBuf,
    pub work: PathBuf,
    pub assets: PathBuf,
    pub kdk: PathBuf,
    pub osk: Option<PathBuf>,
    /// The user's configuration file, where key.check records a key it was given another way; None: not recorded.
    pub config: Option<PathBuf>,
    pub build: PathBuf,
    pub macos_build: String,
    /// Whose account macOS has (BERINGIA_ACCOUNT_MODE): which image step setup ends with.
    pub account: Account,
}

impl Paths {
    pub fn from_env(env: &beringia_core::Env) -> Paths {
        let get = |k: &str| env.get(k).unwrap_or("").to_string();
        let osk = get("BERINGIA_OSK_FILE");
        Paths {
            repo: env.root().to_path_buf(),
            work: PathBuf::from(get("BERINGIA_WORK")),
            assets: PathBuf::from(get("BERINGIA_ASSETS")),
            kdk: PathBuf::from(get("BERINGIA_KDK")),
            osk: (!osk.is_empty()).then(|| PathBuf::from(osk)),
            config: Some(beringia_core::env::config_path()),
            build: env
                .build()
                .unwrap_or_else(|_| PathBuf::from(get("BERINGIA_WORK")).join("build")),
            macos_build: get("MACOS_BUILD"),
            account: account(&get("BERINGIA_ACCOUNT_MODE"), false),
        }
    }
}

/// The downloads given once (--kdk-file, --update-file), kept for the next run.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub kdk_file: Option<String>,
    pub update_file: Option<String>,
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn mtime_ns(m: &std::fs::Metadata) -> i128 {
    use std::os::unix::fs::MetadataExt;
    m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128
}

/// What a path holds, as setup.py's _hash_path: a small file's bytes; a large one's size, time and first and last
/// 64 KiB; a directory's entries' names, sizes and times; "missing".
pub fn hash_path(p: Option<&Path>) -> String {
    let Some(p) = p.filter(|p| p.exists()) else {
        return "missing".into();
    };
    let Ok(m) = std::fs::metadata(p) else {
        return "missing".into();
    };
    if m.is_file() {
        if m.len() <= 32 << 20 {
            return hex(&Sha256::digest(std::fs::read(p).unwrap_or_default()));
        }
        let mut h = Sha256::new();
        h.update(format!("{}:{}", m.len(), mtime_ns(&m)).as_bytes());
        if let Ok(mut f) = std::fs::File::open(p) {
            let mut buf = vec![0u8; 65536];
            let n = f.read(&mut buf).unwrap_or(0);
            h.update(&buf[..n]);
            let _ = f.seek(SeekFrom::Start(m.len().saturating_sub(65536)));
            let mut tail = Vec::new();
            let _ = f.take(65536).read_to_end(&mut tail);
            h.update(&tail);
        }
        return hex(&h.finalize());
    }
    let mut h = Sha256::new();
    let mut names: Vec<_> = std::fs::read_dir(p)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    names.sort_by_key(|c: &PathBuf| c.file_name().map(|n| n.to_os_string()));
    for c in names {
        let name = c
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match std::fs::metadata(&c) {
            Ok(m) => h.update(format!("{name}:{}:{}", m.len(), mtime_ns(&m)).as_bytes()),
            Err(_) => h.update(name.as_bytes()),
        }
    }
    hex(&h.finalize())
}

/// What a source tree holds: every file's path under it and its bytes, recursively (hash_path looks only at a
/// directory's own entries, so an edit inside a subdirectory would not change it); "missing" when it is not there.
pub fn hash_tree(p: &Path) -> String {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&path, base, out),
                Ok(_) => out.push((
                    path.strip_prefix(base).unwrap_or(&path).to_string_lossy().into_owned(),
                    path,
                )),
                Err(_) => {}
            }
        }
    }
    if !p.exists() {
        return "missing".into();
    }
    let mut files = Vec::new();
    walk(p, p, &mut files);
    files.sort();
    let mut h = Sha256::new();
    for (rel, path) in files {
        h.update(rel.as_bytes());
        h.update(hash_path(Some(&path)).as_bytes());
    }
    hex(&h.finalize())
}

pub fn input_hash(step: &str, p: &Paths, inputs: &Inputs) -> String {
    let mut h = Sha256::new();
    h.update(step.as_bytes());
    let ota = p.assets.join("ota/AssetData");
    let hp = |x: &Path| hash_path(Some(x));
    match step {
        "runtime.link" => {
            h.update(hp(&p.repo.join("RELEASE")));
            h.update(running_kernel_release());
            h.update(format!("{}{}", p.work.display(), p.build.display()));
        }
        "kdk.import" => {
            h.update(p.kdk.display().to_string());
            h.update(hp(&p.kdk.join("System/Library/Extensions")));
        }
        "key.check" => {
            h.update(p.osk.as_ref().map(|o| o.display().to_string()).unwrap_or_default());
            h.update(hash_path(p.osk.as_deref()));
            // a configuration that names no key: the step is due, and records the one it has (record_key)
            if p.config.as_deref().is_some_and(|c| !names_key(c)) {
                h.update("unrecorded");
            }
        }
        "toolchain" => h.update(hp(&p.repo.join("crates/cli/src/install/toolchain.rs"))),
        "xnu.build" => {
            // v1.1.0 Option A: XNU builds with KDKROOT="" (zero KDK header dependency).
            h.update(hp(&p.repo.join("patches/xnu/series")));
            // the patches themselves and the headers xnu prepare copies in: an update that changes one rebuilds
            h.update(hash_tree(&p.repo.join("patches/xnu")));
            h.update(hash_tree(&p.repo.join("native/include")));
        }
        "kc.link" => {
            h.update(hp(&p.kdk.join("System/Library/Extensions")));
            h.update(hp(&p.repo.join("scripts/kc/full-system.kexts")));
            // Beringia's kexts, built in this step, and the kernel it links (xnu.build's output)
            h.update(hash_tree(&p.repo.join("native/macos/kexts")));
            h.update(hash_tree(&p.repo.join("native/include")));
            h.update(hp(&p
                .build
                .join("xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped")));
        }
        "update.unpack" => {
            h.update(inputs.update_file.clone().unwrap_or_default());
            h.update(hp(&ota.join("payloadv2")));
        }
        "cryptexes" => h.update(hp(&ota.join("payloadv2/image_patches"))),
        "image.build" => {
            h.update(hp(&p.assets.join("cryptex1")));
            h.update(hp(&ota.join("payloadv2")));
        }
        "image.warm" => {
            h.update(hp(&p.assets.join("system.container.img")));
            h.update(hash_path(p.osk.as_deref()));
        }
        // the container, and the key the first start will need (a setup without one must not end "done")
        "image.prepare" => {
            h.update(hp(&p.assets.join("system.container.img")));
            h.update(hash_path(p.osk.as_deref()));
        }
        _ => {}
    }
    hex(&h.finalize())
}

/// Whether prebuilt zero-KDK pure open-source XNU is already staged in `p.build` (v1.1.0 Option A).
pub fn has_prebuilt_xnu(p: &Paths) -> bool {
    p.build
        .join("xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped")
        .is_file()
}

/// Whether all self-authored Beringia kexts are already staged in `p.build/kexts` (v1.1.0 Option A).
pub fn has_prebuilt_kexts(p: &Paths) -> bool {
    super::kc::BERINGIA_KEXTS
        .iter()
        .all(|k| p.build.join("kexts").join(k).join(format!("{k}.kext")).is_dir())
}

/// The running Linux kernel release (`uname -r`), or empty if unavailable.
fn running_kernel_release() -> String {
    std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Whether a usable kernel header tree (`build/Module.symvers`) and `apfs.ko` already exist for `kver`,
/// either bundled in the runtime package (`repo/kernel/<kver>`) or built locally (`work/kernel/<kver>`).
pub fn has_kernel_artifacts(repo: &Path, work: &Path, kver: &str) -> bool {
    if kver.is_empty() {
        return true;
    }
    [repo, work].iter().any(|base| {
        let k = base.join("kernel").join(kver);
        k.join("build/Module.symvers").is_file() && k.join("apfs.ko").is_file()
    })
}

/// Pinned linux-apfs-rw revision (docs/setup/wsl2.md: >= 756ccb7 fixes __GFP_MOVABLE page-allocation failures on 6.7+).
const APFS_RW_GIT: &str = "https://github.com/eafer/linux-apfs-rw.git";
const APFS_RW_COMMIT: &str = "756ccb7";

/// When a runtime package does not carry a prebuilt kernel tree + `apfs.ko` for the running WSL2 kernel (e.g. a user
/// on stable WSL 6.6.x installing a runtime bundled with 6.18.x), build Microsoft's WSL2 kernel source at the exact
/// running tag and compile `linux-apfs-rw`'s `apfs.ko` into `$BERINGIA_WORK/kernel/<kver>/`.
fn ensure_wsl_kernel(p: &Paths, env: &[(String, String)], emit: &mut dyn FnMut(Event)) -> Result<(), String> {
    let kver = running_kernel_release();
    if has_kernel_artifacts(&p.repo, &p.work, &kver) {
        return Ok(());
    }
    if !kver.contains("microsoft-standard-WSL2") {
        return Ok(());
    }
    let wsl_kernel_sh = p.repo.join("scripts/host/wsl-kernel.sh");
    if !wsl_kernel_sh.is_file() {
        return Ok(());
    }
    let kout = p.work.join("kernel").join(&kver);
    let kbuild = kout.join("build");
    let apfs_ko = kout.join("apfs.ko");
    std::fs::create_dir_all(&kout).map_err(|e| format!("{}: {e}", kout.display()))?;

    if !kbuild.join("Module.symvers").is_file() {
        emit(Event::new(
            "runtime.link",
            "running",
            0.6,
            format!("building WSL2 kernel headers for {kver} (not pre-bundled in this runtime)"),
        ));
        let mut kenv = env.to_vec();
        kenv.push(("LINUX_KDIR_SRC".into(), kbuild.display().to_string()));
        run_lines(&["bash".into(), wsl_kernel_sh.display().to_string()], &kenv, |line| {
            emit(Event::new("runtime.link", "running", 0.7, line))
        })?;
    }

    if !apfs_ko.is_file() {
        emit(Event::new(
            "runtime.link",
            "running",
            0.85,
            format!("building apfs.ko for {kver}"),
        ));
        let apfs_src = p.work.join("deps/linux-apfs-rw");
        let build_script = format!(
            "set -euo pipefail; \
             src={src}; kdir={kdir}; out={out}; \
             if [ ! -d \"$src/.git\" ]; then git clone -q '{git}' \"$src\"; fi; \
             git -C \"$src\" fetch -q origin '{rev}' 2>/dev/null || true; \
             git -C \"$src\" checkout -q '{rev}'; \
             make -C \"$kdir\" M=\"$src\" clean >/dev/null 2>&1 || true; \
             make -C \"$kdir\" M=\"$src\" modules -j\"$(nproc)\"; \
             cp -f \"$src/apfs.ko\" \"$out\"",
            src = sh_q(&apfs_src),
            kdir = sh_q(&kbuild),
            out = sh_q(&apfs_ko),
            git = APFS_RW_GIT,
            rev = APFS_RW_COMMIT,
        );
        run_lines(&["bash".into(), "-c".into(), build_script], env, |line| {
            emit(Event::new("runtime.link", "running", 0.92, line))
        })?;
    }
    Ok(())
}

fn sh_q(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"))
}

/// The runtime package's prebuilt artifacts (`cargo xtask release`: prebuilt/LINKS lists them, as work/... and
/// build/...) linked where the scripts look for them; dzn's ICD manifest written for where its library is. A link of
/// an older runtime is replaced; a file or directory of the user's own is kept. Returns what was done.
pub fn link_runtime(prebuilt: &Path, work: &Path, build: &Path) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    let links = std::fs::read_to_string(prebuilt.join("LINKS")).map_err(|e| format!("prebuilt/LINKS: {e}"))?;
    for line in links.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (top, rest) = line.split_once('/').unwrap_or((line, ""));
        let root = match top {
            "work" => work,
            "build" => build,
            _ => return Err(format!("prebuilt/LINKS: '{line}' is not under work/ or build/")),
        };
        if rest.is_empty() || rest.split('/').any(|c| c == "..") {
            return Err(format!("prebuilt/LINKS: '{line}' is not under work/ or build/"));
        }
        let (src, dst) = (prebuilt.join(line), root.join(rest));
        if dst.is_symlink() {
            std::fs::remove_file(&dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        } else if dst.exists() {
            done.push(format!("kept {}", dst.display()));
            continue;
        }
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::os::unix::fs::symlink(&src, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        done.push(format!("linked {}", dst.display()));
    }
    let lib = prebuilt.join("work/gpu/dzn/install/lib/libvulkan_dzn.so");
    if lib.exists() {
        let dir = work.join("gpu/dzn");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let icd = format!(
            "{{\n    \"ICD\": {{\n        \"api_version\": \"1.1.363\",\n        \"library_arch\": \"64\",\n        \"library_path\": {}\n    }},\n    \"file_format_version\": \"1.0.1\"\n}}\n",
            json!(lib.display().to_string())
        );
        std::fs::write(dir.join("dzn_icd.json"), icd).map_err(|e| e.to_string())?;
        done.push(format!("wrote {}", dir.join("dzn_icd.json").display()));
    }
    Ok(done)
}

/// "BERINGIA_PROGRESS 0.42 message" in a script's output: (0.42, the message, else the line).
fn progress_of(line: &str) -> Option<(f64, String)> {
    let at = line.find("BERINGIA_PROGRESS")?;
    let rest = &line[at + "BERINGIA_PROGRESS".len()..];
    let trimmed = rest.trim_start();
    if trimmed.len() == rest.len() {
        return None;
    }
    let n = trimmed
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(trimmed.len());
    if n == 0 {
        return None;
    }
    let v: f64 = trimmed[..n].parse().ok()?;
    let msg = trimmed[n..].trim_start();
    Some((
        v.clamp(0.0, 1.0),
        if msg.is_empty() {
            line.to_string()
        } else {
            msg.to_string()
        },
    ))
}

/// The commands of image.prepare: a failed try's leftovers cleared, then `cli image prepare`.
pub fn prepare_commands(cli: &str, assets: &Path) -> [Vec<String>; 2] {
    let out = assets.join(beringia_core::rules::OWN_IMAGE).display().to_string();
    let [mut clear, _] = warm_commands(cli, assets);
    *clear.last_mut().expect("the image's path") = out.clone();
    [
        clear,
        vec![
            cli.to_string(),
            "image".into(),
            "prepare".into(),
            assets.join("system.container.img").display().to_string(),
            out,
        ],
    ]
}

/// The commands of image.warm: a failed try's leftovers cleared (`beringia image warm` keeps its half-done .tmp "for a
/// look" and refuses while it exists), then `cli image warm`.
pub fn warm_commands(cli: &str, assets: &Path) -> [Vec<String>; 2] {
    let out = assets.join("system.warm.img").display().to_string();
    [
        vec![
            "bash".into(),
            "-c".into(),
            r#"for f in "$1" "$1.tmp"; do if [ -e "$f" ]; then chattr -i "$f" 2> /dev/null; fi; done; rm -f "$1" "$1.tmp" "$1.provenance" "$1.sha256""#.into(),
            "_".into(),
            out.clone(),
        ],
        vec![
            cli.to_string(),
            "image".into(),
            "warm".into(),
            assets.join("system.container.img").display().to_string(),
            out,
        ],
    ]
}

/// Whether the configuration file names a DSMOS key file (one that cannot be read names none).
fn names_key(config: &Path) -> bool {
    beringia_core::config::load(config, beringia_core::env::linux_cpus())
        .ok()
        .and_then(|c| c.get("paths.osk_file").ok().map(|v| !v.to_string().is_empty()))
        .unwrap_or(false)
}

/// Record the key file in the configuration when it names none (true), so that the boots after setup have the key
/// setup had. A configuration that names a key keeps it (false).
pub fn record_key(config: &Path, osk: &Path, linux_cpus: u32) -> Result<bool, String> {
    use beringia_core::config;
    let mut c = config::load(config, linux_cpus).map_err(|e| e.to_string())?;
    if !c
        .get("paths.osk_file")
        .map_err(|e| e.to_string())?
        .to_string()
        .is_empty()
    {
        return Ok(false);
    }
    let abs = std::path::absolute(osk).unwrap_or_else(|_| osk.to_path_buf());
    c.set_text("paths.osk_file", &abs.display().to_string())
        .map_err(|e| e.to_string())?;
    config::save(&c, config).map_err(|e| e.to_string())?;
    Ok(true)
}

/// `beringia setup --account own|ready`: the mode written to the configuration, before the steps read it.
pub fn record_account(config: &Path, mode: &str, linux_cpus: u32) -> Result<(), String> {
    use beringia_core::config;
    if !["own", "ready"].contains(&mode) {
        return Err(format!("--account: expected own or ready, got '{mode}'"));
    }
    let mut c = config::load(config, linux_cpus).map_err(|e| e.to_string())?;
    c.set_text("setup.account", mode).map_err(|e| e.to_string())?;
    config::save(&c, config).map_err(|e| e.to_string())
}

/// A setup without --account: the mode found (what the configuration says, else `ready` where a warmed image is,
/// else `own`) is written down where the configuration says nothing. Without this an install from before the choice
/// is `ready` only while its warmed image exists, and the warm-up begins by removing that image. True when written.
pub fn keep_account(config: &Path, found: &str, linux_cpus: u32) -> Result<bool, String> {
    use beringia_core::config;
    let mut c = config::load(config, linux_cpus).map_err(|e| e.to_string())?;
    if !c
        .get("setup.account")
        .map_err(|e| e.to_string())?
        .to_string()
        .is_empty()
    {
        return Ok(false);
    }
    if !["own", "ready"].contains(&found) {
        return Ok(false);
    }
    c.set_text("setup.account", found).map_err(|e| e.to_string())?;
    config::save(&c, config).map_err(|e| e.to_string())?;
    Ok(true)
}

pub type Emit<'a> = &'a mut dyn FnMut(Event);

/// One step, for real: its output path (what the stamp hashes), or why it failed.
pub fn execute_step(step: &str, p: &Paths, inputs: &Inputs, emit: Emit) -> Result<Option<PathBuf>, String> {
    let mut env = vec![
        ("BERINGIA_ASSETS".to_string(), p.assets.display().to_string()),
        ("BERINGIA_KDK".to_string(), p.kdk.display().to_string()),
    ];
    if let Some(o) = &p.osk {
        env.push(("BERINGIA_OSK_FILE".into(), o.display().to_string()));
    }
    // the scripts' `beringia`, and the steps that are this program's own (image build, cryptexes, warm)
    let cli = std::env::current_exe()
        .map(|e| e.display().to_string())
        .unwrap_or_else(|_| "beringia".into());
    env.push(("BERINGIA_CLI".into(), cli.clone()));
    let as_root = |cmd: Vec<String>| -> Vec<String> {
        if super::euid() == 0 {
            cmd
        } else {
            let mut a = sudo_argv("BERINGIA_CONFIG,BERINGIA_ASSETS,BERINGIA_KDK,BERINGIA_OSK_FILE,BERINGIA_CLI");
            a.extend(cmd);
            a
        }
    };
    let run = |argv: Vec<String>, emit: &mut dyn FnMut(Event)| {
        run_lines(&argv, &env, |line| {
            if let Some((v, msg)) = progress_of(line) {
                emit(Event::new(step, "running", v, msg));
            }
        })
    };
    let s = |p: &Path| p.display().to_string();
    let ota = p.assets.join("ota");
    match step {
        "runtime.link" => {
            let pre = p.repo.join("prebuilt");
            if !pre.join("LINKS").is_file() {
                emit(Event::new(
                    step,
                    "running",
                    1.0,
                    "no runtime package here (a development tree): nothing to link",
                ));
                return Ok(None);
            }
            for line in link_runtime(&pre, &p.work, &p.build)? {
                emit(Event::new(step, "running", 0.5, line));
            }
            ensure_wsl_kernel(p, &env, emit)?;
            Ok(Some(p.work.clone()))
        }
        "kdk.import" => {
            let ext = p.kdk.join("System/Library/Extensions");
            if !ext.is_dir() {
                let Some(src) = &inputs.kdk_file else {
                    return Err(format!(
                        "no KDK at {}: give the KDK's .dmg ({}) with --kdk-file",
                        p.kdk.display(),
                        p.macos_build
                    ));
                };
                super::kdk::import(Path::new(src), &p.kdk, &mut |m| {
                    emit(Event::new(step, "running", 0.5, m))
                })?;
            }
            let found = crate::host_check::doctor::detect_kdk_build(&p.kdk, &p.macos_build);
            if !found.is_empty() && found != p.macos_build {
                return Err(format!("KDK build mismatch: found {found}, expected {}", p.macos_build));
            }
            Ok(Some(ext))
        }
        "key.check" => {
            let Some(osk) = p.osk.as_ref().filter(|o| o.is_file()) else {
                return Err("DSMOS key file not configured or missing (set paths.osk_file)".into());
            };
            let raw = std::fs::read(osk)
                .map_err(|e| format!("DSMOS key file unreadable: {}", crate::chan::mux::errtext(&e)))?;
            let mut r = raw.as_slice();
            while let [rest @ .., b'\r' | b'\n'] = r {
                r = rest;
            }
            if r.len() != 64 || !r.iter().all(|b| (0x20..=0x7e).contains(b)) {
                return Err(format!(
                    "DSMOS key invalid: expected 64 printable ASCII characters, got {} bytes",
                    r.len()
                ));
            }
            // a key given by the caller's environment alone would be gone at the next boot
            if let Some(cfg) = &p.config {
                match record_key(cfg, osk, beringia_core::env::linux_cpus()) {
                    Ok(true) => emit(Event::new(
                        step,
                        "running",
                        0.9,
                        format!("paths.osk_file = {} recorded in {}", osk.display(), cfg.display()),
                    )),
                    Ok(false) => {}
                    Err(e) => return Err(format!("the DSMOS key's path could not be recorded: {e}")),
                }
            }
            Ok(Some(osk.clone()))
        }
        "toolchain" => {
            let from_src = std::env::var("BERINGIA_FROM_SOURCE").as_deref() == Ok("1");
            if !from_src && has_prebuilt_xnu(p) && has_prebuilt_kexts(p) {
                emit(Event::new(
                    step,
                    "running",
                    1.0,
                    "skipped: prebuilt zero-KDK open-source XNU and Beringia kexts present",
                ));
                return Ok(None);
            }
            run(vec![cli.clone(), "toolchain".into(), "setup".into()], emit)?;
            Ok(None)
        }
        "xnu.build" => {
            let from_src = std::env::var("BERINGIA_FROM_SOURCE").as_deref() == Ok("1");
            if !from_src && has_prebuilt_xnu(p) {
                emit(Event::new(
                    step,
                    "running",
                    1.0,
                    "using prebuilt zero-KDK pure open-source XNU (0 Apple KDK bytes)",
                ));
                return Ok(Some(p.build.join("xnu")));
            }
            for sc in ["prepare", "fakeroot", "build"] {
                run(vec![cli.clone(), "xnu".into(), sc.into()], emit)?;
            }
            Ok(Some(p.build.join("xnu")))
        }
        "kc.link" => {
            let from_src = std::env::var("BERINGIA_FROM_SOURCE").as_deref() == Ok("1");
            let mut cmd = vec![cli.clone(), "kc".into(), "full".into()];
            if !from_src && has_prebuilt_kexts(p) {
                cmd.push("--no-kexts".into());
            }
            run(cmd, emit)?;
            Ok(Some(p.build.join("kc")))
        }
        "update.unpack" => {
            let src = inputs.update_file.as_deref();
            if ota.join("AssetData/payloadv2/payload.000").is_file() && src.is_none() {
                return Ok(Some(ota));
            }
            let Some(src) = src else {
                return Err(format!(
                    "no {}: give Apple's full update package ({}) with --update-file",
                    ota.display(),
                    p.macos_build
                ));
            };
            super::update::unpack(Path::new(src), &ota, &mut |_, _, v, msg| {
                emit(Event::new(step, "running", v, msg))
            })?;
            Ok(Some(ota))
        }
        "cryptexes" => {
            if !p.assets.join("cryptex1/os.dmg").is_file() {
                run(
                    as_root(vec![cli.clone(), "image".into(), "cryptexes".into(), s(&p.assets)]),
                    emit,
                )?;
            }
            Ok(Some(p.assets.join("cryptex1")))
        }
        "image.build" => {
            let out = p.assets.join("system.container.img");
            let clear = r#"if [ -e "$1" ]; then chattr -i "$1"; rm -f "$1"; fi"#;
            run(
                as_root(vec!["bash".into(), "-c".into(), clear.into(), "_".into(), s(&out)]),
                emit,
            )?;
            run(
                as_root(vec![
                    cli.clone(),
                    "image".into(),
                    "build".into(),
                    s(&ota.join("AssetData/payloadv2")),
                    s(&p.assets.join("cryptex1")),
                    s(&out),
                ]),
                emit,
            )?;
            // v1.2.0: Seal the freshly built System volume into a genuine Apple `Sealed: Yes` SSV with a `Recovery`
            // volume so new installs support macOS built-in Software Update out of the box.
            if super::reseal::find_or_extract_ramdisk(&p.assets, &p.work).is_ok() {
                emit(Event::new(
                    step,
                    "running",
                    0.75,
                    "sealing fresh System volume (Sealed: Yes) and adding Recovery volume",
                ));
                run(
                    as_root(vec![
                        cli.clone(),
                        "image".into(),
                        "reseal".into(),
                        "--disk".into(),
                        s(&out),
                        "--assets".into(),
                        s(&p.assets),
                        "--no-backup".into(),
                    ]),
                    emit,
                )?;
                let lock = r#"chattr +i "$1" 2>/dev/null || true"#;
                let _ = run(
                    as_root(vec!["bash".into(), "-c".into(), lock.into(), "_".into(), s(&out)]),
                    emit,
                );
            }
            Ok(Some(out))
        }
        "image.prepare" => {
            let [clear, prepare] = prepare_commands(&cli, &p.assets);
            run(as_root(clear), emit)?;
            run(as_root(prepare), emit)?;
            Ok(Some(p.assets.join(beringia_core::rules::OWN_IMAGE)))
        }
        "image.warm" => {
            let [clear, warm] = warm_commands(&cli, &p.assets);
            run(as_root(clear), emit)?;
            run(as_root(warm), emit)?;
            Ok(Some(p.assets.join("system.warm.img")))
        }
        _ => Err(format!("unknown setup step: {step}")),
    }
}

fn stamp_path(dir: &Path, step: &str) -> PathBuf {
    dir.join(format!("{step}.stamp.json"))
}

fn up_to_date(dir: &Path, step: &str, input: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(stamp_path(dir, step)) else {
        return false;
    };
    let Ok(stamp) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    if stamp.get("input_hash").and_then(Value::as_str) != Some(input) {
        return false;
    }
    let out = stamp.get("output_path").and_then(Value::as_str).unwrap_or("");
    if !out.is_empty() {
        let out = Path::new(out);
        if !out.exists() || Some(hash_path(Some(out)).as_str()) != stamp.get("output_hash").and_then(Value::as_str) {
            return false;
        }
    }
    true
}

fn write_stamp(dir: &Path, step: &str, input: &str, out: Option<&Path>) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (op, oh) = match out {
        Some(o) => (o.display().to_string(), hash_path(Some(o))),
        None => (String::new(), String::new()),
    };
    let text = format!(
        "{{\n  \"step\": {},\n  \"input_hash\": {},\n  \"output_path\": {},\n  \"output_hash\": {}\n}}",
        json!(step),
        json!(input),
        json!(op),
        json!(oh)
    );
    std::fs::write(stamp_path(dir, step), text).map_err(|e| e.to_string())
}

pub type Executor<'a> = &'a mut dyn FnMut(&str, Emit) -> Result<Option<PathBuf>, String>;

/// The steps (all, or only one), each skipped when its inputs and output did not change. 0: done; 1: a step failed;
/// 2: no such step.
pub fn run_setup(p: &Paths, inputs: &Inputs, only: Option<&str>, dir: &Path, exec: Executor, emit: Emit) -> i32 {
    let selected: Vec<&str> = match only {
        Some(o) if !known(o) => {
            emit(Event::new(
                o,
                "failed",
                0.0,
                format!(
                    "unknown step '{o}'; valid: {}, image.warm",
                    steps(Account::Own).join(", ")
                ),
            ));
            return 2;
        }
        Some(o) => vec![o],
        None => steps(p.account).to_vec(),
    };
    for step in selected {
        let input = input_hash(step, p, inputs);
        if up_to_date(dir, step, &input) {
            emit(Event::new(step, "skipped", 1.0, "inputs and output unchanged"));
            continue;
        }
        emit(Event::new(step, "running", 0.0, format!("starting {step}")));
        match exec(step, &mut *emit) {
            Ok(out) => {
                if let Err(e) = write_stamp(dir, step, &input, out.as_deref()) {
                    emit(Event::new(step, "failed", 0.0, e));
                    return 1;
                }
                emit(Event::new(step, "done", 1.0, format!("{step} complete")));
            }
            Err(e) => {
                emit(Event::new(step, "failed", 0.0, e));
                return 1;
            }
        }
    }
    0
}

pub struct Args {
    pub json: bool,
    pub only: Option<String>,
    pub kdk_file: Option<String>,
    pub update_file: Option<String>,
    pub disk_dir: Option<String>,
    pub disk_size_gib: u64,
    pub disk_fixed: bool,
    pub no_disk: bool,
}

fn ensure_vhdx_step(p: &Paths, a: &Args, emit: Emit) -> Result<(), String> {
    let cfg = p.config.clone().unwrap_or_else(beringia_core::env::config_path);
    let existing = super::user_disk::configured_vhdx(&cfg);
    if !existing.is_empty() {
        emit(Event::new(
            "disk.vhdx",
            "skipped",
            1.0,
            format!("system disk already configured at {existing}"),
        ));
        return Ok(());
    }
    emit(Event::new(
        "disk.vhdx",
        "running",
        0.1,
        format!(
            "creating Windows .vhdx system disk ({} GiB {})",
            a.disk_size_gib,
            if a.disk_fixed { "fixed" } else { "dynamic sparse" }
        ),
    ));
    let cli = std::env::current_exe()
        .map(|e| e.display().to_string())
        .unwrap_or_else(|_| "beringia".into());
    let mut cmd = vec![
        cli,
        "disk".into(),
        "create".into(),
        "--size".into(),
        a.disk_size_gib.to_string(),
        "--json".into(),
    ];
    if let Some(dir) = a.disk_dir.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.push("--dir".into());
        cmd.push(dir.to_string());
    }
    if a.disk_fixed {
        cmd.push("--fixed".into());
    }
    let argv = if super::euid() == 0 {
        cmd
    } else {
        let mut s = sudo_argv("BERINGIA_CONFIG,BERINGIA_ASSETS,BERINGIA_WIN_CLI,PATH");
        s.extend(cmd);
        s
    };
    let mut last_msg = String::new();
    run_lines(&argv, &[], |line| {
        if !line.trim().is_empty() {
            last_msg = line.to_string();
            emit(Event::new("disk.vhdx", "running", 0.7, line));
        }
    })?;
    emit(Event::new(
        "disk.vhdx",
        "done",
        1.0,
        if last_msg.is_empty() {
            "disk.vhdx complete".into()
        } else {
            last_msg
        },
    ));
    Ok(())
}

pub fn cmd_setup(env: &beringia_core::Env, a: &Args) -> i32 {
    let p = Paths::from_env(env);
    let dir = match std::env::var("BERINGIA_SETUP_STATE_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => p.work.join("setup-stamps"),
    };
    // the downloads given once are kept for the next run (a stopped setup goes on without them again)
    let kept = dir.join("inputs.json");
    let mut saved: serde_json::Map<String, Value> = std::fs::read_to_string(&kept)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    for (k, v) in [("kdk_file", &a.kdk_file), ("update_file", &a.update_file)] {
        if let Some(v) = v {
            saved.insert(k.into(), json!(super::absolute(v)));
        }
    }
    if !saved.is_empty() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&kept, serde_json::to_string_pretty(&saved).unwrap_or_default());
    }
    let get = |k: &str| saved.get(k).and_then(Value::as_str).map(String::from);
    let inputs = Inputs {
        kdk_file: get("kdk_file"),
        update_file: get("update_file"),
    };
    let as_json = a.json;
    let mut emit = |ev: Event| {
        if as_json {
            println!("{}", ev.json());
        } else {
            let pct = (ev.progress * 100.0).round() as i64;
            println!(
                "[{:<7}] {} ({pct:>3}%): {}",
                ev.state.to_uppercase(),
                ev.step,
                ev.message
            );
        }
    };
    if a.only.as_deref() == Some("disk.vhdx") {
        return match ensure_vhdx_step(&p, a, &mut emit) {
            Ok(()) => 0,
            Err(e) => {
                emit(Event::new("disk.vhdx", "failed", 0.0, e));
                1
            }
        };
    }
    let mut exec = |step: &str, emit: Emit| execute_step(step, &p, &inputs, emit);
    let rc = run_setup(&p, &inputs, a.only.as_deref(), &dir, &mut exec, &mut emit);
    if rc == 0 && a.only.is_none() && !a.no_disk && p.account == Account::Own {
        if let Err(e) = ensure_vhdx_step(&p, a, &mut emit) {
            emit(Event::new("disk.vhdx", "failed", 0.0, e));
            return 1;
        }
    }
    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        root: PathBuf,
        p: Paths,
    }

    impl T {
        fn new(tag: &str) -> T {
            let root = std::env::temp_dir().join(format!("beringia-setup-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("assets/ota/AssetData/payloadv2")).unwrap();
            std::fs::create_dir_all(root.join("kdk/System/Library/Extensions")).unwrap();
            std::fs::write(
                root.join("kdk/Info.plist"),
                "<plist><dict><key>CFBundleVersion</key><string>25F80</string></dict></plist>",
            )
            .unwrap();
            std::fs::write(root.join("osk.key"), "B".repeat(64) + "\n").unwrap();
            let p = Paths {
                repo: root.join("repo"),
                work: root.join("work"),
                assets: root.join("assets"),
                kdk: root.join("kdk"),
                osk: Some(root.join("osk.key")),
                config: None,
                build: root.join("build"),
                macos_build: "25F80".into(),
                account: Account::Ready,
            };
            T { root, p }
        }
    }

    impl Drop for T {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn kernel_artifacts_check_prefers_repo_or_work_kernel() {
        let t = T::new("kernel-artifacts");
        let kver = "6.6.87.2-microsoft-standard-WSL2";
        assert!(!has_kernel_artifacts(&t.p.repo, &t.p.work, kver));
        // Built locally in work/kernel/<kver>
        let wk = t.p.work.join("kernel").join(kver);
        std::fs::create_dir_all(wk.join("build")).unwrap();
        std::fs::write(wk.join("build/Module.symvers"), "").unwrap();
        assert!(!has_kernel_artifacts(&t.p.repo, &t.p.work, kver), "missing apfs.ko");
        std::fs::write(wk.join("apfs.ko"), "").unwrap();
        assert!(has_kernel_artifacts(&t.p.repo, &t.p.work, kver));
        // Or bundled in repo/kernel/<kver>
        std::fs::remove_dir_all(&wk).unwrap();
        let rk = t.p.repo.join("kernel").join(kver);
        std::fs::create_dir_all(rk.join("build")).unwrap();
        std::fs::write(rk.join("build/Module.symvers"), "").unwrap();
        std::fs::write(rk.join("apfs.ko"), "").unwrap();
        assert!(has_kernel_artifacts(&t.p.repo, &t.p.work, kver));
    }

    #[test]
    fn image_prepare_clears_its_own_leftovers_and_seals_the_own_image() {
        let [clear, prepare] = prepare_commands("/opt/b/beringia", Path::new("/a"));
        assert_eq!(clear.last().map(String::as_str), Some("/a/system.own.img"));
        assert!(
            clear[2].contains(r#"rm -f "$1" "$1.tmp" "$1.provenance" "$1.sha256""#),
            "{}",
            clear[2]
        );
        assert_eq!(
            prepare,
            [
                "/opt/b/beringia",
                "image",
                "prepare",
                "/a/system.container.img",
                "/a/system.own.img"
            ]
        );
        // the warm image is another file: preparing does not touch it
        assert!(!clear.iter().chain(&prepare).any(|a| a.contains("system.warm.img")));
    }

    #[test]
    fn image_prepare_is_due_again_when_the_container_changes() {
        let t = T::new("prepare-hash");
        let before = input_hash("image.prepare", &t.p, &Inputs::default());
        std::fs::write(t.p.assets.join("system.container.img"), "new").unwrap();
        assert_ne!(input_hash("image.prepare", &t.p, &Inputs::default()), before);
    }

    #[test]
    fn a_new_install_sets_itself_up() {
        assert_eq!(account("", false), Account::Own);
        let s = steps(Account::Own);
        assert_eq!(s[9], "image.prepare");
        assert!(!s.contains(&"image.warm"));
    }

    #[test]
    fn an_install_with_a_warm_image_stays_ready() {
        assert_eq!(account("", true), Account::Ready);
        assert_eq!(
            steps(Account::Ready),
            [
                "runtime.link",
                "kdk.import",
                "key.check",
                "toolchain",
                "xnu.build",
                "kc.link",
                "update.unpack",
                "cryptexes",
                "image.build",
                "image.warm"
            ]
        );
    }

    #[test]
    fn the_modes_differ_only_in_the_last_step() {
        assert_eq!(steps(Account::Own)[..9], steps(Account::Ready)[..9]);
    }

    /// An install from before the choice is `ready` only while its warmed image is there, and the warm-up's first
    /// act is to remove that image: the mode found is written down, so a warm-up that fails does not turn the
    /// install into one whose user sets macOS up.
    #[test]
    fn the_mode_found_is_kept_in_the_configuration() {
        let t = T::new("keep-account");
        let cfg = t.root.join("config.toml");
        assert_eq!(keep_account(&cfg, "ready", 8), Ok(true));
        let c = beringia_core::config::load(&cfg, 8).unwrap();
        assert_eq!(c.get("setup.account").unwrap().to_string(), "ready");
        // what is written already stays, whatever is found now
        assert_eq!(keep_account(&cfg, "own", 8), Ok(false));
        assert!(std::fs::read_to_string(&cfg).unwrap().contains("account = \"ready\""));
    }

    #[test]
    fn the_account_option_is_written_and_a_wrong_one_refused() {
        let t = T::new("account");
        let cfg = t.root.join("config.toml");
        record_account(&cfg, "own", 8).unwrap();
        let c = beringia_core::config::load(&cfg, 8).unwrap();
        assert_eq!(c.get("setup.account").unwrap().to_string(), "own");
        assert_eq!(
            record_account(&cfg, "mine", 8),
            Err("--account: expected own or ready, got 'mine'".to_string())
        );
        record_account(&cfg, "ready", 8).unwrap();
        assert!(std::fs::read_to_string(&cfg).unwrap().contains("account = \"ready\""));
    }

    #[test]
    fn a_mode_runs_its_own_image_step_and_only_takes_the_others() {
        let mut t = T::new("mode-steps");
        t.p.account = Account::Own;
        let dir = t.root.join("stamps");
        let ran = std::cell::RefCell::new(Vec::new());
        let mut exec = |step: &str, _: Emit| {
            ran.borrow_mut().push(step.to_string());
            Ok(None)
        };
        let mut emit = |_: Event| {};
        assert_eq!(run_setup(&t.p, &Inputs::default(), None, &dir, &mut exec, &mut emit), 0);
        assert_eq!(ran.borrow().last().map(String::as_str), Some("image.prepare"));
        assert!(!ran.borrow().iter().any(|s| s == "image.warm"));
        ran.borrow_mut().clear();
        assert_eq!(
            run_setup(&t.p, &Inputs::default(), Some("image.warm"), &dir, &mut exec, &mut emit),
            0
        );
        assert_eq!(*ran.borrow(), ["image.warm"]);
        assert_eq!(
            run_setup(&t.p, &Inputs::default(), Some("image.cook"), &dir, &mut exec, &mut emit),
            2
        );
    }

    #[test]
    fn a_stopped_setup_goes_on_and_a_changed_input_runs_its_step_again() {
        let t = T::new("resume");
        let dir = t.root.join("state");
        let inputs = Inputs::default();
        let calls = std::cell::RefCell::new(Vec::<String>::new());
        let fake = |step: &str| -> Result<Option<PathBuf>, String> {
            calls.borrow_mut().push(step.into());
            let out = t.root.join(format!("out-{step}.bin"));
            std::fs::write(&out, format!("done-{step}-{}", calls.borrow().len())).unwrap();
            Ok(Some(out))
        };
        let mut ev1 = Vec::new();
        let rc = run_setup(
            &t.p,
            &inputs,
            None,
            &dir,
            &mut |s, _| {
                if s == "xnu.build" {
                    Err("interrupted mid-build".into())
                } else {
                    fake(s)
                }
            },
            &mut |e| ev1.push(e),
        );
        assert_ne!(rc, 0);
        assert_eq!(
            *calls.borrow(),
            ["runtime.link", "kdk.import", "key.check", "toolchain"]
        );
        let last = ev1.last().unwrap();
        assert_eq!((last.step.as_str(), last.state), ("xnu.build", "failed"));

        calls.borrow_mut().clear();
        let mut ev2 = Vec::new();
        assert_eq!(
            run_setup(&t.p, &inputs, None, &dir, &mut |s, _| fake(s), &mut |e| ev2.push(e)),
            0
        );
        assert_eq!(
            *calls.borrow(),
            [
                "xnu.build",
                "kc.link",
                "update.unpack",
                "cryptexes",
                "image.build",
                "image.warm"
            ]
        );
        let skipped: Vec<&str> = ev2
            .iter()
            .filter(|e| e.state == "skipped")
            .map(|e| e.step.as_str())
            .collect();
        assert_eq!(skipped, ["runtime.link", "kdk.import", "key.check", "toolchain"]);

        std::fs::write(t.root.join("osk.key"), "C".repeat(64) + "\n").unwrap();
        calls.borrow_mut().clear();
        assert_eq!(
            run_setup(&t.p, &inputs, None, &dir, &mut |s, _| fake(s), &mut |_| {}),
            0
        );
        assert!(calls.borrow().iter().any(|s| s == "key.check"));
        assert!(!calls.borrow().iter().any(|s| s == "toolchain"));
    }

    #[test]
    fn a_wrong_kdk_and_a_bad_key_fail_with_their_reason_and_never_show_the_key() {
        let t = T::new("bad");
        let dir = t.root.join("state");
        let inputs = Inputs::default();
        std::fs::write(
            t.p.kdk.join("Info.plist"),
            "<plist><dict><key>CFBundleVersion</key><string>24Z000</string></dict></plist>",
        )
        .unwrap();
        let mut ev = Vec::new();
        let rc = run_setup(
            &t.p,
            &inputs,
            Some("kdk.import"),
            &dir,
            &mut |s, e| execute_step(s, &t.p, &inputs, e),
            &mut |e| ev.push(e),
        );
        assert_ne!(rc, 0);
        let last = ev.last().unwrap();
        assert!(
            last.state == "failed" && last.step == "kdk.import" && last.message.contains("25F80"),
            "{last:?}"
        );

        let bad = "BAD_SECRET_VALUE_SHOULD_NEVER_LEAK";
        std::fs::write(t.root.join("osk.key"), format!("{bad}\n")).unwrap();
        let mut ev = Vec::new();
        let rc = run_setup(
            &t.p,
            &inputs,
            Some("key.check"),
            &dir,
            &mut |s, e| execute_step(s, &t.p, &inputs, e),
            &mut |e| ev.push(e),
        );
        assert_ne!(rc, 0);
        assert_eq!(ev.last().unwrap().state, "failed");
        assert!(!ev.iter().any(|e| e.json().contains(bad)));

        std::fs::write(t.root.join("osk.key"), "B".repeat(64) + "\n").unwrap();
        let mut ev = Vec::new();
        assert_eq!(
            run_setup(
                &t.p,
                &inputs,
                Some("key.check"),
                &dir,
                &mut |s, e| execute_step(s, &t.p, &inputs, e),
                &mut |e| ev.push(e)
            ),
            0
        );
        let last = ev.last().unwrap();
        assert_eq!(
            last.json(),
            r#"{"step": "key.check", "state": "done", "progress": 1.0, "message": "key.check complete"}"#
        );
        assert!(!ev.iter().any(|e| e.json().contains(&"B".repeat(64))));
        assert_eq!(
            run_setup(&t.p, &inputs, Some("nope"), &dir, &mut |_, _| Ok(None), &mut |_| {}),
            2
        );
    }

    fn prebuilt(t: &T) -> (PathBuf, PathBuf, PathBuf) {
        let (pre, work, build) = (t.root.join("prebuilt"), t.root.join("w"), t.root.join("b"));
        for f in [
            "work/gpu/dzn/install/lib/libvulkan_dzn.so",
            "work/gpu/dzn/remote-client/manifest.json",
            "build/windows/beringia-ui.exe",
            "build/tools/beringia/beringia-chand",
        ] {
            std::fs::create_dir_all(pre.join(f).parent().unwrap()).unwrap();
            std::fs::write(pre.join(f), "x").unwrap();
        }
        std::fs::write(
            pre.join("LINKS"),
            "build/tools/beringia/beringia-chand\nbuild/windows\nwork/gpu/dzn/install\nwork/gpu/dzn/remote-client\n",
        )
        .unwrap();
        (pre, work, build)
    }

    #[test]
    fn the_runtime_is_linked_where_the_scripts_look_and_the_users_files_stay() {
        let t = T::new("link");
        let (pre, work, build) = prebuilt(&t);
        std::fs::create_dir_all(build.join("windows")).unwrap();
        std::fs::write(build.join("windows/mine.txt"), "mine").unwrap();
        link_runtime(&pre, &work, &build).unwrap();
        assert!(build.join("tools/beringia/beringia-chand").is_symlink());
        assert!(work.join("gpu/dzn/remote-client/manifest.json").is_file());
        let icd: Value =
            serde_json::from_str(&std::fs::read_to_string(work.join("gpu/dzn/dzn_icd.json")).unwrap()).unwrap();
        assert_eq!(
            icd["ICD"]["library_path"],
            json!(pre
                .join("work/gpu/dzn/install/lib/libvulkan_dzn.so")
                .display()
                .to_string())
        );
        let out = link_runtime(&pre, &work, &build).unwrap();
        assert!(build.join("windows/mine.txt").is_file());
        assert!(out.contains(&format!("kept {}", build.join("windows").display())));
        assert!(out.contains(&format!("linked {}", work.join("gpu/dzn/install").display())));
        std::fs::write(pre.join("LINKS"), "work/../../etc\n").unwrap();
        assert!(link_runtime(&pre, &work, &build).is_err());
    }

    #[test]
    fn a_failed_warm_s_leftovers_go_before_warm_golden_runs() {
        let t = T::new("warm");
        for f in ["system.warm.img", "system.warm.img.tmp", "system.warm.img.provenance"] {
            std::fs::write(t.p.assets.join(f), "x").unwrap();
        }
        let [clear, warm] = warm_commands("/bin/beringia", &t.p.assets);
        assert_eq!(warm[..3], ["/bin/beringia", "image", "warm"]);
        assert!(std::process::Command::new(&clear[0])
            .args(&clear[1..])
            .status()
            .unwrap()
            .success());
        let left: Vec<_> = std::fs::read_dir(&t.p.assets)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["ota"]);
    }

    #[test]
    fn a_script_s_progress_lines() {
        assert_eq!(
            progress_of("BERINGIA_PROGRESS 0.5 building"),
            Some((0.5, "building".into()))
        );
        assert_eq!(
            progress_of("x BERINGIA_PROGRESS 2"),
            Some((1.0, "x BERINGIA_PROGRESS 2".into()))
        );
        assert_eq!(progress_of("BERINGIA_PROGRESS0.5"), None);
        assert_eq!(progress_of("plain"), None);
    }

    /// An edit inside a kext's directory, a patch or the kernel changes the step that builds from it (a setup after an
    /// update used to skip kc.link: "inputs and output unchanged", and boot the old kexts).
    #[test]
    fn the_sources_a_step_builds_from_change_its_hash() {
        let t = T::new("srchash");
        let kext = t.p.repo.join("native/macos/kexts/BeringiaFramebuffer");
        std::fs::create_dir_all(&kext).unwrap();
        std::fs::write(kext.join("a.cpp"), "one\n").unwrap();
        std::fs::create_dir_all(t.p.repo.join("patches/xnu/hosted")).unwrap();
        std::fs::write(t.p.repo.join("patches/xnu/hosted/0001.patch"), "p\n").unwrap();
        let kc = || input_hash("kc.link", &t.p, &Inputs::default());
        let xnu = || input_hash("xnu.build", &t.p, &Inputs::default());
        let (kc0, xnu0) = (kc(), xnu());
        std::fs::write(kext.join("a.cpp"), "two\n").unwrap();
        assert_ne!(kc(), kc0, "a kext's source");
        let kc1 = kc();
        let kernel =
            t.p.build
                .join("xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped");
        std::fs::create_dir_all(kernel.parent().unwrap()).unwrap();
        std::fs::write(&kernel, "k").unwrap();
        assert_ne!(kc(), kc1, "the kernel");
        assert_eq!(xnu(), xnu0, "kexts and the kernel are not xnu.build's");
        std::fs::write(t.p.repo.join("patches/xnu/hosted/0001.patch"), "q\n").unwrap();
        assert_ne!(xnu(), xnu0, "a patch");
        assert_eq!(hash_tree(&t.p.repo.join("nope")), "missing");
    }

    #[test]
    fn the_hashes_are_setup_py_s() {
        // sha256("key.check" + str(path) + sha256(bytes)) as setup.py computes it, for a fixed path and content
        let t = T::new("hash");
        let p = Paths {
            osk: Some(PathBuf::from("/nonexistent/key")),
            config: None,
            ..t.p.clone()
        };
        let mut h = Sha256::new();
        h.update(b"key.check");
        h.update(b"/nonexistent/key");
        h.update(b"missing");
        assert_eq!(input_hash("key.check", &p, &Inputs::default()), hex(&h.finalize()));
    }
    /// The key setup was given is the key later boots need: a configuration that does not name it gets it, and one
    /// that names a key keeps its own.
    #[test]
    fn setup_records_a_key_the_configuration_lacks() {
        let d = std::env::temp_dir().join(format!("beringia-setup-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (cfg, key) = (d.join("config.toml"), d.join("osk.key"));
        std::fs::write(&key, "B".repeat(64)).unwrap();
        assert_eq!(record_key(&cfg, &key, 8), Ok(true));
        let c = beringia_core::config::load(&cfg, 8).unwrap();
        assert_eq!(c.get("paths.osk_file").unwrap().to_string(), key.display().to_string());
        assert_eq!(record_key(&cfg, &key, 8), Ok(false));
        let other = d.join("other.key");
        assert_eq!(record_key(&cfg, &other, 8), Ok(false));
        let c = beringia_core::config::load(&cfg, 8).unwrap();
        assert_eq!(c.get("paths.osk_file").unwrap().to_string(), key.display().to_string());
        let _ = std::fs::remove_dir_all(&d);
    }
    /// An install whose key step is done but whose configuration names no key (set up before 2026-12-17 with the key
    /// in the environment) runs the step again, which records it; after that the step is up to date.
    #[test]
    fn the_key_step_is_due_while_the_key_is_unrecorded() {
        let d = std::env::temp_dir().join(format!("beringia-setup-keydue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let key = d.join("osk.key");
        std::fs::write(&key, "B".repeat(64)).unwrap();
        let mut p = Paths {
            repo: d.join("repo"),
            work: d.join("work"),
            assets: d.join("assets"),
            kdk: d.join("kdk"),
            osk: Some(key.clone()),
            config: None,
            build: d.join("build"),
            macos_build: "25F80".into(),
            account: Account::Ready,
        };
        let unconfigured = input_hash("key.check", &p, &Inputs::default());
        p.config = Some(d.join("config.toml"));
        let due = input_hash("key.check", &p, &Inputs::default());
        assert_ne!(due, unconfigured);
        assert_eq!(record_key(&d.join("config.toml"), &key, 8), Ok(true));
        assert_eq!(input_hash("key.check", &p, &Inputs::default()), unconfigured);
        let _ = std::fs::remove_dir_all(&d);
    }
}
