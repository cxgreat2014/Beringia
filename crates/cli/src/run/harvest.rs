// SPDX-License-Identifier: GPL-2.0-only
//! macOS's own logs out of a system image after a run: launchd's log, system.log, crash reports (.ips, the system's
//! and each user's) and the unified log (tracev3 + uuidtext, kept by content: `beringia debug logarchive`), decoded to
//! JSON lines if a decoder is there. `beringia debug harvest [--clear] [IMAGE] [OUTDIR]`, as root; moved from
//! tools/debug/harvest.sh (migration step 6).
//!
//! OUTDIR defaults to "macos-logs" in the newest run directory of the instance, IMAGE to the disk that run booted (its
//! meta.txt: with a golden image, the run's own snapshot or copy; a snapshot gone with a restart of the WSL VM is put
//! together again), else BERINGIA_DISK. --clear then empties the image's unified log, launchd log and crash reports,
//! for an image that is booted again (a per-run copy needs none). Refuses while a loaded loader has the image (XNU
//! writes it) or the run is still loaded and armed. The image is mounted with `beringia image mount` in a private
//! mount namespace (WSL services hold copies of shared mounts, which keeps the loop device and the module busy); a
//! container is read as macOS sees it, and --clear writes its Data volume alone, where all of these logs are.
//!
//! The unified log is decoded with Mandiant's macos-UnifiedLogs (Apache-2.0) `unifiedlog_iterator`
//! (BERINGIA_UNIFIEDLOG) on a Linux scratch copy, into OUTDIR/unifiedlog.jsonl.gz, one JSON object per entry.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use beringia_core::Env;

use super::common::{log, num, var};
use super::sys::Sys;

/// The run directories of instance `n` under `runs` (instance 1's end in -i1), oldest first.
pub fn runs_of(runs: &str, n: u32) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(runs)
        .map(|d| {
            d.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .filter(|p| {
                    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let i = match name.rsplit_once("-i") {
                        Some((_, k)) if !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) => {
                            k.parse().unwrap_or(0)
                        }
                        _ => 0,
                    };
                    name.starts_with('2') && i == n
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn meta(dir: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(dir.join("meta.txt")).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .map(str::to_string)
}

fn temp_dir(parent: &Path, stem: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    for k in 0..1000u32 {
        let d = parent.join(format!("{stem}.{}{k:03}", std::process::id()));
        if fs::create_dir(&d).is_ok() {
            return Ok(d);
        }
    }
    Err(format!("no temporary directory in {}", parent.display()))
}

/// `cp -a SRC/. DST/` when SRC exists.
fn copy_tree(sys: &Sys, src: &Path, dst: &Path) -> Result<(), String> {
    if !src.exists() {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let ok = sys
        .tool("cp")
        .arg("-a")
        .arg(format!("{}/.", src.display()))
        .arg(format!("{}/", dst.display()))
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(()).ok_or(format!("cp -a {} failed", src.display()))
}

fn copy_file(sys: &Sys, src: &Path, dst: &Path) -> Result<(), String> {
    let ok = sys
        .tool("cp")
        .arg("-a")
        .arg(src)
        .arg(dst)
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(()).ok_or(format!("cp -a {} failed", src.display()))
}

/// Deletes the files below `dir` that `pick` takes (by their path); a directory that is not there is no error.
fn delete_below(dir: &Path, pick: &dyn Fn(&Path) -> bool) {
    fn walk(d: &Path, pick: &dyn Fn(&Path) -> bool) -> std::io::Result<()> {
        for e in fs::read_dir(d)? {
            let e = e?;
            let p = e.path();
            let t = e.file_type()?;
            if t.is_dir() {
                walk(&p, pick)?;
            } else if t.is_file() && pick(&p) {
                fs::remove_file(&p)?;
            }
        }
        Ok(())
    }
    if dir.is_dir() {
        if let Err(e) = walk(dir, pick) {
            eprintln!("warning: could not empty {}: {e}", dir.display());
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Copies the logs from the mounted image into `dst`; with `clear`, empties them in the image afterwards.
fn take(sys: &Sys, mnt: &Path, dst: &Path, clear: bool) -> Result<(), String> {
    copy_tree(
        sys,
        &mnt.join("private/var/log/com.apple.xpc.launchd"),
        &dst.join("launchd"),
    )?;
    for f in ["system.log", "install.log"] {
        let p = mnt.join("private/var/log").join(f);
        if p.is_file() {
            copy_file(sys, &p, dst)?;
        }
    }
    copy_tree(
        sys,
        &mnt.join("Library/Logs/DiagnosticReports"),
        &dst.join("DiagnosticReports"),
    )?;
    // the user's own crash reports (Finder's and Safari's go to ~/Library/Logs/DiagnosticReports, not /Library's)
    let mut users: Vec<PathBuf> = fs::read_dir(mnt.join("Users"))
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    users.sort();
    for u in users {
        let d = u.join("Library/Logs/DiagnosticReports");
        if !d.is_dir() {
            continue;
        }
        let out = dst.join("DiagnosticReports");
        fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        let mut ips: Vec<PathBuf> = fs::read_dir(&d)
            .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        ips.sort();
        for f in ips.iter().filter(|f| name_of(f).ends_with(".ips")) {
            copy_file(sys, f, &out)?;
        }
    }
    // the unified log reader wants uuidtext and diagnostics merged into one log-archive directory
    copy_tree(sys, &mnt.join("private/var/db/uuidtext"), &dst.join("logarchive"))?;
    copy_tree(sys, &mnt.join("private/var/db/diagnostics"), &dst.join("logarchive"))?;
    if clear {
        // the logs, not the structure: logd recreates its files; uuidtext stays (it describes the binaries, not a
        // boot). A missing directory is no error: the logs were copied above.
        delete_below(&mnt.join("private/var/db/diagnostics"), &|p| {
            let n = name_of(p);
            n.ends_with(".tracev3") || n.ends_with(".timesync")
        });
        delete_below(&mnt.join("private/var/log/com.apple.xpc.launchd"), &|p| {
            name_of(p).starts_with("launchd.log")
        });
        let reports = mnt.join("Library/Logs/DiagnosticReports");
        delete_below(&reports, &|p| {
            p.parent() == Some(reports.as_path()) && name_of(p).ends_with(".ips")
        });
        delete_below(&mnt.join("Users"), &|p| {
            name_of(p).ends_with(".ips")
                && p.parent()
                    .is_some_and(|d| d.ends_with("Library/Logs/DiagnosticReports"))
        });
        println!("cleared the image's unified log, launchd log and crash reports");
    }
    Ok(())
}

/// Runs one of this program's commands as the owner of the run's directory.
fn as_owner(sys: &Sys, owner: &str, args: &[&str], out: &Path, append: bool) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let Ok(f) = fs::OpenOptions::new()
        .create(true)
        .append(append)
        .write(true)
        .truncate(!append)
        .open(out)
    else {
        return false;
    };
    let Ok(f2) = f.try_clone() else { return false };
    sys.tool("runuser")
        .args(["-u", owner, "--"])
        .arg(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(f)
        .stderr(f2)
        .status()
        .is_ok_and(|s| s.success())
}

pub fn harvest(env: &Env, sys: &Sys, clear: bool, image: Option<&str>, outdir: Option<&str>) -> Result<(), String> {
    if !sys.is_root() {
        return Err("run as root (mount)".into());
    }
    let bi: u32 = num(env, "bi", 0);
    let runs = runs_of(var(env, "BERINGIA_RUNS_DIR"), bi);
    let last = runs.last().cloned();
    let mut img = image.unwrap_or_default().to_string();
    if img.is_empty() {
        if let Some(d) = last.as_ref().and_then(|l| meta(l, "disk")) {
            img = d;
        }
    }
    if img.is_empty() || img == "<none>" {
        img = var(env, "BERINGIA_DISK").to_string();
    }
    // a run's snapshot is gone after a restart of the WSL VM; its files are not
    if let Some(id) = img.strip_prefix("/dev/mapper/beringia-") {
        if !sys.exists(&img) {
            img = super::disk::attach(env, sys, id)?;
        }
    }
    let kind = fs::metadata(sys.path(&img)).map(|m| m.file_type());
    let usable = kind.is_ok_and(|t| t.is_file() || std::os::unix::fs::FileTypeExt::is_block_device(&t));
    if img.is_empty() || !usable {
        return Err(format!(
            "no image {}",
            if img.is_empty() {
                "given, none in the meta.txt of the newest run, no BERINGIA_DISK".to_string()
            } else {
                img.clone()
            }
        ));
    }
    if super::machine::disk_in_use(sys, &img) {
        return Err(format!(
            "{img} is the disk of a loaded run: end the run first (beringia stop --run)"
        ));
    }
    let mut rd = last.clone();
    if let Some(o) = outdir {
        if let Some(p) = Path::new(o).parent().filter(|p| p.join("meta.txt").is_file()) {
            rd = fs::canonicalize(p).ok();
        }
    }
    if let Some(rd) = rd.as_ref().filter(|r| r.join("meta.txt").is_file()) {
        let ri: u32 = meta(rd, "instance")
            .and_then(|v| {
                v.split(|c: char| !c.is_ascii_digit())
                    .next()
                    .and_then(|n| n.parse().ok())
            })
            .unwrap_or(0);
        let win = var(env, "BERINGIA_WIN_DIR");
        let sfx = if ri == 0 { String::new() } else { ri.to_string() };
        let armed = Path::new(win).join(format!("run{sfx}/armed"));
        let loaded = super::machine::loaded(sys).iter().any(|(i, _)| *i == ri);
        let same = fs::read_to_string(&armed)
            .ok()
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("run_dir_wsl="))
                    .map(str::to_string)
            })
            .is_some_and(|d| Path::new(&d) == rd.as_path());
        if !win.is_empty() && loaded && same {
            return Err(format!(
                "run {} of instance {ri} is still loaded: end it first (BERINGIA_INSTANCE={ri} beringia stop --run)",
                name_of(rd)
            ));
        }
    }
    let out = match outdir {
        Some(o) => PathBuf::from(o),
        None => last
            .as_ref()
            .ok_or("no OUTDIR and no run directory under BERINGIA_RUNS_DIR")?
            .join("macos-logs"),
    };
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let out = fs::canonicalize(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let parent = out.parent().unwrap_or(Path::new("/"));
    let owner = sys
        .text("stat", ["-c", "%U", &parent.display().to_string()])
        .ok_or(format!("stat {}", parent.display()))?;
    let tmp_root = Path::new(var(env, "BERINGIA_WORK")).join("tmp");
    // Reclaim stale harvest/harvest-decoded directories left behind if a previous harvest was SIGKILLed.
    if let Ok(entries) = fs::read_dir(&tmp_root) {
        let now = std::time::SystemTime::now();
        for ent in entries.flatten() {
            let name = ent.file_name();
            let s = name.to_string_lossy();
            if !(s.starts_with("harvest.") || s.starts_with("harvest-decoded.")) {
                continue;
            }
            let stale = ent
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age > std::time::Duration::from_secs(1800));
            if stale {
                let _ = fs::remove_dir_all(ent.path());
            }
        }
    }
    let scratch = temp_dir(&tmp_root, "harvest")?;
    struct Gone(Vec<PathBuf>);
    impl Drop for Gone {
        fn drop(&mut self) {
            for d in &self.0 {
                let _ = fs::remove_dir_all(d);
            }
        }
    }
    let mut gone = Gone(vec![scratch.clone()]);
    log(&format!("copying logs from {img}"));
    sys.private_mounts()?;
    let mnt = temp_dir(&std::env::temp_dir(), "beringia-harvest-mnt")?;
    let mnt_s = mnt.display().to_string();
    super::mount::mount(env, sys, if clear { "readwrite" } else { "ro" }, &img, &mnt_s)?;
    let took = take(sys, &mnt, &scratch, clear);
    let _ = sys.quiet("sync", [] as [&str; 0]);
    let unmounted = super::mount::unmount(sys, &mnt_s);
    let _ = fs::remove_dir(&mnt);
    took?;
    unmounted?;
    let _ = sys.quiet("chown", ["-R", &format!("{owner}:"), &scratch.display().to_string()]);
    let store = out
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .unwrap_or(Path::new("/"))
        .join("shared/uuidtext");
    let (sc, st) = (scratch.display().to_string(), store.display().to_string());
    let cas = scratch.join("harvest-cas.txt");
    let keep = |why: &str| -> String {
        log(why);
        let _ = sys
            .tool("cp")
            .args([
                "-r",
                "--preserve=timestamps",
                &format!("{sc}/."),
                &format!("{}/", out.display()),
            ])
            .status();
        let _ = sys.quiet("chown", ["-R", &format!("{owner}:"), &out.display().to_string()]);
        why.to_string()
    };
    let la = format!("{sc}/logarchive");
    if !as_owner(
        sys,
        &owner,
        &["debug", "logarchive", "store", &la, "--store", &st, "--apply"],
        &cas,
        false,
    ) {
        return Err(keep(&format!(
            "log archive store failed; keeping the original logarchive in {}",
            out.display()
        )));
    }
    let decoder = var(env, "BERINGIA_UNIFIEDLOG");
    let runnable = fs::metadata(decoder).is_ok_and(|m| {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    });
    if !decoder.is_empty() && runnable {
        log("decoding the unified log");
        let decoded = temp_dir(&Path::new(var(env, "BERINGIA_WORK")).join("tmp"), "harvest-decoded")?;
        gone.0.push(decoded.clone());
        let ds = decoded.display().to_string();
        let _ = sys.quiet("chown", [format!("{owner}:").as_str(), ds.as_str()]);
        if !as_owner(
            sys,
            &owner,
            &["debug", "logarchive", "assemble", &la, &ds, "--store", &st],
            &cas,
            true,
        ) {
            return Err(keep(&format!(
                "log archive assemble failed; keeping the refs in {}",
                out.display()
            )));
        }
        // in the scratch directory: the decoder also writes an issues.jsonl into the current directory
        let stderr = fs::File::create(scratch.join("unifiedlog.stderr")).map_err(|e| e.to_string())?;
        let stdout = stderr.try_clone().map_err(|e| e.to_string())?;
        let ok = sys
            .tool("runuser")
            .args(["-u", &owner, "--", decoder, "-m", "log-archive", "-i", &ds, "-o"])
            .arg(scratch.join("unifiedlog.jsonl"))
            .current_dir(&scratch)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            let _ = sys.quiet("gzip", ["-1", &format!("{sc}/unifiedlog.jsonl")]);
        } else {
            log("unifiedlog_iterator failed (see unifiedlog.stderr)");
        }
        let _ = fs::remove_dir_all(&decoded);
    }
    // timestamps only: OUTDIR is often on drvfs (/mnt/c), where owners and modes cannot be kept
    let ok = sys
        .tool("cp")
        .args([
            "-r",
            "--preserve=timestamps",
            &format!("{sc}/."),
            &format!("{}/", out.display()),
        ])
        .status()
        .is_ok_and(|s| s.success());
    let _ = sys.quiet("chown", ["-R", &format!("{owner}:"), &out.display().to_string()]);
    if !ok {
        return Err(format!("copying into {} failed", out.display()));
    }
    let _ = sys.tool("ls").args(["-la"]).arg(&out).status();
    Ok(())
}
