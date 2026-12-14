// SPDX-License-Identifier: GPL-2.0-only
//! 登录 Windows 时启动 macOS (the configuration page's startup.autostart): beringia-ui.exe in the user's Run key
//! (HKCU\Software\Microsoft\Windows\CurrentVersion\Run, value "Beringia"), started with `--autostart`: it stays in the
//! tray and starts macOS once WSL answers. The Run key needs no administrator (a Task Scheduler log-on task does).
use std::path::Path;

pub const VALUE: &str = "Beringia";
pub const FLAG: &str = "--autostart";
#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The Run value's command line for `exe`.
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" {FLAG}", exe.display())
}

/// Whether this launch was the sign-in's.
pub fn launched_at_sign_in(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|a| a == FLAG)
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The Run value as it is now, if there is one.
#[cfg(windows)]
pub fn current() -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let (key, value) = (wide(RUN_KEY), wide(VALUE));
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: the buffer and its length in bytes; the strings are NUL-terminated
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
    };
    if r.is_err() {
        return None;
    }
    buf.truncate((len as usize / 2).saturating_sub(1));
    Some(String::from_utf16_lossy(&buf))
}

/// Set (`Some(command line)`) or remove (`None`) the Run value.
#[cfg(windows)]
pub fn set(line: Option<&str>) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    let (key, value) = (wide(RUN_KEY), wide(VALUE));
    // SAFETY: NUL-terminated strings; the data is the UTF-16 line with its NUL, its length in bytes
    let r = unsafe {
        match line {
            Some(l) => {
                let data = wide(l);
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(key.as_ptr()),
                    PCWSTR(value.as_ptr()),
                    REG_SZ.0,
                    Some(data.as_ptr() as *const _),
                    (data.len() * 2) as u32,
                )
            }
            None => {
                let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()));
                // gone already is what was asked
                if r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                    windows::Win32::Foundation::ERROR_SUCCESS
                } else {
                    r
                }
            }
        }
    };
    if r.is_ok() {
        Ok(())
    } else {
        Err(format!("Run key: {r:?}"))
    }
}

/// Make the Run value say what the configuration says, for this beringia-ui.exe (it may have moved).
#[cfg(windows)]
pub fn sync(on: bool) -> Result<(), String> {
    let want = if on {
        Some(command_line(&std::env::current_exe().map_err(|e| e.to_string())?))
    } else {
        None
    };
    if current() == want {
        return Ok(());
    }
    set(want.as_deref())
}
