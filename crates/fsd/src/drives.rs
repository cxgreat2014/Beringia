// SPDX-License-Identifier: GPL-2.0-only
//! The drives served: -d NAME=PATH[:ro], or without -d every drvfs mount in /proc/mounts as its letter.
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use beringia_abi::BFS_DRIVE_MAX;

use crate::log::{errno, log, strerror};

pub const MAX_DRIVES: usize = 26;

pub struct Drive {
    pub name: String,
    pub path: String,
    pub ro: bool,
    /// O_PATH, the drive's root
    pub root: OwnedFd,
}

/// fstat of a descriptor.
pub fn fstat(fd: i32) -> Result<libc::stat, i32> {
    // SAFETY: fstat into a structure we own
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(fd, &mut st) != 0 {
            return Err(errno());
        }
        Ok(st)
    }
}

pub fn add(drives: &mut Vec<Drive>, name: &str, path: &str, ro: bool) -> Result<(), ()> {
    if drives.len() >= MAX_DRIVES
        || name.is_empty()
        || name.len() >= BFS_DRIVE_MAX as usize
        || name.contains('/')
        || path.len() >= 256
    {
        log(&format!("bad drive {name}={path}"));
        return Err(());
    }
    let c = CString::new(path).map_err(|_| log(&format!("bad drive {name}={path}")))?;
    // SAFETY: open with a valid path
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        log(&format!("drive {name}: cannot open {path}: {}", strerror(errno())));
        return Err(());
    }
    // SAFETY: open gave us this descriptor
    let root = unsafe { OwnedFd::from_raw_fd(fd) };
    if let Err(e) = fstat(root.as_raw_fd()) {
        log(&format!("drive {name}: cannot open {path}: {}", strerror(e)));
        return Err(());
    }
    log(&format!("drive {name}: {path}{}", if ro { " (read-only)" } else { "" }));
    drives.push(Drive {
        name: name.into(),
        path: path.into(),
        ro,
        root,
    });
    Ok(())
}

/// Without -d: every drvfs mount ("C:\ on /mnt/c type 9p (...aname=drvfs;path=C:\...)") as its letter.
pub fn find_drvfs(drives: &mut Vec<Drive>) {
    let Ok(text) = std::fs::read_to_string("/proc/mounts") else {
        return;
    };
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 {
            continue;
        }
        let (mnt, opts) = (f[1], f[3]);
        let Some(i) = opts.find("path=") else { continue };
        let p = &opts.as_bytes()[i + 5..];
        if !opts.contains("aname=drvfs") || p.len() < 2 || p[1] != b':' {
            continue;
        }
        let letter = (p[0] as char).to_ascii_uppercase().to_string();
        let _ = add(drives, &letter, mnt, false);
    }
}
