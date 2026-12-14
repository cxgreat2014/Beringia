// SPDX-License-Identifier: GPL-2.0-only
//! Confinement: every path is opened from a drive's root with openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS |
//! RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV) — no link followed, no '..' above the root, no other mount entered — and a
//! name in a request is one component that goes to an *at() call on such a directory.
use std::ffi::CString;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

use beringia_abi::BFS_NAME_MAX;

/// struct open_how and the RESOLVE_ flags, as linux/openat2.h has them (openat2.h:19-32).
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}
const RESOLVE_NO_XDEV: u64 = 0x01;
const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;

/// `name` opened below `dir`, confined; Err(errno).
pub fn openat2(dir: RawFd, name: &[u8], flags: i32, mode: u32) -> Result<OwnedFd, i32> {
    let c = CString::new(name).map_err(|_| libc::EINVAL)?;
    let flags = flags as u64;
    let how = OpenHow {
        flags: flags | libc::O_CLOEXEC as u64,
        mode: if flags & (libc::O_CREAT | libc::O_TMPFILE) as u64 != 0 {
            mode as u64
        } else {
            0
        },
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV,
    };
    // SAFETY: openat2 with a valid path and a struct open_how of its size
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            c.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(crate::log::errno());
    }
    // SAFETY: openat2 gave us this descriptor
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// One path component, as macOS's VFS hands it to the kext: nothing that names another directory.
pub fn valid_name(p: &[u8]) -> bool {
    !(p.is_empty() || p.len() > BFS_NAME_MAX as usize || p.contains(&b'/') || p.contains(&0) || p == b"." || p == b"..")
}

/// A NUL-terminated, valid name at the start of `p`: the name (without its NUL).
pub fn take_name(p: &[u8]) -> Option<&[u8]> {
    let z = p.iter().position(|&c| c == 0)?;
    valid_name(&p[..z]).then_some(&p[..z])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn names_with_a_slash_or_dots_are_refused() {
        for bad in [&b""[..], b".", b"..", b"a/b", b"/etc", b"a\0b"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(!valid_name(&[b'x'; 256]));
        assert!(valid_name(&[b'x'; 255]) && valid_name(b"...") && valid_name(b".hidden"));
        assert_eq!(take_name(b"name\0rest"), Some(&b"name"[..]));
        assert_eq!(take_name(b"no-nul"), None);
        assert_eq!(take_name(b"..\0"), None);
    }

    #[test]
    fn a_link_is_not_followed() {
        let d = std::env::temp_dir().join(format!("fsd-confine-{}", std::process::id()));
        std::fs::create_dir_all(d.join("in")).unwrap();
        std::fs::write(d.join("secret"), "x").unwrap();
        std::os::unix::fs::symlink("../secret", d.join("in/up")).unwrap();
        std::fs::write(d.join("in/plain"), "y").unwrap();
        let root = std::fs::File::open(d.join("in")).unwrap();
        let r = root.as_raw_fd();
        assert!(openat2(r, b"plain", libc::O_RDONLY, 0).is_ok());
        assert_eq!(openat2(r, b"up", libc::O_RDONLY, 0).err(), Some(libc::ELOOP));
        assert_eq!(openat2(r, b"../secret", libc::O_RDONLY, 0).err(), Some(libc::EXDEV));
        assert!(
            openat2(r, b"up", libc::O_PATH | libc::O_NOFOLLOW, 0).is_ok(),
            "the link itself, as a node"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }
}
