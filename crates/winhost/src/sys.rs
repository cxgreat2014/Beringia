// SPDX-License-Identifier: GPL-2.0-only
//! The operating system's calls: on Windows the Win32 ones, elsewhere what stands in for them so that the logic and
//! its tests run on Linux too (no WSL VM there: no process ids; a mutex of this process; plain reads and writes).
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN: a read past the Windows cache, in sector-aligned chunks into
/// page-aligned memory, so that the bytes are the disk's (fileapi.h).
pub const UNBUFFERED_FLAGS: u32 = 0x2000_0000 | 0x0800_0000;
/// FILE_FLAG_WRITE_THROUGH: a write the disk fails fails here, not later in the cache's lazy writer.
pub const WRITE_THROUGH_FLAG: u32 = 0x8000_0000;

/// Opens a file for reading while others write it, rename it or delete it (FILE_SHARE_READ | WRITE | DELETE: how
/// std opens on Windows, and how the WSL service's console log must be read: WSL keeps it open for appending).
pub fn open_shared_read(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// A new file (fails if it exists) whose writes go through to the disk.
pub fn create_write_through(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(WRITE_THROUGH_FLAG).share_mode(0);
    }
    o.open(path)
}

/// A file opened for reading past the cache (Windows: UNBUFFERED_FLAGS, others may only read it meanwhile).
pub fn open_unbuffered(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(UNBUFFERED_FLAGS).share_mode(1);
    }
    o.open(path)
}

/// The ids of the running processes with the first of `names` that has any (an image name, with or without .exe,
/// case ignored), sorted and joined with ','; "" when there is none.
#[cfg(windows)]
pub fn process_ids(names: &[&str]) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let mut all: Vec<(String, u32)> = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return String::new();
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                all.push((
                    String::from_utf16_lossy(&e.szExeFile[..n]).to_ascii_lowercase(),
                    e.th32ProcessID,
                ));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    ids_of(&all, names)
}

#[cfg(not(windows))]
pub fn process_ids(_names: &[&str]) -> String {
    String::new()
}

/// The ids of the first of `names` found in `all` (lower-case image names), as process_ids returns them.
pub fn ids_of(all: &[(String, u32)], names: &[&str]) -> String {
    for name in names {
        let want = name.to_ascii_lowercase();
        let mut ids: Vec<u32> = all
            .iter()
            .filter(|(n, _)| *n == want || n.strip_suffix(".exe") == Some(want.as_str()))
            .map(|(_, id)| *id)
            .collect();
        if !ids.is_empty() {
            ids.sort_unstable();
            return ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        }
    }
    String::new()
}

/// A named mutex of the logon session (Local\NAME): one restart, one archive, one watchdog at a time, also against
/// the PowerShell scripts that used the same names.
pub struct NamedMutex {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
    owned: bool,
}

impl NamedMutex {
    pub fn new(name: &str) -> io::Result<NamedMutex> {
        #[cfg(windows)]
        {
            use windows::core::HSTRING;
            use windows::Win32::System::Threading::CreateMutexW;
            let h = unsafe { CreateMutexW(None, false, &HSTRING::from(format!("Local\\{name}"))) }
                .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(NamedMutex {
                handle: h,
                owned: false,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Ok(NamedMutex { owned: false })
        }
    }

    fn wait(&mut self, ms: u32) -> bool {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
            use windows::Win32::System::Threading::WaitForSingleObject;
            let r = unsafe { WaitForSingleObject(self.handle, ms) };
            self.owned = r == WAIT_OBJECT_0 || r == WAIT_ABANDONED;
        }
        #[cfg(not(windows))]
        {
            let _ = ms;
            self.owned = true;
        }
        self.owned
    }

    /// Takes it if nobody holds it.
    pub fn try_lock(&mut self) -> bool {
        self.wait(0)
    }

    /// Waits for it.
    pub fn lock(&mut self) {
        self.wait(u32::MAX);
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::CloseHandle;
            use windows::Win32::System::Threading::ReleaseMutex;
            if self.owned {
                let _ = ReleaseMutex(self.handle);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

/// The offset of local time from UTC now, in seconds (Windows: GetLocalTime against GetSystemTime).
#[cfg(windows)]
pub fn utc_offset_seconds() -> i64 {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let secs = |t: SYSTEMTIME| {
        crate::time::days_from_civil(t.wYear as i64, t.wMonth as u32, t.wDay as u32) * 86400
            + t.wHour as i64 * 3600
            + t.wMinute as i64 * 60
            + t.wSecond as i64
    };
    let (l, u) = unsafe { (GetLocalTime(), GetSystemTime()) };
    // to the minute: the two calls are not at the same instant
    ((secs(l) - secs(u)) as f64 / 60.0).round() as i64 * 60
}

/// The offset of local time from UTC at `unix` seconds (libc's localtime_r, which knows the zone's rules).
#[cfg(unix)]
pub fn utc_offset_at(unix: i64) -> i64 {
    let t = unix as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff
}

/// The processes that hold `path` open, as "NAME (pid N)": the Restart Manager's list (RmGetList), the processes a
/// rename or a delete of the file waits for. Empty when there is none or it cannot be told, and on other systems.
pub fn holders(path: &Path) -> Vec<String> {
    rm_list(path).unwrap_or_default()
}

/// [`holders`], or which Restart Manager call failed with what.
#[cfg(windows)]
pub fn rm_list(path: &Path) -> Result<Vec<String>, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::RestartManager::{
        RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY, RM_PROCESS_INFO,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut session = 0u32;
    // SAFETY: the session key and the file name are NUL-terminated buffers that outlive the calls; RmGetList writes at
    // most `n` entries into `infos`, which has `n`.
    unsafe {
        let r = RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr()));
        if r != ERROR_SUCCESS {
            return Err(format!("RmStartSession: {}", r.0));
        }
        let files = [PCWSTR(wide.as_ptr())];
        let mut out = Err(String::new());
        let r = RmRegisterResources(session, Some(&files), None, None);
        if r != ERROR_SUCCESS {
            out = Err(format!("RmRegisterResources: {}", r.0));
        } else {
            let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
            for _ in 0..4 {
                let (mut needed, mut n, mut reasons) = (0u32, infos.len() as u32, 0u32);
                let list = if infos.is_empty() {
                    None
                } else {
                    Some(infos.as_mut_ptr())
                };
                let r = RmGetList(session, &mut needed, &mut n, list, &mut reasons);
                if r == ERROR_MORE_DATA {
                    infos = vec![RM_PROCESS_INFO::default(); needed as usize + 2];
                    continue;
                }
                out = if r == ERROR_SUCCESS {
                    Ok(infos[..(n as usize).min(infos.len())]
                        .iter()
                        .map(|i| {
                            let name = &i.strAppName;
                            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                            format!(
                                "{} (pid {})",
                                String::from_utf16_lossy(&name[..end]),
                                i.Process.dwProcessId
                            )
                        })
                        .collect())
                } else {
                    Err(format!("RmGetList: {} (needed {needed})", r.0))
                };
                break;
            }
        }
        let _ = RmEndSession(session);
        out
    }
}

#[cfg(not(windows))]
pub fn rm_list(_path: &Path) -> Result<Vec<String>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    /// A file this process holds without FILE_SHARE_DELETE: the Restart Manager names this process.
    #[cfg(windows)]
    #[test]
    fn the_restart_manager_names_who_holds_a_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = std::env::temp_dir().join(format!("beringia-holders-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(&p)
            .unwrap();
        let got = super::rm_list(&p);
        drop(held);
        let _ = std::fs::remove_file(&p);
        let me = format!("(pid {})", std::process::id());
        assert!(
            got.as_ref().is_ok_and(|l| l.iter().any(|h| h.ends_with(&me))),
            "{got:?}"
        );
    }

    use super::*;

    #[test]
    fn ids_of_takes_the_first_name_that_runs_sorted() {
        let all = vec![
            ("vmmem".to_string(), 9),
            ("vmmemwsl".to_string(), 30),
            ("vmmemwsl".to_string(), 4),
            ("wsl.exe".to_string(), 7),
        ];
        assert_eq!(ids_of(&all, &["vmmemWSL", "vmmem"]), "4,30");
        assert_eq!(ids_of(&all, &["nothing", "vmmem"]), "9");
        assert_eq!(ids_of(&all, &["wsl"]), "7");
        assert_eq!(ids_of(&all, &["nothing"]), "");
    }

    #[test]
    fn the_unbuffered_read_bypasses_the_cache() {
        assert_eq!(UNBUFFERED_FLAGS & 0x2000_0000, 0x2000_0000);
    }
}
