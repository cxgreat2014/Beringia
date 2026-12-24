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

/// Sanitize a bundle ID into a safe filename stem (`com.apple.Safari`).
pub fn safe_bundle_stem(bundle_id: &str) -> String {
    let stem: String = bundle_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        "app".into()
    } else {
        stem
    }
}

fn decode_b64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = val(chunk[0])? as u32;
        let b = val(chunk[1])? as u32;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2])? as u32 };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3])? as u32 };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

/// Parse `<bundle_id> <base64_png>` lines from `beringia-agent --app-icons`.
pub fn parse_app_icons(raw: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let Some((bid, b64)) = line.trim().split_once(' ') else {
            continue;
        };
        if bid.is_empty() {
            continue;
        }
        if let Some(png) = decode_b64(b64.trim()) {
            if beringia_icon::icns::png_dims(&png).is_some() {
                out.push((bid.to_string(), png));
            }
        }
    }
    out
}

/// Batch-export 64x64 PNG + Windows `.ico` icons for all discovered macOS apps into `out_dir` in one guest exec.
pub fn export_all_icons(instance: Option<u32>, out_dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let raw = exec_guest(instance, &[AGENT_BIN, "--app-icons"])?;
    let text = String::from_utf8_lossy(&raw);
    let icons = parse_app_icons(&text);
    let mut written = 0usize;
    for (bid, png) in icons {
        let stem = safe_bundle_stem(&bid);
        let png_path = out_dir.join(format!("{stem}.png"));
        if std::fs::write(&png_path, &png).is_ok() {
            written += 1;
        }
        if let Some((w, h)) = beringia_icon::icns::png_dims(&png) {
            if let Ok(ico) = beringia_icon::icns::pack_ico_from_pngs(&[(w, h, png.as_slice())]) {
                let _ = std::fs::write(out_dir.join(format!("{stem}.ico")), ico);
            }
        }
    }
    Ok(written)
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

    #[test]
    fn parses_batch_app_icon_lines() {
        // Minimal valid PNG header (24 bytes with 64x64 IHDR)
        let mut hdr = Vec::new();
        hdr.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        hdr.extend_from_slice(&13u32.to_be_bytes());
        hdr.extend_from_slice(b"IHDR");
        hdr.extend_from_slice(&64u32.to_be_bytes());
        hdr.extend_from_slice(&64u32.to_be_bytes());
        // Base64 of that 24-byte header:
        let b64 = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABA";
        let raw = format!("com.apple.Safari {b64}\nbad line\ncom.apple.Bad notbase64!!\n");
        let parsed = parse_app_icons(&raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "com.apple.Safari");
        assert_eq!(parsed[0].1, hdr);
    }
}
