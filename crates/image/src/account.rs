// SPDX-License-Identifier: GPL-2.0-only
//! The hosted macOS's local account and automatic login, written into a mounted system image (`beringia image patch
//! gui-user`). Moved from tools/disk/gui-user.py (migration step 6), which came from xnulinux's tools/hosted/gui-user.py
//! (github.com/AFK-surf/xnulinux at dc8b093, GPL-2.0-only). The image build runs it once (beringia image warm):
//! a run's entry never makes the account anew (the golden image has logged it in already).
use std::fs;
use std::io::Read;
use std::os::unix::fs::{lchown, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use plist::{Dictionary, Value};
use sha1::Sha1;
use sha2::{Digest, Sha512};

use crate::patch::Owner;

/// HMAC-SHA512 (RFC 2104) of `msg` under `key`.
fn hmac_sha512(key: &[u8], msg: &[u8]) -> [u8; 64] {
    const BLOCK: usize = 128;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..64].copy_from_slice(&Sha512::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha512::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha512::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// PBKDF2 with HMAC-SHA512 (RFC 8018 5.2): `len` bytes from `password` and `salt` after `iterations` rounds.
pub fn pbkdf2_sha512(password: &[u8], salt: &[u8], iterations: u32, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut block = 1u32;
    while out.len() < len {
        let mut s = salt.to_vec();
        s.extend_from_slice(&block.to_be_bytes());
        let mut u = hmac_sha512(password, &s);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac_sha512(password, &u);
            t.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
        }
        out.extend_from_slice(&t);
        block += 1;
    }
    out.truncate(len);
    out
}

/// A name-based UUID (RFC 4122 version 5, SHA-1) in the DNS namespace, upper case, as Python's
/// `str(uuid.uuid5(uuid.NAMESPACE_DNS, name)).upper()`.
pub fn uuid5_dns(name: &str) -> String {
    const DNS: [u8; 16] = [
        0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
    ];
    let mut h = Sha1::new();
    h.update(DNS);
    h.update(name.as_bytes());
    let d = h.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&d[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02X}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The account's GeneratedUID: the same in every image built for the same name (the account directory under
/// /private/var/folders is named by it).
pub fn account_guid(name: &str) -> String {
    uuid5_dns(&format!("beringia.user.{name}"))
}

/// /etc/kcpassword's bytes for `password`: the password and a NUL, padded to a multiple of 12, XORed with loginwindow's
/// key, as macOS writes it for automatic login.
pub fn kcpassword(password: &str) -> Vec<u8> {
    const KEY: [u8; 11] = [0x7D, 0x89, 0x52, 0x23, 0xD2, 0xBC, 0xDD, 0xEA, 0xA3, 0xB9, 0x1F];
    let mut b = password.as_bytes().to_vec();
    b.push(0);
    while !b.len().is_multiple_of(12) {
        b.push(0);
    }
    b.iter().enumerate().map(|(i, c)| c ^ KEY[i % KEY.len()]).collect()
}

/// The account: name, password, uid. The golden image's is beringia / beringia / 501, a test account like xnulinux's
/// xnu / xnulinux.
pub struct Account<'a> {
    pub name: &'a str,
    pub password: &'a str,
    pub uid: u32,
}

pub const DEFAULT: Account<'static> = Account {
    name: "beringia",
    password: "beringia",
    uid: 501,
};

/// The account of the person who uses this macOS, from the image's local directory
/// (private/var/db/dslocal/nodes/Default/users/*.plist): the lowest uid from 501 up (macOS gives 501 to the first
/// account its setup makes; the system's own are below, and nobody's is 4294967294), with its short name and its
/// group. None while there is none (an image whose user has not finished macOS's setup). A record that cannot be read
/// is passed over (said on stderr): this runs at every start of the user's own system, and one damaged record must
/// not keep that system from starting. What an account is given by it is small (the displays agent's grant, a
/// preference, the channel's default session).
pub fn find(mount: &Path) -> Result<Option<(String, Owner)>, String> {
    let users = mount.join("private/var/db/dslocal/nodes/Default/users");
    let entries = match fs::read_dir(&users) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", users.display())),
    };
    let mut best: Option<(u32, String, u32)> = None;
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("plist") {
            continue;
        }
        let v = match Value::from_file(&path) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("account: {} passed over: {e}", path.display());
                continue;
            }
        };
        let first = |key: &str| -> Option<String> {
            match v.as_dictionary()?.get(key)? {
                Value::Array(a) => a.first()?.as_string().map(str::to_string),
                Value::String(s) => Some(s.clone()),
                _ => None,
            }
        };
        let (Some(name), Some(uid)) = (first("name"), first("uid").and_then(|u| u.parse::<u32>().ok())) else {
            continue;
        };
        // 501 and up are people; the top of the range is nobody and its like (uid -2 as unsigned)
        if !(501..0x7fff_ffff).contains(&uid) || name.is_empty() {
            continue;
        }
        let gid = first("gid").and_then(|g| g.parse().ok()).unwrap_or(STAFF);
        if best.as_ref().is_none_or(|(u, _, _)| uid < *u) {
            best = Some((uid, name, gid));
        }
    }
    Ok(best.map(|(uid, name, gid)| (name, Owner { uid, gid })))
}

const STAFF: u32 = 20;
const SEEN: [&str; 18] = [
    "DidSeeCloudSetup",
    "DidSeePrivacy",
    "DidSeeSiriSetup",
    "DidSeeTouchIDSetup",
    "DidSeeScreenTime",
    "DidSeeAppearanceSetup",
    "DidSeeAccessibility",
    "DidSeeActivationLock",
    "DidSeeTermsOfAddress",
    "DidSeeIntelligence",
    "DidSeeApplePaySetup",
    "DidSeeAvatarSetup",
    "DidSeeiCloudLoginForStorageServices",
    "DidSeeSyncSetup",
    "DidSeeSyncSetup2",
    "DidSeeTrueTonePrivacy",
    "DidSeeWalletSetup",
    "SkipFirstLoginOptimization",
];
const SEEN_VERSION: [&str; 12] = [
    "LastSeenCloudProductVersion",
    "LastSeenDiagnosticsProductVersion",
    "LastSeenSiriProductVersion",
    "LastSeenGlassTintUpsellProductVersion",
    "LastSeenIntelligenceProductVersion",
    "LastSeenSyncProductVersion",
    "LastSeeniCloudStorageServicesProductVersion",
    "LastSeenAgeRangeSelectionProductVersion",
    "LastPreLoginTasksPerformedVersion",
    "PreviousSystemVersion",
    "InitialSetupProductVersion",
    "LastLaunchedMiniBuddyForStorageServicesVersion",
];
const SEEN_BUILD: [&str; 4] = [
    "LastSeenBuddyBuildVersion",
    "LastPreLoginTasksPerformedBuild",
    "PreviousBuildVersion",
    "InitialSetupBuildVersion",
];

fn strs(v: &[&str]) -> Value {
    Value::Array(v.iter().map(|s| Value::String(s.to_string())).collect())
}

fn load(path: &Path) -> Result<Dictionary, String> {
    if !path.exists() {
        return Ok(Dictionary::new());
    }
    match Value::from_file(path).map_err(|e| format!("{}: {e}", path.display()))? {
        Value::Dictionary(d) => Ok(d),
        _ => Err(format!("{}: not a dictionary", path.display())),
    }
}

/// A binary property list at `path`, `mode`, owned by `owner`.
fn dump(path: &Path, d: Dictionary, mode: u32, owner: Owner) -> Result<(), String> {
    let e = |x: std::io::Error| format!("{}: {x}", path.display());
    Value::Dictionary(d)
        .to_file_binary(path)
        .map_err(|x| format!("{}: {x}", path.display()))?;
    lchown(path, Some(owner.uid), Some(owner.gid)).map_err(e)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(e)
}

fn touch(path: &Path, owner: Owner) -> Result<(), String> {
    let e = |x: std::io::Error| format!("{}: {x}", path.display());
    fs::write(path, b"").map_err(e)?;
    lchown(path, Some(owner.uid), Some(owner.gid)).map_err(e)
}

fn random(n: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; n];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(b)
}

/// Who owns what `gui_user` writes: the system's files (`system`, root:wheel in an image) and the home (`home`, the
/// account and staff in an image).
#[derive(Clone, Copy)]
pub struct Owners {
    pub system: Owner,
    pub home: Owner,
}

impl Owners {
    /// An image's: root:wheel, and the account's uid with staff.
    pub fn image(uid: u32) -> Owners {
        Owners {
            system: crate::patch::ROOT,
            home: Owner { uid, gid: STAFF },
        }
    }
}

/// `gui-user`: one local administrator (`account`) with the password as opendirectoryd keeps it
/// (SALTED-SHA512-PBKDF2, 45000 rounds), member of admin and staff, a home from the system's own template, automatic
/// login (loginwindow's autoLoginUser and /etc/kcpassword), Setup Assistant marked done for the system and the account,
/// and the account's preferences for a hosted machine (WebKit's GPU process for the DOM, the wheel's classic direction).
/// `mount` is the user-data root; the user template and SystemVersion.plist are the System volume's, under `system`
/// (BERINGIA_SYSTEM_ROOT: a container's System volume when `mount` is its Data volume) or else under `mount`.
pub fn gui_user(mount: &Path, system: Option<&Path>, account: &Account, owners: Owners) -> Result<String, String> {
    if !crate::patch::valid_user(account.name) {
        return Err(format!("bad account name {:?}", account.name));
    }
    let template = system.unwrap_or(mount).join("System/Library/User Template");
    if !template.is_dir() {
        return Err(format!("no user template at {}", template.display()));
    }
    let name = account.name;
    let nodes = mount.join("private/var/db/dslocal/nodes/Default");
    let e = |p: &Path| {
        let p = p.to_path_buf();
        move |x: std::io::Error| format!("{}: {x}", p.display())
    };
    for d in [nodes.join("users"), nodes.join("groups")] {
        if !d.is_dir() {
            return Err(format!("no {} in the image", d.display()));
        }
    }

    let salt = random(32)?;
    let iterations = 45000u32;
    let mut pbkdf2 = Dictionary::new();
    pbkdf2.insert(
        "entropy".into(),
        Value::Data(pbkdf2_sha512(account.password.as_bytes(), &salt, iterations, 128)),
    );
    pbkdf2.insert("iterations".into(), Value::Integer(iterations.into()));
    pbkdf2.insert("salt".into(), Value::Data(salt));
    let mut shadow = Dictionary::new();
    shadow.insert("SALTED-SHA512-PBKDF2".into(), Value::Dictionary(pbkdf2));
    let mut shadow_bytes = Vec::new();
    Value::Dictionary(shadow)
        .to_writer_binary(&mut shadow_bytes)
        .map_err(|x| x.to_string())?;
    let guid = account_guid(name);
    let mut user = Dictionary::new();
    let home_path = format!("/Users/{name}");
    for (k, v) in [
        ("ShadowHashData", Value::Array(vec![Value::Data(shadow_bytes)])),
        (
            "authentication_authority",
            strs(&[";ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>"]),
        ),
        ("generateduid", strs(&[&guid])),
        ("gid", strs(&["20"])),
        ("home", strs(&[&home_path])),
        ("name", strs(&[name])),
        ("passwd", strs(&["********"])),
        ("realname", strs(&[name])),
        ("shell", strs(&["/bin/zsh"])),
        ("uid", strs(&[&account.uid.to_string()])),
    ] {
        user.insert(k.into(), v);
    }
    dump(&nodes.join(format!("users/{name}.plist")), user, 0o600, owners.system)?;

    for (group, gid, gguid) in [
        ("admin", 80, "ABCDEFAB-CDEF-ABCD-EFAB-CDEF00000050"),
        ("staff", 20, "ABCDEFAB-CDEF-ABCD-EFAB-CDEF00000014"),
    ] {
        let p = nodes.join(format!("groups/{group}.plist"));
        let mut g = if p.exists() {
            load(&p)?
        } else {
            let mut g = Dictionary::new();
            g.insert("generateduid".into(), strs(&[gguid]));
            g.insert("gid".into(), strs(&[&gid.to_string()]));
            g.insert("name".into(), strs(&[group]));
            g
        };
        let mut add = |k: &str, v: &str| {
            let mut set: Vec<String> = match g.get(k) {
                Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_string().map(str::to_string)).collect(),
                _ => vec![],
            };
            set.push(v.to_string());
            set.sort();
            set.dedup();
            g.insert(k.into(), Value::Array(set.into_iter().map(Value::String).collect()));
        };
        add("users", name);
        add("groupmembers", &guid);
        dump(&p, g, 0o600, owners.system)?;
    }

    let etc = mount.join("private/etc");
    fs::create_dir_all(&etc).map_err(e(&etc))?;
    let kc = etc.join("kcpassword");
    fs::write(&kc, kcpassword(account.password)).map_err(e(&kc))?;
    lchown(&kc, Some(owners.system.uid), Some(owners.system.gid)).map_err(e(&kc))?;
    fs::set_permissions(&kc, fs::Permissions::from_mode(0o600)).map_err(e(&kc))?;

    let prefs = mount.join("Library/Preferences");
    fs::create_dir_all(&prefs).map_err(e(&prefs))?;
    let lp = prefs.join("com.apple.loginwindow.plist");
    let mut lw = load(&lp)?;
    lw.insert("autoLoginUser".into(), Value::String(name.into()));
    lw.insert("autoLoginUserUID".into(), Value::Integer(account.uid.into()));
    lw.insert("GuestEnabled".into(), Value::Boolean(false));
    dump(&lp, lw, 0o644, owners.system)?;
    touch(&mount.join("private/var/db/.AppleSetupDone"), owners.system)?;

    let home = mount.join("Users").join(name);
    if !home.is_dir() {
        fs::create_dir_all(&home).map_err(e(&home))?;
        for sub in ["Non_localized", "English.lproj"] {
            let src = template.join(sub);
            if src.is_dir() {
                // cp -a keeps the template's links, modes and extended attributes
                let _ = Command::new("cp")
                    .arg("-a")
                    .arg(format!("{}/.", src.display()))
                    .arg(format!("{}/", home.display()))
                    .status();
            }
        }
    }
    let uprefs = home.join("Library/Preferences");
    fs::create_dir_all(&uprefs).map_err(e(&uprefs))?;
    let sv_path = template
        .parent()
        .map(|l| l.join("CoreServices/SystemVersion.plist"))
        .unwrap_or_default();
    let sv = load(&sv_path)?;
    let field = |k: &str| {
        sv.get(k)
            .and_then(Value::as_string)
            .map(str::to_string)
            .ok_or_else(|| format!("{}: no {k}", sv_path.display()))
    };
    let (version, build) = (field("ProductVersion")?, field("ProductBuildVersion")?);
    let mut seen = Dictionary::new();
    for k in SEEN {
        seen.insert(k.into(), Value::Boolean(true));
    }
    for k in SEEN_VERSION {
        seen.insert(k.into(), Value::String(version.clone()));
    }
    for k in SEEN_BUILD {
        seen.insert(k.into(), Value::String(build.clone()));
    }
    seen.insert("MiniBuddyLaunchReason".into(), Value::Integer(0.into()));
    seen.insert("MiniBuddyShouldLaunchToResumeSetup".into(), Value::Boolean(false));
    seen.insert("LastPrivacyBundleVersion".into(), Value::String("2".into()));
    seen.insert("selectedFDEEscrowType".into(), Value::String("DeclinedFDE".into()));
    seen.insert("InitialAccountOnMac".into(), Value::Boolean(false));
    dump(&uprefs.join("com.apple.SetupAssistant.plist"), seen, 0o644, owners.home)?;
    let ulp = uprefs.join("com.apple.loginwindow.plist");
    let mut ulw = load(&ulp)?;
    ulw.insert("MiniBuddyLaunch".into(), Value::Boolean(false));
    dump(&ulp, ulw, 0o600, owners.home)?;
    touch(&home.join(".skipbuddy"), owners.home)?;
    let gp = uprefs.join(".GlobalPreferences.plist");
    let mut g = load(&gp)?;
    g.insert("WebKit2GPUProcessForDOMRendering".into(), Value::Boolean(true));
    g.insert("com.apple.swipescrolldirection".into(), Value::Boolean(false));
    dump(&gp, g, 0o600, owners.home)?;
    crate::patch::chown_tree(&home, owners.home).map_err(e(&home))?;
    fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).map_err(e(&home))?;
    Ok(format!(
        "gui-user: {name} ({}), admin, automatic login, home from the template, classic scroll direction",
        account.uid
    ))
}

/// BERINGIA_SYSTEM_ROOT, when set: the System volume a Data volume's patch reads the template from.
pub fn system_root_from_env() -> Option<PathBuf> {
    std::env::var_os("BERINGIA_SYSTEM_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
