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

/// When a step of a boot's preparation ended, appended to BERINGIA_PREP_LOG when the entry set it (prep_times turns
/// the marks into each step's seconds).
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

/// Each step of a boot's preparation and its seconds, longest first, then the whole, from prep_mark's lines (seconds
/// since the epoch, then the step that ended); a line that is not a mark is passed over.
pub fn prep_times(log: &str) -> String {
    let marks: Vec<(f64, &str)> = log
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let (t, name) = l.split_once(' ').unwrap_or((l, ""));
            t.parse::<f64>().ok().map(|t| (t, name))
        })
        .collect();
    let mut rows: Vec<(&str, f64)> = marks.windows(2).map(|w| (w[1].1, w[1].0 - w[0].0)).collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total = match (marks.first(), marks.last()) {
        (Some(a), Some(b)) => b.0 - a.0,
        _ => 0.0,
    };
    let mut out = String::new();
    for (name, secs) in rows {
        out += &format!("{secs:7.2} s  {name}\n");
    }
    out + &format!("{total:7.2} s  in all, start to the last mark\n")
}

/// A release's runtime (/opt/beringia): `xtask release` wrote RELEASE into a `git archive` of its commit and built
/// its artifacts from that commit; a development tree has .git.
pub fn release_tree(root: &std::path::Path) -> bool {
    root.join("RELEASE").is_file() && !root.join(".git").exists()
}

/// The artifact registry's directories in this configuration: the tree, BERINGIA_WORK, BERINGIA_BUILD and
/// BERINGIA_GPUD_OUT.
pub fn artifact_paths(env: &Env) -> beringia_artifacts::Paths {
    beringia_artifacts::Paths::new(
        env.root(),
        std::path::Path::new(var(env, "BERINGIA_WORK")),
        std::path::Path::new(var(env, "BERINGIA_BUILD")),
        env.get("BERINGIA_GPUD_OUT"),
    )
}

/// The gate's artifacts checked against this tree (beringia_artifacts, as `cargo xtask artifacts check --gate GATE`):
/// nothing, or each stale artifact and why, printed to stderr as the check prints them. A release's runtime has none
/// to check: its artifacts are its own commit's.
pub fn stale_artifacts(env: &Env, gate: &str) -> Result<Vec<(String, String)>, String> {
    let root = env.root();
    if release_tree(root) {
        return Ok(Vec::new());
    }
    let stale = beringia_artifacts::check(
        &beringia_artifacts::gate(gate)?,
        &artifact_paths(env),
        &beringia_artifacts::builtin(),
    )?;
    for (artifact, error) in &stale {
        eprintln!("STALE {artifact}: {error}");
        eprintln!("fix: {}", beringia_artifacts::fix(artifact));
    }
    Ok(stale)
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
    if var(env, "BERINGIA_NO_BUILD") == "1" {
        return Ok(());
    }
    let mstate = var(env, "BERINGIA_MACHINE_STATE");
    let _lock = if !mstate.is_empty() && !sys.is_test() {
        let _ = std::fs::create_dir_all(sys.path(mstate));
        super::lock::Flock::take(&sys.path(format!("{mstate}/build.lock")), 120)
            .ok()
            .flatten()
    } else {
        None
    };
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

/// Extract the `vermagic=` kernel release token from a compiled Linux `.ko` ELF binary's `.modinfo` bytes (v0.5.0).
pub fn extract_vermagic_release(ko_bytes: &[u8]) -> Option<String> {
    let needle = b"vermagic=";
    let pos = ko_bytes.windows(needle.len()).position(|w| w == needle)?;
    let rest = &ko_bytes[pos + needle.len()..];
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let text = std::str::from_utf8(&rest[..end]).ok()?;
    text.split_whitespace().next().map(str::to_string)
}

/// Read the kernel release string embedded in a compiled `.ko` file on disk.
pub fn module_vermagic(ko: &Path) -> Option<String> {
    std::fs::read(ko).ok().and_then(|b| extract_vermagic_release(&b))
}

/// Result of verifying or rebuilding host kernel modules against the running WSL2 kernel (v0.5.0).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ModuleEnsureReport {
    pub kernel_release: String,
    pub kdir: String,
    pub kdir_ready: bool,
    pub host_vermagic: Option<String>,
    pub loader_vermagic: Option<String>,
    pub rebuilt: bool,
}

/// Ensure `beringia_host.ko` and `beringia_xnu.ko` match the running kernel release (`uname -r`):
/// when WSL2 updates its kernel (e.g. 6.6.x <-> 6.18.x) and the compiled `.ko` vermagic no longer matches,
/// automatically rebuild against `LINUX_KDIR` (or trigger `beringia setup --only runtime.link` when `build_headers`
/// is requested and `Module.symvers` is missing).
pub fn ensure_modules(env: &Env, sys: &Sys, build_headers: bool) -> Result<ModuleEnsureReport, String> {
    let kernel_release = sys.text("uname", ["-r"]).unwrap_or_default().trim().to_string();
    let kdir = var(env, "LINUX_KDIR").to_string();
    let mut kdir_ready = Path::new(&kdir).join("Module.symvers").is_file();

    if !kdir_ready && build_headers && kernel_release.contains("microsoft-standard-WSL2") {
        let exe = std::env::current_exe().unwrap_or_else(|_| "beringia".into());
        let st = std::process::Command::new(exe)
            .args(["setup", "--only", "runtime.link"])
            .status()
            .map_err(|e| format!("beringia setup --only runtime.link: {e}"))?;
        if !st.success() {
            return Err(format!(
                "building WSL2 kernel headers for {kernel_release} failed (run `beringia setup --only runtime.link`)"
            ));
        }
        let work_kdir = Path::new(var(env, "BERINGIA_WORK"))
            .join("kernel")
            .join(&kernel_release)
            .join("build");
        kdir_ready = work_kdir.join("Module.symvers").is_file() || Path::new(&kdir).join("Module.symvers").is_file();
    }

    let host_ko = env.root().join("native/linux/host/beringia_host.ko");
    let loader_ko = env.root().join("native/linux/loader/beringia_xnu.ko");
    let host_vm = module_vermagic(&host_ko);
    let loader_vm = module_vermagic(&loader_ko);
    let needs_rebuild =
        host_vm.as_deref() != Some(kernel_release.as_str()) || loader_vm.as_deref() != Some(kernel_release.as_str());

    let mut rebuilt = false;
    if needs_rebuild && kdir_ready {
        build_modules(env, sys)?;
        rebuilt = true;
    }

    Ok(ModuleEnsureReport {
        kernel_release,
        kdir,
        kdir_ready,
        host_vermagic: module_vermagic(&host_ko),
        loader_vermagic: module_vermagic(&loader_ko),
        rebuilt,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Before cutting the 33 s before the hosted kernel starts: each step's share (was tests/tools/test_prep_times.py).
    #[test]
    fn each_step_is_the_time_since_the_mark_before_longest_first() {
        let out = prep_times("100.0 start\n101.5 checks\n104.0 preflight\nnot a mark\n119.5 image patch\n");
        assert_eq!(
            out,
            "  15.50 s  image patch\n   2.50 s  preflight\n   1.50 s  checks\n  19.50 s  in all, start to the last mark\n"
        );
        assert_eq!(prep_times(""), "   0.00 s  in all, start to the last mark\n");
    }

    #[test]
    fn a_release_tree_has_release_and_no_git() {
        let d = std::env::temp_dir().join(format!("beringia-release-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(!release_tree(&d));
        std::fs::write(d.join("RELEASE"), "commit=abc\n").unwrap();
        assert!(release_tree(&d));
        std::fs::create_dir(d.join(".git")).unwrap();
        assert!(!release_tree(&d), "a development tree");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extracts_vermagic_release_from_modinfo_bytes() {
        let fake_ko =
            b"\x7fELF\0\0vermagic=6.6.87.2-microsoft-standard-WSL2 SMP preempt mod_unload \0author=beringia\0";
        assert_eq!(
            extract_vermagic_release(fake_ko).as_deref(),
            Some("6.6.87.2-microsoft-standard-WSL2")
        );
        assert_eq!(extract_vermagic_release(b"no modinfo here"), None);
    }
}
