// SPDX-License-Identifier: GPL-2.0-only
//! The system settings a run's image gets, through launchd's own override database and the files System Settings
//! writes (`beringia image patch launchd-disabled|hosted-settings|remote-login`). Moved from tools/disk/
//! launchd-disabled.py, hosted-settings.py and remote-login.py (migration step 6). The mount point is the volume's
//! root: a single-volume image's, or a container's Data volume as `beringia image mount -o readwrite` mounts it.
use std::fs;
use std::io::{Cursor, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use plist::{Dictionary, Value};

use crate::patch::Owner;

fn system_or_data(root: &Path) -> bool {
    root.join("System/Library").is_dir() || root.join("private/var/db").is_dir()
}

/// A plist file's value and whether it was binary; None when there is no file.
fn read(path: &Path) -> Result<Option<(Value, bool)>, String> {
    let raw = match fs::read(path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let v = Value::from_reader(Cursor::new(&raw)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some((v, raw.starts_with(b"bplist"))))
}

fn write(path: &Path, v: &Value, binary: bool) -> Result<(), String> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let r = if binary {
        v.to_file_binary(path)
    } else {
        v.to_file_xml(path)
    };
    r.map_err(|e| format!("{}: {e}", path.display()))
}

fn own(path: &Path, uid: u32, gid: u32, mode: u32) -> Result<(), String> {
    std::os::unix::fs::chown(path, Some(uid), Some(gid)).map_err(|e| format!("chown {}: {e}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| format!("chmod {}: {e}", path.display()))
}

/// launchd's override file of the system domain, or of a user's (its gui/UID and user/UID domains), as `launchctl
/// disable` writes them; macOS 26's launchd reads both ("%s/disabled.plist", "%s/disabled.%u.plist" in /sbin/launchd).
pub fn overrides_path(root: &Path, uid: Option<u32>) -> PathBuf {
    let name = match uid {
        None => "disabled.plist".to_string(),
        Some(u) => format!("disabled.{u}.plist"),
    };
    root.join("private/var/db/com.apple.xpc.launchd").join(name)
}

/// Sets each label's override: Some(true) disabled, Some(false) enabled even though its plist says Disabled (as Remote
/// Login's ssh.plist does), None no override (an override file left empty is removed: launchd reads a missing file the
/// same way). The job's plist stays untouched; the file keeps its format (binary or XML) and is root:wheel 0644.
pub fn launchd_disabled(
    root: &Path,
    labels: &[&str],
    value: Option<bool>,
    uid: Option<u32>,
    owner: Owner,
) -> Result<Dictionary, String> {
    if !system_or_data(root) {
        return Err(format!("{} is not the root of a macOS system volume", root.display()));
    }
    let path = overrides_path(root, uid);
    let (mut d, binary) = match read(&path)? {
        Some((Value::Dictionary(d), b)) => (d, b),
        Some(_) => return Err(format!("{}: not a dictionary", path.display())),
        None => (Dictionary::new(), false),
    };
    for l in labels {
        match value {
            None => {
                d.remove(l);
            }
            Some(v) => {
                d.insert(l.to_string(), Value::Boolean(v));
            }
        }
    }
    if value.is_none() && d.is_empty() {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    } else {
        write(&path, &Value::Dictionary(d.clone()), binary)?;
        own(&path, owner.uid, owner.gid, 0o644)?;
    }
    Ok(d)
}

/// "disabled.plist: disabled ['a', 'b'], enabled ['c']", as launchd-disabled.py printed it.
pub fn overrides_summary(root: &Path, uid: Option<u32>, d: &Dictionary) -> String {
    let list = |want: bool| {
        let mut v: Vec<String> = d
            .iter()
            .filter(|(_, x)| x.as_boolean() == Some(want))
            .map(|(k, _)| format!("'{k}'"))
            .collect();
        v.sort();
        format!("[{}]", v.join(", "))
    };
    let name = overrides_path(root, uid);
    format!(
        "{}: disabled {}, enabled {}",
        name.file_name().unwrap_or_default().to_string_lossy(),
        list(true),
        list(false)
    )
}

/// The user's agents disabled for the golden account: with bluetoothd disabled (no controller) both retry
/// com.apple.server.bluetooth.general.xpc without pause, about 1.3 million failed lookups each over run
/// 20261201-054038. Nothing else of the user's: a disabled agent takes its Mach services with it (siriactionsd, on this
/// list until 2026-12-12, left Control Center's control extensions without com.apple.siri.VoiceShortcuts.xpc and they
/// ended with a fatal error in every boot: runs 20261212-124954, 20261212-063731).
pub const SPIN_AGENTS: [&str; 2] = ["com.apple.ContextStoreAgent", "com.apple.tipsd"];
/// The golden account (gui-user's default).
pub const GUI_UID: u32 = 501;

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    let mut d = Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.to_string(), v);
    }
    Value::Dictionary(d)
}

fn strings(v: &[&str]) -> Value {
    Value::Array(v.iter().map(|s| Value::String(s.to_string())).collect())
}

/// The system settings the hosted macOS needs (from xnulinux's scripts/mk-macvm-disk.sh at dc8b093, GPL-2.0-only, the
/// parts that apply, and Beringia's own):
/// - /private/etc/sysctl.conf: kern.memorystatus_highwater_enabled=0. The CPU Metal device does a GPU's work in the
///   process that asks for it, over the jetsam high-water marks set for a real GPU's clients; with them on, the
///   plugin's Vulkan device fails in WindowServer with OutOfMemory(Host).
/// - com.apple.keyboardtype: BeringiaInput's keyboard ("1-4617-0") as ANSI (40), as Keyboard Setup Assistant records a
///   keyboard it cannot identify (belt and suspenders: the keyboard's identity is what keeps the assistant away).
/// - No display or system sleep (org.beringia.awake runs pmset): a hosted display has no one to wake it.
/// - No screen saver (org.beringia.nosaver at login): the aerial video, decoded in software, takes the CPUs.
/// - SPIN_AGENTS off for GUI_UID; with `iconservices_off` (a high-refresh A/B only) iconservicesagent too.
pub fn hosted_settings(root: &Path, iconservices_off: bool, owner: Owner) -> Result<String, String> {
    if !system_or_data(root) {
        return Err(format!("{} does not look like a mounted system volume", root.display()));
    }
    let path = root.join("private/etc/sysctl.conf");
    let old = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<&str> = old
        .lines()
        .filter(|l| !l.starts_with("kern.memorystatus_highwater_enabled"))
        .collect();
    lines.push("kern.memorystatus_highwater_enabled=0");
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    fs::write(&path, lines.join("\n") + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
    own(&path, owner.uid, owner.gid, 0o644)?;

    let path = root.join("Library/Preferences/com.apple.keyboardtype.plist");
    let mut prefs = match read(&path)? {
        Some((Value::Dictionary(d), _)) => d,
        _ => Dictionary::new(),
    };
    let mut types = match prefs.remove("keyboardtype") {
        Some(Value::Dictionary(d)) => d,
        _ => Dictionary::new(),
    };
    types.insert("1-4617-0".into(), Value::Integer(40.into()));
    prefs.insert("keyboardtype".into(), Value::Dictionary(types));
    write(&path, &Value::Dictionary(prefs), false)?;
    own(&path, owner.uid, owner.gid, 0o644)?;

    let awake = dict(vec![
        ("Label", Value::String("org.beringia.awake".into())),
        (
            "ProgramArguments",
            strings(&[
                "/usr/bin/pmset",
                "-a",
                "displaysleep",
                "0",
                "sleep",
                "0",
                "disksleep",
                "0",
            ]),
        ),
        ("RunAtLoad", Value::Boolean(true)),
    ]);
    let p = root.join("Library/LaunchDaemons/org.beringia.awake.plist");
    write(&p, &awake, false)?;
    own(&p, owner.uid, owner.gid, 0o644)?;
    let nosaver = dict(vec![
        ("Label", Value::String("org.beringia.nosaver".into())),
        ("LimitLoadToSessionType", Value::String("Aqua".into())),
        (
            "ProgramArguments",
            strings(&[
                "/usr/bin/defaults",
                "-currentHost",
                "write",
                "com.apple.screensaver",
                "idleTime",
                "-int",
                "0",
            ]),
        ),
        ("RunAtLoad", Value::Boolean(true)),
    ]);
    let p = root.join("Library/LaunchAgents/org.beringia.nosaver.plist");
    write(&p, &nosaver, false)?;
    own(&p, owner.uid, owner.gid, 0o644)?;

    let mut agents: Vec<&str> = SPIN_AGENTS.to_vec();
    if iconservices_off {
        agents.push("com.apple.iconservicesagent");
    }
    launchd_disabled(root, &agents, Some(true), Some(GUI_UID), owner)?;
    let names: Vec<&str> = agents.iter().map(|a| a.rsplit('.').next().unwrap_or(a)).collect();
    Ok(format!(
        "hosted-settings: sysctl.conf (memorystatus high-water off), keyboard type ANSI, no sleep, no screen saver, {} off for uid {GUI_UID}",
        names.join(" and ")
    ))
}

const DROPIN: &str = "private/etc/ssh/sshd_config.d/050-beringia-keys-only.conf";
const KEYS_ONLY: &str = "# Beringia (beringia image patch remote-login --key): public keys only. The test account's password is public.\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n";
const KEY_TYPES: [&str; 5] = [
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-",
];

/// The OpenSSH public keys in `path`; a file that holds a private key is refused.
pub fn public_keys(path: &Path) -> Result<Vec<String>, String> {
    let mut raw = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(65536).read_to_end(&mut raw))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if raw.windows(11).any(|w| w == b"PRIVATE KEY") {
        return Err(format!("{} holds a private key; give the .pub file", path.display()));
    }
    let not_pub = || format!("{} is not an OpenSSH public key file", path.display());
    if !raw.is_ascii() {
        return Err(not_pub());
    }
    let text = String::from_utf8_lossy(&raw);
    let lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect();
    let typed = |l: &String| {
        let t = l.split_whitespace().next().unwrap_or("");
        KEY_TYPES.iter().any(|k| t.starts_with(k))
    };
    if lines.is_empty() || !lines.iter().all(typed) {
        return Err(not_pub());
    }
    Ok(lines)
}

fn first_string(d: &Dictionary, key: &str) -> Option<String> {
    match d.get(key)? {
        Value::Array(a) => a.first()?.as_string().map(str::to_string),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Remote Login (sshd) on, as System Settings turns it on (com.openssh.sshd enabled in launchd's overrides), with NAME
/// in com.apple.access_ssh (the group pam_sacl checks for sshd). With a public key: the key into NAME's
/// ~/.ssh/authorized_keys (the account and its home come from gui-user), and the sshd_config.d drop-in that turns
/// password and keyboard-interactive logins off (macOS 26's sshd_config includes sshd_config.d/* first, and sshd keeps
/// the first value it reads; the test account's password is public). `allow_passwords`, or no key, removes the
/// drop-in of an earlier run. The key files are the account's (`home_owner`, else the account's ids in the image).
pub fn remote_login(
    root: &Path,
    key: Option<&Path>,
    allow_passwords: bool,
    name: &str,
    owner: Owner,
    home_owner: Option<Owner>,
) -> Result<String, String> {
    if !root.join("System/Library").is_dir() {
        return Err(format!("{} does not look like a mounted system volume", root.display()));
    }
    launchd_disabled(root, &["com.openssh.sshd"], Some(false), None, owner)?;
    let mut done = vec!["sshd enabled".to_string()];
    let dropin = root.join(DROPIN);
    if key.is_some() && !allow_passwords {
        let dir = dropin.parent().unwrap_or(root);
        if !dir.is_dir() {
            return Err(format!(
                "no {} in the image: cannot turn password logins off",
                Path::new(DROPIN).parent().unwrap_or(Path::new("")).display()
            ));
        }
        fs::write(&dropin, KEYS_ONLY).map_err(|e| format!("{}: {e}", dropin.display()))?;
        own(&dropin, owner.uid, owner.gid, 0o644)?;
        done.push("keys only".into());
    } else {
        if fs::symlink_metadata(&dropin).is_ok() {
            fs::remove_file(&dropin).map_err(|e| format!("{}: {e}", dropin.display()))?;
        }
        done.push("passwords allowed".into());
    }
    let nodes = root.join("private/var/db/dslocal/nodes/Default");
    let upath = nodes.join("users").join(format!("{name}.plist"));
    let Some((Value::Dictionary(user), _)) = read(&upath)? else {
        if key.is_some() {
            return Err(format!(
                "no account {name} in the image (beringia image patch gui-user first)"
            ));
        }
        return Ok(format!("remote-login: {}", done.join(", ")));
    };
    let num = |k: &str| first_string(&user, k).and_then(|s| s.parse::<u32>().ok());
    let (uid, gid) = (
        num("uid").ok_or("the account has no uid")?,
        num("gid").ok_or("the account has no gid")?,
    );
    let guid = first_string(&user, "generateduid").ok_or("the account has no generateduid")?;

    let gpath = nodes.join("groups/com.apple.access_ssh.plist");
    if let Some((Value::Dictionary(mut group), binary)) = read(&gpath)? {
        let mut add = |k: &str, v: &str| {
            let mut set: Vec<String> = match group.get(k) {
                Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_string().map(str::to_string)).collect(),
                _ => vec![],
            };
            set.push(v.to_string());
            set.sort();
            set.dedup();
            group.insert(k.into(), Value::Array(set.into_iter().map(Value::String).collect()));
        };
        add("users", name);
        add("groupmembers", &guid);
        write(&gpath, &Value::Dictionary(group), binary)?;
        fs::set_permissions(&gpath, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        done.push(format!("{name} in com.apple.access_ssh"));
    }

    if let Some(key) = key {
        let home_s = first_string(&user, "home").ok_or("the account has no home")?;
        let home = root.join(home_s.trim_start_matches('/'));
        if !home.is_dir() {
            return Err(format!(
                "no home {} (beringia image patch gui-user first)",
                home.display()
            ));
        }
        let keys = public_keys(key)?;
        let ssh = home.join(".ssh");
        fs::create_dir_all(&ssh).map_err(|e| format!("{}: {e}", ssh.display()))?;
        let auth = ssh.join("authorized_keys");
        let have: Vec<String> = fs::read_to_string(&auth)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        let new: Vec<String> = keys.into_iter().filter(|k| !have.contains(k)).collect();
        let all: String = have.iter().chain(new.iter()).map(|l| format!("{l}\n")).collect();
        fs::write(&auth, all).map_err(|e| format!("{}: {e}", auth.display()))?;
        // sshd's StrictModes: the user owns ~/.ssh and the file, and nobody else may write them
        let h = home_owner.unwrap_or(Owner { uid, gid });
        own(&ssh, h.uid, h.gid, 0o700)?;
        own(&auth, h.uid, h.gid, 0o600)?;
        done.push(format!("{} key(s) for {name}", new.len()));
    }
    Ok(format!("remote-login: {}", done.join(", ")))
}
