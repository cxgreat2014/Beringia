// SPDX-License-Identifier: GPL-2.0-only
//! `beringia kc build|full|kpibind|deps|skeleton` (were scripts/kc/build.sh, build-full.sh and tools/kc/*.py): the
//! prelinked kernel, the built XNU kernel plus kexts from your KDK, linked the way OpenCore injects kexts.
//!
//! `kc build [KEXT ...]` (default pthread) or `kc build --closure BUNDLE_ID ...` (the dependency closure): KEXT is a
//! bundle name in BERINGIA_KDK_EXTENSIONS (pthread, corecrypto) or a bundle path relative to it, in load order. The
//! result is BERINGIA_BUILD/kc/prelinkedkernel; boot it with BERINGIA_KERNEL. OpenCorePkg and acidanthera's EDK2
//! (audk, headers only) are fetched at their pinned revisions into BERINGIA_WORK/deps, and kcinject (tools/kc, C,
//! BSD-3-Clause, derived from OpenCorePkg's TestKextInject) is built from them with make.
//!
//! `kc full [--no-kexts]`: the full-system kernel collection a boot loads: Apple's kexts listed in
//! scripts/kc/full-system.kexts plus Beringia's own ([`BERINGIA_KEXTS`], built first unless --no-kexts); its log is
//! BERINGIA_BUILD/kc/build.log.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use beringia_core::Env;
use beringia_kc::{deps, extract, kpibind, macho, skeleton};

use crate::run::common::{log, var};

/// Beringia's kexts in the full-system collection, in link order after Apple's.
pub const BERINGIA_KEXTS: [&str; 9] = [
    "BeringiaDisk",
    "BeringiaSMC",
    "BeringiaFramebuffer",
    "BeringiaInput",
    "BeringiaNet",
    "BeringiaChannel",
    "BeringiaSMB",
    "BeringiaFS",
    "BeringiaAudio",
];

fn get(env: &Env, name: &str) -> Option<String> {
    env.get(name).filter(|v| !v.is_empty()).map(str::to_string)
}

fn status(c: &mut Command, what: &str) -> Result<(), String> {
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what} failed ({s})")),
        Err(e) => Err(format!("{what}: {e}")),
    }
}

/// A git checkout of `url` at `commit` in `dir`, fetched shallow when it is not there yet.
pub fn fetch(dir: &Path, url: &str, commit: &str) -> Result<(), String> {
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.arg("-C").arg(dir).args(args);
        c
    };
    if !dir.join(".git").is_dir() {
        log(&format!(
            "fetching {} {commit}",
            dir.file_name().unwrap_or_default().to_string_lossy()
        ));
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        status(git(&["init", "-q"]).arg("."), "git init")?;
        status(&mut git(&["remote", "add", "origin", url]), "git remote add")?;
    }
    let head = git(&["rev-parse", "HEAD"])
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if head != commit {
        status(
            &mut git(&["fetch", "-q", "--depth", "1", "origin", commit]),
            "git fetch",
        )?;
        status(
            &mut git(&["-c", "advice.detachedHead=false", "checkout", "-q", commit]),
            "git checkout",
        )?;
    }
    Ok(())
}

/// `kc build`: the prelinked kernel from the kernel and `kexts` (or the closure of bundle identifiers).
pub fn build(env: &Env, closure: bool, kexts: Vec<String>) -> Result<ExitCode, String> {
    let build = PathBuf::from(var(env, "BERINGIA_BUILD"));
    let ext = PathBuf::from(var(env, "BERINGIA_KDK_EXTENSIONS"));
    let kernel = get(env, "BERINGIA_KC_KERNEL")
        .map(PathBuf::from)
        .unwrap_or_else(|| build.join("xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"));
    let out = build.join("kc");
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let index = deps::bundle_index(&ext)?;
    let mut kexts = kexts;
    if closure {
        if kexts.is_empty() {
            return Err("--closure needs at least one bundle identifier".into());
        }
        let (order, problems) = deps::closure(&ext, &index, &kexts)?;
        for p in &problems {
            eprintln!("deps: {p}");
        }
        eprintln!("deps: {} kexts, {} problems", order.len(), problems.len());
        for k in &order {
            println!("{k}");
        }
        kexts = order;
    }
    if kexts.is_empty() {
        kexts.push("pthread".into());
    }
    fetch(
        Path::new(var(env, "BERINGIA_OPENCORE")),
        var(env, "OPENCORE_GIT"),
        var(env, "OPENCORE_COMMIT"),
    )?;
    fetch(
        Path::new(var(env, "BERINGIA_AUDK")),
        var(env, "AUDK_GIT"),
        var(env, "AUDK_COMMIT"),
    )?;
    fs::create_dir_all(out.join("thin")).map_err(|e| e.to_string())?;
    log("building kcinject");
    status(
        Command::new("make")
            .args(["-s", "-C"])
            .arg(&out)
            .arg("-f")
            .arg(env.root().join("tools/kc/Makefile"))
            .arg(format!("-j{}", var(env, "BERINGIA_JOBS")))
            .arg(format!("OC_USER={}", var(env, "BERINGIA_OPENCORE")))
            .arg(format!("UDK_PATH={}", var(env, "BERINGIA_AUDK")))
            .arg("WERROR=1")
            .stdout(Stdio::null()),
        "building kcinject",
    )?;
    if !kernel.is_file() {
        return Err(format!("no kernel at {} (beringia xnu build)", kernel.display()));
    }
    if !ext.join("System.kext/PlugIns").is_dir() {
        return Err(format!("no KDK extensions at {}", ext.display()));
    }
    let (sk, line) = skeleton::skeleton(&kernel, &ext.join("System.kext/PlugIns"))?;
    let skel = out.join("skeleton");
    fs::write(&skel, sk).map_err(|e| format!("{}: {e}", skel.display()))?;
    println!("skeleton: {}: {line}", skel.display());

    let mut args: Vec<String> = Vec::new();
    for k in &kexts {
        let b = if k.ends_with(".kext") {
            ext.join(k)
        } else {
            ext.join(format!("{k}.kext"))
        };
        let rel = b.strip_prefix(&ext).unwrap_or(&b).display().to_string();
        let name = b.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // Contents/ layout (Contents/Info.plist, Contents/MacOS/EXE) or flat (Info.plist, EXE: IOGraphicsFamily)
        let (info, exedir) = if b.join("Contents/Info.plist").is_file() {
            (b.join("Contents/Info.plist"), "Contents/MacOS/")
        } else if b.join("Info.plist").is_file() {
            (b.join("Info.plist"), "")
        } else {
            return Err(format!("no Info.plist in {}", b.display()));
        };
        let exe = macho::read_dict(&info)?
            .get("CFBundleExecutable")
            .and_then(|v| v.as_string())
            .unwrap_or("")
            .to_string();
        let exe_path = b.join(format!("{exedir}{exe}"));
        if !exe.is_empty() && exe_path.is_file() {
            let raw = fs::read(&exe_path).map_err(|e| format!("{}: {e}", exe_path.display()))?;
            let (thin, _) = macho::thin_x86_64(&raw, &exe_path.display().to_string())?;
            let tp = out.join("thin").join(&name);
            fs::write(&tp, &thin).map_err(|e| format!("{}: {e}", tp.display()))?;
            let bound = kpibind::bind(&thin, &tp.display().to_string(), &info, &ext, &index, &[])?;
            let bp = out.join("thin").join(format!("{name}.bound"));
            fs::write(&bp, &bound.data).map_err(|e| format!("{}: {e}", bp.display()))?;
            for l in &bound.lines {
                println!("{l}");
            }
            args.extend([
                format!("/System/Library/Extensions/{rel}"),
                format!("{exedir}{exe}"),
                bp.display().to_string(),
                info.display().to_string(),
            ]);
        } else {
            args.extend([
                format!("/System/Library/Extensions/{rel}"),
                "-".into(),
                "-".into(),
                info.display().to_string(),
            ]);
        }
    }
    let mut list = kexts.join("\n");
    list.push('\n');
    fs::write(out.join("kexts.txt"), list).map_err(|e| e.to_string())?;
    status(
        Command::new(out.join("kcinject"))
            .arg(&skel)
            .arg(out.join("prelinkedkernel"))
            .args(&args),
        "kcinject",
    )?;
    Ok(ExitCode::SUCCESS)
}

/// `target` relative to `base` (both made absolute and resolved), with ".." where it leaves `base`: realpath
/// --relative-to.
pub fn relative_to(target: &Path, base: &Path) -> Result<String, String> {
    let t = fs::canonicalize(target).map_err(|e| format!("{}: {e}", target.display()))?;
    let b = fs::canonicalize(base).map_err(|e| format!("{}: {e}", base.display()))?;
    let tc: Vec<_> = t.components().collect();
    let bc: Vec<_> = b.components().collect();
    let common = tc.iter().zip(&bc).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), bc.len() - common).collect();
    parts.extend(
        tc[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    Ok(if parts.is_empty() { ".".into() } else { parts.join("/") })
}

/// The KDK kexts of the full-system collection: scripts/kc/full-system.kexts without its '#' lines and empty lines.
pub fn full_system_list(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// `kc full`: Beringia's kexts built (unless `no_kexts`), then `kc build` of Apple's list and them, its output in
/// BERINGIA_BUILD/kc/build.log.
/// Extract Apple kexts from a macOS system volume (or direct `BootKernelExtensions.kc` / `SystemKernelExtensions.kc`
/// `MH_FILESET` binary) into `dest` for KDK-free relinking, and optionally verify static KPI ABI compatibility
/// against the target XNU kernel's exported symbols (`v1.1.0`).
pub fn extract_from_system(source: &Path, dest: &Path, kernel_unstripped: Option<&Path>) -> Result<usize, String> {
    let mut kc_files = Vec::new();
    if source.is_file() {
        kc_files.push(source.to_path_buf());
    } else if source.is_dir() {
        let kc_dir = source.join("System/Library/KernelCollections");
        for name in ["BootKernelExtensions.kc", "SystemKernelExtensions.kc"] {
            let cand = kc_dir.join(name);
            if cand.is_file() {
                kc_files.push(cand);
            }
        }
    }
    if kc_files.is_empty() {
        return Err(format!("no Apple KernelCollection (.kc) found at {}", source.display()));
    }
    fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;

    let kernel_exports: Option<std::collections::HashSet<String>> = if let Some(kp) = kernel_unstripped {
        if kp.is_file() {
            let raw = fs::read(kp).map_err(|e| format!("read {}: {e}", kp.display()))?;
            let mut set = std::collections::HashSet::new();
            for sym in macho::symbols(&raw) {
                if !sym.name.is_empty() && (sym.typ & macho::N_TYPE) != macho::N_UNDF {
                    set.insert(sym.name);
                }
            }
            Some(set)
        } else {
            None
        }
    } else {
        None
    };

    let mut extracted = 0usize;
    let mut kext_imports: Vec<(String, Vec<String>)> = Vec::new();
    for kc_path in &kc_files {
        let raw = fs::read(kc_path).map_err(|e| format!("read {}: {e}", kc_path.display()))?;
        let payload = extract::unwrap_im4p(&raw);
        let name = kc_path.display().to_string();
        let entries = extract::list_entries(payload, &name)?;
        for entry in &entries {
            if entry.bundle_id == "com.apple.kernel" || entry.bundle_id.is_empty() {
                continue;
            }
            let slice = extract::extract_kext_slice(payload, entry)?;
            if kernel_exports.is_some() {
                let undefs: Vec<String> = macho::symbols(&slice)
                    .into_iter()
                    .filter(|s| (s.typ & macho::N_TYPE) == macho::N_UNDF && !s.name.is_empty())
                    .map(|s| s.name)
                    .collect();
                kext_imports.push((entry.bundle_id.clone(), undefs));
            }
            let short = entry.bundle_id.rsplit('.').next().unwrap_or(&entry.bundle_id);
            let macos_dir = dest.join(format!("{short}.kext/Contents/MacOS"));
            fs::create_dir_all(&macos_dir).map_err(|e| format!("create {}: {e}", macos_dir.display()))?;
            fs::write(macos_dir.join(short), &slice).map_err(|e| format!("write {short}: {e}"))?;
            extracted += 1;
        }
    }
    if let Some(ref exports) = kernel_exports {
        let refs: Vec<(&str, Vec<String>)> = kext_imports
            .iter()
            .map(|(id, syms)| (id.as_str(), syms.clone()))
            .collect();
        let check = extract::verify_kpi_abi(exports, &refs);
        if !check.ok {
            let preview: Vec<String> = check
                .missing_symbols
                .iter()
                .take(8)
                .map(|(id, sym)| format!("{id}:{sym}"))
                .collect();
            return Err(format!(
                "ABI_MISMATCH: target XNU kernel missing {} Apple kext KPI symbol(s): {}",
                check.missing_symbols.len(),
                preview.join(", ")
            ));
        }
    }
    Ok(extracted)
}

pub fn full(env: &Env, no_kexts: bool, from_system: Option<&Path>) -> Result<ExitCode, String> {
    let root = env.root().to_path_buf();
    let build = PathBuf::from(var(env, "BERINGIA_BUILD"));
    let kernel_unstripped = build.join("xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped");
    let ext = if let Some(src) = from_system {
        let staged = build.join("kc/extracted-extensions");
        let n = extract_from_system(src, &staged, Some(&kernel_unstripped))?;
        log(&format!(
            "KC: extracted {n} Apple kext(s) from {} into {} (KPI ABI verified)",
            src.display(),
            staged.display()
        ));
        staged
    } else {
        PathBuf::from(var(env, "BERINGIA_KDK_EXTENSIONS"))
    };
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if !no_kexts {
        for k in BERINGIA_KEXTS {
            status(
                Command::new(root.join(format!("native/macos/kexts/{k}/build.sh")))
                    .env("BERINGIA_CLI", &me)
                    .stdout(Stdio::null()),
                &format!("building {k}"),
            )?;
        }
    }
    let list = root.join("scripts/kc/full-system.kexts");
    let mut kexts = full_system_list(&fs::read_to_string(&list).map_err(|e| format!("{}: {e}", list.display()))?);
    for k in BERINGIA_KEXTS {
        kexts.push(relative_to(
            &build.join("kexts").join(k).join(format!("{k}.kext")),
            &ext,
        )?);
    }
    let dir = build.join("kc");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let logp = dir.join("build.log");
    let f = fs::File::create(&logp).map_err(|e| format!("{}: {e}", logp.display()))?;
    let e2 = f.try_clone().map_err(|e| e.to_string())?;
    let ok = Command::new(&me)
        .env("BERINGIA_KDK_EXTENSIONS", &ext)
        .args(["kc", "build"])
        .args(&kexts)
        .stdout(f)
        .stderr(e2)
        .status()
        .is_ok_and(|s| s.success());
    let text = fs::read_to_string(&logp).unwrap_or_default();
    if !ok {
        let lines: Vec<&str> = text.lines().collect();
        eprintln!("{}", lines[lines.len().saturating_sub(20)..].join("\n"));
        return Err("KC build failed".into());
    }
    let n = text.lines().filter(|l| l.contains("kcinject: OK")).count();
    log(&format!("KC: {n} kexts; log {}", logp.display()));
    Ok(ExitCode::SUCCESS)
}

/// `kc kpibind [--strict] [--allow REGEX]... KEXT INFO_PLIST EXTENSIONS OUT`: one kext bound (the kexts' build.sh
/// check theirs with --strict); exit 1 under --strict when a dependency is missing or an import is unresolved.
pub fn kpibind_cmd(
    strict: bool,
    allow: &[String],
    kext: &Path,
    info: &Path,
    ext: &Path,
    out: &Path,
) -> Result<ExitCode, String> {
    let allows = allow
        .iter()
        .map(|a| regex::Regex::new(a).map_err(|e| format!("--allow {a}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let raw = fs::read(kext).map_err(|e| format!("{}: {e}", kext.display()))?;
    let index = deps::bundle_index(ext)?;
    let b = kpibind::bind(&raw, &kext.display().to_string(), info, ext, &index, &allows)?;
    fs::write(out, &b.data).map_err(|e| format!("{}: {e}", out.display()))?;
    for l in &b.lines {
        println!("{l}");
    }
    Ok(if strict && (!b.unresolved.is_empty() || !b.missing.is_empty()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// `kc deps EXTENSIONS BUNDLE_ID...`: the closure's bundle paths, one per line, dependencies first; problems on stderr.
pub fn deps_cmd(ext: &Path, ids: &[String]) -> Result<ExitCode, String> {
    let (order, problems) = deps::closure(ext, &deps::bundle_index(ext)?, ids)?;
    for p in &problems {
        eprintln!("deps: {p}");
    }
    for r in &order {
        println!("{r}");
    }
    eprintln!("deps: {} kexts, {} problems", order.len(), problems.len());
    Ok(ExitCode::SUCCESS)
}

/// `kc skeleton KERNEL KPI_DIR OUT`: the empty prelinked kernel.
pub fn skeleton_cmd(kernel: &Path, kpi: &Path, out: &Path) -> Result<ExitCode, String> {
    let (b, line) = skeleton::skeleton(kernel, kpi)?;
    fs::write(out, b).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("skeleton: {}: {line}", out.display());
    Ok(ExitCode::SUCCESS)
}

/// `kc ota-reconcile --build BUILD --from-system PATH [--root-hash HEX]`: verify & relink Apple's post-OTA
/// KernelCollection against Beringia's zero-KDK XNU, rolling back automatically in `ota-state.json` on ABI break.
pub fn ota_reconcile(env: &Env, build: &str, from_system: &Path, root_hash: Option<&str>) -> Result<ExitCode, String> {
    let assets = PathBuf::from(var(env, "BERINGIA_ASSETS"));
    let relink = full(env, true, Some(from_system)).map(|_| ());
    let state = crate::run::ota::reconcile_post_ota(&assets, build, root_hash, relink)?;
    if state.status == "rolled_back" {
        if let Some(ref msg) = state.rollback_notice {
            eprintln!("{msg}");
        }
        return Ok(ExitCode::FAILURE);
    }
    log(&format!(
        "OTA reconcile OK: active_build={} status={}",
        state.active_build, state.status
    ));
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sound driver is linked into the collection, where every desktop boot loads it, and each of Beringia's
    /// kexts has its source and build (was tests/tools/test_audio_kext.py's and test_audio_install.py's checks of
    /// this list).
    #[test]
    fn the_collection_has_the_sound_driver_and_each_kext_is_ours() {
        assert!(BERINGIA_KEXTS.contains(&"BeringiaAudio"));
        let kexts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/macos/kexts");
        for k in BERINGIA_KEXTS {
            assert!(kexts.join(k).join("build.sh").is_file(), "{k}");
        }
    }

    #[test]
    fn the_full_list_drops_comments_and_empty_lines_only() {
        assert_eq!(
            full_system_list("# c\n\nAppleSMC.kext\n IOX.kext\n#x\n"),
            ["AppleSMC.kext", " IOX.kext"]
        );
    }

    #[test]
    fn relative_paths_climb_out_of_the_extensions() {
        let d = std::env::temp_dir().join(format!("beringia-kc-rel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("kdk/S/L/E")).unwrap();
        fs::create_dir_all(d.join("build/kexts/X/X.kext")).unwrap();
        assert_eq!(
            relative_to(&d.join("build/kexts/X/X.kext"), &d.join("kdk/S/L/E")).unwrap(),
            "../../../../build/kexts/X/X.kext"
        );
        assert_eq!(relative_to(&d.join("kdk/S/L/E"), &d.join("kdk/S/L/E")).unwrap(), ".");
        let _ = fs::remove_dir_all(&d);
    }
}
