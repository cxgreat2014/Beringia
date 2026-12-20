// SPDX-License-Identifier: GPL-2.0-only
//! launchd jobs the tests, the demos and the bring-up experiments put into a run's image (`beringia image patch
//! probe-daemon|fs-mount|windows-share`). Moved from tools/disk/probe-daemon.py, fs-mount.py and windows-share.py
//! (migration step 6). Each program goes to /usr/local/libexec/beringia/ and its job's log is /var/tmp/LABEL.log
//! (tools/debug/run-files.sh reads them after a run).
use std::fs;
use std::io;
use std::os::unix::fs::{lchown, PermissionsExt};
use std::path::{Path, PathBuf};

use plist::{Dictionary, Value};

use crate::patch::{install, macho, system_volume, valid_user, Owner, LIBEXEC};

/// The session types launchctl(1) -S names for a per-user launchd ("Relevant sessions are Aqua (the default),
/// Background and LoginWindow"). A misspelt one would load the agent into no session at all.
pub const SESSIONS: [&str; 3] = ["Aqua", "LoginWindow", "Background"];

/// A probe's job, as `probe-daemon`'s words give it:
///
/// `probe-daemon [--agent | --aqua | --session NAME] [--keepalive | --interval SECONDS] LABEL PROGRAM [ARG...] MNT`
///
/// - a LaunchDaemon (root, at boot) without a session; with `--agent` a LaunchAgent in the loginwindow and Aqua
///   sessions (it can open windows; two instances run, one log), `--aqua` the user's (Aqua) session only (after a
///   login; one instance), `--session NAME` one session type (LoginWindow agents run as root, before a login);
/// - `--keepalive` (agents only): KeepAlive {Crashed: true}, ThrottleInterval 10: started again after a crash, not after
///   an ordinary exit (exit 3 for a missing grant, 8 for a missing host);
/// - `--interval SECONDS`: StartInterval and ThrottleInterval SECONDS, for a probe that snapshots and exits (launchd
///   spawns a job at most once every 10 s unless ThrottleInterval says otherwise, launchd.plist(5)).
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    pub sessions: Option<Vec<String>>,
    pub keepalive: bool,
    pub interval: Option<u32>,
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub mount: PathBuf,
}

pub const PROBE_USAGE: &str =
    "probe-daemon [--agent | --aqua | --session NAME] [--keepalive | --interval SECONDS] LABEL PROGRAM [ARG...] MNT";

impl Probe {
    /// The options and operands of `probe-daemon`'s words, or what is wrong with them.
    pub fn parse(words: &[String]) -> Result<Probe, String> {
        let mut w = words;
        let (mut sessions, mut keepalive, mut interval) = (None::<Vec<String>>, false, None::<u32>);
        while let Some(flag) = w.first().map(String::as_str) {
            if !matches!(flag, "--agent" | "--aqua" | "--session" | "--keepalive" | "--interval") {
                break;
            }
            w = &w[1..];
            if matches!(flag, "--agent" | "--aqua" | "--session") && sessions.is_some() {
                return Err("one of --agent, --aqua and --session, once".into());
            }
            match flag {
                "--agent" => sessions = Some(vec!["LoginWindow".into(), "Aqua".into()]),
                "--aqua" => sessions = Some(vec!["Aqua".into()]),
                "--keepalive" => keepalive = true,
                "--session" => {
                    let Some(s) = w.first().filter(|s| SESSIONS.contains(&s.as_str())) else {
                        return Err(format!("--session takes one of {}", SESSIONS.join(", ")));
                    };
                    sessions = Some(vec![s.clone()]);
                    w = &w[1..];
                }
                _ => {
                    let n = w
                        .first()
                        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|n| *n >= 1)
                        .ok_or("--interval takes a whole number of seconds, at least 1")?;
                    interval = Some(n);
                    w = &w[1..];
                }
            }
        }
        if keepalive && sessions.is_none() {
            return Err("--keepalive is for an agent (--agent, --aqua or --session)".into());
        }
        if keepalive && interval.is_some() {
            return Err("--keepalive keeps a program running, --interval starts again one that exits: not both".into());
        }
        if w.len() < 3 {
            return Err(format!("usage: {PROBE_USAGE}"));
        }
        let label = w[0].clone();
        let good = !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        if !good || label.starts_with("com.apple.") {
            return Err(format!("bad label {label:?}"));
        }
        Ok(Probe {
            sessions,
            keepalive,
            interval,
            label,
            program: PathBuf::from(&w[1]),
            args: w[2..w.len() - 1].to_vec(),
            mount: PathBuf::from(&w[w.len() - 1]),
        })
    }

    fn name(&self) -> String {
        self.program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn log(&self) -> String {
        format!("/var/tmp/{}.log", self.label)
    }

    /// The launchd job: a LaunchDaemon's, or a LaunchAgent's when it has sessions (keys in plistlib's sorted order).
    pub fn job(&self) -> Dictionary {
        let mut argv = vec![Value::String(format!("/{LIBEXEC}/{}", self.name()))];
        argv.extend(self.args.iter().cloned().map(Value::String));
        let mut j = Dictionary::new();
        if self.keepalive {
            let mut k = Dictionary::new();
            k.insert("Crashed".into(), Value::Boolean(true));
            j.insert("KeepAlive".into(), Value::Dictionary(k));
        }
        j.insert("Label".into(), Value::String(self.label.clone()));
        if let Some(s) = &self.sessions {
            j.insert(
                "LimitLoadToSessionType".into(),
                Value::Array(s.iter().cloned().map(Value::String).collect()),
            );
        }
        j.insert("ProgramArguments".into(), Value::Array(argv));
        j.insert("RunAtLoad".into(), Value::Boolean(true));
        if let Some(n) = self.interval {
            j.insert("StartInterval".into(), Value::Integer(n.into()));
        }
        j.insert("StandardErrorPath".into(), Value::String(self.log()));
        j.insert("StandardOutPath".into(), Value::String(self.log()));
        if let Some(n) = self.interval {
            j.insert("ThrottleInterval".into(), Value::Integer(n.into()));
        } else if self.keepalive {
            j.insert("ThrottleInterval".into(), Value::Integer(10.into()));
        }
        j
    }
}

/// "a daemon", or "an agent for S+S" for an agent's session types.
pub fn job_kind(sessions: Option<&[String]>) -> String {
    match sessions {
        None => "a daemon".into(),
        Some([]) => "an agent for no session type".into(),
        Some(s) => format!("an agent for {}", s.join("+")),
    }
}

/// `job_kind` of each launchd job the image at `mount` already has under `label`.
fn installed_kinds(mount: &Path, label: &str) -> Result<Vec<String>, String> {
    let mut kinds = Vec::new();
    for (folder, agent) in [("LaunchAgents", true), ("LaunchDaemons", false)] {
        let p = mount.join("Library").join(folder).join(format!("{label}.plist"));
        if !p.exists() {
            continue;
        }
        if !agent {
            kinds.push(job_kind(None));
            continue;
        }
        let v = Value::from_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let s: Vec<String> = match v.as_dictionary().and_then(|d| d.get("LimitLoadToSessionType")) {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_string().map(str::to_string)).collect(),
            _ => vec![],
        };
        kinds.push(job_kind(Some(&s)));
    }
    Ok(kinds)
}

/// A launchd job's property list (XML) at `rel` in the image, root's and 0644: launchd refuses one not owned by root or
/// writable by others.
fn write_job(mount: &Path, rel: &str, job: Dictionary, owner: Owner) -> Result<PathBuf, String> {
    let path = mount.join(rel);
    let e = |x: io::Error| format!("{}: {x}", path.display());
    fs::create_dir_all(path.parent().unwrap_or(mount)).map_err(e)?;
    Value::Dictionary(job)
        .to_file_xml(&path)
        .map_err(|x| format!("{}: {x}", path.display()))?;
    lchown(&path, Some(owner.uid), Some(owner.gid)).map_err(e)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).map_err(e)?;
    Ok(path)
}

/// `probe-daemon`: the probe's program into the image and its launchd job; the same install again is fine, one under a
/// label the image has for another session or as the other kind of job is refused (the label names the plist and the
/// log). An agent runs as its session's user, so its log is made beforehand, writable by everyone.
pub fn probe_daemon(p: &Probe, owner: Owner) -> Result<(PathBuf, String), String> {
    if !p.program.is_file() {
        return Err(format!("no program {}", p.program.display()));
    }
    system_volume(&p.mount)?;
    let kind = job_kind(p.sessions.as_deref());
    for old in installed_kinds(&p.mount, &p.label)? {
        if old != kind {
            let lw = p.sessions.as_deref() == Some(&["LoginWindow".to_string()][..]);
            return Err(format!(
                "{} is already {old} in this image; {kind} needs a label of its own (the label names the plist and the \
                 log){}",
                p.label,
                if lw { format!(", e.g. {}-lw", p.label) } else { String::new() }
            ));
        }
    }
    let name = p.name();
    install(&p.program, &name, &p.mount, owner)?;
    let agent = p.sessions.is_some();
    if agent {
        let log = p.mount.join(format!("private{}", p.log()));
        let e = |x: io::Error| format!("{}: {x}", log.display());
        fs::create_dir_all(log.parent().unwrap_or(&p.mount)).map_err(e)?;
        fs::OpenOptions::new().create(true).append(true).open(&log).map_err(e)?;
        fs::set_permissions(&log, fs::Permissions::from_mode(0o666)).map_err(e)?;
    }
    let folder = if agent { "LaunchAgents" } else { "LaunchDaemons" };
    let path = write_job(&p.mount, &format!("Library/{folder}/{}.plist", p.label), p.job(), owner)?;
    let said = format!(
        "probe {} ({}): /{LIBEXEC}/{name} {} -> {}",
        p.label,
        if agent { "agent" } else { "daemon" },
        p.args.join(" "),
        p.log()
    );
    Ok((path, said))
}

pub const FS_LABEL: &str = "org.beringia.fs";

fn valid_drive(d: &str) -> bool {
    let mut c = d.chars();
    matches!(c.next(), Some(f) if f.is_ascii_alphanumeric())
        && d.len() <= 31
        && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '.' | '-'))
}

/// `fs-mount`: beringia-mount (`cargo xtask macos fs-mount`, a Mach-O) into the image and its LaunchDaemon
/// org.beringia.fs, which mounts each of BeringiaFS's `drives` that Linux's beringia-fsd serves at /Volumes/DRIVE for
/// `user`, trying again until the server answers, and unmounts them at the shutdown (ExitTimeOut 30).
pub fn fs_mount(program: &Path, drives: &[String], mount: &Path, user: &str, owner: Owner) -> Result<String, String> {
    if !valid_user(user) {
        return Err(format!("fs-mount: bad user name {user:?}"));
    }
    if let Some(d) = drives.iter().find(|d| !valid_drive(d)) {
        return Err(format!("fs-mount: bad drive name {d:?}"));
    }
    macho(program, "cargo xtask macos fs-mount")?;
    system_volume(mount)?;
    install(program, "beringia-mount", mount, owner)?;
    let log = format!("/var/tmp/{FS_LABEL}.log");
    let mut argv = vec![
        Value::String(format!("/{LIBEXEC}/beringia-mount")),
        Value::String("-u".into()),
        Value::String(user.into()),
    ];
    argv.extend(drives.iter().cloned().map(Value::String));
    let mut j = Dictionary::new();
    j.insert("ExitTimeOut".into(), Value::Integer(30.into()));
    j.insert("KeepAlive".into(), Value::Boolean(true));
    j.insert("Label".into(), Value::String(FS_LABEL.into()));
    j.insert("ProgramArguments".into(), Value::Array(argv));
    j.insert("RunAtLoad".into(), Value::Boolean(true));
    j.insert("StandardErrorPath".into(), Value::String(log.clone()));
    j.insert("StandardOutPath".into(), Value::String(log.clone()));
    j.insert("ThrottleInterval".into(), Value::Integer(5.into()));
    write_job(mount, &format!("Library/LaunchDaemons/{FS_LABEL}.plist"), j, owner)?;
    Ok(format!(
        "fs-mount: {FS_LABEL} -> /{LIBEXEC}/beringia-mount, drives {} for {user}, log {log}",
        drives.join(" ")
    ))
}

pub const SHARE_LABEL: &str = "org.beringia.windows-share";

/// client.conf's keys (but share=) and its shares, checked: what share-mount.sh puts into an smb:// URL and mount
/// point names as they are.
/// client.conf's `key=value` lines (but share=), in order.
pub type Keys = Vec<(String, String)>;

pub fn client_conf(text: &str) -> Result<(Keys, Vec<String>), String> {
    let mut keys = Vec::new();
    let mut shares = Vec::new();
    for l in text.lines() {
        if let Some(s) = l.strip_prefix("share=") {
            shares.push(s.to_string());
        } else if let Some((k, v)) = l.split_once('=') {
            keys.push((k.to_string(), v.to_string()));
        }
    }
    let get = |k: &str| {
        keys.iter()
            .rev()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    };
    let options = get("options");
    if !options
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b',' || b == b'=')
    {
        return Err(format!("unexpected mount options {options:?}"));
    }
    if ["host", "user", "password"].iter().any(|k| get(k).is_empty()) || shares.is_empty() {
        return Err("want host=, user=, password= and share= lines (beringia-share.sh prepare)".into());
    }
    let share_ok = |s: &String| {
        let mut c = s.chars();
        matches!(c.next(), Some(f) if f.is_ascii_alphanumeric())
            && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
    };
    if !get("password").bytes().all(|b| b.is_ascii_alphanumeric()) || !shares.iter().all(share_ok) {
        return Err("unexpected characters in the password or a share name".into());
    }
    Ok((keys, shares))
}

/// An account's uid, gid and home (in the image) from its dslocal record.
pub fn account_record(mount: &Path, name: &str) -> Result<Option<(u32, u32, PathBuf)>, String> {
    let p = mount.join(format!("private/var/db/dslocal/nodes/Default/users/{name}.plist"));
    if !p.exists() {
        return Ok(None);
    }
    let v = Value::from_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let d = v.as_dictionary().ok_or(format!("{}: not a dictionary", p.display()))?;
    let first = |k: &str| match d.get(k) {
        Some(Value::Array(a)) => a.first().and_then(Value::as_string).map(str::to_string),
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    let num = |k: &str| {
        first(k)
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or(format!("the account has no {k}"))
    };
    let home = first("home").ok_or("the account has no home")?;
    Ok(Some((
        num("uid")?,
        num("gid")?,
        mount.join(home.trim_start_matches('/')),
    )))
}

/// `windows-share`: the Windows folders tools/net/beringia-share.sh shares, mounted in macOS at boot.
/// - `conf` (the instance's client.conf from `beringia-share.sh prepare`: server, login, this run's password, mount
///   options, shares) goes to /private/var/db/beringia/windows-share.conf, root:wheel 0600 (only root reads it in macOS
///   either);
/// - `script` (tools/net/share-mount.sh) becomes the LaunchDaemon org.beringia.windows-share, which mounts every share
///   for `user` at /Volumes/SHARE once the server answers and unmounts them at the shutdown (ExitTimeOut 15);
/// - `user`'s Finder shows connected servers on the desktop (com.apple.finder ShowMountedServersOnDesktop).
///
/// `user` (gui-user's account) must exist.
pub fn windows_share(
    conf: &Path,
    script: &Path,
    mount: &Path,
    user: &str,
    owner: Owner,
    home_owner: Option<Owner>,
) -> Result<String, String> {
    system_volume(mount)?;
    let text = fs::read_to_string(conf).map_err(|e| format!("{}: {e}", conf.display()))?;
    let (keys, shares) = client_conf(&text).map_err(|e| format!("{}: {e}", conf.display()))?;
    let Some((uid, gid, home)) = account_record(mount, user)? else {
        return Err(format!(
            "windows-share: no account {user} in the image (beringia image patch gui-user first)"
        ));
    };
    let home_owner = home_owner.unwrap_or(Owner { uid, gid });
    let e = |p: &Path| {
        let p = p.to_path_buf();
        move |x: io::Error| format!("{}: {x}", p.display())
    };
    let db = mount.join("private/var/db/beringia");
    fs::create_dir_all(&db).map_err(e(&db))?;
    lchown(&db, Some(owner.uid), Some(owner.gid)).map_err(e(&db))?;
    fs::set_permissions(&db, fs::Permissions::from_mode(0o700)).map_err(e(&db))?;
    let target = db.join("windows-share.conf");
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&target)
            .map_err(e(&target))?;
        f.write_all(text.as_bytes()).map_err(e(&target))?;
    }
    lchown(&target, Some(owner.uid), Some(owner.gid)).map_err(e(&target))?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).map_err(e(&target))?;
    install(script, "share-mount.sh", mount, owner)?;
    let log = format!("/var/tmp/{SHARE_LABEL}.log");
    let mut j = Dictionary::new();
    j.insert("ExitTimeOut".into(), Value::Integer(15.into()));
    j.insert("Label".into(), Value::String(SHARE_LABEL.into()));
    j.insert(
        "ProgramArguments".into(),
        Value::Array(vec![
            Value::String("/bin/sh".into()),
            Value::String(format!("/{LIBEXEC}/share-mount.sh")),
            Value::String(user.into()),
        ]),
    );
    j.insert("RunAtLoad".into(), Value::Boolean(true));
    j.insert("StandardErrorPath".into(), Value::String(log.clone()));
    j.insert("StandardOutPath".into(), Value::String(log.clone()));
    write_job(mount, &format!("Library/LaunchDaemons/{SHARE_LABEL}.plist"), j, owner)?;

    let prefs = home.join("Library/Preferences");
    fs::create_dir_all(&prefs).map_err(e(&prefs))?;
    let finder = prefs.join("com.apple.finder.plist");
    let mut v = if finder.exists() {
        match Value::from_file(&finder).map_err(|x| format!("{}: {x}", finder.display()))? {
            Value::Dictionary(d) => d,
            _ => Dictionary::new(),
        }
    } else {
        Dictionary::new()
    };
    v.insert("ShowMountedServersOnDesktop".into(), Value::Boolean(true));
    Value::Dictionary(v)
        .to_file_binary(&finder)
        .map_err(|x| format!("{}: {x}", finder.display()))?;
    lchown(&finder, Some(home_owner.uid), Some(home_owner.gid)).map_err(e(&finder))?;
    fs::set_permissions(&finder, fs::Permissions::from_mode(0o600)).map_err(e(&finder))?;
    let get = |k: &str| {
        keys.iter()
            .rev()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let at: Vec<String> = shares.iter().map(|s| format!("/Volumes/{s}")).collect();
    Ok(format!(
        "windows-share: {SHARE_LABEL} for {user} at {} from //{}@{} ({log})",
        at.join(", "),
        get("user"),
        get("host")
    ))
}
