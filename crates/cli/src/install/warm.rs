// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image warm COLD_IMAGE OUTPUT_IMAGE` (was tools/disk/warm-golden.sh with warm_settle.py, warm-converged.py
//! and warm-check.py), as root, a job that holds the whole machine: make the golden image a warm one.
//!
//! Why (docs/research/2026-12-08-first-login-black-screen.md): a container never booted makes every run its first boot
//! and first login (about 27 s of black screen behind UserAccountUpdater, hosted CPUs busy for minutes). One boot is not
//! enough (docs/research/2026-12-12-boot-record.md, section 9): the aerial wallpaper's full-length video arrives during
//! the first boot and its first frame is cached only once a later boot has decoded it.
//!
//! 1. COLD_IMAGE (only read) is copied to OUTPUT_IMAGE.tmp, sparse;
//! 2. the hosted settings, the account with automatic login and this tree's CPU Metal bundle are written into it;
//! 3. it boots on the GPU display path with a live viewer, the network up as the entries have it, until the hosted CPUs
//!    are idle ([`settled`]: WARM_WINDOWS windows in a row with every CPU at WARM_MIN_IDLE percent or more; default 2
//!    and 85), at least WARM_MIN_SECS (300; WARM_NEXT_MIN_SECS, 120, for the boots after the first) and at most
//!    WARM_MAX_SECS (2400): past that nothing is sealed;
//! 4. macOS is shut down orderly; that boot's logs are kept in its run directory and cleared from the image;
//! 5. that boot's unified log is read for first-time work ([`converged`]); again from 3 while there is some,
//!    WARM_MAX_BOOTS (3) boots at most. Then every other diagnostic report is cleared;
//! 6. the image is checked ([`check`]: the account, automatic login, the login keychain, no logs) and its volumes
//!    (apfsck cannot read a container macOS has booted: "Keybag entry: is too big.");
//! 7. OUTPUT_IMAGE.provenance is written, the image moved into place, made immutable, its digest kept ([`digest`]).
//!
//! The machine identity is a constant of the loader (native/linux/loader/boot.c, system-id), so the warm-up boot and
//! every run are the same machine to macOS. Evidence: $BERINGIA_WORK/evidence/warm-golden-<time>/ and the warm-up
//! boots' run directories.
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};

use beringia_core::Env;
use sha2::{Digest, Sha256};

use crate::run::common::{num, owner, var};
use crate::run::machine;
use crate::run::sys::Sys;

/// One window: each hosted CPU's idle share in one interval of the loader's per-CPU lines
/// (native/linux/loader/cpustats.c: "xnu: cpu 2: 30.0 s, idle 92.4% (412/s), ..."). A CPU's second line starts the next.
pub fn windows(text: &str) -> Vec<BTreeMap<u32, f64>> {
    let mut out = Vec::new();
    let mut cur = BTreeMap::new();
    for line in text.lines() {
        let Some(i) = line.find("xnu: cpu ") else { continue };
        let rest = &line[i + 9..];
        let Some((cpu, rest)) = rest.split_once(": ") else {
            continue;
        };
        let Ok(cpu) = cpu.parse::<u32>() else { continue };
        let Some(j) = rest.find(" s, idle ") else { continue };
        if rest[..j].parse::<f64>().is_err() {
            continue;
        }
        let idle = &rest[j + 9..];
        let Some(k) = idle.find('%') else { continue };
        let Ok(idle) = idle[..k].parse::<f64>() else { continue };
        if cur.contains_key(&cpu) {
            out.push(std::mem::take(&mut cur));
        }
        cur.insert(cpu, idle);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The last `count` windows all have every CPU at or above `min_idle`. A window with fewer CPUs than the widest one
/// seen is incomplete (the log was read mid-interval) and is not judged.
pub fn settled(wins: &[BTreeMap<u32, f64>], min_idle: f64, count: usize) -> bool {
    let Some(width) = wins.iter().map(BTreeMap::len).max() else {
        return false;
    };
    let full: Vec<_> = wins.iter().filter(|w| w.len() == width).collect();
    full.len() >= count
        && full[full.len() - count..]
            .iter()
            .all(|w| w.values().all(|&v| v >= min_idle))
}

/// Every window's lowest and highest idle share, and the verdict, as lines; and whether it settled.
pub fn settle_report(text: &str, min_idle: f64, count: usize) -> (bool, String) {
    let wins = windows(text);
    let mut s = String::new();
    for (i, w) in wins.iter().enumerate() {
        let lo = w.values().cloned().fold(f64::INFINITY, f64::min);
        let hi = w.values().cloned().fold(f64::NEG_INFINITY, f64::max);
        s.push_str(&format!("window {}: {} CPUs, idle {lo:.1}-{hi:.1}%\n", i + 1, w.len()));
    }
    let ok = settled(&wins, min_idle, count);
    if ok {
        s.push_str("settled\n");
    } else {
        s.push_str(&format!(
            "not settled (wanted the last {count} windows at {min_idle:.0}% idle or more)\n"
        ));
    }
    (ok, s)
}

/// Work that only a first boot does, by who logs it (docs/research/2026-12-12-boot-record.md, section 9): the login
/// keychain made (the user had never logged in); the aerial wallpaper's full-length video fetched (the wallpaper is that
/// file from the next boot on); the wallpaper's first frame missing from its image cache (the video is decoded for it
/// while the Dock, and with it loginwindow, waits).
const FIRST_TIME: [(&str, &str, &[&str]); 3] = [
    ("first-login", "loginwindow", &["Creating login keychain"]),
    (
        "wallpaper-download",
        "WallpaperAerialsExtension",
        &["Attempting to download full length default aerial"],
    ),
    (
        "wallpaper-frame",
        "WallpaperAerialsExtension",
        &["Image cache lookup", "Failed to create image source"],
    ),
];

/// A boot's decoded unified log (`beringia debug harvest`: unifiedlog.jsonl.gz, one JSON object per entry; plain or
/// gzip): whether it holds a login (loginwindow's "login state: FinderEtcLaunched"), and each kind of first-time work
/// found with its count and first message.
/// Each kind of first-time work found: its name, how often, the first message.
pub type FirstTime = Vec<(&'static str, usize, String)>;

pub fn converged(path: &Path) -> Result<(bool, FirstTime), String> {
    let mut f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut magic = [0u8; 2];
    let zipped = f.read_exact(&mut magic).is_ok() && magic == [0x1f, 0x8b];
    let f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let r: Box<dyn BufRead> = if zipped {
        Box::new(BufReader::new(flate2::read::MultiGzDecoder::new(f)))
    } else {
        Box::new(BufReader::new(f))
    };
    let mut login = false;
    let mut found: BTreeMap<&str, (usize, String)> = BTreeMap::new();
    for line in r.split(b'\n') {
        let line = line.map_err(|e| format!("{}: {e}", path.display()))?;
        let Ok(serde_json::Value::Object(o)) = serde_json::from_slice::<serde_json::Value>(&line) else {
            continue;
        };
        let Some(proc_) = o.get("process").and_then(|p| p.as_str()) else {
            continue;
        };
        let proc_ = proc_.rsplit('/').next().unwrap_or(proc_);
        let msg = o.get("message").and_then(|m| m.as_str()).unwrap_or("");
        if proc_ == "loginwindow" && msg.contains("login state: FinderEtcLaunched") {
            login = true;
        }
        for (kind, who, parts) in FIRST_TIME {
            // the parts in this order ("Image cache lookup.*Failed to create image source")
            let mut at = 0;
            let hit = parts.iter().all(|p| match msg[at..].find(p) {
                Some(i) => {
                    at += i + p.len();
                    true
                }
                None => false,
            });
            if proc_ == who && hit {
                found.entry(kind).or_insert((0, msg.to_string())).0 += 1;
            }
        }
    }
    let mut out = Vec::new();
    for (kind, _, _) in FIRST_TIME {
        if let Some((n, m)) = found.remove(kind) {
            out.push((kind, n, m));
        }
    }
    Ok((login, out))
}

/// [`converged`]'s verdict as lines and a status: 0 converged, 1 first-time work, 2 not judged (unreadable, no login).
pub fn converged_report(path: &Path) -> (u8, String) {
    match converged(path) {
        Err(e) => (2, format!("{e}\n")),
        Ok((false, _)) => (2, format!("{}: no login in this log\n", path.display())),
        Ok((true, found)) if found.is_empty() => (0, "converged: no first-time work in this boot's log\n".into()),
        Ok((true, found)) => {
            let mut s = String::new();
            for (kind, n, msg) in found {
                let m: String = msg.split_whitespace().collect::<Vec<_>>().join(" ");
                s.push_str(&format!(
                    "first-time work: {kind}: {n} ({})\n",
                    m.chars().take(120).collect::<String>()
                ));
            }
            (1, s)
        }
    }
}

fn plist_dict(p: &Path) -> Result<plist::Dictionary, String> {
    match plist::Value::from_file(p) {
        Ok(plist::Value::Dictionary(d)) => Ok(d),
        Ok(_) => Err(format!("unreadable {}: not a dictionary", p.display())),
        Err(e) => Err(format!("unreadable {}: {e}", p.display())),
    }
}

/// Files under `dir` (recursively), for the leftover-log check.
fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => files_under(&p, out),
            Ok(t) if t.is_file() => out.push(p),
            _ => {}
        }
    }
}

/// A mounted image is a warm golden image: booted and logged in once, then cleaned of that boot's logs. Each check's
/// name and, when it fails, why (docs/research/2026-12-08-first-login-black-screen.md). Every path is on the Data volume.
pub fn check(root: &Path, user: &str) -> Vec<(&'static str, Option<String>)> {
    let rec = root.join(format!("private/var/db/dslocal/nodes/Default/users/{user}.plist"));
    let account = if !rec.is_file() {
        Some(format!("no user record {}", rec.display()))
    } else {
        match plist_dict(&rec) {
            Err(_) => Some(format!("unreadable user record {}", rec.display())),
            Ok(d) => {
                let name: Vec<&str> = d
                    .get("name")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_string()).collect())
                    .unwrap_or_default();
                (name != [user]).then(|| format!("the record {} names {name:?}, not {user:?}", rec.display()))
            }
        }
    };
    let lw = root.join("Library/Preferences/com.apple.loginwindow.plist");
    let kc = root.join("private/etc/kcpassword");
    let autologin = if !lw.exists() {
        Some(format!("no {}", lw.display()))
    } else {
        match plist_dict(&lw) {
            Err(e) => Some(e),
            Ok(d) => match d.get("autoLoginUser").and_then(|v| v.as_string()) {
                Some(u) if u == user => (!kc.is_file() || fs::metadata(&kc).map_or(0, |m| m.len()) == 0)
                    .then(|| format!("no {}", kc.display())),
                other => Some(format!("autoLoginUser is {:?}, not {user:?}", other.unwrap_or("none"))),
            },
        }
    };
    let keychain = root.join(format!("Users/{user}/Library/Keychains/login.keychain-db"));
    let logged_in = (!keychain.is_file() || fs::metadata(&keychain).map_or(0, |m| m.len()) == 0).then(|| {
        format!(
            "no login keychain {}: the image has never been logged in to",
            keychain.display()
        )
    });
    let mut left = Vec::new();
    let mut diag = Vec::new();
    files_under(&root.join("private/var/db/diagnostics"), &mut diag);
    left.extend(
        diag.into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "tracev3" || e == "timesync")),
    );
    if let Ok(rd) = fs::read_dir(root.join("private/var/log/com.apple.xpc.launchd")) {
        left.extend(rd.flatten().map(|e| e.path()).filter(|p| {
            p.is_file()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("launchd.log"))
        }));
    }
    files_under(&root.join("Library/Logs/DiagnosticReports"), &mut left);
    if let Ok(rd) = fs::read_dir(root.join("Users")) {
        for u in rd.flatten() {
            files_under(&u.path().join("Library/Logs/DiagnosticReports"), &mut left);
        }
    }
    let logs = (!left.is_empty()).then(|| {
        format!(
            "{} log file(s) of an earlier boot, e.g. {}",
            left.len(),
            left[0].strip_prefix(root).unwrap_or(&left[0]).display()
        )
    });
    vec![
        ("account", account),
        ("autologin", autologin),
        ("logged-in", logged_in),
        ("logs-cleared", logs),
    ]
}

/// [`check`]'s lines ("NAME ok" or "NAME FAIL: why") and whether all passed.
pub fn check_report(checks: &[(&str, Option<String>)]) -> (bool, String) {
    let mut s = String::new();
    for (name, why) in checks {
        match why {
            None => s.push_str(&format!("{name:<12} ok\n")),
            Some(w) => s.push_str(&format!("{name:<12} FAIL: {w}\n")),
        }
    }
    (checks.iter().all(|(_, w)| w.is_none()), s)
}

fn identity(p: &Path) -> Result<String, String> {
    let m = fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let ns = |s: i64, n: i64| s as i128 * 1_000_000_000 + n as i128;
    Ok(format!(
        "{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.size(),
        ns(m.mtime(), m.mtime_nsec()),
        ns(m.ctime(), m.ctime_nsec())
    ))
}

/// A file's sha256, read whole.
pub fn sha256_of(p: &Path) -> Result<String, String> {
    let mut f = fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 8 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", p.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The golden image's sha256, computed once (tools/build/golden_digest.py keeps the same file): IMAGE.sha256 holds
/// "IDENTITY DIGEST", the identity device:inode:size:mtime_ns:ctime_ns; while it is the same, the file is the same one,
/// unchanged, and the kept digest is its. Reading the 40 GiB image took 29 s of every boot's 33 s before it was kept.
pub fn digest(p: &Path) -> Result<String, String> {
    let kept = PathBuf::from(format!("{}.sha256", p.display()));
    let ident = identity(p)?;
    if let Ok(t) = fs::read_to_string(&kept) {
        if let [k, v] = t.split_whitespace().collect::<Vec<_>>()[..] {
            if k == ident && v.len() == 64 {
                return Ok(v.to_string());
            }
        }
    }
    let value = sha256_of(p)?;
    if identity(p)? == ident {
        let tmp = PathBuf::from(format!("{}.tmp", kept.display()));
        if fs::write(&tmp, format!("{ident} {value}\n")).is_ok() {
            let _ = fs::rename(&tmp, &kept);
        }
    }
    Ok(value)
}

/// `f` in a child process with a mount namespace of its own: what it mounts is nobody else's and goes with it (the
/// boots this command starts must not inherit a private namespace). Its error is the child's message. Call it while
/// this process has one thread.
pub fn in_own_mounts(sys: &Sys, f: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let mut fds = [0i32; 2];
    // SAFETY: pipe fills two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(format!("pipe: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: fork in a process with one thread; the child only runs `f` and exits.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        // SAFETY: the child's own copy of the read end
        unsafe { libc::close(fds[0]) };
        let r = sys.private_mounts().and_then(|_| f());
        let code = match r {
            Ok(()) => 0,
            Err(msg) => {
                // SAFETY: the write end is this child's
                let mut w = unsafe { <fs::File as std::os::fd::FromRawFd>::from_raw_fd(fds[1]) };
                let _ = w.write_all(msg.as_bytes());
                drop(w);
                1
            }
        };
        // SAFETY: leave without running the parent's exit handlers twice
        unsafe { libc::_exit(code) };
    }
    // SAFETY: the parent's write end is not needed; the read end is ours
    unsafe { libc::close(fds[1]) };
    let mut msg = String::new();
    // SAFETY: fds[0] is open and ours
    let mut r = unsafe { <fs::File as std::os::fd::FromRawFd>::from_raw_fd(fds[0]) };
    let _ = r.read_to_string(&mut msg);
    let mut status = 0;
    // SAFETY: pid is our child
    unsafe { libc::waitpid(pid, &mut status, 0) };
    if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
        Ok(())
    } else if msg.is_empty() {
        Err(format!("the child ended with status {status}"))
    } else {
        Err(msg)
    }
}

/// Mount `img` (`opt`: ro or readwrite) at a new directory in this process's namespace, run `f` on it, unmount it.
pub fn with_mount(
    env: &Env,
    sys: &Sys,
    opt: &str,
    img: &Path,
    f: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let m = std::env::temp_dir().join(format!("beringia-warm-{}-{opt}", std::process::id()));
    fs::create_dir_all(&m).map_err(|e| format!("{}: {e}", m.display()))?;
    let ms = m.display().to_string();
    crate::run::mount::mount(env, sys, opt, &img.display().to_string(), &ms)?;
    let r = f(&m);
    let u = crate::run::mount::unmount(sys, &ms);
    let _ = fs::remove_dir(&m);
    r.and(u)
}

fn now(sys: &Sys, fmt: &str) -> String {
    sys.text("date", [fmt]).unwrap_or_default().trim().to_string()
}

pub struct Args {
    pub cold: PathBuf,
    pub out: PathBuf,
}

struct Warm<'a> {
    sys: &'a Sys,
    ev: PathBuf,
    tmp: PathBuf,
    me: PathBuf,
}

impl Warm<'_> {
    fn say(&self, s: &str) {
        let line = format!("{} {s}", now(self.sys, "+%T"));
        println!("{line}");
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.ev.join("warm.log"))
        {
            let _ = writeln!(f, "{line}");
        }
    }

    fn fail(&self, why: &str) -> String {
        self.say(&format!("FAILED: {why}"));
        self.say(&format!(
            "nothing sealed; {} is kept for a look (remove it before the next try)",
            self.tmp.display()
        ));
        why.to_string()
    }

    /// This program with `args`, its output into the evidence file `log`; whether it succeeded.
    fn me(&self, args: &[&str], envs: &[(&str, &str)], log: &str) -> bool {
        let out = fs::File::create(self.ev.join(log));
        let mut c = Command::new(&self.me);
        c.args(args).envs(envs.iter().copied());
        if let Ok(o) = out {
            if let Ok(e) = o.try_clone() {
                c.stderr(e);
            }
            c.stdout(o);
        }
        c.status().is_ok_and(|s| s.success())
    }
}

fn knob<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub fn run(a: &Args, env: &Env, sys: &Sys) -> Result<ExitCode, String> {
    if !sys.is_root() {
        return Err("run as root".into());
    }
    let cold = fs::canonicalize(&a.cold).map_err(|_| format!("no {}", a.cold.display()))?;
    let out = std::path::absolute(&a.out).map_err(|e| e.to_string())?;
    let (min_idle, windows_n) = (knob("WARM_MIN_IDLE", 85.0f64), knob("WARM_WINDOWS", 2usize));
    let (min_secs, max_secs) = (knob("WARM_MIN_SECS", 300u64), knob("WARM_MAX_SECS", 2400u64));
    let (next_min_secs, max_boots) = (knob("WARM_NEXT_MIN_SECS", 120u64), knob("WARM_MAX_BOOTS", 3u32));
    let user = std::env::var("WARM_USER").unwrap_or_else(|_| "beringia".into());
    let tmp = PathBuf::from(format!("{}.tmp", out.display()));
    if fs::symlink_metadata(&out).is_ok() || fs::symlink_metadata(&tmp).is_ok() {
        return Err(format!(
            "{} or {} exists (remove it first: chattr -i, rm)",
            out.display(),
            tmp.display()
        ));
    }
    let bi: u32 = num(env, "bi", 0);
    if machine::active(sys, bi) {
        return Err("a run is active: end it with beringia stop --run".into());
    }
    // the boots below run with BERINGIA_NO_BUILD=1: the modules are built once here
    crate::run::common::build_modules(env, sys)?;
    let c = beringia_image::apfs::read(&cold).map_err(|e| format!("{}: {e}", cold.display()))?;
    if !beringia_image::apfs::missing_roles(&c.volumes, &["preboot"]).is_empty() {
        return Err(format!("{} is no container image (no Preboot volume)", cold.display()));
    }
    crate::desktop::display::prereq(env)?;
    let desktop_args = crate::desktop::display::boot_args(env);
    let bundle_dir = std::env::var("WARM_BUNDLE_DIR")
        .unwrap_or_else(|_| format!("{}/gpu/dzn/remote-client", var(env, "BERINGIA_WORK")));
    let bundle = PathBuf::from(bundle_dir).join("XnuCpuMetal.bundle");
    if !bundle.is_dir() {
        return Err(format!(
            "no {} (scripts/build/artifacts.sh --gate display-acceptance)",
            bundle.display()
        ));
    }
    let root = env.root().to_path_buf();
    let (_, _, owner_name) = owner(env);
    // as the owner of the tree: the checker asks git for the commit, and git refuses a repository of another user
    let fresh = sys
        .tool("runuser")
        .args(["-u", &owner_name, "--", "python3", "-I"])
        .arg(root.join("tools/build/check_artifacts.py"))
        .args(["--gate", "display-acceptance"])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !fresh {
        return Err(format!(
            "the display-acceptance artifacts are stale (as {owner_name}: scripts/build/artifacts.sh --gate display-acceptance)"
        ));
    }
    crate::run::mount::apfs_module(env, sys)?;

    let ev = PathBuf::from(format!(
        "{}/evidence/warm-golden-{}",
        var(env, "BERINGIA_WORK"),
        now(sys, "+%Y%m%d-%H%M%S")
    ));
    fs::create_dir_all(&ev).map_err(|e| format!("{}: {e}", ev.display()))?;
    let w = Warm {
        sys,
        ev: ev.clone(),
        tmp: tmp.clone(),
        me: std::env::current_exe().map_err(|e| e.to_string())?,
    };
    w.say(&format!("cold image {}; evidence {}", cold.display(), ev.display()));
    let cold_sha = sha256_of(&cold)?;
    w.say(&format!("sha256 {cold_sha}; copying to {}", tmp.display()));
    if !sys.quiet(
        "cp",
        [
            "--sparse=always",
            &cold.display().to_string(),
            &tmp.display().to_string(),
        ],
    ) {
        return Err(w.fail("copying the cold image"));
    }

    w.say("the account, the hosted settings and this tree's CPU Metal bundle");
    let patched = in_own_mounts(sys, || {
        with_mount(env, sys, "readwrite", &tmp, |m| {
            // the System volume from the cold image, another device: linux-apfs-rw must not write a container with
            // another mount
            with_mount(env, sys, "ro", &cold, |g| {
                use beringia_image::{account, patch, settings};
                let mut log = String::new();
                log += &patch::copy_into(&bundle, "/Library/GPUBundles/XnuCpuMetal.bundle", m, patch::ROOT)?;
                let icons = std::env::var("BERINGIA_DISABLE_ICONSERVICES").as_deref() == Ok("1");
                log += &format!("\n{}", settings::hosted_settings(m, icons, patch::ROOT)?);
                let a = account::DEFAULT;
                log += &format!(
                    "\n{}\n",
                    account::gui_user(m, Some(g), &a, account::Owners::image(a.uid))?
                );
                fs::write(ev.join("patch.log"), log).map_err(|e| e.to_string())
            })
        })
    });
    if let Err(e) = patched {
        let _ = fs::write(ev.join("patch.log"), &e);
        return Err(w.fail(&format!("writing the account and settings: {e}")));
    }
    let _ = sys.tool("sync").status();
    let _ = sys.write("/proc/sys/vm/drop_caches", "1");

    let (mut runs, mut secs_all) = (Vec::new(), Vec::new());
    let prefix = var(env, "BERINGIA_LOG_PREFIX").to_string();
    let xnu_mod = var(env, "BERINGIA_XNU_MOD").to_string();
    let tmp_s = tmp.display().to_string();
    let mut n = 0u32;
    let mut last_settle: String;
    loop {
        n += 1;
        let run_id = now(sys, "+%Y%m%d-%H%M%S");
        let run_dir = PathBuf::from(format!("{}/{run_id}", var(env, "BERINGIA_RUNS_DIR")));
        runs.push(run_id.clone());
        let need = if n == 1 { min_secs } else { next_min_secs };
        let load = sys.read("/proc/loadavg").unwrap_or_default();
        let load: Vec<&str> = load.split_whitespace().take(3).collect();
        w.say(&format!(
            "warm-up boot {n} is run {run_id}; host load {}",
            load.join(" ")
        ));
        let side: Option<Child> = Command::new(&w.me)
            .args([
                "display",
                "side",
                &ev.display().to_string(),
                &format!("warm{n}"),
                "--view-only",
            ])
            .stdout(fs::File::create(ev.join(format!("side-warm{n}.txt"))).map_err(|e| e.to_string())?)
            .stderr(Stdio::null())
            .spawn()
            .ok();
        let side_stop = |side: Option<Child>| {
            if let Some(mut c) = side {
                // SAFETY: a TERM to our own child
                unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
                let _ = c.wait();
            }
        };
        let note = format!("warm-golden: boot {n} of {}", cold.display());
        let booted = w.me(
            &["boot", "1"],
            &[
                ("BERINGIA_RUN_ID", &run_id),
                ("BERINGIA_DISK", &tmp_s),
                ("BERINGIA_NO_BUILD", "1"),
                ("BERINGIA_BOOT_ARGS", &desktop_args),
                ("BERINGIA_NOTE", &note),
            ],
            &format!("boot-{n}.log"),
        );
        if !booted {
            side_stop(side);
            w.me(&["stop", "--run"], &[], &format!("stop-{n}.log"));
            return Err(w.fail(&format!("boot {n} (boot-{n}.log)")));
        }
        let t0 = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_secs(3));
        if !w.me(&["net", "up"], &[], &format!("net-up-{n}.log")) {
            w.say(&format!("warning: the network did not come up (net-up-{n}.log)"));
        }
        let mut settled_now = false;
        let trace = run_dir.join("trace.txt");
        let secs = loop {
            std::thread::sleep(std::time::Duration::from_secs(15));
            let secs = t0.elapsed().as_secs() + 3;
            if machine::panicked(&prefix, &sys.text("dmesg", [] as [&str; 0]).unwrap_or_default()) {
                w.say("XNU panicked");
                break secs;
            }
            if !sys.exists(format!("/sys/module/{xnu_mod}")) {
                w.say("the run ended by itself");
                break secs;
            }
            if secs >= need {
                let text = fs::read_to_string(&trace).unwrap_or_default();
                if settle_report(&text, min_idle, windows_n).0 {
                    settled_now = true;
                    break secs;
                }
            }
            if secs >= max_secs {
                break secs;
            }
        };
        let (_, report) = settle_report(&fs::read_to_string(&trace).unwrap_or_default(), min_idle, windows_n);
        let _ = fs::write(ev.join(format!("settle-{n}.txt")), &report);
        last_settle = report.clone();
        secs_all.push(secs.to_string());
        w.say(&format!(
            "boot {n} after {secs} s: {}",
            report.lines().last().unwrap_or("")
        ));
        w.me(&["net", "down"], &[], &format!("net-down-{n}.log"));
        w.me(&["stop", "--run"], &[], &format!("stop-{n}.log"));
        let stop_log = fs::read_to_string(ev.join(format!("stop-{n}.log"))).unwrap_or_default();
        for l in stop_log.lines() {
            w.say(&format!("  stop: {l}"));
        }
        side_stop(side);
        if !stop_log.contains("XNU shut down and halted") {
            return Err(w.fail(&format!("macOS did not shut down orderly (stop-{n}.log)")));
        }
        if !settled_now {
            return Err(w.fail(&format!(
                "the hosted CPUs did not settle within {max_secs} s (settle-{n}.txt)"
            )));
        }
        w.say(&format!(
            "boot {n}'s logs: kept in {}/macos-logs, cleared from the image",
            run_dir.display()
        ));
        let logs = run_dir.join("macos-logs");
        if !w.me(
            &["debug", "harvest", "--clear", &tmp_s, &logs.display().to_string()],
            &[],
            &format!("harvest-{n}.log"),
        ) {
            return Err(w.fail(&format!("harvest --clear (harvest-{n}.log)")));
        }
        let (rc, verdict) = converged_report(&logs.join("unifiedlog.jsonl.gz"));
        let _ = fs::write(ev.join(format!("converged-{n}.txt")), &verdict);
        for l in verdict.lines() {
            w.say(&format!("  boot {n}: {l}"));
        }
        match rc {
            0 => break,
            1 if n < max_boots => continue,
            1 => {
                return Err(w.fail(&format!(
                    "boot {n} still did first-time work (converged-{n}.txt); WARM_MAX_BOOTS is {max_boots}"
                )))
            }
            _ => {
                return Err(w.fail(&format!(
                    "boot {n}'s unified log could not be judged (converged-{n}.txt; harvest-{n}.log)"
                )))
            }
        }
    }
    // harvest --clear removes the crash reports (*.ips); the warm-up boot leaves other reports there too (an analytics
    // census, a .diag), and they would turn up in every run's harvest as if they were the run's own
    let cleared = in_own_mounts(sys, || {
        with_mount(env, sys, "readwrite", &tmp, |m| {
            let mut gone = Vec::new();
            let mut dirs = vec![m.join("Library/Logs/DiagnosticReports")];
            if let Ok(rd) = fs::read_dir(m.join("Users")) {
                dirs.extend(rd.flatten().map(|u| u.path().join("Library/Logs/DiagnosticReports")));
            }
            for d in dirs {
                let mut files = Vec::new();
                files_under(&d, &mut files);
                for f in files {
                    fs::remove_file(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                    gone.push(f.display().to_string());
                }
            }
            fs::write(ev.join("reports-cleared.txt"), gone.join("\n")).map_err(|e| e.to_string())
        })
    });
    if let Err(e) = cleared {
        return Err(w.fail(&format!("clearing the diagnostic reports: {e}")));
    }
    let checked = in_own_mounts(sys, || {
        with_mount(env, sys, "ro", &tmp, |m| {
            let (ok, text) = check_report(&check(m, &user));
            fs::write(ev.join("warm-check.txt"), &text).map_err(|e| e.to_string())?;
            if ok {
                Ok(())
            } else {
                Err(text)
            }
        })
    });
    if let Err(e) = checked {
        eprint!("{e}");
        return Err(w.fail("the image is not warm (warm-check.txt)"));
    }
    for l in fs::read_to_string(ev.join("warm-check.txt"))
        .unwrap_or_default()
        .lines()
    {
        w.say(&format!("  check: {l}"));
    }
    let c = beringia_image::apfs::read(&tmp).map_err(|e| w.fail(&format!("the container's volumes: {e}")))?;
    if !beringia_image::apfs::missing_roles(&c.volumes, &["preboot"]).is_empty() {
        return Err(w.fail("the container's volumes: no Preboot volume"));
    }
    let commit = sys
        .text(
            "runuser",
            [
                "-u",
                &owner_name,
                "--",
                "git",
                "-C",
                &root.display().to_string(),
                "rev-parse",
                "HEAD",
            ],
        )
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());
    let windows_seen = last_settle.lines().filter(|l| l.starts_with("window")).count();
    let mut prov = format!(
        "made={}\ncold_image={}\ncold_sha256={cold_sha}\ncommit={commit}\nwarm_runs={}\nwarm_seconds={}\n\
         settle=min_idle {min_idle}, windows {windows_n}: {windows_seen} windows seen in the last boot\nuser={user}\n\
         bundle={}\nboot_args={desktop_args}\nevidence={}\n",
        now(sys, "-u +%Y-%m-%dT%H:%M:%SZ"),
        cold.display(),
        runs.join(" "),
        secs_all.join(" "),
        bundle.display(),
        ev.display()
    );
    for l in last_settle.lines() {
        prov.push_str(&format!("idle: {l}\n"));
    }
    let pv = PathBuf::from(format!("{}.provenance", out.display()));
    fs::write(&pv, prov).map_err(|e| format!("{}: {e}", pv.display()))?;
    fs::rename(&tmp, &out).map_err(|e| format!("{}: {e}", out.display()))?;
    if !sys.quiet("chattr", ["+i", &out.display().to_string()]) {
        w.say(&format!("warning: chattr +i failed on {}", out.display()));
    }
    // its digest now, kept beside it, so that no boot's preflight reads the whole image
    if digest(&out).is_err() {
        w.say(&format!("warning: no digest of {}", out.display()));
    }
    let used = sys
        .text("du", ["-h", &out.display().to_string()])
        .and_then(|s| s.split_whitespace().next().map(str::to_string))
        .unwrap_or_default();
    w.say(&format!(
        "sealed {} ({used} used); provenance {}",
        out.display(),
        pv.display()
    ));
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(rows: &[&[f64]]) -> String {
        let mut s = String::new();
        for r in rows {
            for (cpu, idle) in r.iter().enumerate() {
                s.push_str(&format!(
                    "[  1.0] xnu: cpu {cpu}: 30.0 s, idle {idle}% (412/s), timer 1150/s\n"
                ));
            }
        }
        s
    }

    #[test]
    fn windows_group_by_the_repeat_of_a_cpu() {
        let w = windows(&lines(&[&[10.0, 20.0, 30.0, 40.0], &[90.0, 91.0, 92.0, 93.0]]));
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].get(&3), Some(&40.0));
        assert_eq!(w[1].get(&0), Some(&90.0));
        let real = "Dec 08 xnu: cpu 0: 30.0 s, idle 23.8% (812/s), timer 1063/s, ipi 1288/s, irq 1287/s, yield 0/s";
        assert_eq!(windows(real)[0].get(&0), Some(&23.8));
        assert!(windows("nothing here").is_empty());
    }

    #[test]
    fn settled_wants_the_last_windows_quiet_in_a_row() {
        let s = |rows: &[&[f64]]| settled(&windows(&lines(rows)), 85.0, 2);
        assert!(s(&[
            &[0.0, 0.0, 0.0, 0.0],
            &[90.0, 91.0, 92.0, 93.0],
            &[86.0, 95.0, 97.0, 85.0]
        ]));
        assert!(!s(&[&[90.0, 91.0, 92.0, 93.0], &[86.0, 95.0, 97.0, 84.9]]));
        assert!(!s(&[&[90.0, 90.0], &[10.0, 90.0], &[90.0, 90.0]]));
        assert!(!s(&[&[99.0, 99.0, 99.0, 99.0]]));
        assert!(!settled(&[], 85.0, 2));
        // a window cut short (read mid-interval) is not judged
        let mut text = lines(&[&[90.0, 90.0, 90.0, 90.0], &[90.0, 90.0, 90.0, 90.0]]);
        text.push_str("xnu: cpu 0: 30.0 s, idle 10.0% (1/s)\n");
        assert!(settled(&windows(&text), 85.0, 2));
        let (ok, report) = settle_report(&lines(&[&[90.0, 91.0], &[92.0, 93.0]]), 85.0, 2);
        assert!(ok && report.contains("window 2: 2 CPUs, idle 92.0-93.0%") && report.ends_with("settled\n"));
        assert!(!settle_report("nothing", 85.0, 2).0);
    }

    fn log(dir: &Path, name: &str, entries: &[(&str, &str)], gz: bool) -> PathBuf {
        let mut text = String::from("{\"header\": true}\nnot json\n");
        for (p, m) in entries {
            text.push_str(&serde_json::json!({"process": p, "message": m}).to_string());
            text.push('\n');
        }
        let p = dir.join(name);
        if gz {
            let mut e = flate2::write::GzEncoder::new(fs::File::create(&p).unwrap(), flate2::Compression::fast());
            e.write_all(text.as_bytes()).unwrap();
            e.finish().unwrap();
        } else {
            fs::write(&p, text).unwrap();
        }
        p
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-warm-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const LOGIN: (&str, &str) = (
        "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow",
        "login state: FinderEtcLaunched",
    );

    #[test]
    fn a_boots_first_time_work_from_its_unified_log() {
        let d = scratch("converged");
        let quiet = log(&d, "quiet.gz", &[LOGIN], true);
        assert_eq!(converged_report(&quiet).0, 0);
        let frame = (
            "/x/WallpaperAerialsExtension",
            "Image cache lookup for x: Failed to create image source",
        );
        let p = log(&d, "frame.gz", &[LOGIN, frame, frame], true);
        let (rc, text) = converged_report(&p);
        assert_eq!(rc, 1);
        assert!(text.contains("first-time work: wallpaper-frame: 2"), "{text}");
        let first = log(
            &d,
            "first",
            &[
                LOGIN,
                ("loginwindow", "Creating login keychain"),
                (
                    "WallpaperAerialsExtension",
                    "Attempting to download full length default aerial x",
                ),
                frame,
            ],
            false,
        );
        let kinds: Vec<String> = converged_report(&first)
            .1
            .lines()
            .map(|l| l.split(':').nth(1).unwrap().trim().to_string())
            .collect();
        assert_eq!(kinds, ["first-login", "wallpaper-download", "wallpaper-frame"]);
        // the same words from another process do not count
        let other = log(&d, "other", &[LOGIN, ("Finder", "Creating login keychain")], false);
        assert_eq!(converged_report(&other).0, 0);
        // a log without a login proves nothing; a missing one is an error, not a verdict
        assert_eq!(converged_report(&log(&d, "nologin", &[frame], false)).0, 2);
        assert_eq!(converged_report(&d.join("missing")).0, 2);
    }

    fn warm_tree(d: &Path) -> PathBuf {
        let m = d.join("m");
        let users = m.join("private/var/db/dslocal/nodes/Default/users");
        fs::create_dir_all(&users).unwrap();
        let mut rec = plist::Dictionary::new();
        rec.insert(
            "name".into(),
            plist::Value::Array(vec![plist::Value::String("beringia".into())]),
        );
        plist::Value::Dictionary(rec)
            .to_file_binary(users.join("beringia.plist"))
            .unwrap();
        fs::create_dir_all(m.join("Library/Preferences")).unwrap();
        let mut lw = plist::Dictionary::new();
        lw.insert("autoLoginUser".into(), plist::Value::String("beringia".into()));
        plist::Value::Dictionary(lw)
            .to_file_binary(m.join("Library/Preferences/com.apple.loginwindow.plist"))
            .unwrap();
        fs::create_dir_all(m.join("private/etc")).unwrap();
        fs::write(m.join("private/etc/kcpassword"), b"x").unwrap();
        fs::create_dir_all(m.join("Users/beringia/Library/Keychains")).unwrap();
        fs::write(m.join("Users/beringia/Library/Keychains/login.keychain-db"), b"kc").unwrap();
        m
    }

    #[test]
    fn a_warm_image_passes_and_each_lack_fails_its_check() {
        let d = scratch("check");
        let m = warm_tree(&d);
        let (ok, text) = check_report(&check(&m, "beringia"));
        assert!(ok, "{text}");
        assert!(text.contains("logs-cleared ok"), "{text}");
        assert!(!check_report(&check(&m, "other")).0);
        for rel in [
            "private/var/db/diagnostics/Persist/0000.tracev3",
            "private/var/log/com.apple.xpc.launchd/launchd.log.1",
            "Library/Logs/DiagnosticReports/x.ips",
            "Users/beringia/Library/Logs/DiagnosticReports/Retired/y.diag",
        ] {
            let p = m.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"log").unwrap();
            let (ok, text) = check_report(&check(&m, "beringia"));
            assert!(!ok && text.contains("logs-cleared FAIL: 1 log file"), "{rel}: {text}");
            fs::remove_file(&p).unwrap();
        }
        fs::remove_file(m.join("Users/beringia/Library/Keychains/login.keychain-db")).unwrap();
        assert!(check_report(&check(&m, "beringia"))
            .1
            .contains("logged-in    FAIL: no login keychain"));
        fs::write(
            m.join("private/var/db/dslocal/nodes/Default/users/beringia.plist"),
            b"garbage",
        )
        .unwrap();
        assert!(check_report(&check(&m, "beringia"))
            .1
            .contains("account      FAIL: unreadable user record"));
        fs::remove_file(m.join("private/etc/kcpassword")).unwrap();
        assert!(check_report(&check(&m, "beringia"))
            .1
            .contains("autologin    FAIL: no "));
    }

    #[test]
    fn the_digest_is_kept_beside_the_image_and_read_again_while_it_is_the_same_file() {
        let d = scratch("digest");
        let img = d.join("system.warm.img");
        fs::write(&img, b"an image\n").unwrap();
        let first = digest(&img).unwrap();
        assert_eq!(first, sha256_of(&img).unwrap());
        let kept = fs::read_to_string(d.join("system.warm.img.sha256")).unwrap();
        assert!(
            kept.trim_end().ends_with(&first) && kept.split_whitespace().count() == 2,
            "{kept}"
        );
        // the kept value is used: a lie in it with the right identity is believed
        let ident = kept.split_whitespace().next().unwrap();
        fs::write(
            d.join("system.warm.img.sha256"),
            format!("{ident} {}\n", "0".repeat(64)),
        )
        .unwrap();
        assert_eq!(digest(&img).unwrap(), "0".repeat(64));
        // another file at the same path is read again
        fs::write(&img, b"another image\n").unwrap();
        assert_eq!(digest(&img).unwrap(), sha256_of(&img).unwrap());
    }
}
