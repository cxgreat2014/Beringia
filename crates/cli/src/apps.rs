// SPDX-License-Identifier: GPL-2.0-only
//! App-level macOS subsystem commands (`v0.5.0`):
//! - `beringia apps list [--json]` — discover installed `.app` bundles inside macOS (zero Python)
//! - `beringia apps icon <GUEST_ICNS> <OUT_ICO>` — convert a guest `.icns` directly to Windows `.ico`
//! - `beringia launch <APP_OR_BUNDLE_ID>` — open a macOS app from Windows or WSL
//! - `beringia install-app <PATH>` — zero-copy install `.dmg`, `.pkg`, or `.app` via BeringiaFS `/Volumes/<Drive>`

use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

const AGENT_BIN: &str = "/Library/Application Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestApp {
    pub name: String,
    pub bundle_id: String,
    #[serde(default)]
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub icon_path: String,
}

/// Map a Windows path (`C:\Users\me\App.dmg`) or WSL drvfs path (`/mnt/c/Users/me/App.dmg`) to its zero-copy
/// BeringiaFS mount path inside macOS (`/Volumes/C/Users/me/App.dmg`). Guest-native paths (starting with `/`
/// outside `/mnt/<letter>/`) are returned unchanged.
pub fn host_path_to_guest_volume(path: &str) -> Result<String, String> {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("empty installer path".into());
    }
    let b = trimmed.as_bytes();
    // Windows drive path: C:\... or C:/...
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
        let drive = (b[0] as char).to_ascii_uppercase();
        let rest = trimmed[3..].replace('\\', "/");
        return Ok(format!("/Volumes/{drive}/{rest}"));
    }
    // WSL drvfs path: /mnt/c/...
    if let Some(after) = trimmed.strip_prefix("/mnt/") {
        let ab = after.as_bytes();
        if ab.len() >= 2 && ab[0].is_ascii_alphabetic() && ab[1] == b'/' {
            let drive = (ab[0] as char).to_ascii_uppercase();
            return Ok(format!("/Volumes/{drive}/{}", &after[2..]));
        }
    }
    if trimmed.starts_with('/') {
        return Ok(trimmed.to_string());
    }
    Err(format!(
        "path {trimmed:?} must be on a Windows drive (C:\\... or /mnt/c/...) or an absolute macOS path"
    ))
}

fn self_exe() -> String {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "beringia".into())
}

fn exec_guest(instance: Option<u32>, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(self_exe());
    if let Some(i) = instance {
        cmd.args(["-i", &i.to_string()]);
    }
    cmd.args(["exec", "-n", "--"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = cmd.output().map_err(|e| format!("beringia exec: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("guest command exited {}", out.status.code().unwrap_or(-1))
        } else {
            err
        });
    }
    Ok(out.stdout)
}

/// List installed macOS applications by querying `beringia-agent --list-apps`.
pub fn list_apps(instance: Option<u32>) -> Result<Vec<GuestApp>, String> {
    let raw = exec_guest(instance, &[AGENT_BIN, "--list-apps"])?;
    serde_json::from_slice(&raw).map_err(|e| format!("invalid app list JSON from macOS: {e}"))
}

/// Launch a macOS application by bundle identifier (`com.apple.Safari`), app name (`Safari`), or `.app` path.
pub fn launch_app(instance: Option<u32>, target: &str) -> Result<(), String> {
    exec_guest(instance, &[AGENT_BIN, "--launch", target]).map(|_| ())
}

/// Zero-copy install a `.dmg`, `.pkg`, or `.app` from Windows/WSL/macOS into macOS `/Applications`.
pub fn install_app(instance: Option<u32>, host_or_guest_path: &str) -> Result<String, String> {
    let guest_path = host_path_to_guest_volume(host_or_guest_path)?;
    let out = exec_guest(instance, &[AGENT_BIN, "--install-app", &guest_path])?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// Stream a macOS `.icns` icon file out of the guest and convert it into a Windows `.ico` file on disk.
pub fn export_icon(instance: Option<u32>, guest_icns_path: &str, out_ico: &Path) -> Result<(), String> {
    let icns_bytes = exec_guest(instance, &["/bin/cat", guest_icns_path])?;
    let ico_bytes = beringia_icon::icns::icns_to_ico(&icns_bytes)?;
    if let Some(parent) = out_ico.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(out_ico, ico_bytes).map_err(|e| format!("{}: {e}", out_ico.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_and_wsl_paths_zero_copy_to_beringiafs() {
        assert_eq!(
            host_path_to_guest_volume(r"C:\Users\solar\Downloads\Raycast.dmg").unwrap(),
            "/Volumes/C/Users/solar/Downloads/Raycast.dmg"
        );
        assert_eq!(
            host_path_to_guest_volume("/mnt/d/Installers/Xcode.pkg").unwrap(),
            "/Volumes/D/Installers/Xcode.pkg"
        );
        assert_eq!(
            host_path_to_guest_volume("/Applications/Safari.app").unwrap(),
            "/Applications/Safari.app"
        );
        assert!(host_path_to_guest_volume("relative.dmg").is_err());
    }

    #[test]
    fn parses_guest_app_json() {
        let raw = r#"[{"name":"Safari","bundle_id":"com.apple.Safari","version":"18.5","path":"/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app","icon_path":"/System/Applications/Safari.app/Contents/Resources/AppIcon.icns"}]"#;
        let apps: Vec<GuestApp> = serde_json::from_str(raw).unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Safari");
        assert_eq!(apps[0].bundle_id, "com.apple.Safari");
    }
}
