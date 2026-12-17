// SPDX-License-Identifier: GPL-2.0-only
//! `beringia image prepare COLD_IMAGE OUTPUT_IMAGE`, as root: the golden image of an install whose user sets macOS up
//! themselves (docs/adr/0018-the-user-sets-macos-up.md; setup's image.prepare).
//!
//! 1. COLD_IMAGE (only read: the container setup's image.build made) is copied to OUTPUT_IMAGE.tmp, sparse;
//! 2. the hosted settings and this tree's CPU Metal bundle are written into it. No account: macOS's own Setup
//!    Assistant makes it at the first start, with the name and password its user chooses;
//! 3. OUTPUT_IMAGE.provenance is written (`kind=own`), the image moved into place, made immutable, its digest kept.
//!
//! Nothing boots here (the warm-up's boots are what `beringia image warm` is for): this takes about a minute, most of
//! it the copy and the digest.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beringia_core::Env;
use beringia_image::patch::Owner;

use super::warm::{digest, in_own_mounts, sha256_of, with_mount};
use crate::run::common::{owner, var};
use crate::run::machine;
use crate::run::sys::Sys;

/// What a mounted image is given: the CPU Metal bundle and the hosted settings. The text says what was written.
pub fn patch_tree(m: &Path, bundle: &Path, iconservices_off: bool, owner: Owner) -> Result<String, String> {
    use beringia_image::{patch, settings};
    let mut log = patch::copy_into(bundle, "/Library/GPUBundles/XnuCpuMetal.bundle", m, owner)?;
    log += &format!("\n{}\n", settings::hosted_settings(m, iconservices_off, owner)?);
    Ok(log)
}

/// The provenance file's text. `kind=own` is what tells this image from a warmed one, which has no such line
/// ([`crate::run::disk::kind`]).
pub fn provenance(made: &str, cold: &Path, cold_sha: &str, commit: &str, bundle: &Path) -> String {
    format!(
        "kind=own\nmade={made}\ncold_image={}\ncold_sha256={cold_sha}\ncommit={commit}\nbundle={}\n",
        cold.display(),
        bundle.display()
    )
}

pub fn run(cold: &Path, out: &Path, env: &Env, sys: &Sys) -> Result<ExitCode, String> {
    if !sys.is_root() {
        return Err("run as root".into());
    }
    let cold = fs::canonicalize(cold).map_err(|_| format!("no {}", cold.display()))?;
    let out = std::path::absolute(out).map_err(|e| e.to_string())?;
    let tmp = PathBuf::from(format!("{}.tmp", out.display()));
    if fs::symlink_metadata(&out).is_ok() || fs::symlink_metadata(&tmp).is_ok() {
        return Err(format!(
            "{} or {} exists (remove it first: chattr -i, rm)",
            out.display(),
            tmp.display()
        ));
    }
    if machine::active(sys, crate::run::common::num(env, "bi", 0)) {
        return Err("a run is active: end it with beringia stop --run".into());
    }
    let preboot = |img: &Path| -> Result<(), String> {
        let c = beringia_image::apfs::read(img).map_err(|e| format!("{}: {e}", img.display()))?;
        if !beringia_image::apfs::missing_roles(&c.volumes, &["preboot"]).is_empty() {
            return Err(format!("{} is no container image (no Preboot volume)", img.display()));
        }
        Ok(())
    };
    preboot(&cold)?;
    let bundle_dir = std::env::var("WARM_BUNDLE_DIR")
        .unwrap_or_else(|_| format!("{}/gpu/dzn/remote-client", var(env, "BERINGIA_WORK")));
    let bundle = PathBuf::from(bundle_dir).join("XnuCpuMetal.bundle");
    if !bundle.is_dir() {
        return Err(format!(
            "no {} (cargo xtask artifacts build --gate display-acceptance)",
            bundle.display()
        ));
    }
    let (_, _, owner_name) = owner(env);
    if !crate::run::common::stale_artifacts(env, "display-acceptance")?.is_empty() {
        return Err(format!(
            "the display-acceptance artifacts are stale (as {owner_name}: cargo xtask artifacts build --gate display-acceptance)"
        ));
    }
    crate::run::mount::apfs_module(env, sys)?;

    let say = |s: &str| println!("prepare: {s}");
    say(&format!("cold image {}", cold.display()));
    let cold_sha = sha256_of(&cold)?;
    say(&format!("sha256 {cold_sha}; copying to {}", tmp.display()));
    let fail = |why: String| {
        let _ = fs::remove_file(&tmp);
        why
    };
    if !sys.quiet(
        "cp",
        [
            "--sparse=always",
            &cold.display().to_string(),
            &tmp.display().to_string(),
        ],
    ) {
        return Err(fail("copying the cold image failed".into()));
    }
    say("the hosted settings and this tree's CPU Metal bundle (no account: macOS's own setup makes it)");
    let icons = std::env::var("BERINGIA_DISABLE_ICONSERVICES").as_deref() == Ok("1");
    in_own_mounts(sys, || {
        with_mount(env, sys, "readwrite", &tmp, |m| {
            patch_tree(m, &bundle, icons, beringia_image::patch::ROOT).map(|log| print!("{log}"))
        })
    })
    .map_err(|e| fail(format!("writing the settings: {e}")))?;
    let _ = sys.tool("sync").status();
    let _ = sys.write("/proc/sys/vm/drop_caches", "1");
    preboot(&tmp).map_err(fail)?;

    let commit = sys
        .text(
            "runuser",
            [
                "-u",
                &owner_name,
                "--",
                "git",
                "-C",
                &env.root().display().to_string(),
                "rev-parse",
                "HEAD",
            ],
        )
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());
    let made = sys
        .text("date", ["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .unwrap_or_default()
        .trim()
        .to_string();
    let pv = PathBuf::from(format!("{}.provenance", out.display()));
    fs::write(&pv, provenance(&made, &cold, &cold_sha, &commit, &bundle))
        .map_err(|e| format!("{}: {e}", pv.display()))?;
    fs::rename(&tmp, &out).map_err(|e| format!("{}: {e}", out.display()))?;
    if !sys.quiet("chattr", ["+i", &out.display().to_string()]) {
        say(&format!("warning: chattr +i failed on {}", out.display()));
    }
    // its digest now, kept beside it, so that no boot's preflight reads the whole image
    if digest(&out).is_err() {
        say(&format!("warning: no digest of {}", out.display()));
    }
    say(&format!("sealed {}; provenance {}", out.display(), pv.display()));
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-prepare-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn me() -> Owner {
        // SAFETY: two calls without arguments
        Owner {
            uid: unsafe { libc::getuid() },
            gid: unsafe { libc::getgid() },
        }
    }

    #[test]
    fn a_prepared_image_has_the_settings_and_no_account() {
        let d = scratch("tree");
        let m = d.join("m");
        fs::create_dir_all(m.join("System/Library")).unwrap();
        fs::create_dir_all(m.join("private/var/db/dslocal/nodes/Default/users")).unwrap();
        fs::create_dir_all(m.join("private/etc")).unwrap();
        fs::create_dir_all(m.join("Library/Preferences")).unwrap();
        let bundle = d.join("XnuCpuMetal.bundle");
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::write(bundle.join("Contents/MacOS/XnuCpuMetal"), b"plugin").unwrap();
        let log = patch_tree(&m, &bundle, false, me()).unwrap();
        assert!(log.contains("XnuCpuMetal.bundle"), "{log}");
        assert_eq!(
            fs::read(m.join("Library/GPUBundles/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal")).unwrap(),
            b"plugin"
        );
        let sysctl = fs::read_to_string(m.join("private/etc/sysctl.conf")).unwrap();
        assert!(sysctl.contains("kern.memorystatus_highwater_enabled=0"), "{sysctl}");
        // no account, and nothing that logs one in: Setup Assistant runs because there is none
        let users: Vec<_> = fs::read_dir(m.join("private/var/db/dslocal/nodes/Default/users"))
            .unwrap()
            .collect();
        assert!(users.is_empty(), "{users:?}");
        assert!(!m.join("private/etc/kcpassword").exists());
        assert!(!m.join("Users/beringia").exists());
        assert!(!m.join("private/var/db/.AppleSetupDone").exists());
        let lw = m.join("Library/Preferences/com.apple.loginwindow.plist");
        assert!(!lw.exists() || !fs::read(&lw).unwrap().windows(13).any(|w| w == b"autoLoginUser"));
    }

    #[test]
    fn its_provenance_says_own() {
        let p = provenance(
            "2026-12-17T00:00:00Z",
            Path::new("/a/system.container.img"),
            "abc",
            "c0ffee",
            Path::new("/w/XnuCpuMetal.bundle"),
        );
        assert_eq!(p.lines().next(), Some("kind=own"));
        assert!(p.contains("cold_sha256=abc\ncommit=c0ffee\n"), "{p}");
        let d = scratch("kind");
        let img = d.join("system.own.img");
        fs::write(format!("{}.provenance", img.display()), &p).unwrap();
        assert_eq!(
            crate::run::disk::kind(&img.display().to_string()),
            Some("own".to_string())
        );
        // a warmed image's provenance has no kind line; an image without the file is no golden image
        let warm = d.join("system.warm.img");
        fs::write(format!("{}.provenance", warm.display()), "made=x\nuser=beringia\n").unwrap();
        assert_eq!(
            crate::run::disk::kind(&warm.display().to_string()),
            Some("warm".to_string())
        );
        assert_eq!(crate::run::disk::kind(&d.join("none.img").display().to_string()), None);
    }
}
