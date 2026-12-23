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

pub fn tcc_grant_bundle(mount: &Path, service: &str, bundle_id: &str) -> Result<String, String> {
    let path = mount.join(TCC_DB);
    if !path.is_file() {
        return Err(format!("no TCC database at {} in the image", path.display()));
    }
    grant_with_type(&path, service, bundle_id, 0, "system")
}

fn grant(path: &Path, service: &str, client: &str, which: &str) -> Result<String, String> {
    if !client.starts_with('/') {
        return Err(format!("bad service {service:?} or client {client:?}"));
    }
    grant_with_type(path, service, client, 1, which)
}

fn grant_with_type(path: &Path, service: &str, client: &str, client_type: u32, which: &str) -> Result<String, String> {
    if !service.starts_with("kTCCService") || client.is_empty() {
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
    let ct = client_type.to_string();
    db.query(
        "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, csreq, \
         flags) VALUES (?1, ?2, CAST(?3 AS INTEGER), 2, 4, 1, NULL, 0)",
        &[service, client, &ct],
    )?;
    let n = db.query(
        "SELECT count(*) FROM access WHERE service = ?1 AND client = ?2 AND client_type = CAST(?3 AS INTEGER)",
        &[service, client, &ct],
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

/// Unified macOS guest agent bundle (`BeringiaAgent.app`, v0.3.0 / 6.2) consolidating the 5 legacy launchd jobs
/// (`beringia-chand`, `beringia-mount`, `beringia-displays-agent`, `pmset awake`, `defaults nosaver`) into one binary
/// and 2 plists (`org.beringia.agent` LaunchDaemon + `org.beringia.agent.gui` LaunchAgent).
pub const AGENT_BUNDLE_ID: &str = "org.beringia.agent";
pub const AGENT_DAEMON_LABEL: &str = "org.beringia.agent";
pub const AGENT_GUI_LABEL: &str = "org.beringia.agent.gui";
pub const AGENT_BUNDLE_REL: &str = "Library/Application Support/Beringia/BeringiaAgent.app";
pub const AGENT_EXEC_PATH: &str =
    "/Library/Application Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent";

/// Legacy plists superseded by `org.beringia.agent` + `org.beringia.agent.gui`.
const LEGACY_PLISTS: [&str; 5] = [
    "Library/LaunchDaemons/org.beringia.chand.plist",
    "Library/LaunchDaemons/org.beringia.fs.plist",
    "Library/LaunchDaemons/org.beringia.awake.plist",
    "Library/LaunchAgents/org.beringia.displays.plist",
    "Library/LaunchAgents/org.beringia.nosaver.plist",
];

fn agent_info_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>Beringia Agent</string>
	<key>CFBundleExecutable</key>
	<string>beringia-agent</string>
	<key>CFBundleIconFile</key>
	<string>BeringiaAgent</string>
	<key>CFBundleIdentifier</key>
	<string>{AGENT_BUNDLE_ID}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Beringia Agent</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{}</string>
	<key>CFBundleVersion</key>
	<string>{}</string>
	<key>LSBackgroundOnly</key>
	<true/>
	<key>LSUIElement</key>
	<true/>
</dict>
</plist>
"#,
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_VERSION"),
    )
}

/// Wrap the 256×256 Beringia PNG inside a valid Apple ICNS container (`icns` + `ic08` chunk) so macOS System Settings
/// displays the real Beringia icon instead of the default black `exec` box.
fn agent_icns_bytes() -> Vec<u8> {
    let png = beringia_icon::WINDOW_PNG;
    let chunk_len = (8 + png.len()) as u32;
    let total_len = 8 + chunk_len;
    let mut out = Vec::with_capacity(total_len as usize);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(b"ic08");
    out.extend_from_slice(&chunk_len.to_be_bytes());
    out.extend_from_slice(png);
    out
}

pub fn agent_daemon_plist(user: &str, drives: &[String], trim: bool, tz: Option<&str>) -> String {
    let log = format!("/var/tmp/{AGENT_DAEMON_LABEL}.log");
    let mut args = format!(
        "\t\t<string>{AGENT_EXEC_PATH}</string>\n\t\t<string>--daemon</string>\n\t\t<string>-u</string>\n\t\t<string>{user}</string>"
    );
    if !drives.is_empty() {
        args.push_str(&format!(
            "\n\t\t<string>--drives</string>\n\t\t<string>{}</string>",
            drives.join(",")
        ));
    }
    if trim {
        args.push_str("\n\t\t<string>--trim</string>");
    }
    if let Some(z) = tz.filter(|s| !s.is_empty() && !s.contains("..") && !s.starts_with('/')) {
        args.push_str(&format!("\n\t\t<string>--tz</string>\n\t\t<string>{z}</string>"));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AssociatedBundleIdentifiers</key>
	<array>
		<string>{AGENT_BUNDLE_ID}</string>
	</array>
	<key>ExitTimeOut</key>
	<integer>30</integer>
	<key>KeepAlive</key>
	<true/>
	<key>Label</key>
	<string>{AGENT_DAEMON_LABEL}</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>ProgramArguments</key>
	<array>
{args}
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

pub fn agent_gui_plist() -> String {
    let log = format!("/var/tmp/{AGENT_GUI_LABEL}.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AssociatedBundleIdentifiers</key>
	<array>
		<string>{AGENT_BUNDLE_ID}</string>
	</array>
	<key>KeepAlive</key>
	<true/>
	<key>Label</key>
	<string>{AGENT_GUI_LABEL}</string>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>ProgramArguments</key>
	<array>
		<string>{AGENT_EXEC_PATH}</string>
		<string>--gui</string>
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

/// `guest-agent`: install the unified `beringia-agent` Mach-O inside `BeringiaAgent.app`, write its two launchd
/// jobs (`org.beringia.agent` LaunchDaemon + `org.beringia.agent.gui` LaunchAgent), remove the 5 legacy plists,
/// grant Accessibility in TCC when present, and enable `spans-displays` for `account`.
#[allow(clippy::too_many_arguments)]
pub fn guest_agent(
    program: &Path,
    mount: &Path,
    user: &str,
    drives: &[String],
    trim: bool,
    tz: Option<&str>,
    owner: Owner,
    account: Option<(String, Owner)>,
) -> Result<String, String> {
    if !valid_user(user) {
        return Err(format!("bad user name {user:?}"));
    }
    for d in drives {
        let mut c = d.chars();
        let ok = matches!(c.next(), Some(f) if f.is_ascii_alphanumeric())
            && d.len() <= 31
            && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '.' | '-'));
        if !ok {
            return Err(format!("guest-agent: bad drive name {d:?}"));
        }
    }
    macho(program, "cargo xtask macos guest-agent")?;
    system_volume(mount)?;

    let err = |e: io::Error| e.to_string();
    let app_dir = mount.join(AGENT_BUNDLE_REL);
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let res_dir = contents.join("Resources");
    fs::create_dir_all(&macos_dir).map_err(err)?;
    fs::create_dir_all(&res_dir).map_err(err)?;

    let exec_target = macos_dir.join("beringia-agent");
    fs::copy(program, &exec_target).map_err(err)?;
    fs::set_permissions(&exec_target, fs::Permissions::from_mode(0o755)).map_err(err)?;

    let info_path = contents.join("Info.plist");
    fs::write(&info_path, agent_info_plist()).map_err(err)?;
    fs::set_permissions(&info_path, fs::Permissions::from_mode(0o644)).map_err(err)?;

    let icns_path = res_dir.join("BeringiaAgent.icns");
    fs::write(&icns_path, agent_icns_bytes()).map_err(err)?;
    fs::set_permissions(&icns_path, fs::Permissions::from_mode(0o644)).map_err(err)?;

    own_tree(&app_dir, owner).map_err(err)?;

    // Backward-compatible symlink so any host script invoking `/usr/local/libexec/beringia/beringia-displays-agent --ctl`
    // seamlessly reaches `beringia-agent --ctl`.
    let libexec = mount.join(CHAND_LIBEXEC);
    fs::create_dir_all(&libexec).map_err(err)?;
    let compat = libexec.join("beringia-displays-agent");
    let _ = fs::remove_file(&compat);
    let _ = symlink(AGENT_EXEC_PATH, &compat);

    // Remove the 5 legacy plists so macOS Login Items & Background Activity shows only Beringia Agent.
    for rel in LEGACY_PLISTS {
        let p = mount.join(rel);
        if p.exists() || fs::symlink_metadata(&p).is_ok() {
            let _ = fs::remove_file(&p);
        }
    }

    // Only pass --drives when an account already exists (mirrors `fs-mount --if-account`).
    let active_drives: &[String] = if account.is_some() { drives } else { &[] };
    launchd_plist(
        mount,
        &format!("Library/LaunchDaemons/{AGENT_DAEMON_LABEL}.plist"),
        &agent_daemon_plist(user, active_drives, trim, tz),
        owner,
    )?;
    launchd_plist(
        mount,
        &format!("Library/LaunchAgents/{AGENT_GUI_LABEL}.plist"),
        &agent_gui_plist(),
        owner,
    )?;

    let grant = if mount.join(TCC_DB).is_file() {
        // Because beringia-agent lives inside BeringiaAgent.app (CFBundleIdentifier = org.beringia.agent),
        // macOS tccd evaluates Accessibility against the bundle ID (client_type = 0) rather than the Mach-O path.
        // Grant both bundle ID (client_type = 0) and executable path (client_type = 1) so AXIsProcessTrusted()
        // succeeds immediately without a TCC prompt.
        let g_bundle = tcc_grant_bundle(mount, "kTCCServiceAccessibility", AGENT_BUNDLE_ID)?;
        let g_path = tcc_grant(mount, "kTCCServiceAccessibility", AGENT_EXEC_PATH)?;
        format!("{g_bundle}\n{g_path}")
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
        Some((name, u)) => spans_displays(mount, &name, u).unwrap_or_else(|e| format!("spans-displays skipped: {e}")),
    };
    let drives_note = if active_drives.is_empty() {
        "no drives".to_string()
    } else {
        format!("drives {}", active_drives.join(","))
    };
    Ok(format!(
        "guest-agent: {AGENT_DAEMON_LABEL} + {AGENT_GUI_LABEL} -> {AGENT_EXEC_PATH}, user {user}, {drives_note}\n{grant}\n{spans}"
    ))
}

#[cfg(test)]
mod guest_agent_tests {
    use super::*;

    #[test]
    fn guest_agent_installs_bundle_two_plists_and_cleans_legacy_five() {
        let dir = std::env::temp_dir().join(format!("beringia-ga-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mnt = dir.join("mnt");
        fs::create_dir_all(mnt.join("System/Library")).unwrap();
        fs::create_dir_all(mnt.join("Users/alice")).unwrap();
        // Seed all 5 legacy plists to verify automatic cleanup.
        for rel in LEGACY_PLISTS {
            let p = mnt.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "<plist/>").unwrap();
        }
        // Seed a minimal macOS TCC.db so we verify both bundle ID (client_type=0) and path (client_type=1) grants.
        let tcc_path = mnt.join(TCC_DB);
        fs::create_dir_all(tcc_path.parent().unwrap()).unwrap();
        {
            let db = crate::sqlite::Db::open(&tcc_path, true).unwrap();
            db.query(
                "CREATE TABLE access (service TEXT NOT NULL, client TEXT NOT NULL, client_type INTEGER NOT NULL, \
                 auth_value INTEGER NOT NULL, auth_reason INTEGER NOT NULL, auth_version INTEGER NOT NULL, \
                 csreq BLOB, flags INTEGER, PRIMARY KEY (service, client, client_type))",
                &[],
            )
            .unwrap();
        }
        // Create a dummy Mach-O binary.
        let prog = dir.join("beringia-agent");
        fs::write(&prog, [0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0]).unwrap();

        let me = Owner {
            uid: unsafe { libc::geteuid() },
            gid: unsafe { libc::getegid() },
        };
        let out = guest_agent(
            &prog,
            &mnt,
            "alice",
            &["C".into(), "D".into()],
            true,
            Some("Asia/Shanghai"),
            me,
            Some(("alice".into(), me)),
        )
        .unwrap();
        assert!(out.contains("org.beringia.agent + org.beringia.agent.gui"), "{out}");
        assert!(out.contains("drives C,D"), "{out}");

        // Bundle structure + valid ICNS + Info.plist
        let app = mnt.join(AGENT_BUNDLE_REL);
        assert!(app.join("Contents/MacOS/beringia-agent").is_file());
        let info = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(info.contains("<string>org.beringia.agent</string>"));
        let icns = fs::read(app.join("Contents/Resources/BeringiaAgent.icns")).unwrap();
        assert_eq!(&icns[0..4], b"icns");
        assert_eq!(&icns[8..12], b"ic08");

        // Only 2 launchd plists remain, both carrying AssociatedBundleIdentifiers
        let daemon = fs::read_to_string(mnt.join("Library/LaunchDaemons/org.beringia.agent.plist")).unwrap();
        assert!(daemon.contains("AssociatedBundleIdentifiers"));
        assert!(daemon.contains("--daemon"));
        assert!(daemon.contains("C,D"));
        assert!(daemon.contains("--trim"));
        assert!(daemon.contains("Asia/Shanghai"));
        let gui = fs::read_to_string(mnt.join("Library/LaunchAgents/org.beringia.agent.gui.plist")).unwrap();
        assert!(gui.contains("AssociatedBundleIdentifiers"));
        assert!(gui.contains("--gui"));

        // All 5 legacy plists removed
        for rel in LEGACY_PLISTS {
            assert!(!mnt.join(rel).exists(), "legacy plist still exists: {rel}");
        }
        // Compat symlink exists
        assert!(mnt
            .join("usr/local/libexec/beringia/beringia-displays-agent")
            .symlink_metadata()
            .is_ok());

        // TCC database contains BOTH bundle ID (client_type=0) and executable path (client_type=1) grants
        let db = crate::sqlite::Db::open(&tcc_path, false).unwrap();
        let rows = db
            .query(
                "SELECT client, client_type, auth_value FROM access WHERE service = 'kTCCServiceAccessibility' ORDER BY client_type",
                &[],
            )
            .unwrap();
        assert_eq!(
            rows,
            vec![
                vec![AGENT_BUNDLE_ID.to_string(), "0".to_string(), "2".to_string()],
                vec![AGENT_EXEC_PATH.to_string(), "1".to_string(), "2".to_string()],
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
