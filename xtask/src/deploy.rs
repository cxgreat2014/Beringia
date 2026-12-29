// SPDX-License-Identifier: GPL-2.0-only
//! Single-source local build, deploy, and SHA-256 verification (`cargo xtask deploy-local`).
//!
//! Eliminates "stale binary ghost regressions" by atomically syncing Windows, WSL CLI, and macOS guest binaries to all
//! four runtime locations and recording their exact SHA-256 hashes alongside `git HEAD` in `build-manifest.json`.
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const USAGE: &str = "\
usage: cargo xtask deploy-local [OPTIONS]
  Build (optional), atomically sync all runtime binaries, and write/verify build-manifest.json.

Options:
  --distro NAME        Target WSL runtime distro (default: Beringia)
  --win-repo PATH      Windows repo checkout for beringia-ui.exe (default: /mnt/d/ws/Beringia)
  --install-dir PATH   Windows install dir in WSL path form (default: /mnt/c/Program Files/Beringia)
  --skip-build         Skip cargo builds; only sync existing release binaries and verify hashes
  --verify-only        Verify all deployment targets match build-manifest.json without modifying files
  -h, --help           Show this help";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactEntry {
    pub sha256: String,
    pub size: u64,
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuildManifest {
    pub git_head: String,
    pub git_dirty: bool,
    pub generated_at_unix: u64,
    pub artifacts: BTreeMap<String, ArtifactEntry>,
}

pub fn sha256_file(path: &Path) -> Result<(String, u64), String> {
    let mut f = fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    let hex = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok((hex, total))
}

/// Copy `src` to `dst`, falling back to rename-swap (`dst -> dst.prev`) if `dst` is currently locked by a running
/// Windows process (e.g. `beringia-ui.exe --window`).
pub fn safe_swap_copy(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    if fs::copy(src, dst).is_ok() {
        return Ok(());
    }
    let prev = PathBuf::from(format!("{}.prev", dst.display()));
    let _ = fs::remove_file(&prev);
    if dst.exists() {
        fs::rename(dst, &prev).map_err(|e| format!("rename {} -> {}: {e}", dst.display(), prev.display()))?;
    }
    fs::copy(src, dst).map_err(|e| {
        let _ = fs::rename(&prev, dst);
        format!("copy {} -> {}: {e}", src.display(), dst.display())
    })?;
    Ok(())
}

pub fn manifest_path(root: &Path) -> PathBuf {
    root.join("target").join("build-manifest.json")
}

pub fn load_manifest(path: &Path) -> Result<BuildManifest, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn save_manifest(path: &Path, m: &BuildManifest) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(m).map_err(|e| format!("serialize manifest: {e}"))?;
    fs::write(path, json + "\n").map_err(|e| format!("write {}: {e}", path.display()))
}

pub fn git_head_and_dirty(root: &Path) -> (String, bool) {
    let head = Command::new("git")
        .args(["-c", "safe.directory=*", "rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let dirty = Command::new("git")
        .args([
            "-c",
            "safe.directory=*",
            "status",
            "--porcelain",
            "--untracked-files=no",
        ])
        .current_dir(root)
        .output()
        .ok()
        .is_some_and(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty());
    (head, dirty)
}

fn distro_run(distro: &str, script: &str) -> Result<String, String> {
    let cur = std::env::var("WSL_DISTRO_NAME").unwrap_or_default();
    let out = if cur == distro {
        Command::new("bash").args(["-c", script]).output()
    } else {
        Command::new("wsl.exe")
            .args(["-d", distro, "-e", "bash", "-c", script])
            .output()
    }
    .map_err(|e| format!("run in {distro}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        return Err(format!(
            "distro {distro} command failed ({:?}):\n{stdout}{stderr}",
            out.status.code()
        ));
    }
    Ok(stdout)
}

pub fn distro_sha256(distro: &str, path: &str) -> Result<(String, u64), String> {
    let out = distro_run(distro, &format!("sha256sum -- '{path}' && stat -c '%s' -- '{path}'"))?;
    let mut lines = out.lines();
    let hash = lines
        .next()
        .and_then(|l| l.split_whitespace().next())
        .ok_or_else(|| format!("unexpected sha256sum output for {path}: {out}"))?
        .to_string();
    let size = lines
        .next()
        .and_then(|l| l.trim().parse::<u64>().ok())
        .ok_or_else(|| format!("unexpected stat output for {path}: {out}"))?;
    Ok((hash, size))
}

pub fn verify_manifest(root: &Path, distro: &str) -> Result<BuildManifest, String> {
    let mpath = manifest_path(root);
    let m = load_manifest(&mpath)?;
    let (cur_head, _) = git_head_and_dirty(root);
    if m.git_head != cur_head {
        return Err(format!(
            "build-manifest.json git_head {} != current HEAD {} (re-run `cargo xtask deploy-local`)",
            m.git_head, cur_head
        ));
    }
    for (name, entry) in &m.artifacts {
        for tgt in &entry.targets {
            let (actual, _) = if let Some(wsl_path) = tgt.strip_prefix("wsl:") {
                distro_sha256(distro, wsl_path)?
            } else if let Some(host_path) = tgt.strip_prefix("path:") {
                sha256_file(Path::new(host_path))?
            } else {
                sha256_file(Path::new(tgt))?
            };
            if actual != entry.sha256 {
                return Err(format!(
                    "artifact mismatch for {name} at {tgt}: expected {}, got {actual}",
                    entry.sha256
                ));
            }
        }
    }
    let link = distro_run(distro, "readlink /usr/local/bin/beringia 2>/dev/null || true")?;
    if link.trim() != "/opt/beringia/target/release/beringia" {
        return Err(format!(
            "/usr/local/bin/beringia must be a symlink to /opt/beringia/target/release/beringia (got {:?})",
            link.trim()
        ));
    }
    Ok(m)
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut distro = "Beringia".to_string();
    let mut win_repo = PathBuf::from("/mnt/d/ws/Beringia");
    let mut install_dir = PathBuf::from("/mnt/c/Program Files/Beringia");
    let mut skip_build = false;
    let mut verify_only = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            "--distro" if i + 1 < args.len() => {
                distro = args[i + 1].clone();
                i += 2;
            }
            "--win-repo" if i + 1 < args.len() => {
                win_repo = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--install-dir" if i + 1 < args.len() => {
                install_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--skip-build" => {
                skip_build = true;
                i += 1;
            }
            "--verify-only" => {
                verify_only = true;
                i += 1;
            }
            other => {
                eprintln!("deploy-local: unknown option: {other}\n{USAGE}");
                return 2;
            }
        }
    }

    if verify_only {
        return match verify_manifest(root, &distro) {
            Ok(m) => {
                eprintln!(
                    "deploy-local: VERIFIED ({} artifacts match HEAD={})",
                    m.artifacts.len(),
                    &m.git_head[..m.git_head.len().min(8)]
                );
                0
            }
            Err(e) => {
                eprintln!("deploy-local: VERIFY FAILED: {e}");
                1
            }
        };
    }

    if !skip_build {
        eprintln!("==> deploy-local: building Linux CLI + macOS beringia-agent");
        let build_script = format!(
            "set -euo pipefail; export PATH=\"$HOME/.cargo/bin:$PATH\"; cd '{}'; \
             export CARGO_TARGET_DIR=\"${{CARGO_TARGET_DIR:-/tmp/beringia-linux-target}}\"; \
             cargo build --release -p beringia --bin beringia; \
             eval \"$(\"$CARGO_TARGET_DIR/release/beringia\" env --shell)\"; \
             export BERINGIA_SDK SDKROOT=\"$BERINGIA_SDK\" MACOSX_DEPLOYMENT_TARGET=26.0; \
             export CC_x86_64_apple_darwin='{}/gpu/cpu-metal/scripts/darwin-cc'; \
             export CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER='{}/gpu/cpu-metal/scripts/darwin-cc'; \
             cargo build --release --target x86_64-apple-darwin -p beringia-guest-agent --bin beringia-agent",
            root.display(),
            root.display(),
            root.display()
        );
        let st = Command::new("bash").args(["-c", &build_script]).status();
        if !st.is_ok_and(|s| s.success()) {
            eprintln!("deploy-local: Linux/macOS build failed");
            return 1;
        }
        eprintln!("==> deploy-local: building Windows release beringia-ui.exe + beringia.exe");
        let st = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "$env:CARGO_TARGET_DIR='C:\\Windows\\Temp\\beringia-win-target'; Set-Location D:\\ws\\Beringia; cargo build --release -p beringia-app --bin beringia-ui -p beringia --bin beringia",
            ])
            .status();
        if !st.is_ok_and(|s| s.success()) {
            eprintln!("deploy-local: Windows beringia-ui.exe / beringia.exe build failed");
            return 1;
        }
    }

    let mut artifacts = BTreeMap::new();

    // 1. Windows beringia-ui.exe -> C:\Program Files\Beringia + WSL prebuilt/work + manifest.json
    let ui_candidates: Vec<PathBuf> = [
        PathBuf::from("/mnt/c/Windows/Temp/beringia-win-target/release/beringia-ui.exe"),
        win_repo.join("target/release/beringia-ui.exe"),
    ]
    .into_iter()
    .filter(|p| p.is_file())
    .collect();
    let ui_src = match ui_candidates
        .into_iter()
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
    {
        Some(p) => p,
        None => {
            eprintln!(
                "deploy-local: beringia-ui.exe not found in C:\\Windows\\Temp\\beringia-win-target or repo target"
            );
            return 1;
        }
    };
    let (ui_hash, ui_size) = match sha256_file(&ui_src) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("deploy-local: {e}");
            return 1;
        }
    };
    let ui_dst = install_dir.join("beringia-ui.exe");
    if let Err(e) = safe_swap_copy(&ui_src, &ui_dst) {
        eprintln!("deploy-local: {e}");
        return 1;
    }
    let mut ui_recorded = vec![format!("path:{}", ui_dst.display())];
    for t in [
        "/opt/beringia/prebuilt/build/windows/beringia-ui.exe",
        "/home/beringia/beringia-work/build/windows/beringia-ui.exe",
    ] {
        let cmd = format!(
            "if [ -d \"$(dirname '{t}')\" ]; then sudo cp '{}' '{t}.new' && sudo chown 1000:1000 '{t}.new' && sudo chmod 755 '{t}.new' && sudo mv '{t}.new' '{t}'; echo OK; fi",
            ui_src.display()
        );
        match distro_run(&distro, &cmd) {
            Ok(out) if out.contains("OK") => ui_recorded.push(format!("wsl:{t}")),
            Ok(_) => {}
            Err(e) => {
                eprintln!("deploy-local: sync {t} failed: {e}");
                return 1;
            }
        }
    }
    // Keep /opt/beringia/prebuilt/build/windows/manifest.json in sync with beringia-ui.exe.
    let mf_sync = format!(
        "for MF in /opt/beringia/prebuilt/build/windows/manifest.json /home/beringia/beringia-work/build/windows/manifest.json; do \
         if [ -f \"$MF\" ]; then sudo python3 -c \"import json; p='$MF'; d=json.load(open(p)); \
         [e.update({{'sha256':'{ui_hash}','size':{ui_size}}}) for e in d.get('outputs',[]) if e.get('path')=='beringia-ui.exe']; \
         open(p,'w').write(json.dumps(d,indent=2)+'\\n')\" && sudo chown 1000:1000 \"$MF\" && sudo chmod 644 \"$MF\"; fi; done"
    );
    if let Err(e) = distro_run(&distro, &mf_sync) {
        eprintln!("deploy-local: sync windows manifest.json failed: {e}");
        return 1;
    }
    artifacts.insert(
        "beringia-ui.exe".into(),
        ArtifactEntry {
            sha256: ui_hash,
            size: ui_size,
            targets: ui_recorded,
        },
    );

    // 1b. Windows beringia.exe -> C:\Program Files\Beringia + WSL prebuilt/work + manifest.json
    let win_cli_candidates: Vec<PathBuf> = [
        PathBuf::from("/mnt/c/Windows/Temp/beringia-win-target/release/beringia.exe"),
        win_repo.join("target/release/beringia.exe"),
    ]
    .into_iter()
    .filter(|p| p.is_file())
    .collect();
    if let Some(wcli_src) = win_cli_candidates
        .into_iter()
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
    {
        let (wcli_hash, wcli_size) = match sha256_file(&wcli_src) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("deploy-local: {e}");
                return 1;
            }
        };
        let wcli_dst = install_dir.join("beringia.exe");
        if let Err(e) = safe_swap_copy(&wcli_src, &wcli_dst) {
            eprintln!("deploy-local: {e}");
            return 1;
        }
        let mut wcli_recorded = vec![format!("path:{}", wcli_dst.display())];
        for t in [
            "/opt/beringia/prebuilt/build/windows/beringia.exe",
            "/home/beringia/beringia-work/build/windows/beringia.exe",
        ] {
            let cmd = format!(
                "if [ -d \"$(dirname '{t}')\" ]; then sudo cp '{}' '{t}.new' && sudo chown 1000:1000 '{t}.new' && sudo chmod 755 '{t}.new' && sudo mv '{t}.new' '{t}'; echo OK; fi",
                wcli_src.display()
            );
            match distro_run(&distro, &cmd) {
                Ok(out) if out.contains("OK") => wcli_recorded.push(format!("wsl:{t}")),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("deploy-local: sync {t} failed: {e}");
                    return 1;
                }
            }
        }
        let wcli_mf_sync = format!(
            "for MF in /opt/beringia/prebuilt/build/windows/manifest.json /home/beringia/beringia-work/build/windows/manifest.json; do \
             if [ -f \"$MF\" ]; then sudo python3 -c \"import json; p='$MF'; d=json.load(open(p)); \
             [e.update({{'sha256':'{wcli_hash}','size':{wcli_size}}}) for e in d.get('outputs',[]) if e.get('path')=='beringia.exe']; \
             open(p,'w').write(json.dumps(d,indent=2)+'\\n')\" && sudo chown 1000:1000 \"$MF\" && sudo chmod 644 \"$MF\"; fi; done"
        );
        if let Err(e) = distro_run(&distro, &wcli_mf_sync) {
            eprintln!("deploy-local: sync windows manifest.json for beringia.exe failed: {e}");
            return 1;
        }
        artifacts.insert(
            "beringia.exe".into(),
            ArtifactEntry {
                sha256: wcli_hash,
                size: wcli_size,
                targets: wcli_recorded,
            },
        );
    }

    // 2. Stage Linux CLI + macOS agent onto shared /mnt/c/Users/Public/beringia-stage so cross-distro copy works.
    let stage = PathBuf::from("/mnt/c/Users/Public/beringia-deploy-stage");
    let _ = fs::create_dir_all(&stage);

    let cli_candidates: Vec<PathBuf> = [
        std::env::var_os("CARGO_TARGET_DIR").map(|d| PathBuf::from(d).join("release/beringia")),
        Some(PathBuf::from("/tmp/beringia-linux-target/release/beringia")),
        Some(root.join("target/release/beringia")),
    ]
    .into_iter()
    .flatten()
    .filter(|p| p.is_file())
    .collect();
    let cli_src = match cli_candidates
        .into_iter()
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
    {
        Some(p) => p,
        None => {
            eprintln!("deploy-local: beringia CLI binary not found");
            return 1;
        }
    };
    let (cli_hash, cli_size) = match sha256_file(&cli_src) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("deploy-local: {e}");
            return 1;
        }
    };
    let cli_stage = stage.join("beringia");
    if let Err(e) = fs::copy(&cli_src, &cli_stage) {
        eprintln!("deploy-local: stage beringia failed: {e}");
        return 1;
    }
    let cli_target = "/opt/beringia/target/release/beringia";
    let cli_sync = format!(
        "set -euo pipefail; sudo cp '{}' '{cli_target}.new' && sudo chmod 755 '{cli_target}.new' && sudo mv '{cli_target}.new' '{cli_target}' && sudo ln -sfn '{cli_target}' /usr/local/bin/beringia",
        cli_stage.display()
    );
    if let Err(e) = distro_run(&distro, &cli_sync) {
        eprintln!("deploy-local: sync {cli_target} failed: {e}");
        return 1;
    }
    artifacts.insert(
        "beringia".into(),
        ArtifactEntry {
            sha256: cli_hash,
            size: cli_size,
            targets: vec![format!("wsl:{cli_target}")],
        },
    );

    let agent_candidates: Vec<PathBuf> = [
        beringia_core::Env::load(root)
            .ok()
            .and_then(|e| e.build().ok())
            .map(|b| b.join("agent/beringia-agent")),
        Some(root.join("target/x86_64-apple-darwin/release/beringia-agent")),
    ]
    .into_iter()
    .flatten()
    .filter(|p| p.is_file())
    .collect();
    let agent_src = match agent_candidates
        .into_iter()
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
    {
        Some(p) => p,
        None => {
            eprintln!("deploy-local: beringia-agent not found in build/agent or target/x86_64-apple-darwin/release");
            return 1;
        }
    };
    let (agent_hash, agent_size) = match sha256_file(&agent_src) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("deploy-local: {e}");
            return 1;
        }
    };
    let agent_stage = stage.join("beringia-agent");
    if let Err(e) = fs::copy(&agent_src, &agent_stage) {
        eprintln!("deploy-local: stage beringia-agent failed: {e}");
        return 1;
    }
    let mut agent_recorded = Vec::new();
    for t in [
        "/home/beringia/beringia-work/build/agent/beringia-agent",
        "/opt/beringia/prebuilt/build/agent/beringia-agent",
    ] {
        let cmd = format!(
            "if [ -d \"$(dirname '{t}')\" ]; then sudo cp '{}' '{t}.new' && sudo chmod 755 '{t}.new' && sudo mv '{t}.new' '{t}'; echo OK; fi",
            agent_stage.display()
        );
        match distro_run(&distro, &cmd) {
            Ok(out) if out.contains("OK") => agent_recorded.push(format!("wsl:{t}")),
            Ok(_) => {}
            Err(e) => {
                eprintln!("deploy-local: sync {t} failed: {e}");
                return 1;
            }
        }
    }
    // Keep /opt/beringia/prebuilt/build/agent/manifest.json in sync with beringia-agent.
    let agent_mf_sync = format!(
        "for MF in /opt/beringia/prebuilt/build/agent/manifest.json /home/beringia/beringia-work/build/agent/manifest.json; do \
         if [ -f \"$MF\" ]; then sudo python3 -c \"import json; p='$MF'; d=json.load(open(p)); \
         [e.update({{'sha256':'{agent_hash}','size':{agent_size}}}) for e in d.get('outputs',[]) if e.get('path')=='beringia-agent']; \
         open(p,'w').write(json.dumps(d,indent=2)+'\\n')\" && sudo chown 1000:1000 \"$MF\" && sudo chmod 644 \"$MF\"; fi; done"
    );
    if let Err(e) = distro_run(&distro, &agent_mf_sync) {
        eprintln!("deploy-local: sync agent manifest.json failed: {e}");
        return 1;
    }
    artifacts.insert(
        "beringia-agent".into(),
        ArtifactEntry {
            sha256: agent_hash,
            size: agent_size,
            targets: agent_recorded,
        },
    );

    // 2c. Sync Linux beringia-gpud (if freshly built in target dir) + update gpud/manifest.json.
    let gpud_candidates: Vec<PathBuf> = [
        std::env::var_os("CARGO_TARGET_DIR").map(|d| PathBuf::from(d).join("release/beringia-gpud")),
        Some(PathBuf::from("/tmp/beringia-linux-target/release/beringia-gpud")),
        Some(root.join("target/release/beringia-gpud")),
    ]
    .into_iter()
    .flatten()
    .filter(|p| p.is_file())
    .collect();
    if let Some(gpud_src) = gpud_candidates
        .into_iter()
        .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
    {
        let (gpud_hash, gpud_size) = match sha256_file(&gpud_src) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("deploy-local: {e}");
                return 1;
            }
        };
        let gpud_stage = stage.join("beringia-gpud");
        if let Err(e) = fs::copy(&gpud_src, &gpud_stage) {
            eprintln!("deploy-local: stage beringia-gpud failed: {e}");
            return 1;
        }
        let mut gpud_recorded = Vec::new();
        for t in [
            "/home/beringia/beringia-work/build/gpud/beringia-gpud",
            "/opt/beringia/prebuilt/build/gpud/beringia-gpud",
        ] {
            let cmd = format!(
                "if [ -d \"$(dirname '{t}')\" ]; then sudo cp '{}' '{t}.new' && sudo chown 1000:1000 '{t}.new' && sudo chmod 755 '{t}.new' && sudo mv '{t}.new' '{t}'; echo OK; fi",
                gpud_stage.display()
            );
            match distro_run(&distro, &cmd) {
                Ok(out) if out.contains("OK") => gpud_recorded.push(format!("wsl:{t}")),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("deploy-local: sync {t} failed: {e}");
                    return 1;
                }
            }
        }
        let gpud_mf_sync = format!(
            "for MF in /opt/beringia/prebuilt/build/gpud/manifest.json /home/beringia/beringia-work/build/gpud/manifest.json; do \
             if [ -f \"$MF\" ]; then sudo python3 -c \"import json; p='$MF'; d=json.load(open(p)); \
             [e.update({{'sha256':'{gpud_hash}','size':{gpud_size}}}) for e in d.get('outputs',[]) if e.get('path')=='beringia-gpud']; \
             open(p,'w').write(json.dumps(d,indent=2)+'\\n')\" && sudo chown 1000:1000 \"$MF\" && sudo chmod 644 \"$MF\"; fi; done"
        );
        if let Err(e) = distro_run(&distro, &gpud_mf_sync) {
            eprintln!("deploy-local: sync gpud manifest.json failed: {e}");
            return 1;
        }
        artifacts.insert(
            "beringia-gpud".into(),
            ArtifactEntry {
                sha256: gpud_hash,
                size: gpud_size,
                targets: gpud_recorded,
            },
        );
    }

    // 3. Record XnuCpuMetal.bundle hash so E2E verifies Metal plugin identity too.
    let xcm_path = "/home/beringia/beringia-work/gpu/dzn/remote-client/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal";
    if let Ok((xcm_hash, xcm_size)) = distro_sha256(&distro, xcm_path) {
        artifacts.insert(
            "XnuCpuMetal".into(),
            ArtifactEntry {
                sha256: xcm_hash,
                size: xcm_size,
                targets: vec![format!("wsl:{xcm_path}")],
            },
        );
    }

    let _ = fs::remove_dir_all(&stage);

    let (git_head, git_dirty) = git_head_and_dirty(root);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let manifest = BuildManifest {
        git_head,
        git_dirty,
        generated_at_unix: now,
        artifacts,
    };
    let mpath = manifest_path(root);
    if let Err(e) = save_manifest(&mpath, &manifest) {
        eprintln!("deploy-local: {e}");
        return 1;
    }

    if let Err(e) = verify_manifest(root, &distro) {
        eprintln!("deploy-local: post-deploy verification FAILED: {e}");
        return 1;
    }

    eprintln!(
        "deploy-local: ALL SYNCED & VERIFIED ({} artifacts, HEAD={})",
        manifest.artifacts.len(),
        &manifest.git_head[..manifest.git_head.len().min(8)]
    );
    for (name, e) in &manifest.artifacts {
        eprintln!(
            "  {name:<16} sha256={} ({} bytes) -> {} target(s)",
            &e.sha256[..16],
            e.size,
            e.targets.len()
        );
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_round_trip_and_sha256_verify() {
        let dir = std::env::temp_dir().join(format!("xtask-deploy-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sample.bin");
        let dst = dir.join("installed.bin");
        fs::write(&src, b"beringia-deploy-payload-v1").unwrap();
        safe_swap_copy(&src, &dst).unwrap();
        let (h1, s1) = sha256_file(&src).unwrap();
        let (h2, s2) = sha256_file(&dst).unwrap();
        assert_eq!((h1.clone(), s1), (h2, s2));

        let mut artifacts = BTreeMap::new();
        artifacts.insert(
            "sample.bin".into(),
            ArtifactEntry {
                sha256: h1,
                size: s1,
                targets: vec![format!("path:{}", dst.display())],
            },
        );
        let m = BuildManifest {
            git_head: "0123456789abcdef0123456789abcdef01234567".into(),
            git_dirty: false,
            generated_at_unix: 123456,
            artifacts,
        };
        let mp = dir.join("build-manifest.json");
        save_manifest(&mp, &m).unwrap();
        assert_eq!(load_manifest(&mp).unwrap(), m);
        let _ = fs::remove_dir_all(&dir);
    }
}
