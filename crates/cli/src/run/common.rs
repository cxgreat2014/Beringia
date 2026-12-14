// SPDX-License-Identifier: GPL-2.0-only
//! What every run command shares: messages as the scripts printed them, the preparation's time marks, the tree's
//! owner, the modules' build.
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use beringia_core::Env;

use super::sys::Sys;

/// "==> MESSAGE" (the scripts' log).
pub fn log(msg: &str) {
    println!("==> {msg}");
}

/// A variable of the configuration, "" when unset.
pub fn var<'a>(env: &'a Env, name: &str) -> &'a str {
    env.get(name).unwrap_or("")
}

/// A number from the environment (a run's switches: BERINGIA_LOCK_WAIT and the like), with its default.
pub fn num<T: std::str::FromStr>(env: &Env, name: &str, default: T) -> T {
    env.get(name).and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// When a step of a boot's preparation ended, appended to BERINGIA_PREP_LOG when the entry set it
/// (tools/perf/prep-times.py turns the marks into each step's seconds).
pub fn prep_mark(step: &str) {
    let Ok(f) = std::env::var("BERINGIA_PREP_LOG") else {
        return;
    };
    if f.is_empty() {
        return;
    }
    let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(f) {
        let _ = writeln!(file, "{}.{:09} {step}", t.as_secs(), t.subsec_nanos());
    }
}

/// The tree's owner: (uid, gid, name).
pub fn owner(env: &Env) -> (u32, u32, String) {
    let root = env.root();
    let m = std::fs::metadata(root).ok();
    let (uid, gid) = m.map_or((0, 0), |m| (m.uid(), m.gid()));
    // SAFETY: getpwuid returns a pointer to static storage or null; read at once.
    let name = unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() {
            uid.to_string()
        } else {
            std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned()
        }
    };
    (uid, gid, name)
}

/// Builds the host and loader modules in the tree against LINUX_KDIR, as the tree's owner (root-owned objects break
/// the owner's next build). Built, not only found: make rebuilds only what changed, and a loader left from an older
/// build once answered the disk's unmaps with EINVAL (runs of 2026-12-14).
pub fn build_modules(env: &Env, sys: &Sys) -> Result<(), String> {
    let (uid, _, name) = owner(env);
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    let kdir = format!("KDIR={}", var(env, "LINUX_KDIR"));
    for d in ["native/linux/host", "native/linux/loader"] {
        let dir = env.root().join(d);
        let mut c = if uid != 0 && uid != me {
            let mut c = sys.tool("runuser");
            c.args(["-u", &name, "--", "make"]);
            c
        } else {
            sys.tool("make")
        };
        c.arg("-s")
            .arg("-C")
            .arg(&dir)
            .arg(&kdir)
            .stdout(std::process::Stdio::null());
        if !c.status().is_ok_and(|s| s.success()) {
            return Err(format!(
                "building {d} failed (make -C {d} KDIR=$LINUX_KDIR as {name} shows why)"
            ));
        }
    }
    Ok(())
}

/// Copies a file into place with mode 0644 (install -m 0644).
pub fn install(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = dst.with_extension("install-tmp");
    std::fs::copy(src, &tmp)
        .and_then(|_| std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)))
        .and_then(|()| std::fs::rename(&tmp, dst))
        .map_err(|e| format!("{} -> {}: {e}", src.display(), dst.display()))
}
