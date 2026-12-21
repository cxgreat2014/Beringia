// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image cryptexes [ASSETS]` (was tools/disk/restore-cryptexes.sh), as root, one boot (a job that holds the
//! whole machine): restore the update's OS and App cryptex images on a machine that has no macOS yet. The native image
//! needs them (`beringia image build`'s CRYPTEX1); the update ships them only as RIDIFF10 patches, and macOS's own
//! RawImagePatch, which restores them bit for bit, runs only in a booted macOS (docs/research/
//! 2026-12-12-image-builder-phase0.md, "还原 OS 映像的第二条路"). So a bootstrap system boots once:
//!   1. the OS cryptex's dyld shared cache, from the update's patch (beringia image dyld-cache);
//!   2. the bootstrap image: the update's System volume with that cache on it and no cryptex in Preboot (image build
//!      --bootstrap);
//!   3. into its Data volume: both patches, tools/macos/rawimgpatch and the console channel's daemon;
//!   4. boot it (the software display path: nothing is shown), run rawimgpatch for app.dmg and os.dmg over the console
//!      channel (RawImagePatch checks what it wrote against the digests the patch carries), shut it down;
//!   5. CRYPTEX1 from the restored images and the update's root hashes, trust caches and ticket (image cryptex1), with
//!      SHA256SUMS; the bootstrap image is removed.
//!
//! ASSETS: default BERINGIA_ASSETS (ota/AssetData in it); writes ASSETS/cryptex1. Needs the kernel and the kernel
//! collection, beringia-chand (`cargo xtask macos chand`), rawimgpatch (`cargo xtask macos rawimgpatch`) and apfsprogs;
//! about 40 GB free under BERINGIA_WORK. Evidence: BERINGIA_WORK/restore-cryptexes (kept when it fails; the next try
//! keeps its logs in restore-cryptexes.failed-<time> and starts anew) and the boot's run directory.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use beringia_core::Env;

use super::warm::{in_own_mounts, with_mount};
use crate::run::common::{num, owner, var};
use crate::run::machine;
use crate::run::sys::Sys;

fn now(sys: &Sys, fmt: &str) -> String {
    sys.text("date", [fmt]).unwrap_or_default().trim().to_string()
}

fn say(sys: &Sys, s: &str) {
    println!("{} {s}", now(sys, "+%T"));
}

/// The loop devices attached to `img`.
fn loops_of(sys: &Sys, img: &Path) -> Vec<String> {
    sys.text("losetup", ["-n", "-O", "NAME", "-j", &img.display().to_string()])
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn release(sys: &Sys, img: &Path) {
    for l in loops_of(sys, img) {
        let _ = sys.tool("losetup").args(["-d", &l]).status();
    }
    if img.exists() {
        let _ = sys.tool("chattr").args(["-i", &img.display().to_string()]).status();
    }
}

/// This program with `args` (and `envs`), its output into `log`; whether it succeeded.
fn me(args: &[&str], envs: &[(&str, &str)], log: &Path) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut c = Command::new(exe);
    c.args(args).envs(envs.iter().copied());
    if let Ok(o) = fs::File::create(log) {
        if let Ok(e) = o.try_clone() {
            c.stderr(e);
        }
        c.stdout(o);
    }
    c.status().is_ok_and(|s| s.success())
}

fn tail(p: &Path, n: usize) -> String {
    let t = fs::read_to_string(p).unwrap_or_default();
    let lines: Vec<&str> = t.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

pub fn run(assets: Option<PathBuf>, env: &Env, sys: &Sys) -> Result<ExitCode, String> {
    if !sys.is_root() {
        return Err("run as root (wsl -u root)".into());
    }
    let assets = assets.unwrap_or_else(|| PathBuf::from(var(env, "BERINGIA_ASSETS")));
    let ota = assets.join("ota/AssetData");
    let patches = ota.join("payloadv2/image_patches");
    let out = assets.join("cryptex1");
    let build = PathBuf::from(var(env, "BERINGIA_BUILD"));
    let chand = build.join("tools/beringia/beringia-chand");
    let rawimg = build.join("tools/macos/rawimgpatch");
    for f in [
        patches.join("cryptex-system-x86_64"),
        patches.join("cryptex-app"),
        ota.join("boot/Firmware"),
        chand.clone(),
        rawimg.clone(),
    ] {
        if !f.exists() {
            return Err(format!("no {}", f.display()));
        }
    }
    if out.join("os.dmg").exists() {
        return Err(format!("{}/os.dmg exists: the cryptexes are restored", out.display()));
    }
    let bi: u32 = num(env, "bi", 0);
    if machine::active(sys, bi) {
        return Err("a run is going: end it first".into());
    }
    let (uid, gid, owner_name) = owner(env);
    let work = PathBuf::from(var(env, "BERINGIA_WORK"));
    let w = work.join("restore-cryptexes");
    let img = w.join("bootstrap.img");
    if w.exists() {
        // a try that failed (beringia setup runs this again): its logs kept beside it, its 40G image not
        let kept = PathBuf::from(format!("{}.failed-{}", w.display(), now(sys, "+%Y%m%d-%H%M%S")));
        fs::create_dir_all(&kept).map_err(|e| format!("{}: {e}", kept.display()))?;
        for e in fs::read_dir(&w).map_err(|e| e.to_string())?.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "log" || x == "txt") {
                let _ = fs::copy(&p, kept.join(e.file_name()));
            }
        }
        release(sys, &img);
        release(sys, &PathBuf::from(format!("{}.tmp", img.display())));
        fs::remove_dir_all(&w).map_err(|e| format!("{}: {e}", w.display()))?;
        say(
            sys,
            &format!("an earlier try failed: its logs are in {}", kept.display()),
        );
    }
    // what the bootstrap writes (25F80, measured): the System volume 19.2 GB, the dyld cache 5.8 GB, the patches and
    // os.dmg on Data about 4 GB; the image is sparse
    let free = sys
        .text("df", ["-BG", "--output=avail", &work.display().to_string()])
        .unwrap_or_default()
        .lines()
        .last()
        .unwrap_or("")
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse::<u64>()
        .unwrap_or(0);
    if free < 40 {
        return Err(format!(
            "{} has {free} GiB free; the bootstrap needs about 40",
            work.display()
        ));
    }
    fs::create_dir_all(&w).map_err(|e| format!("{}: {e}", w.display()))?;
    let result = restore(
        env,
        sys,
        &assets,
        &ota,
        &patches,
        &out,
        &chand,
        &rawimg,
        &w,
        &img,
        (uid, gid, &owner_name),
    );
    release(sys, &img);
    match result {
        Ok(()) => {
            let _ = fs::remove_dir_all(&w);
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => {
            say(sys, &format!("failed: {} is kept for a look", w.display()));
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn restore(
    env: &Env,
    sys: &Sys,
    assets: &Path,
    ota: &Path,
    patches: &Path,
    out: &Path,
    chand: &Path,
    rawimg: &Path,
    w: &Path,
    img: &Path,
    (uid, gid, owner_name): (u32, u32, &str),
) -> Result<(), String> {
    crate::run::mount::apfs_module(env, sys)?;
    let s = |p: &Path| p.display().to_string();
    say(sys, "1. the OS cryptex's dyld cache");
    let dyld = w.join("dyld");
    if !me(
        &[
            "image",
            "dyld-cache",
            &s(&patches.join("cryptex-system-x86_64")),
            &s(&dyld),
        ],
        &[],
        &w.join("dyld.txt"),
    ) {
        return Err(format!("the dyld cache ({})", w.join("dyld.txt").display()));
    }
    say(sys, "2. the bootstrap image");
    let build_log = w.join("build.log");
    if !me(
        &[
            "image",
            "build",
            "--bootstrap",
            &s(&ota.join("payloadv2")),
            &s(&dyld),
            &s(img),
        ],
        &[],
        &build_log,
    ) {
        eprintln!("{}", tail(&build_log, 5));
        return Err(format!("image build --bootstrap failed ({})", build_log.display()));
    }
    let _ = sys.tool("chattr").args(["-i", &s(img)]).status();
    let _ = fs::remove_dir_all(&dyld);

    say(
        sys,
        "3. the patches, rawimgpatch and the console channel into its Data volume",
    );
    in_own_mounts(sys, || {
        with_mount(env, sys, "readwrite", img, |m| {
            let d = m.join("private/var/tmp/beringia-cx");
            fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            for f in [
                patches.join("cryptex-system-x86_64"),
                patches.join("cryptex-app"),
                rawimg.to_path_buf(),
            ] {
                let name = f.file_name().unwrap_or_default().to_os_string();
                fs::copy(&f, d.join(&name)).map_err(|e| format!("{}: {e}", f.display()))?;
            }
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.join("rawimgpatch"), fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
            let said = beringia_image::patch::chan_daemon(chand, m, "beringia", beringia_image::patch::ROOT)?;
            fs::write(w.join("put.log"), said).map_err(|e| e.to_string())?;
            let _ = sys.tool("sync").status();
            Ok(())
        })
    })
    .map_err(|e| format!("writing into the bootstrap's Data volume: {e}"))?;

    say(sys, "4. the bootstrap boot");
    let run_id = now(sys, "+%Y%m%d-%H%M%S");
    // a desktop run's arguments with no GPU path: nothing is shown
    let args = crate::desktop::display::boot_args(env)
        .replace("beringia_metal=2", "beringia_metal=0")
        .replace("beringia_present=2", "beringia_present=0");
    let note = format!("restore-cryptexes: the bootstrap of {}", assets.display());
    let boot_log = w.join("boot.log");
    if !me(
        &["boot", "1"],
        &[
            ("BERINGIA_RUN_ID", &run_id),
            ("BERINGIA_DISK", &s(img)),
            ("BERINGIA_BOOT_ARGS", &args),
            ("BERINGIA_NOTE", &note),
        ],
        &boot_log,
    ) {
        me(&["stop", "--run"], &[], &w.join("stop.log"));
        eprintln!("{}", tail(&boot_log, 5));
        return Err(format!("the bootstrap did not boot ({})", boot_log.display()));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // a command in macOS as root over the console channel, as the tree's owner (the channel's socket is theirs)
    let guest = |secs: &str, cmd: &[&str], log: Option<&Path>| -> bool {
        let mut c = sys.tool("runuser");
        c.args(["-u", owner_name, "--", "timeout", secs])
            .arg(&exe)
            .args(["--wait", "5", "exec", "-u", "root", "-n", "--"])
            .args(cmd);
        match log.and_then(|l| fs::File::create(l).ok()) {
            Some(o) => {
                if let Ok(e) = o.try_clone() {
                    c.stderr(e);
                }
                c.stdout(o);
            }
            None => {
                c.stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
            }
        }
        c.status().is_ok_and(|st| st.success())
    };
    let stop_it = || me(&["stop", "--run"], &[], &w.join("stop.log"));
    let prefix = var(env, "BERINGIA_LOG_PREFIX").to_string();
    let xnu_mod = var(env, "BERINGIA_XNU_MOD").to_string();
    let mut n = 0;
    while !guest("30", &["/usr/bin/true"], None) {
        n += 1;
        if machine::panicked(&prefix, &sys.text("dmesg", [] as [&str; 0]).unwrap_or_default()) {
            stop_it();
            return Err(format!("XNU panicked in the bootstrap (run {run_id})"));
        }
        if !sys.exists(format!("/sys/module/{xnu_mod}")) {
            return Err(format!("the bootstrap ended by itself (run {run_id})"));
        }
        if n >= 60 {
            stop_it();
            return Err(format!(
                "the console channel did not answer in 10 minutes (run {run_id})"
            ));
        }
        std::thread::sleep(std::time::Duration::from_secs(10));
    }
    say(
        sys,
        &format!(
            "the console channel answers after {} s; RawImagePatch: app.dmg, then os.dmg",
            n * 10
        ),
    );
    let restore_log = w.join("restore.log");
    let ok = guest(
        "3600",
        &[
            "/bin/sh",
            "-c",
            "cd /private/var/tmp/beringia-cx && ./rawimgpatch cryptex-app app.dmg && \
             ./rawimgpatch cryptex-system-x86_64 os.dmg && rm -f cryptex-app cryptex-system-x86_64 && /bin/sync",
        ],
        Some(&restore_log),
    );
    print!("{}", fs::read_to_string(&restore_log).unwrap_or_default());
    stop_it();
    if !fs::read_to_string(w.join("stop.log"))
        .unwrap_or_default()
        .contains("XNU shut down and halted")
    {
        say(
            sys,
            &format!(
                "warning: the bootstrap did not shut down orderly ({})",
                w.join("stop.log").display()
            ),
        );
    }
    if !ok {
        return Err(format!(
            "RawImagePatch failed ({}, run {run_id})",
            restore_log.display()
        ));
    }

    say(sys, "5. CRYPTEX1");
    let restored = w.join("restored");
    fs::create_dir_all(&restored).map_err(|e| e.to_string())?;
    in_own_mounts(sys, || {
        with_mount(env, sys, "readwrite", img, |m| {
            for f in ["os.dmg", "app.dmg"] {
                let src = m.join("private/var/tmp/beringia-cx").join(f);
                fs::copy(&src, restored.join(f)).map_err(|e| format!("{}: {e}", src.display()))?;
            }
            Ok(())
        })
    })
    .map_err(|e| format!("copying the restored images out of the bootstrap: {e}"))?;
    let tmp = PathBuf::from(format!("{}.tmp", out.display()));
    let _ = fs::remove_dir_all(&tmp);
    if !me(
        &[
            "image",
            "cryptex1",
            "--firmware",
            &s(&ota.join("boot/Firmware")),
            "--restored",
            &s(&restored),
            &s(&tmp),
        ],
        &[],
        &w.join("cryptex1.log"),
    ) {
        return Err(format!("image cryptex1 ({})", w.join("cryptex1.log").display()));
    }
    let mut sums = String::new();
    let mut names: Vec<_> = fs::read_dir(&tmp)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .collect();
    names.sort();
    for p in &names {
        let d = super::warm::sha256_of(p)?;
        sums.push_str(&format!(
            "{d}  {}\n",
            p.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    fs::write(tmp.join("SHA256SUMS"), &sums).map_err(|e| e.to_string())?;
    let mut stack = vec![tmp.clone()];
    while let Some(p) = stack.pop() {
        let _ = std::os::unix::fs::lchown(&p, Some(uid), Some(gid));
        if p.is_dir() {
            stack.extend(fs::read_dir(&p).map_err(|e| e.to_string())?.flatten().map(|e| e.path()));
        }
    }
    fs::rename(&tmp, out).map_err(|e| format!("{}: {e}", out.display()))?;
    print!("{sums}");
    say(sys, &format!("restored: {} (bootstrap run {run_id})", out.display()));
    Ok(())
}
