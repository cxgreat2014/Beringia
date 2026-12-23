// SPDX-License-Identifier: GPL-2.0-only
//! `beringia xnu prepare|fakeroot|build|export` (were scripts/xnu/*.sh and tools/build/iig_fixup.py): XNU at the pinned
//! tag with patches/xnu applied, the header-only SDK root its build compiles against, the x86_64 kernel built on this
//! Linux host, and the patches regenerated from the source tree's commits.
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use beringia_core::Env;

use crate::run::common::{log, var};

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

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir);
    c
}

fn out(c: &mut Command) -> Option<String> {
    let o = c.stderr(Stdio::null()).output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The series' patch names: its lines without '#' lines and empty ones.
pub fn series(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// `xnu prepare [--check]`: XNU cloned at XNU_TAG (if needed), reset to XNU_COMMIT on branch beringia with every
/// patch of patches/xnu/series applied (git am), and native/include/beringia's headers copied in; with --check, only
/// whether the series applies, in a throwaway worktree.
pub fn prepare(env: &Env, check: bool) -> Result<ExitCode, String> {
    let src = PathBuf::from(var(env, "BERINGIA_XNU_SRC"));
    let root = env.root().to_path_buf();
    let (tag, commit) = (var(env, "XNU_TAG"), var(env, "XNU_COMMIT"));
    if !src.join(".git").exists() {
        log(&format!("cloning {} at {tag}", var(env, "XNU_GIT")));
        if let Some(p) = src.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        status(
            Command::new("git")
                .args(["clone", "-q", "--branch", tag, "--depth", "1", var(env, "XNU_GIT")])
                .arg(&src),
            "git clone",
        )?;
    }
    let at = out(git(&src).args(["rev-parse", &format!("{tag}^{{commit}}")]))
        .or_else(|| out(git(&src).args(["rev-parse", "HEAD"])))
        .unwrap_or_default();
    if at != commit {
        eprintln!("warning: {tag} is not {commit} here");
    }
    let list_path = root.join("patches/xnu/series");
    let list = series(&fs::read_to_string(&list_path).map_err(|e| format!("{}: {e}", list_path.display()))?);
    if check {
        let tmp = std::env::temp_dir().join(format!("beringia-xnu-check-{}", std::process::id()));
        status(
            git(&src)
                .args(["worktree", "add", "-q", "--detach"])
                .arg(&tmp)
                .arg(commit),
            "git worktree add",
        )?;
        // applied for real (not --check): a file created by an earlier patch must exist for a later one
        let mut r = Ok(());
        for p in &list {
            if let Err(e) = status(
                git(&tmp).arg("apply").arg(root.join("patches/xnu").join(p)),
                &format!("patch {p}"),
            ) {
                r = Err(e);
                break;
            }
            println!("ok  {p}");
        }
        let _ = git(&src).args(["worktree", "remove", "--force"]).arg(&tmp).status();
        return r.map(|()| ExitCode::SUCCESS);
    }
    if !out(git(&src).args(["status", "--porcelain"]))
        .unwrap_or_default()
        .is_empty()
    {
        return Err(format!(
            "{} has local changes; commit or discard them first (patches are regenerated from this tree with beringia xnu export)",
            src.display()
        ));
    }
    status(
        git(&src).args(["checkout", "-q", "-B", "beringia", commit]),
        "git checkout",
    )?;
    // git am records a committer: where git has no identity (a new machine's user), the build names itself
    let mut am_env: Vec<(&str, String)> = Vec::new();
    if out(git(&src).args(["config", "user.email"])).is_none() {
        am_env.push((
            "GIT_COMMITTER_NAME",
            std::env::var("GIT_COMMITTER_NAME").unwrap_or_else(|_| "Beringia build".into()),
        ));
        am_env.push((
            "GIT_COMMITTER_EMAIL",
            std::env::var("GIT_COMMITTER_EMAIL").unwrap_or_else(|_| "beringia-build@localhost".into()),
        ));
    }
    for p in &list {
        status(
            git(&src)
                .args(["am", "-q", "--keep-cr"])
                .arg(root.join("patches/xnu").join(p))
                .envs(am_env.iter().map(|(k, v)| (*k, v.as_str()))),
            &format!("patch {p} does not apply: git am"),
        )?;
        println!("applied {p}");
    }
    // the ABI header shared with the loader module
    let dst = src.join("EXTERNAL_HEADERS/beringia");
    fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
    for h in headers(&root)? {
        fs::copy(&h, dst.join(h.file_name().unwrap())).map_err(|e| format!("{}: {e}", h.display()))?;
    }
    log(&format!("XNU source ready at {} (branch beringia)", src.display()));
    Ok(ExitCode::SUCCESS)
}

fn headers(root: &Path) -> Result<Vec<PathBuf>, String> {
    let d = root.join("native/include/beringia");
    let mut v: Vec<PathBuf> = fs::read_dir(&d)
        .map_err(|e| format!("{}: {e}", d.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "h"))
        .collect();
    v.sort();
    Ok(v)
}

/// Dispatchers for RPCs xnu-12377.1.9 does not implement, replaced by KERN_NOT_SUPPORTED (what a kernel without the
/// method answers): Apple's iig compiler is not public, so the build reuses iig output generated for a later XNU.
const IIG_MISSING: [(&str, &str); 1] = [("IOUserServer", "Panic")];

/// One generated file adapted (was tools/build/iig_fixup.py); whether it changed.
pub fn iig_fixup_text(s: &str) -> Option<String> {
    let mut t = s.to_string();
    for (cls, method) in IIG_MISSING {
        let old = format!(
            "ret = {cls}::{method}_Invoke(rpc, self, SimpleMemberFunctionCast({cls}::{method}_Handler, *self, &{cls}::{method}_Impl));"
        );
        t = t.replace(
            &old,
            &format!("ret = KERN_NOT_SUPPORTED; /* {cls}::{method} is not in xnu-12377.1.9 */"),
        );
    }
    (t != s).then_some(t)
}

/// Every *.iig.cpp under `obj` adapted; how many changed.
pub fn iig_fixup(obj: &Path) -> Result<usize, String> {
    let mut n = 0;
    let mut stack = vec![obj.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let ft = e.file_type().map_err(|e| e.to_string())?;
            if ft.is_dir() {
                stack.push(p);
            } else if p.to_string_lossy().ends_with(".iig.cpp") {
                let s = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                if let Some(t) = iig_fixup_text(&s) {
                    fs::write(&p, t).map_err(|e| format!("{}: {e}", p.display()))?;
                    n += 1;
                }
            }
        }
    }
    Ok(n)
}

/// The iig outputs (DriverKit interface headers, arch independent) copied into the object tree under this
/// configuration's name; a file already there is kept, and every one touched.
fn copy_iig(iig: &Path, obj: &Path, cfg: &str) -> Result<(), String> {
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = fs::read_dir(iig.join(&rel)) else { continue };
        for e in rd.flatten() {
            let r = rel.join(e.file_name());
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(r);
                continue;
            }
            let t = obj.join(r.to_string_lossy().replace("DEVELOPMENT_ARM64_BCM2837", cfg));
            if let Some(p) = t.parent() {
                fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            if !t.exists() {
                fs::copy(e.path(), &t).map_err(|e| format!("{}: {e}", t.display()))?;
            }
            let f = fs::File::options().write(true).open(&t).map_err(|e| e.to_string())?;
            f.set_modified(std::time::SystemTime::now())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// `xnu build [TARGET]` (default build): the x86_64 kernel (KERNEL_CONFIG, default DEVELOPMENT) from
/// BERINGIA_XNU_SRC: BERINGIA_BUILD/xnu/obj/<CONFIG>_X86_64/kernel.<config>. Runs make in place of this process.
pub fn build(env: &Env, target: Option<String>) -> Result<ExitCode, String> {
    let config = get(env, "KERNEL_CONFIG").unwrap_or_else(|| "DEVELOPMENT".into());
    let target = target.unwrap_or_else(|| "build".into());
    let tc = PathBuf::from(var(env, "BERINGIA_TOOLCHAIN"));
    let build = PathBuf::from(var(env, "BERINGIA_BUILD"));
    let obj = build.join("xnu/obj");
    let (mk, src, fakeroot) = (
        var(env, "BERINGIA_XNU_MK"),
        var(env, "BERINGIA_XNU_SRC"),
        var(env, "BERINGIA_FAKEROOT"),
    );
    if !tc.join("binx86/target-clang").exists() {
        return Err(format!("no toolchain at {} (beringia toolchain setup)", tc.display()));
    }
    if !Path::new(mk).is_file() {
        return Err(format!("no {mk} (beringia toolchain setup)"));
    }
    if !Path::new(src).is_dir() {
        return Err("no XNU source (beringia xnu prepare)".into());
    }
    if target != "installhdrs"
        && !Path::new(fakeroot)
            .join("usr/local/lib/kernel/libfirehose_kernel.a")
            .is_file()
    {
        return Err("no fakeroot (beringia xnu fakeroot)".into());
    }
    let cfg = format!("{config}_X86_64");
    let iig = PathBuf::from(var(env, "BERINGIA_IIG"));
    if iig.is_dir() {
        copy_iig(&iig, &obj, &cfg)?;
    }
    println!("iig fixup: {} file(s) adapted", iig_fixup(&obj)?);

    let (tmp, cache) = (build.join("tmp"), build.join("cache"));
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let dv = var(env, "BERINGIA_DROIDVM");
    let path = format!(
        "{dv}/compat/droidvm-linux/shims:{}/binx86:{}:{}",
        tc.display(),
        var(env, "LLVM_BIN"),
        std::env::var("PATH").unwrap_or_default()
    );
    let cflags = format!(
        "-Wno-reserved-identifier -Wno-pre-c11-compat -Wno-missing-designated-field-initializers -Wno-suggest-override \
         -Wno-unnecessary-virtual-specifier -Wno-suggest-destructor-override -Wno-ms-bitfield-padding {}",
        get(env, "XNU_EXTRA_CFLAGS").unwrap_or_default()
    );
    log(&format!("building XNU ({cfg}, target {target})"));
    let err = Command::new("make")
        .arg("-C")
        .arg(src)
        .arg(&target)
        .args([
            "SDKROOT=macosx".to_string(),
            "ARCH_CONFIGS=X86_64".into(),
            "MACHINE_CONFIGS=NONE".into(),
            format!("KERNEL_CONFIGS={config}"),
            // Zero-KDK pure open-source XNU build (v1.1.0, Option A): never pass KDKROOT.
            "KDKROOT=".into(),
            format!("CFLAGS_EXTRA={cflags}"),
            "ARCH_STRING_FOR_CURRENT_MACHINE_CONFIG=x86_64".into(),
            "DEPLOYMENT_TARGET_FLAGS=-mmacosx-version-min=26.0 -DXNU_TARGET_OS_OSX".into(),
            "DEPLOYMENT_LINKER_FLAGS=-Wl,-macosx_version_min,26.0".into(),
            format!("RC_DARWIN_KERNEL_VERSION={}", var(env, "XNU_DARWIN_VERSION")),
            format!("RC_ProjectSourceVersion={}", var(env, "XNU_PROJECT_VERSION")),
            "BUILD_LTO=0".into(),
            "BOUND_CHECKS=0".into(),
            "BUILD_WERROR=0".into(),
            format!("MAKEJOBS=-j{}", var(env, "BERINGIA_JOBS")),
            format!("OBJROOT={}", obj.display()),
            format!("SYMROOT={}", build.join("xnu/sym").display()),
            format!("DSTROOT={}", build.join("xnu/dst").display()),
        ])
        .env("TMPDIR", &tmp)
        .env("XDG_CACHE_HOME", &cache)
        .env("PATH", path)
        .env("GUNYAH_APPLE_TARGET", "x86_64-apple-macos26.0")
        .env("GUNYAH_LINUX_BIN", tc.join("binx86"))
        .env("GUNYAH_LINUX", "1")
        .env("GUNYAH_LINUX_C_SUPPORT", "0")
        .env("GUNYAH_LINUX_MAKEFILE", mk)
        .env("GUNYAH_LINUX_CC", tc.join("binx86/target-clang"))
        .env("GUNYAH_LINUX_CXX", tc.join("binx86/target-clang++"))
        .env("KERNEL_SDKROOT", fakeroot)
        .exec();
    Err(format!("make: {err}"))
}

/// `cp -a SRC/. DST/`: a tree copied over another, links as links, modes and times kept.
fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    status(
        Command::new("cp")
            .arg("-a")
            .arg(format!("{}/.", src.display()))
            .arg(format!("{}/", dst.display())),
        &format!("copying {}", src.display()),
    )
}

/// `chmod -R u+w`, errors ignored.
fn user_writable(p: &Path) {
    let _ = Command::new("chmod")
        .args(["-R", "u+w"])
        .arg(p)
        .stderr(Stdio::null())
        .status();
}

/// `xnu fakeroot`: the header-only SDK root XNU's kernel build compiles and links against (BERINGIA_FAKEROOT):
/// AvailabilityVersions, libplatform and libdispatch headers (DroidVM's pinned reference sources), XNU's own exported
/// headers (installhdrs of BERINGIA_XNU_SRC), and libfirehose_kernel.a for x86_64. AvailabilityVersions' headers are
/// made in-process from its data and templates (`darwin::availability`, which was its Python script run by CMake and
/// Ninja), and its `availability.pl` in the fakeroot and in BERINGIA_SDK is this program.
pub fn fakeroot(env: &Env) -> Result<ExitCode, String> {
    let tc = PathBuf::from(var(env, "BERINGIA_TOOLCHAIN"));
    let dv = PathBuf::from(var(env, "BERINGIA_DROIDVM"));
    // refer-libdispatch, refer-libplatform, refer-AvailabilityVersions
    let refs = get(env, "BERINGIA_REFS")
        .map(PathBuf::from)
        .unwrap_or_else(|| dv.join("out/x12377"));
    let out = PathBuf::from(var(env, "BERINGIA_FAKEROOT"));
    let build = PathBuf::from(var(env, "BERINGIA_BUILD"));
    let sdk = PathBuf::from(var(env, "BERINGIA_SDK"));
    let logs = build.join("logs");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
    user_writable(&out);
    let to_log = |c: &mut Command, name: &str| -> Result<(), String> {
        let f = fs::File::create(logs.join(name)).map_err(|e| e.to_string())?;
        let e2 = f.try_clone().map_err(|e| e.to_string())?;
        status(
            c.stdout(f).stderr(e2),
            &format!("{name} ({})", logs.join(name).display()),
        )
    };

    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let av = refs.join("refer-AvailabilityVersions");
    if !out.join("usr/include/AvailabilityVersions.h").exists() {
        log("AvailabilityVersions");
        crate::darwin::availability::install(&av, &build.join("availability"), &out, &me)?;
    }
    // availability.pl is this program with the data beside it, in the fakeroot (also one made before) and in the SDK,
    // whose script XNU's bsd/sys/make_symbol_aliasing.sh runs
    let dsl = av.join(crate::darwin::availability::DSL);
    let text = fs::read_to_string(&dsl).map_err(|e| format!("{}: {e}", dsl.display()))?;
    for root in [&out, &sdk] {
        crate::darwin::availability::link_script(&root.join(crate::darwin::availability::SCRIPT), &me, &text)?;
    }
    let header = "usr/include/AvailabilityVersions.h";
    let d = sdk.join(header);
    fs::create_dir_all(d.parent().unwrap()).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&d);
    fs::copy(out.join(header), &d).map_err(|e| format!("{}: {e}", d.display()))?;

    log("libplatform / libdispatch headers");
    for (src, dst) in [
        ("include", "usr/local/include"),
        ("private", "usr/local/include"),
        (
            "private/platform",
            "System/Library/Frameworks/Kernel.framework/Versions/A/PrivateHeaders/platform",
        ),
    ] {
        copy_tree(&refs.join("refer-libplatform").join(src), &out.join(dst))?;
    }
    let os_dir = out.join("usr/local/include/os");
    fs::create_dir_all(&os_dir).map_err(|e| e.to_string())?;
    let osrc = refs.join("refer-libdispatch/os");
    for e in fs::read_dir(&osrc)
        .map_err(|e| format!("{}: {e}", osrc.display()))?
        .flatten()
    {
        let h = e.path();
        if h.extension().is_none_or(|x| x != "h") {
            continue;
        }
        let o = Command::new("unifdef")
            .args([
                "-DKERNEL=1",
                "-DOS_FIREHOSE_SPI=1",
                "-DOS_VOUCHER_ACTIVITY_SPI_TYPES=1",
                "-UOS_VOUCHER_ACTIVITY_SPI",
            ])
            .arg(&h)
            .output()
            .map_err(|e| format!("unifdef: {e}"))?;
        // 0: unchanged, 1: changed, 2: trouble
        if !matches!(o.status.code(), Some(0 | 1)) {
            return Err(String::from_utf8_lossy(&o.stderr).into_owned());
        }
        fs::write(os_dir.join(e.file_name()), o.stdout).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(out.join("AppleInternal")).map_err(|e| e.to_string())?;

    log("XNU installhdrs");
    let hdrs = build.join("hdrs");
    to_log(
        Command::new(&me)
            .args(["xnu", "build", "installhdrs"])
            .env("BERINGIA_BUILD", &hdrs),
        "installhdrs.log",
    )?;
    user_writable(&out);
    copy_tree(&hdrs.join("xnu/dst"), &out)?;

    log("libfirehose_kernel.a (x86_64)");
    let k = out.join("System/Library/Frameworks/Kernel.framework/Versions/A");
    let cc = tc.join("binx86/target-clang");
    let fh = build.join("firehose");
    fs::create_dir_all(&fh).map_err(|e| e.to_string())?;
    fs::create_dir_all(out.join("usr/local/lib/kernel")).map_err(|e| e.to_string())?;
    let resource = out_of(Command::new(&cc).arg("-print-resource-dir"))?;
    let inc = |p: PathBuf| vec!["-I".to_string(), p.display().to_string()];
    let mut c = Command::new(&cc);
    c.env("GUNYAH_APPLE_TARGET", "x86_64-apple-macos26.0")
        .args(["-target", "x86_64-apple-macos26.0", "-isysroot"])
        .arg(&sdk)
        .args([
            "-ffreestanding",
            "-nostdinc",
            "-fno-stack-protector",
            "-mno-implicit-float",
            "-fblocks",
            "-O2",
            "-std=gnu11",
            "-DKERNEL=1",
            "-DDISPATCH_USE_DTRACE=0",
            "-DOS_ATOMIC_CONFIG_MEMORY_ORDER_DEPENDENCY=1",
            "-DOS_ATOMIC_CONFIG_STARVATION_FREE_ONLY=0",
            "-Wno-packed",
            "-Wno-deprecated-declarations",
        ])
        .args(inc(refs.join("refer-libdispatch")))
        .args(inc(k.join("PrivateHeaders")))
        .args(inc(k.join("Headers")))
        .args(inc(out.join("usr/local/include/os")))
        .args(inc(out.join("usr/local/include/firehose")))
        .args(inc(PathBuf::from(var(env, "BERINGIA_XNU_SRC")).join("EXTERNAL_HEADERS")))
        .args(inc(sdk.join("usr/include")))
        .args(inc(PathBuf::from(&resource).join("include")))
        .arg("-c")
        .arg(refs.join("refer-libdispatch/src/firehose/firehose_buffer.c"))
        .arg("-o")
        .arg(fh.join("firehose_buffer.o"));
    status(&mut c, "compiling firehose_buffer.c")?;
    let lib = out.join("usr/local/lib/kernel/libfirehose_kernel.a");
    let _ = fs::remove_file(&lib);
    status(
        Command::new(tc.join("toolchain/bin/x86_64-apple-darwin-ar"))
            .arg("rcs")
            .arg(&lib)
            .arg(fh.join("firehose_buffer.o")),
        "ar",
    )?;
    log(&format!("fakeroot ready: {}", out.display()));
    Ok(ExitCode::SUCCESS)
}

fn out_of(c: &mut Command) -> Result<String, String> {
    let o = c.output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// A patch's Subject header, unfolded, without its "[PATCH ...] " and with every run of white space one space.
pub fn subject(patch: &str) -> String {
    let mut lines = patch.lines();
    let mut s = String::new();
    for l in lines.by_ref() {
        if l.starts_with("Subject: ") {
            s = l.to_string();
            break;
        }
    }
    for l in lines {
        if l.starts_with(' ') || l.starts_with('\t') {
            s.push_str(l);
        } else {
            break;
        }
    }
    let mut s = s.strip_prefix("Subject: ").map(str::to_string).unwrap_or(s);
    if s.starts_with("[PATCH") {
        if let Some(i) = s.find("] ") {
            if !s[..i].contains(']') {
                s = s[i + 2..].to_string();
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
        + if s.ends_with(char::is_whitespace) && !s.trim().is_empty() {
            " "
        } else {
            ""
        }
}

/// A patch's file-name part from its subject: a leading "word: " dropped, every run of other characters than letters
/// and digits a "-", one "-" off each end, lower case, 48 characters at most.
pub fn slug(subject: &str) -> String {
    let mut s = subject;
    let lower = s.bytes().take_while(|b| b.is_ascii_lowercase()).count();
    if s[lower..].starts_with(": ") {
        s = &s[lower + 2..];
    }
    let mut out = String::new();
    let mut run = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            run = false;
        } else if !run {
            out.push('-');
            run = true;
        }
    }
    let out = out.strip_prefix('-').unwrap_or(&out);
    let out = out.strip_suffix('-').unwrap_or(out);
    out.to_ascii_lowercase().chars().take(48).collect()
}

/// A patch's place in patches/xnu: "build/NNNN-slug.patch" for a "build: ..." subject, else "hosted/NNNN-slug.patch",
/// NNNN counting each directory's patches in series order.
pub fn patch_name(patch: &str, nb: &mut u32, nh: &mut u32) -> String {
    let subj = subject(patch);
    let (dir, n) = if subj.starts_with("build:") {
        *nb += 1;
        ("build", *nb)
    } else {
        *nh += 1;
        ("hosted", *nh)
    };
    format!("{dir}/{n:04}-{}.patch", slug(&subj))
}

/// `xnu export`: patches/xnu regenerated from the commits on top of the pinned tag in BERINGIA_XNU_SRC, one patch a
/// commit (unnumbered subjects, so adding a commit does not rewrite every file); a "build: ..." subject goes to
/// patches/xnu/build/, everything else to patches/xnu/hosted/.
pub fn export(env: &Env) -> Result<ExitCode, String> {
    let src = PathBuf::from(var(env, "BERINGIA_XNU_SRC"));
    let root = env.root().to_path_buf();
    if !out(git(&src).args(["status", "--porcelain"]))
        .unwrap_or_default()
        .is_empty()
    {
        return Err(format!("uncommitted changes in {}", src.display()));
    }
    // prepare copies native/include/beringia/*.h over the tree's EXTERNAL_HEADERS/beringia/: the committed copies
    // must match, or a fresh prepare leaves modified files behind and export refuses that tree
    for h in headers(&root)? {
        let name = h.file_name().unwrap().to_string_lossy().into_owned();
        if fs::read(&h).ok() != fs::read(src.join("EXTERNAL_HEADERS/beringia").join(&name)).ok() {
            return Err(format!(
                "EXTERNAL_HEADERS/beringia/{name} differs from native/include/beringia/{name}: commit the shared header in {} first",
                src.display()
            ));
        }
    }
    let outd = root.join("patches/xnu");
    let tmp = std::env::temp_dir().join(format!("beringia-xnu-export-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let r = (|| {
        status(
            git(&src)
                .args(["format-patch", "-q", "-N", "--no-signature", "--zero-commit", "-o"])
                .arg(&tmp)
                .arg(format!("{}..HEAD", var(env, "XNU_COMMIT"))),
            "git format-patch",
        )?;
        for sub in ["build", "hosted"] {
            let d = outd.join(sub);
            if let Ok(rd) = fs::read_dir(&d) {
                for e in rd.flatten() {
                    if e.path().extension().is_some_and(|x| x == "patch") {
                        fs::remove_file(e.path()).map_err(|e| e.to_string())?;
                    }
                }
            }
            fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        }
        let mut list = format!(
            "# Applied in order onto apple-oss-distributions/xnu tag {} (beringia xnu prepare).\n",
            var(env, "XNU_TAG")
        );
        let mut patches: Vec<PathBuf> = fs::read_dir(&tmp)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "patch"))
            .collect();
        patches.sort();
        let (mut nb, mut nh) = (0u32, 0u32);
        for p in &patches {
            let name = patch_name(&fs::read_to_string(p).map_err(|e| e.to_string())?, &mut nb, &mut nh);
            fs::copy(p, outd.join(&name)).map_err(|e| e.to_string())?;
            list += &format!("{name}\n");
        }
        fs::write(outd.join("series"), &list).map_err(|e| e.to_string())?;
        log(&format!("exported {nb} build and {nh} hosted patches"));
        print!("{list}");
        Ok(())
    })();
    let _ = fs::remove_dir_all(&tmp);
    r.map(|()| ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_name_comes_from_its_unfolded_subject() {
        let p = "From 0 Mon Sep 17 00:00:00 2001\nFrom: A <a@b>\nSubject: [PATCH] hosted: the timer's  deadline\n in\tthe idle loop\nDate: x\n\nbody\n";
        assert_eq!(subject(p), "hosted: the timer's deadline in the idle loop");
        assert_eq!(slug(&subject(p)), "the-timer-s-deadline-in-the-idle-loop");
        assert_eq!(
            slug("build: XNU's Makefile on Linux (gawk)"),
            "xnu-s-makefile-on-linux-gawk"
        );
        assert_eq!(slug("Fix: Capitals first"), "fix-capitals-first");
        assert_eq!(slug("a: b").len(), 1);
        assert_eq!(slug(&"word ".repeat(20)).len(), 48);
        assert_eq!(subject("Subject: [PATCH 2/3] build: x\n"), "build: x");
    }

    #[test]
    fn the_missing_rpc_dispatch_becomes_not_supported() {
        let s = "a\n    ret = IOUserServer::Panic_Invoke(rpc, self, SimpleMemberFunctionCast(IOUserServer::Panic_Handler, *self, &IOUserServer::Panic_Impl));\nb\n";
        let t = iig_fixup_text(s).unwrap();
        assert!(t.contains("ret = KERN_NOT_SUPPORTED; /* IOUserServer::Panic is not in xnu-12377.1.9 */"));
        assert!(iig_fixup_text(&t).is_none());
    }

    #[test]
    fn every_patch_of_the_series_has_the_name_export_gives_it() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../patches/xnu");
        let list = series(&fs::read_to_string(d.join("series")).unwrap());
        assert!(list.len() > 10, "{list:?}");
        let (mut nb, mut nh) = (0, 0);
        for name in list {
            let text = fs::read_to_string(d.join(&name)).unwrap();
            assert_eq!(patch_name(&text, &mut nb, &mut nh), name, "{}", subject(&text));
        }
    }

    #[test]
    fn the_series_skips_comments_and_empty_lines() {
        assert_eq!(
            series("# x\nbuild/0001-a.patch\n\nhosted/0001-b.patch\n"),
            ["build/0001-a.patch", "hosted/0001-b.patch"]
        );
    }
}
