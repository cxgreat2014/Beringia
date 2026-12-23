// SPDX-License-Identifier: GPL-2.0-only
//! beringia-mount: macOS's side of BeringiaFS's mounts (docs/adr/0010-host-filesystem.md). Run by launchd at boot
//! (`beringia image patch fs-mount`), as root:
//!
//!   beringia-mount [-u USER] DRIVE...
//!
//! mounts each DRIVE that Linux's beringia-fsd serves at /Volumes/DRIVE, for USER (default beringia: every file is
//! that user's), trying again every 2 s while the server is not there yet (ENXIO). Then it waits; at SIGTERM
//! (launchd's shutdown) it unmounts them, forcibly if they stay busy, and removes the mount points it made.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::sync::atomic::{AtomicI32, Ordering};

const MAX_DRIVES: usize = 26;

#[repr(C)]
#[derive(Clone, Copy)]
struct BfsMountArgs {
    version: u32,
    drive: [u8; 32],
    uid: u32,
    gid: u32,
    flags: u32,
}

static STOPPING: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_term(_sig: c_int) {
    STOPPING.store(1, Ordering::Relaxed);
}

fn stamp_now() -> String {
    let mut t: libc::time_t = 0;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let mut buf = [0u8; 32];
    unsafe {
        libc::time(&mut t);
        libc::localtime_r(&t, &mut tm);
        let n = libc::strftime(
            buf.as_mut_ptr() as *mut c_char,
            buf.len(),
            c"%Y-%m-%d %H:%M:%S".as_ptr(),
            &tm,
        );
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

fn log_msg(msg: &str) {
    eprintln!("{} beringia-mount: {msg}", stamp_now());
}

fn parse_args<I: Iterator<Item = String>>(mut args: I) -> Result<(String, Vec<String>), ()> {
    let mut user = "beringia".to_string();
    let mut drives = Vec::new();
    while let Some(a) = args.next() {
        if a == "--" {
            drives.extend(args);
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            let rest = &a[1..];
            let mut chars = rest.char_indices();
            if let Some((idx, ch)) = chars.next() {
                if ch == 'u' {
                    let tail = &rest[idx + 1..];
                    user = if !tail.is_empty() {
                        tail.to_string()
                    } else {
                        args.next().ok_or(())?
                    };
                } else {
                    return Err(());
                }
            }
        } else {
            drives.push(a);
        }
    }
    if drives.is_empty() || drives.len() > MAX_DRIVES {
        return Err(());
    }
    Ok((user, drives))
}

fn valid_drive_name(d: &str) -> bool {
    !d.is_empty() && !d.contains('/') && !d.contains('\0') && d.len() < 32
}

#[cfg(target_os = "macos")]
unsafe fn do_mount(point: &CStr, args: &mut BfsMountArgs) -> Result<(), c_int> {
    let fstype = b"beringiafs\0";
    let rc = libc::mount(
        fstype.as_ptr() as *const c_char,
        point.as_ptr(),
        libc::MNT_NOSUID | libc::MNT_NODEV,
        args as *mut BfsMountArgs as *mut std::ffi::c_void,
    );
    if rc == 0 {
        Ok(())
    } else {
        Err(*libc::__error())
    }
}

#[cfg(not(target_os = "macos"))]
unsafe fn do_mount(_point: &CStr, _args: &mut BfsMountArgs) -> Result<(), c_int> {
    Err(libc::ENOTSUP)
}

#[cfg(target_os = "macos")]
unsafe fn do_unmount(point: &CStr, force: bool) -> Result<(), c_int> {
    let flags = if force { libc::MNT_FORCE } else { 0 };
    if libc::unmount(point.as_ptr(), flags) == 0 {
        Ok(())
    } else {
        Err(*libc::__error())
    }
}

#[cfg(not(target_os = "macos"))]
unsafe fn do_unmount(_point: &CStr, _force: bool) -> Result<(), c_int> {
    Err(libc::ENOTSUP)
}

fn err_str(e: c_int) -> String {
    std::io::Error::from_raw_os_error(e).to_string()
}

pub fn run_args<I: Iterator<Item = String>>(args: I) -> i32 {
    let Ok((user, drives)) = parse_args(args) else {
        eprintln!("usage: beringia-mount [-u USER] DRIVE...");
        return 2;
    };
    STOPPING.store(0, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGTERM, on_term as *const () as usize);
        libc::signal(libc::SIGINT, on_term as *const () as usize);
    }
    run_with_stop(&user, &drives, &STOPPING)
}

/// Mount `drives` at `/Volumes/<DRIVE>` for `user`, retrying until `beringia-fsd` answers, then wait until `stop`
/// becomes non-zero and cleanly unmount every drive it mounted.
pub fn run_with_stop(user: &str, drives: &[String], stop: &AtomicI32) -> i32 {
    if drives.is_empty() || drives.len() > MAX_DRIVES {
        log_msg("no drives (or too many)");
        return 2;
    }
    let Ok(user_c) = CString::new(user) else {
        log_msg("bad user name");
        return 2;
    };
    let (pw_name, pw_uid, pw_gid) = unsafe {
        let mut pw = libc::getpwnam(user_c.as_ptr());
        if pw.is_null() {
            pw = libc::getpwuid(0);
        }
        if pw.is_null() {
            log_msg("no user");
            return 2;
        }
        (
            CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned(),
            (*pw).pw_uid,
            (*pw).pw_gid,
        )
    };

    let mut points = Vec::with_capacity(drives.len());
    for d in drives {
        if !valid_drive_name(d) {
            log_msg(&format!("bad drive name {d}"));
            return 2;
        }
        points.push(CString::new(format!("/Volumes/{d}")).unwrap());
    }
    let mut mounted = vec![false; drives.len()];
    let mut made = vec![false; drives.len()];
    let mut last_err = vec![-1 as c_int; drives.len()];

    log_msg(&format!(
        "mounting {} drive{} for {} (uid {})",
        drives.len(),
        if drives.len() == 1 { "" } else { "s" },
        pw_name,
        pw_uid
    ));

    let mut left = drives.len();
    while stop.load(Ordering::Relaxed) == 0 && left != 0 {
        for i in 0..drives.len() {
            if mounted[i] {
                continue;
            }
            if !made[i] {
                let rc = unsafe { libc::mkdir(points[i].as_ptr(), 0o755) };
                if rc == 0 {
                    made[i] = true;
                    unsafe { libc::chown(points[i].as_ptr(), pw_uid, pw_gid) };
                } else {
                    let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                    if e != libc::EEXIST {
                        log_msg(&format!("mkdir {}: {}", points[i].to_string_lossy(), err_str(e)));
                        continue;
                    }
                }
            }
            let mut a = BfsMountArgs {
                version: 1,
                drive: [0; 32],
                uid: pw_uid,
                gid: pw_gid,
                flags: 0,
            };
            let db = drives[i].as_bytes();
            a.drive[..db.len()].copy_from_slice(db);
            match unsafe { do_mount(&points[i], &mut a) } {
                Ok(()) => {
                    mounted[i] = true;
                    left -= 1;
                    log_msg(&format!("{} mounted at {}", drives[i], points[i].to_string_lossy()));
                }
                Err(e) => {
                    if e != last_err[i] {
                        last_err[i] = e;
                        let note = if e == libc::ENXIO {
                            " (no server yet: trying every 2 s)"
                        } else {
                            ""
                        };
                        log_msg(&format!("{}: {}{}", drives[i], err_str(e), note));
                    }
                }
            }
        }
        if left != 0 {
            for _ in 0..10 {
                if stop.load(Ordering::Relaxed) != 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }

    while stop.load(Ordering::Relaxed) == 0 {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    for i in 0..drives.len() {
        if !mounted[i] {
            continue;
        }
        let mut ok = true;
        if let Err(e) = unsafe { do_unmount(&points[i], false) } {
            log_msg(&format!(
                "unmount {}: {}; forcing",
                points[i].to_string_lossy(),
                err_str(e)
            ));
            if let Err(e2) = unsafe { do_unmount(&points[i], true) } {
                log_msg(&format!("unmount -f {}: {}", points[i].to_string_lossy(), err_str(e2)));
                ok = false;
            }
        }
        if ok {
            log_msg(&format!("unmounted {}", points[i].to_string_lossy()));
            if made[i] {
                unsafe { libc::rmdir(points[i].as_ptr()) };
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_user_and_drives() {
        let (u, d) = parse_args(["-u", "alice", "C", "D"].into_iter().map(String::from)).unwrap();
        assert_eq!(u, "alice");
        assert_eq!(d, vec!["C", "D"]);

        let (u, d) = parse_args(["-ubob", "Data"].into_iter().map(String::from)).unwrap();
        assert_eq!(u, "bob");
        assert_eq!(d, vec!["Data"]);

        assert!(parse_args(std::iter::empty()).is_err());
        assert!(parse_args((0..=MAX_DRIVES).map(|i| format!("D{i}"))).is_err());
    }

    #[test]
    fn validates_drive_names_and_args_size() {
        assert!(valid_drive_name("C"));
        assert!(valid_drive_name(&"a".repeat(31)));
        assert!(!valid_drive_name(""));
        assert!(!valid_drive_name("a/b"));
        assert!(!valid_drive_name(&"a".repeat(32)));
        assert_eq!(std::mem::size_of::<BfsMountArgs>(), 48);
    }
}
