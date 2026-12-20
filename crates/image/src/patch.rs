// SPDX-License-Identifier: GPL-2.0-only
//! Changes to a mounted system image that the entries and the experiments make per run (`beringia image patch`),
//! with the mount point last so that they fit `beringia experiment --image-patch` (which appends it):
//!   - `copy-into SRC DEST MNT`: a file or a tree into the image (was tools/disk/copy-into.py);
//!   - `chan-daemon [--user NAME] PROGRAM MNT`: beringia-chand, macOS's end of the console channel, as a root
//!     LaunchDaemon (was tools/disk/chan-daemon.py);
//!   - `tcc-grant [--user] SERVICE CLIENT MNT`: a program allowed a TCC service by path (was tools/disk/tcc-grant.py);
//!   - the jobs of the tests and demos ([`crate::jobs`]), the system settings and Remote Login ([`crate::settings`]),
//!     the account ([`crate::account`]).
//!
//! The entries ran them as Python on every start; a customer's machine needs no Python for them now.
use std::fs::{self, File, FileTimes};
use std::io::{self, Read};
use std::os::unix::fs::{lchown, symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Who the written files belong to: root:wheel in an image (`ROOT`); a test's own ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

pub const ROOT: Owner = Owner { uid: 0, gid: 0 };

pub(crate) fn system_volume(mount: &Path) -> Result<(), String> {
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

/// chown -R: `owner` for the tree, links themselves included; modes as they are.
pub(crate) fn chown_tree(path: &Path, owner: Owner) -> io::Result<()> {
    lchown(path, Some(owner.uid), Some(owner.gid))?;
    if fs::symlink_metadata(path)?.is_dir() {
        for e in fs::read_dir(path)? {
            chown_tree(&e?.path(), owner)?;
        }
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
/// Where the image patches put programs.
pub(crate) const LIBEXEC: &str = CHAND_LIBEXEC;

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

pub(crate) fn valid_user(user: &str) -> bool {
    let mut c = user.chars();
    matches!(c.next(), Some(f) if f.is_ascii_alphanumeric() || f == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

/// Who the console channel's sessions run as when they name no user: the image's account ([`crate::account::find`]);
/// root while there is none (an image at its first start, in macOS's own setup: no other account could run them, and
/// what watches the boot asks through such a session). A name the daemon's property list cannot carry (a record made
/// by hand) is root's too.
pub fn session_user(found: Option<(String, Owner)>) -> String {
    match found {
        Some((name, _)) if valid_user(&name) => name,
        _ => "root".to_string(),
    }
}

/// Whose the shared folders are (`fs-mount`, `windows-share`): the one named, else the image's account (the one its
/// user made, or the warmed image's beringia). None yet is an error: the folders are mounted for an account.
pub fn folders_user(given: Option<String>, found: Option<(String, Owner)>) -> Result<String, String> {
    match (given, found) {
        (Some(u), _) => Ok(u),
        (None, Some((name, _))) => Ok(name),
        (None, None) => {
            Err("no account in the image yet: finish macOS's setup in the window first, or name one with --user".into())
        }
    }
}

/// `chan-daemon`: PROGRAM (`cargo xtask macos chand`'s beringia-chand, a Mach-O) to /usr/local/libexec/beringia/ in
/// the image and its LaunchDaemon org.beringia.chand; it holds /dev/beringia-chan (native/macos/kexts/BeringiaChannel)
/// and runs what Linux's beringia asks for, a session that names no user as `user` (the golden image's account). Its
/// log is /var/tmp/org.beringia.chand.log (tools/debug/run-files.sh reads it after a run).
pub fn chan_daemon(program: &Path, mount: &Path, user: &str, owner: Owner) -> Result<String, String> {
    if !valid_user(user) {
        return Err(format!("bad user name {user:?}"));
    }
    macho(program, "cargo xtask macos chand")?;
    system_volume(mount)?;
    install(program, "beringia-chand", mount, owner)?;
    launchd_plist(
        mount,
        &format!("Library/LaunchDaemons/{CHAND_LABEL}.plist"),
        &chand_plist(user),
        owner,
    )?;
    Ok(format!(
        "chan-daemon: {CHAND_LABEL} -> /{CHAND_LIBEXEC}/beringia-chand, sessions as {user}, log /var/tmp/{CHAND_LABEL}.log"
    ))
}

/// PROGRAM, if it is a Mach-O program (`how` builds it).
pub(crate) fn macho(program: &Path, how: &str) -> Result<(), String> {
    let mut magic = [0u8; 4];
    let read = File::open(program).and_then(|mut f| f.read_exact(&mut magic));
    if !program.is_file() || read.is_err() {
        return Err(format!("no program {} ({how})", program.display()));
    }
    if magic != [0xcf, 0xfa, 0xed, 0xfe] && magic != [0xca, 0xfe, 0xba, 0xbe] {
        return Err(format!(
            "{} is not a Mach-O program ({how} builds one)",
            program.display()
        ));
    }
    Ok(())
}

/// PROGRAM to /usr/local/libexec/beringia/NAME in the image, 0755.
pub(crate) fn install(program: &Path, name: &str, mount: &Path, owner: Owner) -> Result<(), String> {
    let err = |e: io::Error| e.to_string();
    let libexec = mount.join(CHAND_LIBEXEC);
    fs::create_dir_all(&libexec).map_err(err)?;
    let target = libexec.join(name);
    fs::copy(program, &target).map_err(err)?;
    lchown(&target, Some(owner.uid), Some(owner.gid)).map_err(err)?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).map_err(err)
}

/// A launchd property list at REL in the image: launchd refuses one not owned by root or writable by others.
fn launchd_plist(mount: &Path, rel: &str, text: &str, owner: Owner) -> Result<(), String> {
    let err = |e: io::Error| e.to_string();
    let path = mount.join(rel);
    fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
    fs::write(&path, text).map_err(err)?;
    lchown(&path, Some(owner.uid), Some(owner.gid)).map_err(err)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).map_err(err)
}

pub const DISPLAYS_LABEL: &str = "org.beringia.displays";

/// beringia-displays-agent's LaunchAgent property list: in the user's (Aqua) session only, where it has a window
/// server connection, makes display 2 and moves windows through Accessibility; started again when it exits.
pub fn displays_plist() -> String {
    let log = format!("/var/tmp/{DISPLAYS_LABEL}.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>KeepAlive</key>
	<true/>
	<key>Label</key>
	<string>{DISPLAYS_LABEL}</string>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>ProgramArguments</key>
	<array>
		<string>/{CHAND_LIBEXEC}/beringia-displays-agent</string>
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

/// `displays-agent`: PROGRAM (`cargo xtask macos`'s beringia-displays-agent) to /usr/local/libexec/beringia/ in the
/// image and its LaunchAgent org.beringia.displays (the borderless windows' end in macOS: display 2, the window list,
/// the moves), allowed Accessibility before the image boots ([`tcc_grant`]: by path, not the MDM way,
/// docs/current-issues.md), and one Space across the displays for `account` ([`spans_displays`]).
///
/// An image whose user sets macOS up has neither a TCC database (tccd makes it at the first boot) nor an account (the
/// user makes it in Setup Assistant) at its first start: the program and the LaunchAgent go in all the same, and the
/// text says what waits for the next start. That is no error: the desktop window works without the agent, and the
/// borderless mode (which needs it) says so itself.
pub fn displays_agent(
    program: &Path,
    mount: &Path,
    owner: Owner,
    account: Option<(String, Owner)>,
) -> Result<String, String> {
    macho(program, "cargo xtask macos")?;
    system_volume(mount)?;
    install(program, "beringia-displays-agent", mount, owner)?;
    launchd_plist(
        mount,
        &format!("Library/LaunchAgents/{DISPLAYS_LABEL}.plist"),
        &displays_plist(),
        owner,
    )?;
    let grant = if mount.join(TCC_DB).is_file() {
        tcc_grant(
            mount,
            "kTCCServiceAccessibility",
            &format!("/{CHAND_LIBEXEC}/beringia-displays-agent"),
        )?
    } else {
        "grant pending: no TCC database yet (granted on the next start)".to_string()
    };
    let spans = match account {
        None => "spans-displays pending: no account yet (set on the next start)".to_string(),
        Some((name, _)) if !valid_user(&name) => {
            format!("spans-displays skipped: the account's name {name:?} is not one a path can be made of")
        }
        Some((name, _)) if !mount.join("Users").join(&name).is_dir() => {
            format!("spans-displays pending: no home of {name} yet (set on the next start)")
        }
        // a preference file of the user's that cannot be read or written does not end the start
        Some((name, user)) => {
            spans_displays(mount, &name, user).unwrap_or_else(|e| format!("spans-displays skipped: {e}"))
        }
    };
    Ok(format!(
        "displays-agent: {DISPLAYS_LABEL} -> /{CHAND_LIBEXEC}/beringia-displays-agent, the user's session, log \
         /var/tmp/{DISPLAYS_LABEL}.log\n{grant}\n{spans}"
    ))
}

/// The warmed golden image's account (beringia image warm makes it: uid 501, staff). An image whose user sets macOS up
/// has the account its user made: [`crate::account::find`].
pub const ACCOUNT: Owner = Owner { uid: 501, gid: 20 };

/// The system TCC database in the image, where tccd keeps what it allows each program; its MDM grants are rows of the
/// same `access` table (ghidra-dump/tccd/TCCDMDMPolicyOverride__updateDatabaseForPolicyAuthorizationRecord_service_.c
/// :152, INSERT OR REPLACE INTO access).
pub const TCC_DB: &str = "Library/Application Support/com.apple.TCC/TCC.db";

/// `service` allowed to the program at `client` before the image boots: a row of the system TCC database for a path
/// client (client_type 1) without a code requirement, allowed (auth_value 2) and set by the system (auth_reason 4),
/// as tccd keeps a grant. It does not ask the user.
pub fn tcc_grant(mount: &Path, service: &str, client: &str) -> Result<String, String> {
    let path = mount.join(TCC_DB);
    if !path.is_file() {
        return Err(format!(
            "no TCC database at {} (has the image booted once?)",
            path.display()
        ));
    }
    grant(&path, service, client, "system")
}

/// [`tcc_grant`] in `account`'s own database (Users/ACCOUNT/Library/Application Support/com.apple.TCC/TCC.db), which
/// tccd reads for a client in the user's (Aqua) session: a ScreenCapture request from an Aqua LaunchAgent is one. The
/// golden image has the account (gui-user) but no user database: it is made from a copy of the system one (the same
/// schema), the account's (`owner`), the folder 0700. Only for probes on a run's disk copy, never for a golden image.
pub fn tcc_grant_user(
    mount: &Path,
    service: &str,
    client: &str,
    account: &str,
    owner: Owner,
) -> Result<String, String> {
    let home = mount.join("Users").join(account);
    if !valid_user(account) || !home.is_dir() {
        return Err(format!(
            "no account {account} in the image (beringia image patch gui-user first)"
        ));
    }
    let path = home.join(TCC_DB);
    if !path.is_file() {
        let system = mount.join(TCC_DB);
        if !system.is_file() {
            return Err(format!(
                "no system TCC database at {} to seed the user one from",
                system.display()
            ));
        }
        let err = |e: io::Error| format!("{}: {e}", path.display());
        let dir = path.parent().unwrap_or(&home);
        fs::create_dir_all(dir).map_err(err)?;
        fs::copy(&system, &path).map_err(err)?;
        for p in [dir, path.as_path()] {
            lchown(p, Some(owner.uid), Some(owner.gid)).map_err(err)?;
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(err)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).map_err(err)?;
    }
    grant(&path, service, client, "user")
}

fn grant(path: &Path, service: &str, client: &str, which: &str) -> Result<String, String> {
    if !service.starts_with("kTCCService") || !client.starts_with('/') {
        return Err(format!("bad service {service:?} or client {client:?}"));
    }
    let db = crate::sqlite::Db::open(path, false)?;
    let cols: Vec<String> = db
        .query("PRAGMA table_info(access)", &[])?
        .into_iter()
        .map(|r| r[1].clone())
        .collect();
    for c in [
        "service",
        "client",
        "client_type",
        "auth_value",
        "auth_reason",
        "auth_version",
        "csreq",
        "flags",
    ] {
        if !cols.iter().any(|k| k == c) {
            return Err(format!("unexpected access table: {cols:?}"));
        }
    }
    db.query(
        "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, csreq, \
         flags) VALUES (?1, ?2, 1, 2, 4, 1, NULL, 0)",
        &[service, client],
    )?;
    let n = db.query(
        "SELECT count(*) FROM access WHERE service = ?1 AND client = ?2",
        &[service, client],
    )?;
    Ok(format!(
        "tcc: {service} allowed for {client} ({} row, {which} database)",
        n[0][0]
    ))
}

/// One Space across the displays for `account` ("Displays have separate Spaces" off): com.apple.spaces
/// spans-displays = true in its preferences, the file's other keys kept, written before its login (WindowServer reads
/// it then; a logout panics XNU, docs/current-issues.md). With separate Spaces a window across two displays is drawn
/// on one of them only, and the borderless mode's drag from the desktop window to display 2 needs it on both (run
/// 20261214-233716).
pub fn spans_displays(mount: &Path, account: &str, owner: Owner) -> Result<String, String> {
    let home = mount.join("Users").join(account);
    if !valid_user(account) || !home.is_dir() {
        return Err(format!("no account {account:?} in the image"));
    }
    let err = |e: io::Error| e.to_string();
    let prefs = home.join("Library/Preferences");
    for d in [home.join("Library"), prefs.clone()] {
        if !d.is_dir() {
            fs::create_dir(&d).map_err(err)?;
            lchown(&d, Some(owner.uid), Some(owner.gid)).map_err(err)?;
            fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).map_err(err)?;
        }
    }
    let path = prefs.join("com.apple.spaces.plist");
    let mut v = if path.is_file() {
        plist::Value::from_file(&path).map_err(|e| format!("{}: {e}", path.display()))?
    } else {
        plist::Value::Dictionary(plist::Dictionary::new())
    };
    let d = v
        .as_dictionary_mut()
        .ok_or_else(|| format!("{}: not a dictionary", path.display()))?;
    d.insert("spans-displays".into(), plist::Value::Boolean(true));
    let keys = d.len();
    let tmp = prefs.join("com.apple.spaces.plist.new");
    v.to_file_binary(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    lchown(&tmp, Some(owner.uid), Some(owner.gid)).map_err(err)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(err)?;
    fs::rename(&tmp, &path).map_err(err)?;
    Ok(format!("spans-displays: on for {account} ({keys} keys)"))
}
