// SPDX-License-Identifier: GPL-2.0-only
//! Changes to a mounted system image that the entries and the experiments make per run (`beringia image patch`),
//! with the mount point last so that they fit `beringia experiment --image-patch` (which appends it):
//!   - `copy-into SRC DEST MNT`: a file or a tree into the image (was tools/disk/copy-into.py);
//!   - `chan-daemon [--user NAME] PROGRAM MNT`: beringia-chand, macOS's end of the console channel, as a root
//!     LaunchDaemon (was tools/disk/chan-daemon.py).
//!
//! The entries ran them as Python on every start; a customer's machine needs no Python for them now.
use std::fs::{self, File, FileTimes};
use std::io::{self, Read};
use std::os::unix::fs::{lchown, symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Who the written files belong to: root:wheel in an image (`ROOT`); a test's own ids.
#[derive(Clone, Copy, Debug)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

pub const ROOT: Owner = Owner { uid: 0, gid: 0 };

fn system_volume(mount: &Path) -> Result<(), String> {
    if mount.join("System/Library").is_dir() {
        Ok(())
    } else {
        Err(format!(
            "{} does not look like a mounted system volume",
            mount.display()
        ))
    }
}

fn time_of(secs: i64, nsec: i64) -> SystemTime {
    if secs >= 0 {
        UNIX_EPOCH + Duration::new(secs as u64, nsec as u32)
    } else {
        UNIX_EPOCH - Duration::from_secs(secs.unsigned_abs()) + Duration::from_nanos(nsec as u64)
    }
}

/// The access and modification times of `m` onto `dst` (a file or a directory; symlinks have theirs set apart).
fn copy_times(m: &fs::Metadata, dst: &Path) -> io::Result<()> {
    let times = FileTimes::new()
        .set_accessed(time_of(m.atime(), m.atime_nsec()))
        .set_modified(time_of(m.mtime(), m.mtime_nsec()));
    File::open(dst)?.set_times(times)
}

fn copy_link_times(m: &fs::Metadata, dst: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dst.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let ts = [
        libc::timespec {
            tv_sec: m.atime() as libc::time_t,
            tv_nsec: m.atime_nsec() as _,
        },
        libc::timespec {
            tv_sec: m.mtime() as libc::time_t,
            tv_nsec: m.mtime_nsec() as _,
        },
    ];
    if unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), ts.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Extended attributes, as Python's shutil.copystat copies them: what the target cannot take (not supported, not
/// permitted) is left out.
fn copy_xattrs(src: &Path, dst: &Path) {
    let Ok(names) = xattr::list(src) else { return };
    for name in names {
        if let Ok(Some(value)) = xattr::get(src, &name) {
            let _ = xattr::set(dst, &name, &value);
        }
    }
}

/// A file as shutil.copy2 copies it: its bytes, its mode, its times and its extended attributes.
fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    fs::copy(src, dst)?;
    let m = fs::metadata(src)?;
    copy_xattrs(src, dst);
    copy_times(&m, dst)
}

/// A tree as shutil.copytree(symlinks=True) copies it: symlinks as they are, files with copy_file, each directory's
/// mode, times and extended attributes once its contents are in.
fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir(dst)?;
    let mut entries: Vec<_> = fs::read_dir(src)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let (from, to) = (e.path(), dst.join(e.file_name()));
        let m = fs::symlink_metadata(&from)?;
        if m.file_type().is_symlink() {
            symlink(fs::read_link(&from)?, &to)?;
            copy_link_times(&m, &to)?;
        } else if m.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            copy_file(&from, &to)?;
        }
    }
    let m = fs::metadata(src)?;
    fs::set_permissions(dst, fs::Permissions::from_mode(m.mode() & 0o7777))?;
    copy_xattrs(src, dst);
    copy_times(&m, dst)
}

/// root:wheel (`owner`), and no write for group and others (a symlink's own mode is not changed).
fn own(path: &Path, owner: Owner) -> io::Result<()> {
    lchown(path, Some(owner.uid), Some(owner.gid))?;
    let m = fs::symlink_metadata(path)?;
    if !m.file_type().is_symlink() {
        fs::set_permissions(path, fs::Permissions::from_mode(m.mode() & 0o7777 & !0o022))?;
    }
    Ok(())
}

fn own_tree(path: &Path, owner: Owner) -> io::Result<()> {
    own(path, owner)?;
    if fs::symlink_metadata(path)?.is_dir() {
        for e in fs::read_dir(path)? {
            own_tree(&e?.path(), owner)?;
        }
    }
    Ok(())
}

/// DEST inside the image: an absolute path without `..`.
pub fn inside(mount: &Path, dest: &str) -> Result<PathBuf, String> {
    if !dest.starts_with('/') || format!("{dest}/").contains("/../") {
        return Err("DEST must be an absolute path without ..".into());
    }
    Ok(mount.join(dest.trim_start_matches('/')))
}

/// `copy-into`: SRC (a file or a tree) to DEST in the image mounted at `mount`, replacing what is there, every entry
/// owned by `owner` with no group or other write bit. What it did, as one line.
pub fn copy_into(src: &Path, dest: &str, mount: &Path, owner: Owner) -> Result<String, String> {
    let target = inside(mount, dest)?;
    system_volume(mount)?;
    let err = |e: io::Error| format!("{} -> {}: {e}", src.display(), target.display());
    match fs::symlink_metadata(&target) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(&target).map_err(err)?,
        Ok(_) => fs::remove_file(&target).map_err(err)?,
        Err(_) => {}
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(err)?;
    }
    if fs::metadata(src).map_err(err)?.is_dir() {
        copy_tree(src, &target).map_err(err)?;
        own_tree(&target, owner).map_err(err)?;
    } else {
        copy_file(src, &target).map_err(err)?;
        own(&target, owner).map_err(err)?;
    }
    Ok(format!("copied {} -> {dest}", src.display()))
}

pub const CHAND_LABEL: &str = "org.beringia.chand";
const CHAND_LIBEXEC: &str = "usr/local/libexec/beringia";

/// The daemon's LaunchDaemon property list, as Python's plistlib wrote it (keys sorted, tabs): started at boot,
/// started again when it exits, sessions that name no user as `user`. ProcessType Interactive: without it launchd
/// gives a daemon its default limits on CPU and I/O, and under load (the minute after a login) a command asked for
/// over the channel waits tens of seconds for its turn.
pub fn chand_plist(user: &str) -> String {
    let log = format!("/var/tmp/{CHAND_LABEL}.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>KeepAlive</key>
	<true/>
	<key>Label</key>
	<string>{CHAND_LABEL}</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>ProgramArguments</key>
	<array>
		<string>/{CHAND_LIBEXEC}/beringia-chand</string>
		<string>-u</string>
		<string>{user}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>StandardErrorPath</key>
	<string>{log}</string>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>ThrottleInterval</key>
	<integer>5</integer>
</dict>
</plist>
"#
    )
}

fn valid_user(user: &str) -> bool {
    let mut c = user.chars();
    matches!(c.next(), Some(f) if f.is_ascii_alphanumeric() || f == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

/// `chan-daemon`: PROGRAM (tools/beringia/build.sh's beringia-chand, a Mach-O) to /usr/local/libexec/beringia/ in the
/// image and its LaunchDaemon org.beringia.chand; it holds /dev/beringia-chan (native/macos/kexts/BeringiaChannel) and
/// runs what Linux's beringia asks for, a session that names no user as `user` (the golden image's account). Its log
/// is /var/tmp/org.beringia.chand.log (tools/debug/run-files.sh reads it after a run).
pub fn chan_daemon(program: &Path, mount: &Path, user: &str, owner: Owner) -> Result<String, String> {
    if !valid_user(user) {
        return Err(format!("bad user name {user:?}"));
    }
    let mut magic = [0u8; 4];
    let read = File::open(program).and_then(|mut f| f.read_exact(&mut magic));
    if !program.is_file() || read.is_err() {
        return Err(format!("no program {} (tools/beringia/build.sh)", program.display()));
    }
    if magic != [0xcf, 0xfa, 0xed, 0xfe] && magic != [0xca, 0xfe, 0xba, 0xbe] {
        return Err(format!(
            "{} is not a Mach-O program (tools/beringia/build.sh builds one)",
            program.display()
        ));
    }
    system_volume(mount)?;
    let err = |e: io::Error| e.to_string();
    let libexec = mount.join(CHAND_LIBEXEC);
    fs::create_dir_all(&libexec).map_err(err)?;
    let target = libexec.join("beringia-chand");
    fs::copy(program, &target).map_err(err)?;
    lchown(&target, Some(owner.uid), Some(owner.gid)).map_err(err)?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).map_err(err)?;
    let path = mount.join("Library/LaunchDaemons").join(format!("{CHAND_LABEL}.plist"));
    fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
    fs::write(&path, chand_plist(user)).map_err(err)?;
    // launchd refuses a daemon's plist not owned by root or writable by others
    lchown(&path, Some(owner.uid), Some(owner.gid)).map_err(err)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).map_err(err)?;
    Ok(format!(
        "chan-daemon: {CHAND_LABEL} -> /{CHAND_LIBEXEC}/beringia-chand, sessions as {user}, log /var/tmp/{CHAND_LABEL}.log"
    ))
}
