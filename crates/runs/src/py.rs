// SPDX-License-Identifier: GPL-2.0-only
//! What the Python tools these modules replace got from Python itself, kept so that their output stays the same:
//! its whitespace, text-mode newlines, `os.path.abspath`/`realpath`/`ismount`, local time and `shutil.copystat`.
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

/// `str.isspace()` (and `\s` of a `str` pattern): Unicode's White_Space and the separators \x1c-\x1f.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// `str.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `str.split()`: the words between runs of whitespace.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// Text as a file opened in text mode reads it: \r\n and a lone \r become \n.
pub fn universal_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// A file's text, invalid UTF-8 replaced (`open(path, errors="replace").read()`).
pub fn read_lossy(path: &Path) -> io::Result<String> {
    Ok(universal_newlines(&String::from_utf8_lossy(&fs::read(path)?)))
}

/// A file's text, invalid UTF-8 an error (`open(path, encoding="utf-8").read()`).
pub fn read_strict(path: &Path) -> io::Result<String> {
    Ok(universal_newlines(&fs::read_to_string(path)?))
}

/// `os.path.abspath`: absolute against `cwd`, `.` and `..` resolved by name, symlinks left alone.
pub fn abspath(cwd: &Path, p: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for c in cwd.join(p).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// `os.path.realpath`: the symlinks of the part that exists resolved, the rest appended by name.
pub fn realpath(p: &Path) -> PathBuf {
    let p = abspath(Path::new("/"), p);
    let mut head = p.clone();
    let mut tail = Vec::new();
    loop {
        if let Ok(real) = fs::canonicalize(&head) {
            let mut out = real;
            for n in tail.iter().rev() {
                out.push(n);
            }
            return out;
        }
        match (head.file_name().map(|n| n.to_owned()), head.parent()) {
            (Some(n), Some(parent)) => {
                tail.push(n);
                head = parent.to_path_buf();
            }
            _ => return p,
        }
    }
}

/// `posixpath.normpath` of a relative path ("." for none).
pub fn normpath(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            _ => parts.push(c),
        }
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

/// `os.path.ismount`: not a symlink, and on another device than its parent or its own parent.
pub fn ismount(p: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(p) else { return false };
    if m.file_type().is_symlink() {
        return false;
    }
    let Ok(parent) = fs::symlink_metadata(p.join("..")) else {
        return false;
    };
    m.dev() != parent.dev() || m.ino() == parent.ino()
}

/// `shutil.disk_usage(path).free` of the nearest directory that exists.
pub fn free_bytes(path: &Path) -> io::Result<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent().unwrap_or(Path::new("/"));
    }
    let c = CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: statvfs reads the NUL-terminated path and writes only the struct it is given.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st.f_bavail as u64 * st.f_frsize as u64)
}

/// `time.strftime(fmt, time.localtime(secs))` for the two formats the tools use: "%Y%m%d-%H%M%S" (a run id, which
/// is the run's start in local time) and "%Y-%m-%d".
pub fn local_time(secs: i64, run_id: bool) -> io::Result<String> {
    // SAFETY: localtime_r reads the time and writes only the struct it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = secs as libc::time_t;
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return Err(io::Error::other(format!("time {secs} out of range")));
    }
    let (y, mo, d) = (tm.tm_year as i64 + 1900, tm.tm_mon + 1, tm.tm_mday);
    Ok(if run_id {
        format!("{y:04}{mo:02}{d:02}-{:02}{:02}{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    } else {
        format!("{y:04}-{mo:02}-{d:02}")
    })
}

/// Now, in seconds since the epoch.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `shutil.copystat(src, dst)`: the access and modification times, the extended attributes (where the file system
/// has them) and the permission bits.
pub fn copystat(src: &Path, dst: &Path) -> io::Result<()> {
    let m = fs::metadata(src)?;
    let times = fs::FileTimes::new()
        .set_accessed(m.accessed()?)
        .set_modified(m.modified()?);
    fs::File::open(dst)?.set_times(times)?;
    copy_xattrs(src, dst)?;
    fs::set_permissions(dst, fs::Permissions::from_mode(m.mode() & 0o7777))
}

/// The extended attributes, skipped where either side has none (shutil's `_copyxattr`).
fn copy_xattrs(src: &Path, dst: &Path) -> io::Result<()> {
    let skip = |e: &io::Error| {
        matches!(
            e.raw_os_error(),
            Some(libc::ENOTSUP | libc::ENODATA | libc::EINVAL | libc::EPERM)
        )
    };
    let names = match xattr::list(src) {
        Ok(n) => n,
        Err(e) if skip(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    for name in names {
        let value = match xattr::get(src, &name) {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(e) if skip(&e) => continue,
            Err(e) => return Err(e),
        };
        match xattr::set(dst, &name, &value) {
            Err(e) if !skip(&e) => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// `str.isdigit()` for the numbers the tools read: one or more ASCII digits.
pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normpath_and_abspath_resolve_dots_by_name() {
        assert_eq!(
            normpath("docs/superpowers/plans/../specs/s.md"),
            "docs/superpowers/specs/s.md"
        );
        assert_eq!(normpath("a/../../b"), "../b");
        assert_eq!(normpath("./"), ".");
        assert_eq!(
            abspath(Path::new("/x/y"), Path::new("../z/./w")),
            PathBuf::from("/x/z/w")
        );
        assert_eq!(abspath(Path::new("/x"), Path::new("/abs/../b")), PathBuf::from("/b"));
    }

    #[test]
    fn python_whitespace() {
        assert_eq!(strip("\x1c a \u{3000}"), "a");
        assert_eq!(split(" a\tb\u{a0}c "), vec!["a", "b", "c"]);
        assert_eq!(universal_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
    }
}
