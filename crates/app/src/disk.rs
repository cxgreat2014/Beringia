// SPDX-License-Identifier: GPL-2.0-only
//! Making the user's system disk (r0 plan 2026-12-14-gui-v1, G3): a VHDX in a folder the user chooses (vhdx.rs makes
//! it), attached to WSL with `wsl --mount --vhd PATH --bare`, the golden image written onto it by `beringia disk init`
//! as root (tools/beringia/disk.py), and its path kept in the config (disk.vhdx). The checks and the device lookup are
//! here, for every platform; the steps that run Windows' and WSL's commands are below, on Windows.
use serde::Deserialize;

const GIB: u64 = 1 << 30;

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

/// The bytes `beringia disk reclaim DEVICE` gave back, from the one JSON line it prints.
pub fn reclaimed_bytes(out: &str) -> Result<u64, String> {
    let v: serde_json::Value =
        serde_json::from_str(out.trim()).map_err(|e| format!("disk reclaim said {out:?}: {e}"))?;
    if v["dry_run"] != serde_json::Value::Bool(false) {
        return Err(format!("disk reclaim said {out:?}: not a reclaim"));
    }
    v["bytes"]
        .as_u64()
        .ok_or_else(|| format!("disk reclaim said {out:?}: no bytes"))
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::{new_device, reclaimed_bytes, Location};
    use crate::backend::wsl::WslCommand;
    use crate::vhdx::{self, Kind};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetFileAttributesW, GetVolumeInformationW, GetVolumePathNameW, FILE_ATTRIBUTE_COMPRESSED,
        FILE_ATTRIBUTE_ENCRYPTED, INVALID_FILE_ATTRIBUTES,
    };

    const NO_WINDOW: u32 = 0x0800_0000;

    /// What Windows says about `dir` (an existing folder).
    pub fn location(dir: &Path) -> Result<Location, String> {
        let d = HSTRING::from(dir.as_os_str());
        // SAFETY: a NUL-terminated path
        let attrs = unsafe { GetFileAttributesW(&d) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err(format!("{} does not exist", dir.display()));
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

    fn wsl(c: &WslCommand, root: bool, args: &[&str]) -> Result<String, String> {
        let mut w = Command::new("wsl.exe");
        if let Some(d) = &c.distro {
            w.args(["-d", d]);
        }
        if root {
            w.args(["-u", "root"]);
        }
        let o = w
            .arg("--")
            .args(args)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        if o.status.success() {
            Ok(out)
        } else {
            Err(format!(
                "{}: {}",
                args.join(" "),
                String::from_utf8_lossy(&o.stderr).trim()
            ))
        }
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
        // wsl.exe writes UTF-16 to a pipe
        let text: String = String::from_utf16_lossy(
            &o.stdout
                .chunks(2)
                .map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)]))
                .collect::<Vec<_>>(),
        );
        if o.status.success() || text.contains("WSL_E_DISK_ALREADY_ATTACHED") || text.contains("already") {
            Ok(())
        } else {
            Err(format!("wsl --mount --vhd {}: {}", path.display(), text.trim()))
        }
    }

    /// Gives the disk below the APFS container on the chain whose top file is `top` (`size` bytes) the blocks the
    /// container records as free: attached bare for it, `beringia disk reclaim` as root, detached again. macOS does not
    /// unmap what it deletes on this disk (the control panel's guide, docs/control-panel.md), so without this a
    /// compaction gets back next to nothing. With snapshots only the top file gets back what it holds: the files below
    /// it are read-only. Returns the bytes given back. macOS must be off (the command refuses while a run is going).
    pub fn reclaim(c: &WslCommand, top: &Path, size: u64) -> Result<u64, String> {
        let lsblk = ["lsblk", "-J", "-b", "-d", "-o", "NAME,TYPE,SIZE"];
        let before = wsl(c, false, &lsblk)?;
        attach(top)?;
        let done = wsl(c, false, &lsblk)
            .and_then(|after| new_device(&before, &after, size))
            .and_then(|dev| wsl(c, true, &[c.cli.as_str(), "disk", "reclaim", dev.as_str()]))
            .and_then(|out| reclaimed_bytes(&out));
        let off = detach(top);
        let n = done?;
        off?;
        Ok(n)
    }

    pub fn detach(path: &Path) -> Result<(), String> {
        let o = Command::new("wsl.exe")
            .arg("--unmount")
            .arg(path)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        o.status
            .success()
            .then_some(())
            .ok_or_else(|| format!("wsl --unmount {} failed", path.display()))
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

    /// The whole of making a system disk: the VHDX, attached, the golden image onto it, its path in the config.
    /// `say` gets a line per step (the sheet shows them); `progress` the fixed disk's allocation.
    pub fn create_system_disk(
        c: &WslCommand,
        path: &Path,
        size: u64,
        sparse: bool,
        say: &mut dyn FnMut(String),
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), String> {
        let lsblk = ["lsblk", "-J", "-b", "-d", "-o", "NAME,TYPE,SIZE"];
        say(format!("creating {}", path.display()));
        vhdx::create(path, size, if sparse { Kind::Dynamic } else { Kind::Fixed }, progress)?;
        let before = wsl(c, false, &lsblk)?;
        say("attaching it to WSL".into());
        attach(path)?;
        let after = wsl(c, false, &lsblk)?;
        let dev = new_device(&before, &after, size)?;
        say(format!("writing macOS onto it ({dev})"));
        let size_s = size.to_string();
        wsl(
            c,
            true,
            &[c.cli.as_str(), "disk", "init", dev.as_str(), "--size", size_s.as_str()],
        )?;
        let p = path.to_string_lossy().into_owned();
        wsl(c, false, &[c.cli.as_str(), "config", "set", "disk.vhdx", p.as_str()])?;
        say("done".into());
        Ok(())
    }
}
