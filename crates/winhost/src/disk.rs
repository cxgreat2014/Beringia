// SPDX-License-Identifier: GPL-2.0-only
//! Shared Windows-side VHDX location checks, WSL `--mount --vhd --bare` attachment, and file moves.
//! Used by both `beringia-ui.exe` (`crates/app`) and `beringia.exe win-disk ...` (`crates/cli`).
use serde::Deserialize;

const GIB: u64 = 1 << 30;

/// Default virtual capacity (256 GiB dynamic sparse) for newly created macOS `.vhdx` system disks.
pub const DEFAULT_VHDX_GIB: u64 = 256;

/// The folder a new disk would go in, as Windows reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// the volume's file system ("NTFS", "ReFS", "exFAT", …)
    pub fs: String,
    /// the folder is NTFS-compressed (new files would be: a VHDX must not be)
    pub compressed: bool,
    /// the folder is EFS-encrypted (likewise)
    pub encrypted: bool,
    /// bytes free on its volume
    pub free: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    FileSystem(String),
    Compressed,
    Encrypted,
    NoRoom { need: u64, free: u64 },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::FileSystem(fs) => write!(f, "unsupported file system {fs} (VHDX requires NTFS or ReFS)"),
            Problem::Compressed => write!(f, "folder is NTFS-compressed (VHDX requires uncompressed storage)"),
            Problem::Encrypted => write!(f, "folder is EFS-encrypted (VHDX requires unencrypted storage)"),
            Problem::NoRoom { need, free } => write!(
                f,
                "not enough free space: need {:.1} GiB, only {:.1} GiB free",
                *need as f64 / GIB as f64,
                *free as f64 / GIB as f64
            ),
        }
    }
}

/// Whether a disk of `size` bytes (sparse or fixed) may go there; `golden` is what the golden image holds (the
/// sparse disk's first size). A sparse disk needs that and 16 GiB to grow into; a fixed one all of its size and 1 GiB.
pub fn check_location(at: &Location, size: u64, sparse: bool, golden: u64) -> Result<(), Problem> {
    if !matches!(at.fs.as_str(), "NTFS" | "ReFS") {
        return Err(Problem::FileSystem(at.fs.clone()));
    }
    if at.compressed {
        return Err(Problem::Compressed);
    }
    if at.encrypted {
        return Err(Problem::Encrypted);
    }
    let need = if sparse { golden + 16 * GIB } else { size + GIB };
    if at.free < need {
        return Err(Problem::NoRoom { need, free: at.free });
    }
    Ok(())
}

#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<Dev>,
}

#[derive(Deserialize)]
struct Dev {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    size: u64,
}

/// The one whole disk of `size` bytes in `after` (`lsblk -J -b -d -o NAME,TYPE,SIZE`) that `before` did not list: the
/// VHDX just attached. WSL names its disks in order and its own are Virtual Disks too, so this, not a name.
pub fn new_device(before: &str, after: &str, size: u64) -> Result<String, String> {
    let parse = |t: &str| serde_json::from_str::<Lsblk>(t).map_err(|e| format!("lsblk: {e}"));
    let (b, a) = (parse(before)?, parse(after)?);
    let new: Vec<&Dev> = a
        .blockdevices
        .iter()
        .filter(|d| d.kind == "disk" && d.size == size && !b.blockdevices.iter().any(|o| o.name == d.name))
        .collect();
    match new.as_slice() {
        [d] => Ok(format!("/dev/{}", d.name)),
        [] => Err(format!("no new disk of {size} bytes appeared in WSL")),
        _ => Err(format!("{} new disks of {size} bytes appeared in WSL", new.len())),
    }
}

/// Decode `wsl.exe` stdout/stderr which may be UTF-16LE (default) or UTF-8 (when `WSL_UTF8=1`).
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    let utf16 = bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes.iter().skip(1).step_by(2).any(|b| *b == 0);
    if utf16 {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
            .trim_start_matches('\u{feff}')
            .to_string()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::{decode_wsl_output, Location};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetFileAttributesW, GetVolumeInformationW, GetVolumePathNameW, FILE_ATTRIBUTE_COMPRESSED,
        FILE_ATTRIBUTE_ENCRYPTED, INVALID_FILE_ATTRIBUTES,
    };

    const NO_WINDOW: u32 = 0x0800_0000;

    /// Default Windows directory for CLI-created macOS `.vhdx` disks (`%LOCALAPPDATA%\Beringia`,
    /// falling back to `%USERPROFILE%\Beringia`).
    pub fn default_vhdx_dir() -> Result<PathBuf, String> {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(local).join("Beringia"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(profile).join("Beringia"));
        }
        Err("neither LOCALAPPDATA nor USERPROFILE is set".into())
    }

    /// What Windows says about `dir` (an existing folder, or its nearest existing ancestor).
    pub fn location(dir: &Path) -> Result<Location, String> {
        let mut probe = dir;
        while !probe.exists() {
            probe = probe
                .parent()
                .ok_or_else(|| format!("{} does not exist", dir.display()))?;
        }
        let d = HSTRING::from(probe.as_os_str());
        // SAFETY: a NUL-terminated path
        let attrs = unsafe { GetFileAttributesW(&d) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err(format!("{} does not exist", probe.display()));
        }
        let mut root = [0u16; 300];
        // SAFETY: buffers of their stated sizes
        unsafe { GetVolumePathNameW(&d, &mut root) }.map_err(|e| e.to_string())?;
        let mut fs = [0u16; 64];
        unsafe {
            GetVolumeInformationW(
                windows::core::PCWSTR(root.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs),
            )
        }
        .map_err(|e| e.to_string())?;
        let mut free = 0u64;
        unsafe { GetDiskFreeSpaceExW(&d, Some(&mut free), None, None) }.map_err(|e| e.to_string())?;
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        Ok(Location {
            fs: s(&fs),
            compressed: attrs & FILE_ATTRIBUTE_COMPRESSED.0 != 0,
            encrypted: attrs & FILE_ATTRIBUTE_ENCRYPTED.0 != 0,
            free,
        })
    }

    /// Attaches the VHDX to WSL as a bare disk (nothing mounted in Linux; macOS's boot opens the device).
    pub fn attach(path: &Path) -> Result<(), String> {
        let o = Command::new("wsl.exe")
            .args(["--mount", "--vhd"])
            .arg(path)
            .arg("--bare")
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        let mut text = decode_wsl_output(&o.stdout);
        let err = decode_wsl_output(&o.stderr);
        if !err.trim().is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&err);
        }
        if o.status.success()
            || text.contains("WSL_E_DISK_ALREADY_ATTACHED")
            || text.to_ascii_lowercase().contains("already")
            || text.contains("已附加")
            || text.contains("已挂载")
        {
            Ok(())
        } else {
            Err(format!("wsl --mount --vhd {}: {}", path.display(), text.trim()))
        }
    }

    pub fn detach(path: &Path) -> Result<(), String> {
        let o = Command::new("wsl.exe")
            .arg("--unmount")
            .arg(path)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        let mut text = decode_wsl_output(&o.stdout);
        let err = decode_wsl_output(&o.stderr);
        if !err.trim().is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&err);
        }
        if o.status.success()
            || text.contains("WSL_E_DISK_NOT_ATTACHED")
            || text.contains("ERROR_FILE_NOT_FOUND")
            || text.to_ascii_lowercase().contains("not attached")
            || text.contains("未附加")
        {
            Ok(())
        } else {
            Err(format!("wsl --unmount {} failed: {}", path.display(), text.trim()))
        }
    }

    /// One copy with its progress (`done`: bytes of the files before this one).
    fn copy_with_progress(
        from: &Path,
        to: &Path,
        done: u64,
        total: u64,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            CopyFileExW, COPYPROGRESSROUTINE_PROGRESS, COPY_FILE_FAIL_IF_EXISTS, COPY_FILE_NO_BUFFERING,
            LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CONTINUE,
        };
        struct Ctx<'a> {
            done: u64,
            total: u64,
            f: &'a mut dyn FnMut(u64, u64),
        }
        unsafe extern "system" fn cb(
            _size: i64,
            moved: i64,
            _ss: i64,
            _sm: i64,
            _n: u32,
            _r: LPPROGRESS_ROUTINE_CALLBACK_REASON,
            _a: HANDLE,
            _b: HANDLE,
            data: *const core::ffi::c_void,
        ) -> COPYPROGRESSROUTINE_PROGRESS {
            // SAFETY: `data` is the Ctx below, alive for the call
            let c = unsafe { &mut *(data as *mut Ctx) };
            (c.f)(c.done + moved as u64, c.total);
            PROGRESS_CONTINUE
        }
        let mut ctx = Ctx {
            done,
            total,
            f: progress,
        };
        // SAFETY: NUL-terminated paths; the callback's data is `ctx`, which outlives the call
        unsafe {
            CopyFileExW(
                &HSTRING::from(from.as_os_str()),
                &HSTRING::from(to.as_os_str()),
                Some(cb),
                Some(&mut ctx as *mut Ctx as *const _),
                None,
                COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_NO_BUFFERING,
            )
        }
        .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
    }

    /// Moves `files` (the disk, its snapshots, their record) into the folder `to`: on the same volume each renamed
    /// (all undone when one fails); else all copied first (`progress` over their total), checked by size, and only
    /// then the old ones removed. The new paths, in order.
    pub fn move_files(
        files: &[PathBuf],
        to: &Path,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Vec<PathBuf>, String> {
        let dest: Vec<PathBuf> = files
            .iter()
            .map(|f| to.join(f.file_name().unwrap_or_default()))
            .collect();
        if let Some(d) = dest.iter().find(|d| d.exists()) {
            return Err(format!("{} is there already", d.display()));
        }
        let mut renamed = 0;
        let mut cross = false;
        for (f, d) in files.iter().zip(&dest) {
            match std::fs::rename(f, d) {
                Ok(()) => renamed += 1,
                // ERROR_NOT_SAME_DEVICE: another volume
                Err(e) if e.raw_os_error() == Some(17) => {
                    cross = true;
                    break;
                }
                Err(e) => {
                    for (f, d) in files.iter().zip(&dest).take(renamed) {
                        let _ = std::fs::rename(d, f);
                    }
                    return Err(format!("{}: {e}", f.display()));
                }
            }
        }
        if !cross {
            return Ok(dest);
        }
        // another volume (renames there are none: the first one failed)
        copy_then_remove(files, &dest, progress)?;
        Ok(dest)
    }

    /// Each of `files` copied to its `dest` (`progress` over their total) and checked by size; only when all are,
    /// the old ones removed. A failure removes the copies and leaves the old files.
    pub fn copy_then_remove(
        files: &[PathBuf],
        dest: &[PathBuf],
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        let sizes: Vec<u64> = files
            .iter()
            .map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0))
            .collect();
        let total: u64 = sizes.iter().sum();
        let mut done = 0;
        for ((f, d), n) in files.iter().zip(dest).zip(&sizes) {
            let r = copy_with_progress(f, d, done, total, progress).and_then(|()| {
                let got = std::fs::metadata(d).map(|m| m.len()).unwrap_or(u64::MAX);
                (got == *n)
                    .then_some(())
                    .ok_or_else(|| format!("{}: {got} bytes, not {n}", d.display()))
            });
            if let Err(e) = r {
                for d in dest {
                    let _ = std::fs::remove_file(d);
                }
                return Err(e);
            }
            done += n;
        }
        for f in files {
            std::fs::remove_file(f).map_err(|e| format!("{}: {e}", f.display()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_location_enforces_ntfs_uncompressed_unencrypted_and_space() {
        let ok = Location {
            fs: "NTFS".into(),
            compressed: false,
            encrypted: false,
            free: 100 * GIB,
        };
        assert_eq!(check_location(&ok, 256 * GIB, true, 30 * GIB), Ok(()));
        assert_eq!(
            check_location(
                &Location {
                    fs: "exFAT".into(),
                    ..ok.clone()
                },
                256 * GIB,
                true,
                30 * GIB
            ),
            Err(Problem::FileSystem("exFAT".into()))
        );
        assert_eq!(
            check_location(
                &Location {
                    compressed: true,
                    ..ok.clone()
                },
                256 * GIB,
                true,
                30 * GIB
            ),
            Err(Problem::Compressed)
        );
        assert_eq!(
            check_location(
                &Location {
                    encrypted: true,
                    ..ok.clone()
                },
                256 * GIB,
                true,
                30 * GIB
            ),
            Err(Problem::Encrypted)
        );
        assert!(matches!(
            check_location(&Location { free: 20 * GIB, ..ok }, 256 * GIB, true, 30 * GIB),
            Err(Problem::NoRoom { .. })
        ));
    }

    #[test]
    fn new_device_finds_exact_newly_attached_disk() {
        let before = r#"{"blockdevices":[{"name":"sda","type":"disk","size":1099511627776}]}"#;
        let after = r#"{"blockdevices":[{"name":"sda","type":"disk","size":1099511627776},{"name":"sdf","type":"disk","size":274877906944}]}"#;
        assert_eq!(new_device(before, after, 256 * GIB).unwrap(), "/dev/sdf");
        assert!(new_device(before, after, 128 * GIB).is_err());
    }
}
