// SPDX-License-Identifier: GPL-2.0-only
//! Windows Start Menu `.app` shortcut synchronization for installed macOS apps (`v0.5.0`).
//!
//! Creates `.lnk` shortcuts under `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Beringia Apps\` that launch each
//! macOS app via `beringia.exe launch <bundle_id>` with converted `.ico` icons cached in
//! `%LOCALAPPDATA%\Beringia\app-icons\`. Pure path/filename/plan logic is unit-tested on both Linux and Windows.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::backend::GuestApp;

/// Sanitize a macOS app display name into a valid Windows `.lnk` filename stem.
pub fn safe_shortcut_stem(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = clean.trim_matches([' ', '.']);
    if trimmed.is_empty() {
        "macOS App".into()
    } else {
        trimmed.to_string()
    }
}

/// Sanitize a bundle ID (`com.apple.Safari`) into a stable icon cache filename stem (`com.apple.Safari.ico`).
pub fn icon_filename(bundle_id: &str) -> String {
    format!("{}.ico", icon_stem(bundle_id))
}

/// Sanitize a bundle ID (`com.apple.Safari`) into a stable PNG icon cache filename (`com.apple.Safari.png`).
pub fn icon_png_filename(bundle_id: &str) -> String {
    format!("{}.png", icon_stem(bundle_id))
}

fn icon_stem(bundle_id: &str) -> String {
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

/// Compute which `.lnk` files in `existing_lnks` are stale and should be removed for `apps`.
pub fn stale_shortcuts(apps: &[GuestApp], existing_lnks: &[String]) -> Vec<String> {
    let keep: BTreeSet<String> = apps
        .iter()
        .map(|a| format!("{}.lnk", safe_shortcut_stem(&a.name)).to_ascii_lowercase())
        .collect();
    existing_lnks
        .iter()
        .filter(|name| name.to_ascii_lowercase().ends_with(".lnk") && !keep.contains(&name.to_ascii_lowercase()))
        .cloned()
        .collect()
}

/// Default Windows Start Menu folder for synced macOS apps (`%APPDATA%\Microsoft\Windows\Start Menu\Programs\Beringia Apps`).
pub fn start_menu_apps_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Beringia Apps"),
    )
}

/// Local icon cache directory (`%LOCALAPPDATA%\Beringia\app-icons`).
pub fn icon_cache_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join("Beringia").join("app-icons"))
}

/// Synchronize Start Menu `.lnk` shortcuts on Windows for `apps`, converting missing `.ico` icons through `beringia`.
#[cfg(windows)]
pub fn sync_start_menu(c: &crate::backend::wsl::WslCommand, apps: &[GuestApp]) -> Result<(usize, usize), String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let dir = start_menu_apps_dir().ok_or("APPDATA environment variable not set")?;
    let icons = icon_cache_dir().ok_or("LOCALAPPDATA environment variable not set")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::create_dir_all(&icons).map_err(|e| format!("{}: {e}", icons.display()))?;

    let cli_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("beringia.exe")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| crate::program::default_install_dir().join("beringia.exe"));
    let ui_exe =
        std::env::current_exe().unwrap_or_else(|_| crate::program::default_install_dir().join("beringia-ui.exe"));

    // Prune stale shortcuts
    let existing: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let stale = stale_shortcuts(apps, &existing);
    for s in &stale {
        let _ = std::fs::remove_file(dir.join(s));
    }

    let mut synced = 0usize;
    let mut ps_lines = vec!["$ws = New-Object -ComObject WScript.Shell".to_string()];
    let esc = |s: &str| s.replace('\'', "''");

    // Batch-export 64x64 PNG + ICO icons in one guest exec (covers both .icns and macOS Tahoe Assets.car apps).
    if let Some(wsl_dir) = crate::backend::wsl::wsl_path(&icons.to_string_lossy()) {
        if apps.iter().any(|a| !icons.join(icon_filename(&a.bundle_id)).is_file()) {
            let _ = c.command(&["apps", "icons", &wsl_dir]).output();
        }
    }

    for app in apps {
        let ico_path = icons.join(icon_filename(&app.bundle_id));
        if !ico_path.is_file() && !app.icon_path.is_empty() {
            if let Some(wsl_ico) = crate::backend::wsl::wsl_path(&ico_path.to_string_lossy()) {
                let _ = c.command(&["apps", "icon", &app.icon_path, &wsl_ico]).output();
            }
        }
        let icon_loc = if ico_path.is_file() {
            format!("{},0", ico_path.display())
        } else {
            format!("{},0", ui_exe.display())
        };
        let lnk = dir.join(format!("{}.lnk", safe_shortcut_stem(&app.name)));
        let args = format!("launch {}", app.bundle_id);
        ps_lines.push(format!(
            "$s=$ws.CreateShortcut('{lnk}');$s.TargetPath='{target}';$s.Arguments='{args}';$s.IconLocation='{icon}';$s.Description='macOS App ({bid}) via Beringia';$s.WindowStyle=7;$s.Save()",
            lnk = esc(&lnk.to_string_lossy()),
            target = esc(&cli_exe.to_string_lossy()),
            args = esc(&args),
            icon = esc(&icon_loc),
            bid = esc(&app.bundle_id),
        ));
        synced += 1;
    }

    if synced > 0 {
        let script = ps_lines.join("; ");
        let st = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .creation_flags(NO_WINDOW)
            .status()
            .map_err(|e| format!("powershell shortcut sync: {e}"))?;
        if !st.success() {
            return Err(format!("shortcut sync exited with code {:?}", st.code()));
        }
    }
    Ok((synced, stale.len()))
}

/// Keep unused import clean on non-Windows targets.
#[allow(dead_code)]
pub fn shortcut_path_in(dir: &Path, app: &GuestApp) -> PathBuf {
    dir.join(format!("{}.lnk", safe_shortcut_stem(&app.name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, bid: &str) -> GuestApp {
        GuestApp {
            name: name.into(),
            bundle_id: bid.into(),
            version: "1.0".into(),
            path: format!("/Applications/{name}.app"),
            icon_path: String::new(),
        }
    }

    #[test]
    fn sanitizes_windows_shortcut_names_and_prunes_stale() {
        assert_eq!(safe_shortcut_stem("Visual Studio: Code?"), "Visual Studio_ Code_");
        assert_eq!(safe_shortcut_stem("  ... "), "macOS App");
        assert_eq!(icon_filename("com.apple.Safari"), "com.apple.Safari.ico");

        let apps = vec![
            sample("Safari", "com.apple.Safari"),
            sample("Xcode", "com.apple.dt.Xcode"),
        ];
        let existing = vec!["Safari.lnk".into(), "OldApp.lnk".into(), "desktop.ini".into()];
        assert_eq!(stale_shortcuts(&apps, &existing), vec!["OldApp.lnk".to_string()]);
    }
}
