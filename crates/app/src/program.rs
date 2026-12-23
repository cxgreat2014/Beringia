// SPDX-License-Identifier: GPL-2.0-only
//! Standard Windows program installation, PATH registration, Start Menu shortcut, and Uninstall metadata (ADR 0020).
//!
//! Default program directory: `C:\Program Files\Beringia\` holding the three-binary suite:
//! - `beringia-ui.exe` (GUI control panel + `--window` renderer)
//! - `beringia.exe` (CLI)
//! - `beringiad.exe` (watchdog daemon)
//!
//! Pure string/path/argument logic runs and is unit-tested on Linux too; Windows Registry / UAC (`ShellExecuteExW`
//! with `"runas"`) lives behind `#[cfg(windows)]`.

use std::path::{Path, PathBuf};

/// Default program installation directory on Windows (`%ProgramFiles%\Beringia`, fallback `C:\Program Files\Beringia`).
pub fn default_install_dir() -> PathBuf {
    let base = std::env::var("ProgramFiles")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| r"C:\Program Files".to_string());
    PathBuf::from(base).join("Beringia")
}

/// Whether `dir` sits under a system-protected Windows location (`Program Files`, `Program Files (x86)`, `Windows`)
/// that normally requires UAC elevation and belongs in System `PATH`.
pub fn is_protected_dir(dir: &Path) -> bool {
    let norm = dir.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    let norm = norm.trim_end_matches('\\');
    for prefix in [r"c:\program files", r"c:\program files (x86)", r"c:\windows"] {
        if norm == prefix || norm.starts_with(&format!("{prefix}\\")) {
            return true;
        }
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        let p = pf.replace('/', "\\").to_ascii_lowercase();
        let p = p.trim_end_matches('\\');
        if !p.is_empty() && (norm == p || norm.starts_with(&format!("{p}\\"))) {
            return true;
        }
    }
    false
}

fn norm_path_entry(s: &str) -> String {
    s.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Add `dir` to a semicolon-separated Windows `PATH` value if not already present (case-insensitive, ignoring trailing
/// backslashes). Returns `None` when already present.
pub fn add_to_path_value(existing: &str, dir: &str) -> Option<String> {
    let want = norm_path_entry(dir);
    if want.is_empty() {
        return None;
    }
    if existing.split(';').any(|e| norm_path_entry(e) == want) {
        return None;
    }
    let clean_dir = dir.trim().trim_end_matches(['\\', '/']);
    let trimmed = existing.trim_end_matches(';');
    if trimmed.is_empty() {
        Some(clean_dir.to_string())
    } else {
        Some(format!("{trimmed};{clean_dir}"))
    }
}

/// Remove `dir` from a semicolon-separated Windows `PATH` value (case-insensitive). Returns `None` if absent.
pub fn remove_from_path_value(existing: &str, dir: &str) -> Option<String> {
    let want = norm_path_entry(dir);
    if want.is_empty() {
        return None;
    }
    let mut changed = false;
    let kept: Vec<&str> = existing
        .split(';')
        .filter(|e| {
            let m = norm_path_entry(e) == want;
            if m {
                changed = true;
            }
            !m && !e.trim().is_empty()
        })
        .collect();
    changed.then(|| kept.join(";"))
}

/// Quote a single argument for Windows `CommandLineToArgvW` / `ShellExecuteExW`.
pub fn quote_win_arg(s: &str) -> String {
    if !s.is_empty() && !s.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut slashes = 0usize;
    for ch in s.chars() {
        match ch {
            '\\' => slashes += 1,
            '"' => {
                for _ in 0..(slashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                slashes = 0;
            }
            _ => {
                for _ in 0..slashes {
                    out.push('\\');
                }
                slashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(slashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Build the Windows Explorer right-click command line for `.dmg` / `.pkg` zero-copy installation into macOS (v0.5.0).
pub fn explorer_install_command(install_dir: &Path) -> String {
    let base = install_dir.to_string_lossy().replace('/', "\\");
    let base = base.trim_end_matches('\\');
    let cli = format!(r"{base}\beringia.exe");
    format!("{} install-app \"%1\"", quote_win_arg(&cli))
}

/// Arguments for the internal `--install-program` elevation/direct helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallProgramArgs {
    pub program_dir: PathBuf,
    pub ui_src: PathBuf,
    pub cli_src: Option<PathBuf>,
    pub daemon_src: Option<PathBuf>,
    pub add_path: bool,
    pub machine: bool,
}

impl InstallProgramArgs {
    /// Serialize into a Windows command-line parameter string for `ShellExecuteExW`.
    pub fn to_win_params(&self) -> String {
        let mut parts = vec![
            "--install-program-direct".to_string(),
            "--program-dir".to_string(),
            quote_win_arg(&self.program_dir.to_string_lossy()),
            "--ui-src".to_string(),
            quote_win_arg(&self.ui_src.to_string_lossy()),
        ];
        if let Some(c) = &self.cli_src {
            parts.push("--cli-src".to_string());
            parts.push(quote_win_arg(&c.to_string_lossy()));
        }
        if let Some(d) = &self.daemon_src {
            parts.push("--daemon-src".to_string());
            parts.push(quote_win_arg(&d.to_string_lossy()));
        }
        if self.add_path {
            parts.push("--add-path".to_string());
        }
        if self.machine {
            parts.push("--machine".to_string());
        }
        parts.join(" ")
    }
}

/// Parse arguments after `--install-program`.
pub fn parse_install_program_args<I: IntoIterator<Item = String>>(args: I) -> Result<InstallProgramArgs, String> {
    let mut program_dir = default_install_dir();
    let mut ui_src: Option<PathBuf> = None;
    let mut cli_src: Option<PathBuf> = None;
    let mut daemon_src: Option<PathBuf> = None;
    let mut add_path = false;
    let mut machine = false;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--program-dir" => program_dir = PathBuf::from(val()?),
            "--ui-src" => ui_src = Some(PathBuf::from(val()?)),
            "--cli-src" => cli_src = Some(PathBuf::from(val()?)),
            "--daemon-src" => daemon_src = Some(PathBuf::from(val()?)),
            "--add-path" => add_path = true,
            "--machine" => machine = true,
            _ => return Err(format!("unknown option {a}")),
        }
    }
    let ui_src = match ui_src {
        Some(p) => p,
        None => std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?,
    };
    Ok(InstallProgramArgs {
        program_dir,
        ui_src,
        cli_src,
        daemon_src,
        add_path,
        machine,
    })
}

/// Parse arguments after `--uninstall-program`.
pub fn parse_uninstall_program_args<I: IntoIterator<Item = String>>(args: I) -> Result<PathBuf, String> {
    let mut program_dir = default_install_dir();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--program-dir" => {
                program_dir = PathBuf::from(it.next().ok_or_else(|| "--program-dir needs a value".to_string())?);
            }
            _ => return Err(format!("unknown option {a}")),
        }
    }
    Ok(program_dir)
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE,
        REG_SZ, REG_VALUE_TYPE,
    };
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_HIDE, WM_SETTINGCHANGE,
    };

    const NO_WINDOW: u32 = 0x0800_0000;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn is_writable_dir(dir: &Path) -> bool {
        let mut check = dir;
        while !check.exists() {
            match check.parent() {
                Some(p) => check = p,
                None => return false,
            }
        }
        let probe = check.join(format!(".beringia-write-probe-{}", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                true
            }
            Err(_) => false,
        }
    }

    fn same_file(a: &Path, b: &Path) -> bool {
        let na = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
        let nb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
        na.to_string_lossy().eq_ignore_ascii_case(&nb.to_string_lossy())
    }

    fn place_binary(src: &Path, dst: &Path) -> Result<(), String> {
        if !src.is_file() {
            return Err(format!("source binary not found: {}", src.display()));
        }
        if same_file(src, dst) {
            return Ok(());
        }
        let mut tmp_os = dst.as_os_str().to_owned();
        tmp_os.push(".new");
        let tmp = PathBuf::from(tmp_os);
        let mut old_os = dst.as_os_str().to_owned();
        old_os.push(".old");
        let old = PathBuf::from(old_os);

        std::fs::copy(src, &tmp).map_err(|e| format!("copy {} -> {}: {e}", src.display(), tmp.display()))?;
        let _ = std::fs::remove_file(&old);
        if dst.exists() {
            if let Err(e) = std::fs::rename(dst, &old) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("replace {}: {e}", dst.display()));
            }
        }
        if let Err(e) = std::fs::rename(&tmp, dst) {
            let _ = std::fs::rename(&old, dst);
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("install {}: {e}", dst.display()));
        }
        let _ = std::fs::remove_file(&old);
        Ok(())
    }

    fn reg_set_sz(key: HKEY, name: &str, value: &str, kind: REG_VALUE_TYPE) -> Result<(), String> {
        let n = wide(name);
        let v = wide(value);
        let bytes = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) };
        let rc = unsafe { RegSetValueExW(key, PCWSTR(n.as_ptr()), Some(0), kind, Some(bytes)) };
        if rc.is_err() {
            return Err(format!("registry write {name}: {rc:?}"));
        }
        Ok(())
    }

    fn reg_set_dword(key: HKEY, name: &str, value: u32) -> Result<(), String> {
        let n = wide(name);
        let bytes = value.to_le_bytes();
        let rc = unsafe { RegSetValueExW(key, PCWSTR(n.as_ptr()), Some(0), REG_DWORD, Some(&bytes)) };
        if rc.is_err() {
            return Err(format!("registry write {name}: {rc:?}"));
        }
        Ok(())
    }

    fn broadcast_env_change() {
        let env = wide("Environment");
        unsafe {
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(env.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
    }

    fn update_path_registry(dir: &str, add: bool, machine: bool) -> Result<(), String> {
        let (root, subkey) = if machine {
            (
                HKEY_LOCAL_MACHINE,
                r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            )
        } else {
            (HKEY_CURRENT_USER, "Environment")
        };
        let sub_w = wide(subkey);
        let mut hkey = HKEY::default();
        let rc = unsafe { RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), Some(0), KEY_READ | KEY_WRITE, &mut hkey) };
        if rc.is_err() {
            return Err(format!("open {subkey}: {rc:?}"));
        }
        let val_name = wide("Path");
        let mut size: u32 = 0;
        let mut kind = REG_VALUE_TYPE(0);
        let existing = unsafe {
            let r1 = RegQueryValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut size),
            );
            if r1.is_ok() && size > 0 {
                let mut buf = vec![0u16; (size as usize).div_ceil(2)];
                let r2 = RegQueryValueExW(
                    hkey,
                    PCWSTR(val_name.as_ptr()),
                    None,
                    Some(&mut kind),
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut size),
                );
                if r2.is_ok() {
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    String::from_utf16_lossy(&buf[..end])
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        };
        let next = if add {
            add_to_path_value(&existing, dir)
        } else {
            remove_from_path_value(&existing, dir)
        };
        let res = if let Some(new_val) = next {
            let write_kind = if kind == REG_SZ || kind == REG_EXPAND_SZ {
                kind
            } else {
                REG_EXPAND_SZ
            };
            let r = reg_set_sz(hkey, "Path", &new_val, write_kind);
            if r.is_ok() {
                broadcast_env_change();
            }
            r
        } else {
            Ok(())
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        res
    }

    fn write_uninstall_entry(install_dir: &Path, machine: bool) -> Result<(), String> {
        let root = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        let sub = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Beringia");
        let mut hkey = HKEY::default();
        let rc = unsafe {
            RegCreateKeyExW(
                root,
                PCWSTR(sub.as_ptr()),
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
        };
        if rc.is_err() {
            return Err(format!("create Uninstall registry key: {rc:?}"));
        }
        let dir_s = install_dir.to_string_lossy().into_owned();
        let ui_exe = install_dir.join("beringia-ui.exe");
        let icon = format!("{},0", ui_exe.display());
        let uninstall = format!(
            "{} --uninstall-program --program-dir {}",
            quote_win_arg(&ui_exe.to_string_lossy()),
            quote_win_arg(&dir_s)
        );
        let res = (|| {
            reg_set_sz(hkey, "DisplayName", "Beringia", REG_SZ)?;
            reg_set_sz(hkey, "DisplayVersion", env!("CARGO_PKG_VERSION"), REG_SZ)?;
            reg_set_sz(hkey, "Publisher", "Beringia", REG_SZ)?;
            reg_set_sz(hkey, "InstallLocation", &dir_s, REG_SZ)?;
            reg_set_sz(hkey, "DisplayIcon", &icon, REG_SZ)?;
            reg_set_sz(hkey, "UninstallString", &uninstall, REG_SZ)?;
            reg_set_dword(hkey, "NoModify", 1)?;
            reg_set_dword(hkey, "NoRepair", 1)?;
            Ok(())
        })();
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        res
    }

    fn shortcut_path(machine: bool) -> Option<PathBuf> {
        let base = if machine {
            std::env::var("ProgramData").ok()?
        } else {
            std::env::var("APPDATA").ok()?
        };
        Some(
            PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Beringia.lnk"),
        )
    }

    /// Register Windows Explorer right-click context menu `"Install to macOS (Beringia)"` for `.dmg` and `.pkg` files.
    pub fn register_explorer_context_menus(install_dir: &Path, machine: bool) {
        let root = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        let cmd = explorer_install_command(install_dir);
        let icon = format!("{},0", install_dir.join("beringia-ui.exe").display());
        for ext in [".dmg", ".pkg"] {
            let base = format!(r"Software\Classes\SystemFileAssociations\{ext}\shell\BeringiaInstall");
            let base_w = wide(&base);
            let mut hkey = HKEY::default();
            if unsafe {
                RegCreateKeyExW(
                    root,
                    PCWSTR(base_w.as_ptr()),
                    Some(0),
                    None,
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    None,
                    &mut hkey,
                    None,
                )
            }
            .is_ok()
            {
                let _ = reg_set_sz(hkey, "", "Install to macOS (Beringia)", REG_SZ);
                let _ = reg_set_sz(hkey, "Icon", &icon, REG_SZ);
                unsafe {
                    let _ = RegCloseKey(hkey);
                }
            }
            let cmd_sub = format!(r"{base}\command");
            let cmd_w = wide(&cmd_sub);
            let mut chkey = HKEY::default();
            if unsafe {
                RegCreateKeyExW(
                    root,
                    PCWSTR(cmd_w.as_ptr()),
                    Some(0),
                    None,
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    None,
                    &mut chkey,
                    None,
                )
            }
            .is_ok()
            {
                let _ = reg_set_sz(chkey, "", &cmd, REG_SZ);
                unsafe {
                    let _ = RegCloseKey(chkey);
                }
            }
        }
    }

    pub fn remove_explorer_context_menus(machine: bool) {
        let root = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        for ext in [".dmg", ".pkg"] {
            let base = wide(&format!(
                r"Software\Classes\SystemFileAssociations\{ext}\shell\BeringiaInstall"
            ));
            unsafe {
                let _ = RegDeleteTreeW(root, PCWSTR(base.as_ptr()));
            }
        }
    }

    fn create_start_menu_shortcut(install_dir: &Path, machine: bool) {
        let Some(lnk) = shortcut_path(machine) else { return };
        if let Some(parent) = lnk.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let target = install_dir.join("beringia-ui.exe");
        let esc = |s: &str| s.replace('\'', "''");
        let ps = format!(
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{lnk}');\
             $s.TargetPath='{target}';\
             $s.WorkingDirectory='{dir}';\
             $s.IconLocation='{target},0';\
             $s.Description='Beringia — Native macOS on WSL2';\
             $s.Save()",
            lnk = esc(&lnk.to_string_lossy()),
            target = esc(&target.to_string_lossy()),
            dir = esc(&install_dir.to_string_lossy()),
        );
        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps,
            ])
            .creation_flags(NO_WINDOW)
            .status();
    }

    fn run_elevated(exe: &Path, params: &str) -> Result<(), String> {
        let verb = wide("runas");
        let file = wide(&exe.to_string_lossy());
        let parms = wide(params);
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(parms.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = unsafe { ShellExecuteExW(&mut sei) } {
            return Err(format!(
                "administrator elevation cancelled or failed ({e}): approve UAC or choose a user-writable folder"
            ));
        }
        let h = sei.hProcess;
        if h.is_invalid() {
            return Err("elevated helper did not return a process handle".into());
        }
        let mut code: u32 = 1;
        unsafe {
            let _ = WaitForSingleObject(h, INFINITE);
            let _ = GetExitCodeProcess(h, &mut code);
            let _ = CloseHandle(h);
        }
        if code != 0 {
            return Err(format!("elevated program installer exited with code {code}"));
        }
        Ok(())
    }

    pub fn install_direct(args: &InstallProgramArgs) -> Result<(), String> {
        std::fs::create_dir_all(&args.program_dir)
            .map_err(|e| format!("create {}: {e}", args.program_dir.display()))?;
        place_binary(&args.ui_src, &args.program_dir.join("beringia-ui.exe"))?;
        if let Some(cli) = args.cli_src.as_deref().filter(|p| p.is_file()) {
            place_binary(cli, &args.program_dir.join("beringia.exe"))?;
        }
        if let Some(daemon) = args.daemon_src.as_deref().filter(|p| p.is_file()) {
            place_binary(daemon, &args.program_dir.join("beringiad.exe"))?;
        }
        // ADR 0020: remove any legacy standalone beringia-windows.exe if present.
        let _ = std::fs::remove_file(args.program_dir.join("beringia-windows.exe"));
        if args.add_path {
            update_path_registry(&args.program_dir.to_string_lossy(), true, args.machine)?;
        }
        create_start_menu_shortcut(&args.program_dir, args.machine);
        register_explorer_context_menus(&args.program_dir, args.machine);
        let _ = write_uninstall_entry(&args.program_dir, args.machine);
        Ok(())
    }

    pub fn install_maybe_elevated(args: &InstallProgramArgs) -> Result<(), String> {
        let need_uac = args.machine || is_protected_dir(&args.program_dir) || !is_writable_dir(&args.program_dir);
        if !need_uac || (is_writable_dir(&args.program_dir) && (!args.machine || can_write_hklm_env())) {
            return install_direct(args);
        }
        let self_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        run_elevated(&self_exe, &args.to_win_params())
    }

    fn can_write_hklm_env() -> bool {
        let sub = wide(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
        let mut hkey = HKEY::default();
        let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sub.as_ptr()), Some(0), KEY_WRITE, &mut hkey) };
        if rc.is_ok() {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            true
        } else {
            false
        }
    }

    pub fn uninstall_direct(install_dir: &Path) -> Result<(), String> {
        let dir_s = install_dir.to_string_lossy().into_owned();
        let _ = update_path_registry(&dir_s, false, true);
        let _ = update_path_registry(&dir_s, false, false);
        for m in [true, false] {
            if let Some(lnk) = shortcut_path(m) {
                let _ = std::fs::remove_file(lnk);
            }
            remove_explorer_context_menus(m);
            let root = if m { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
            let sub = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Beringia");
            let _ = unsafe { RegDeleteTreeW(root, PCWSTR(sub.as_ptr())) };
        }
        for name in [
            "beringia.exe",
            "beringiad.exe",
            "beringia-windows.exe",
            "beringia-ui.exe.old",
        ] {
            let _ = std::fs::remove_file(install_dir.join(name));
        }
        let ui = install_dir.join("beringia-ui.exe");
        if ui.exists() && std::fs::remove_file(&ui).is_err() {
            let ps = format!(
                "Start-Sleep -Seconds 2; Remove-Item -LiteralPath '{}' -Force -ErrorAction SilentlyContinue; \
                 Remove-Item -LiteralPath '{}' -Force -ErrorAction SilentlyContinue",
                ui.to_string_lossy().replace('\'', "''"),
                install_dir.to_string_lossy().replace('\'', "''"),
            );
            let _ = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &ps,
                ])
                .creation_flags(NO_WINDOW)
                .spawn();
        } else {
            let _ = std::fs::remove_dir(install_dir);
        }
        Ok(())
    }

    pub fn uninstall_maybe_elevated(install_dir: &Path) -> Result<(), String> {
        if is_writable_dir(install_dir) && (!is_protected_dir(install_dir) || can_write_hklm_env()) {
            return uninstall_direct(install_dir);
        }
        let self_exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let params = format!(
            "--uninstall-program --program-dir {}",
            quote_win_arg(&install_dir.to_string_lossy())
        );
        run_elevated(&self_exe, &params)
    }
}

#[cfg(windows)]
pub use win::{install_direct, install_maybe_elevated, is_writable_dir, uninstall_direct, uninstall_maybe_elevated};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_add_and_remove_are_case_insensitive_and_idempotent() {
        let base = r"C:\Windows\System32;C:\Program Files\Git\cmd";
        let added = add_to_path_value(base, r"C:\Program Files\Beringia\").unwrap();
        assert_eq!(
            added,
            r"C:\Windows\System32;C:\Program Files\Git\cmd;C:\Program Files\Beringia"
        );
        assert_eq!(add_to_path_value(&added, r"c:\program files\beringia"), None);
        let removed = remove_from_path_value(&added, r"C:\PROGRAM FILES\BERINGIA\").unwrap();
        assert_eq!(removed, base);
        assert_eq!(remove_from_path_value(&removed, r"C:\Program Files\Beringia"), None);
    }

    #[test]
    fn protected_dir_detects_program_files() {
        assert!(is_protected_dir(Path::new(r"C:\Program Files\Beringia")));
        assert!(is_protected_dir(Path::new(r"c:/Program Files (x86)/Beringia")));
        assert!(!is_protected_dir(Path::new(r"D:\Apps\Beringia")));
    }

    #[test]
    fn install_program_args_round_trip() {
        let args = InstallProgramArgs {
            program_dir: PathBuf::from(r"C:\Program Files\Beringia"),
            ui_src: PathBuf::from(r"D:\Downloads\Beringia-0.2.0-windows-x64.exe"),
            cli_src: Some(PathBuf::from(r"D:\Beringia\downloads\bin\beringia.exe")),
            daemon_src: Some(PathBuf::from(r"D:\Beringia\downloads\bin\beringiad.exe")),
            add_path: true,
            machine: true,
        };
        let params = args.to_win_params();
        assert!(params.contains(r#""C:\Program Files\Beringia""#));
        assert!(params.contains("--add-path"));
        assert!(params.contains("--machine"));

        let parsed = parse_install_program_args([
            "--program-dir".into(),
            r"C:\Program Files\Beringia".into(),
            "--ui-src".into(),
            r"D:\Downloads\Beringia-0.2.0-windows-x64.exe".into(),
            "--cli-src".into(),
            r"D:\Beringia\downloads\bin\beringia.exe".into(),
            "--daemon-src".into(),
            r"D:\Beringia\downloads\bin\beringiad.exe".into(),
            "--add-path".into(),
            "--machine".into(),
        ])
        .unwrap();
        assert_eq!(parsed, args);
    }

    #[test]
    fn explorer_context_menu_command_quotes_cli_path() {
        assert_eq!(
            explorer_install_command(Path::new(r"C:\Program Files\Beringia")),
            r#""C:\Program Files\Beringia\beringia.exe" install-app "%1""#
        );
    }
}
