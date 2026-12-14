// SPDX-License-Identifier: GPL-2.0-only
//! `beringia toolchain setup [STEP...]` (was scripts/toolchain/setup.sh with make-shims.py): the Darwin cross toolchain
//! for building x86_64 XNU on a Linux host. Steps: deps droidvm refs cctools shims appleclang makeconfig (default:
//! all, in that order).
//!
//! Built on macOS-DroidVM's Linux toolchain support (pinned in the rules: DROIDVM_GIT, DROIDVM_COMMIT): its
//! setup-env.py fetches the macOS SDK and the Linux tool sources, its lock file pins the reference sources `beringia
//! xnu fakeroot` builds from, and its darwin-tool.py is the Darwin tools' adapter (these stay DroidVM's own Python).
//! Beringia adds cctools/MIG for the x86_64-apple-darwin target, the tool shims configured for x86_64, AppleClang's
//! kext runtime, and the make configuration XNU's build reads.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use beringia_core::Env;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::run::common::{log, var};

pub const STEPS: [&str; 7] = [
    "deps",
    "droidvm",
    "refs",
    "cctools",
    "shims",
    "appleclang",
    "makeconfig",
];

/// The host packages XNU's build needs. gawk: XNU's makesyscalls.sh writes "\(" in printf strings, which gawk (like
/// macOS's awk) prints as "(" and mawk, Ubuntu's default awk, prints with the backslash: init_sysent.c then does not
/// compile.
pub const PACKAGES: &str = "git make cmake ninja-build clang-21 llvm-21 lld-21 python3 python3-pip autoconf automake \
libtool bison flex m4 gawk tcsh pax unifdef uuid-dev libbsd-dev libmd-dev libssl-dev xz-utils cpio";

/// openstep_parser, which DroidVM's darwin-tool.py reads Xcode-style plists with: the wheel and its sha256.
const WHEEL_URL: &str = "https://files.pythonhosted.org/packages/b5/29/c8212e5b3f7e0f164b425e19f0b58780751d744773805dc35c5b16487a30/openstep_parser-2.0.3-py3-none-any.whl";
const WHEEL_SHA256: &str = "f219954501e92ced2d3589781201786a930e9a8738128f193b4a425bbee517be";

fn status(c: &mut Command, what: &str) -> Result<(), String> {
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what} failed ({s})")),
        Err(e) => Err(format!("{what}: {e}")),
    }
}

/// A command with its output into `log` (created anew).
fn logged(c: &mut Command, log: &Path, what: &str) -> Result<(), String> {
    let f = fs::File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let e2 = f.try_clone().map_err(|e| e.to_string())?;
    status(c.stdout(f).stderr(e2), &format!("{what} ({})", log.display()))
}

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn which(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file()))
        .map(|p| p.display().to_string())
}

struct Ctx {
    tc: PathBuf,
    dv: PathBuf,
    sdk: PathBuf,
    llvm: PathBuf,
    jobs: String,
    root: PathBuf,
    mk: PathBuf,
}

pub fn setup(env: &Env, steps: Vec<String>) -> Result<ExitCode, String> {
    let c = Ctx {
        tc: PathBuf::from(var(env, "BERINGIA_TOOLCHAIN")),
        dv: PathBuf::from(var(env, "BERINGIA_DROIDVM")),
        sdk: PathBuf::from(var(env, "BERINGIA_SDK")),
        llvm: PathBuf::from(var(env, "LLVM_BIN")),
        jobs: var(env, "BERINGIA_JOBS").to_string(),
        root: env.root().to_path_buf(),
        mk: PathBuf::from(var(env, "BERINGIA_XNU_MK")),
    };
    let steps = if steps.is_empty() {
        STEPS.iter().map(|s| s.to_string()).collect()
    } else {
        steps
    };
    for s in &steps {
        if !STEPS.contains(&s.as_str()) {
            return Err(format!("no step {s} (steps: {})", STEPS.join(" ")));
        }
    }
    fs::create_dir_all(c.tc.join("logs")).map_err(|e| e.to_string())?;
    for s in &steps {
        match s.as_str() {
            "deps" => deps(&c)?,
            "droidvm" => droidvm(&c, var(env, "DROIDVM_GIT"), var(env, "DROIDVM_COMMIT"))?,
            "refs" => refs(&c)?,
            "cctools" => cctools(&c)?,
            "shims" => shims(&c)?,
            "appleclang" => appleclang(&c)?,
            _ => makeconfig(&c)?,
        }
    }
    log(&format!("toolchain ready: {}", c.tc.display()));
    Ok(ExitCode::SUCCESS)
}

fn deps(c: &Ctx) -> Result<(), String> {
    log("host packages");
    if which("apt-get").is_some() {
        println!("sudo apt-get install -y {PACKAGES}");
        if std::env::var("BERINGIA_INSTALL").as_deref() == Ok("1") {
            status(
                Command::new("sudo")
                    .args(["apt-get", "install", "-y"])
                    .args(PACKAGES.split_whitespace()),
                "apt-get install",
            )?;
        }
    }
    if !c.llvm.join("clang").is_file() {
        return Err(format!("LLVM 21 not found at {}", c.llvm.display()));
    }
    let awk = Command::new("awk")
        .arg(r#"{ printf("\(") }"#)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut ch| {
            use std::io::Write;
            if let Some(mut i) = ch.stdin.take() {
                let _ = i.write_all(b"\n");
            }
            ch.wait_with_output()
        });
    if !awk.is_ok_and(|o| o.stdout == b"(") {
        return Err("awk is not gawk (XNU's makesyscalls.sh needs it): install gawk".into());
    }
    Ok(())
}

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir);
    c
}

fn droidvm(c: &Ctx, url: &str, commit: &str) -> Result<(), String> {
    log(&format!("macOS-DroidVM at {commit}"));
    if !c.dv.join(".git").is_dir() {
        if let Some(p) = c.dv.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        status(Command::new("git").args(["clone", "-q", url]).arg(&c.dv), "git clone")?;
    }
    status(git(&c.dv).args(["checkout", "-q", commit]), "git checkout")?;
    // the SDK, the reference sources (libdispatch, libplatform, AvailabilityVersions), the Linux tool sources
    // (cctools-port, MIG): DroidVM's own scripts
    let logp = c.tc.join("logs/droidvm.log");
    let f = fs::File::create(&logp).map_err(|e| e.to_string())?;
    let e2 = f.try_clone().map_err(|e| e.to_string())?;
    let ok = Command::new("sh")
        .arg("-c")
        .arg("python3 scripts/setup-env.py sdks && python3 compat/xnu-linux/scripts/setup-linux.py fetch --sources toolchains/linux-sources")
        .current_dir(&c.dv)
        .stdout(f)
        .stderr(e2)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err(format!("DroidVM setup failed ({})", logp.display()));
    }
    if !c.sdk.is_dir() {
        return Err(format!("no SDK at {}", c.sdk.display()));
    }
    Ok(())
}

/// libdispatch, libplatform and AvailabilityVersions at the commits DroidVM's lock (configs/env.lock.json) pins,
/// where `beringia xnu fakeroot` looks for them. DroidVM's own "setup-env.py x12377" would fetch them too, but it also
/// builds DroidVM's arm64 kernel environment, which Beringia does not use.
fn refs(c: &Ctx) -> Result<(), String> {
    log("reference sources (libdispatch, libplatform, AvailabilityVersions) at DroidVM's pins");
    let lockp = c.dv.join("configs/env.lock.json");
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&lockp).map_err(|e| format!("{}: {e}", lockp.display()))?)
            .map_err(|e| format!("{}: {e}", lockp.display()))?;
    for name in ["refer-libdispatch", "refer-libplatform", "refer-AvailabilityVersions"] {
        let entry = &lock["git"][name];
        let field = |k: &str| entry[k].as_str().map(str::to_string);
        let (Some(url), Some(commit), Some(path)) = (field("url"), field("commit"), field("path")) else {
            return Err(format!("{}: no git.{name} url, commit and path", lockp.display()));
        };
        let path = c.dv.join(path);
        if !path.join(".git").exists() {
            if path.exists() && fs::read_dir(&path).map(|mut d| d.next().is_some()).unwrap_or(false) {
                return Err(format!(
                    "{} exists but is not a git checkout; move it aside",
                    path.display()
                ));
            }
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            status(git(&path).args(["init", "-q"]), "git init")?;
            status(git(&path).args(["remote", "add", "origin", &url]), "git remote add")?;
        }
        let head = git(&path)
            .args(["rev-parse", "-q", "--verify", "HEAD"])
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if head != commit {
            status(
                git(&path).args(["fetch", "-q", "--depth", "1", "origin", &commit]),
                "git fetch",
            )?;
            status(
                git(&path).args(["-c", "advice.detachedHead=false", "checkout", "-q", &commit]),
                "git checkout",
            )?;
        }
        println!(
            "{name} at {} ({})",
            &commit[..12.min(commit.len())],
            field("tag").unwrap_or_default()
        );
    }
    Ok(())
}

fn cctools(c: &Ctx) -> Result<(), String> {
    log("cctools + MIG for x86_64-apple-darwin");
    let src = c.dv.join("toolchains/linux-sources");
    let (tc, logs) = (&c.tc, c.tc.join("logs"));
    let prefix = format!("--prefix={}", tc.join("toolchain").display());
    let mig = tc.join("mig-work");
    if !mig.is_dir() {
        status(
            Command::new("git")
                .args(["clone", "-q", "--no-hardlinks"])
                .arg(src.join("bootstrap_cmds-linux"))
                .arg(&mig),
            "git clone (MIG)",
        )?;
    }
    if !mig.join("Makefile").is_file() {
        logged(
            Command::new("sh")
                .arg("-c")
                .arg(format!("autoreconf --install && ./configure {prefix}"))
                .current_dir(&mig),
            &logs.join("mig-configure.log"),
            "configuring MIG",
        )?;
    }
    logged(
        Command::new("make")
            .arg("-C")
            .arg(&mig)
            .arg(format!("-j{}", c.jobs))
            .arg("install"),
        &logs.join("mig.log"),
        "building MIG",
    )?;
    let cw = tc.join("cctools-work");
    if !cw.is_dir() {
        status(
            Command::new("git")
                .args(["clone", "-q", "--no-hardlinks"])
                .arg(src.join("cctools-port-linux"))
                .arg(&cw),
            "git clone (cctools)",
        )?;
    }
    let cc = cw.join("cctools");
    if !cc.join("Makefile").is_file() {
        logged(
            Command::new("./configure")
                .arg(&prefix)
                .args(["--target=x86_64-apple-darwin", "--disable-tapi-support"])
                .arg(format!("--with-llvm-config={}", c.llvm.join("llvm-config").display()))
                .arg(format!("CC={}", c.llvm.join("clang").display()))
                .arg(format!("CXX={}", c.llvm.join("clang++").display()))
                .current_dir(&cc),
            &logs.join("cctools-configure.log"),
            "configuring cctools",
        )?;
    }
    logged(
        Command::new("make")
            .arg("-C")
            .arg(&cc)
            .arg(format!("-j{}", c.jobs))
            .arg("install"),
        &logs.join("cctools.log"),
        "building cctools",
    )?;
    if !tc.join("toolchain/bin/x86_64-apple-darwin-ld").is_file() {
        return Err("cctools build failed".into());
    }
    Ok(())
}

/// The wheel downloaded to `to` (aria2c where there is one, else curl).
fn download(url: &str, to: &Path) -> Result<(), String> {
    let dir = to.parent().ok_or("no directory")?;
    let name = to.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
    let _ = fs::remove_file(to);
    let ok = if which("aria2c").is_some() {
        Command::new("aria2c")
            .args(["-q", "--allow-overwrite=true", "--auto-file-renaming=false", "-d"])
            .arg(dir)
            .args(["-o", &name, url])
            .status()
    } else {
        Command::new("curl")
            .args(["-fsSL", "--max-time", "120", "-o"])
            .arg(to)
            .arg(url)
            .status()
    };
    if ok.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(format!("downloading {url} failed"))
    }
}

/// The adapter's configuration, keys in this order (darwin-tool.py reads it).
#[derive(Serialize)]
struct Config {
    sdk: String,
    sdk_version: serde_json::Value,
    clang: String,
    clangxx: String,
    ld: String,
    tools: Tools,
    python_deps: String,
    sdk_settings_sha256: String,
    native_compile: bool,
    drop_args: Vec<&'static str>,
    extra_args: Vec<&'static str>,
}

/// The tools' paths in their order; a tool not on PATH is null.
struct Tools(Vec<(String, Option<String>)>);
impl Serialize for Tools {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

/// DroidVM's Darwin tool adapter (darwin-tool.py) configured for x86_64-apple-darwin (was make-shims.py):
/// TOOLCHAIN/binx86/{xcrun,target-clang,target-clang++,target-iig,plutil,ditto} -> darwin-tool.py and the
/// linux-toolchain.json it reads.
fn shims(c: &Ctx) -> Result<(), String> {
    log("Darwin tool shims (target-clang, xcrun, plutil, ...) for x86_64");
    let (binpath, deps) = (c.tc.join("binx86"), c.tc.join("python-deps"));
    fs::create_dir_all(&binpath).map_err(|e| e.to_string())?;
    fs::create_dir_all(&deps).map_err(|e| e.to_string())?;
    let wheel = c.tc.join(WHEEL_URL.rsplit('/').next().unwrap());
    if fs::read(&wheel).map(|b| sha256_hex(&b)).ok().as_deref() != Some(WHEEL_SHA256) {
        download(WHEEL_URL, &wheel)?;
        if fs::read(&wheel).map(|b| sha256_hex(&b)).ok().as_deref() != Some(WHEEL_SHA256) {
            return Err("openstep_parser wheel: checksum mismatch".into());
        }
    }
    let f = fs::File::open(&wheel).map_err(|e| e.to_string())?;
    zip::ZipArchive::new(f)
        .and_then(|mut z| z.extract(&deps))
        .map_err(|e| format!("{}: {e}", wheel.display()))?;
    let tool = c.dv.join("compat/xnu-linux/linux/darwin-tool.py");
    for name in [
        "xcrun",
        "target-clang",
        "target-clang++",
        "target-iig",
        "plutil",
        "ditto",
    ] {
        let p = binpath.join(name);
        if fs::symlink_metadata(&p).is_ok() {
            fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
        std::os::unix::fs::symlink(&tool, &p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let prefix = c.tc.join("toolchain");
    let s = |p: PathBuf| p.display().to_string();
    let mut tools: Vec<(String, Option<String>)> = vec![
        ("clang".into(), Some(s(binpath.join("target-clang")))),
        ("clang++".into(), Some(s(binpath.join("target-clang++")))),
        ("mig".into(), Some(s(prefix.join("bin/mig")))),
        ("migcom".into(), Some(s(prefix.join("bin/migcom")))),
        ("dsymutil".into(), Some(s(c.llvm.join("dsymutil")))),
    ];
    for name in ["ar", "nm", "lipo", "libtool", "otool", "strip", "nmedit"] {
        tools.push((
            name.into(),
            Some(s(prefix.join(format!("bin/x86_64-apple-darwin-{name}")))),
        ));
    }
    for name in ["git", "cmake", "ninja", "unifdef", "python3"] {
        tools.push((name.into(), which(name)));
    }
    let settings_path = c.sdk.join("SDKSettings.json");
    let raw = fs::read(&settings_path).map_err(|e| format!("{}: {e}", settings_path.display()))?;
    let settings: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|e| format!("{}: {e}", settings_path.display()))?;
    let config = Config {
        sdk: s(c.sdk.clone()),
        sdk_version: settings["Version"].clone(),
        clang: s(c.llvm.join("clang")),
        clangxx: s(c.llvm.join("clang++")),
        ld: s(prefix.join("bin/x86_64-apple-darwin-ld")),
        tools: Tools(tools),
        python_deps: s(deps),
        sdk_settings_sha256: sha256_hex(&raw),
        native_compile: true,
        drop_args: vec!["-mno-implicit-sme"],
        extra_args: vec![
            "-fno-caret-diagnostics",
            "-fno-diagnostics-show-note-include-stack",
            "-Wno-reserved-identifier",
            "-Wno-unsafe-buffer-usage",
        ],
    };
    let json = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())? + "\n";
    fs::write(binpath.join("linux-toolchain.json"), json).map_err(|e| e.to_string())?;
    println!("shims ready: {}", binpath.display());
    Ok(())
}

fn appleclang(c: &Ctx) -> Result<(), String> {
    log("AppleClang kext runtime (libclang_rt.cc_kext.a)");
    let d = c.dv.join("toolchains/linux/appleclang");
    fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let script = c.dv.join("compat/xnu-linux/scripts/setup-appleclang.py");
    for what in ["fetch", "extract"] {
        status(
            Command::new("python3")
                .arg(&script)
                .arg(what)
                .arg("--directory")
                .arg(&d),
            &format!("setup-appleclang.py {what}"),
        )?;
    }
    Ok(())
}

/// The first libclang_rt.cc_kext.a of AppleClang's runtimes (by version directory name).
fn kext_runtime(dv: &Path) -> Option<PathBuf> {
    let base = dv.join("toolchains/linux/appleclang/apple-tools/Library/Developer/CommandLineTools/usr/lib/clang");
    let mut v: Vec<PathBuf> = fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path().join("lib/darwin/libclang_rt.cc_kext.a"))
        .filter(|p| p.is_file())
        .collect();
    v.sort();
    v.into_iter().next()
}

/// XNU's make configuration: the host and target tool selection for its build on Linux.
pub fn makeconfig_text(tc: &Path, dv: &Path, sdk: &Path, llvm: &Path, rt: &Path, memory: u64, cpus: u32) -> String {
    let (tc, dv, sdk, llvm, rt) = (tc.display(), dv.display(), sdk.display(), llvm.display(), rt.display());
    let ccw = format!("{tc}/cctools-work/cctools");
    format!(
        "# Generated by beringia toolchain setup: the host and target tool selection for XNU's build on Linux.
override XCRUN := {tc}/binx86/xcrun
override SDKROOT_RESOLVED := {sdk}
override HOST_SDKROOT_RESOLVED := /
override SDKVERSION := 26.1
override PLATFORM := MacOSX
override HOST_PLATFORM := Linux
override HOST_OS_VERSION :=
override HOST_CC := {llvm}/clang
override HOST_FLEX := /usr/bin/flex
override HOST_BISON := /usr/bin/bison
override HOST_GM4 := /usr/bin/m4
override CC := {tc}/binx86/target-clang
override CXX := {tc}/binx86/target-clang++
override PLUTIL := {tc}/binx86/plutil
override PAX := /usr/bin/pax
override LINUX_HOST_CFLAGS := -I{dv}/compat/xnu-linux/linux -I{ccw}/include -idirafter {ccw}/include/foreign -include bsd/stdlib.h -include bsd/unistd.h -D__private_extern__=extern
override LINUX_HOST_LIBS := {ccw}/libmacho/.libs/libmacho.a {ccw}/libstuff/.libs/libstuff.a /usr/lib/x86_64-linux-gnu/libbsd.a /usr/lib/x86_64-linux-gnu/libmd.a -luuid
override MEMORY_SIZE := {memory}
override SYSCTL_HW_PHYSICALCPU := {cpus}
override SYSCTL_HW_LOGICALCPU := {cpus}
override DO_CTFMERGE := 0
override IIG := {tc}/binx86/target-iig
override SCAN_BUILD :=
override CTFINSERT :=
override CTFCONVERT :=
override CTFMERGE :=
override CTFDUMP :=
override DOCC :=
override HOST_CODESIGN_ALLOCATE :=
override LD_KERNEL_LIBS := {rt}
override MIG := {tc}/toolchain/bin/mig
override MIGCOM := {tc}/toolchain/bin/migcom
override STRIP := {tc}/toolchain/bin/x86_64-apple-darwin-strip
override LIPO := {tc}/toolchain/bin/x86_64-apple-darwin-lipo
override LIBTOOL := {tc}/toolchain/bin/x86_64-apple-darwin-libtool
override OTOOL := {tc}/toolchain/bin/x86_64-apple-darwin-otool
override NM := {tc}/toolchain/bin/x86_64-apple-darwin-nm
override UNIFDEF := /usr/bin/unifdef
override DSYMUTIL := {llvm}/dsymutil
override NMEDIT := {tc}/toolchain/bin/x86_64-apple-darwin-nmedit
override GIT := /usr/bin/git
override PYTHON := /usr/bin/python3
"
    )
}

fn makeconfig(c: &Ctx) -> Result<(), String> {
    log(&format!("XNU make configuration ({})", c.mk.display()));
    let rt = kext_runtime(&c.dv).ok_or("no libclang_rt.cc_kext.a (step appleclang)")?;
    // SAFETY: sysconf has no preconditions
    let memory = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) as u64 * libc::sysconf(libc::_SC_PAGESIZE) as u64 };
    // nproc: the CPUs this process may run on
    let cpus = Command::new("nproc")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(1);
    let _ = &c.root;
    fs::write(&c.mk, makeconfig_text(&c.tc, &c.dv, &c.sdk, &c.llvm, &rt, memory, cpus))
        .map_err(|e| format!("{}: {e}", c.mk.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_make_configuration_names_the_toolchain_s_tools() {
        let t = makeconfig_text(
            Path::new("/tc"),
            Path::new("/dv"),
            Path::new("/sdk"),
            Path::new("/llvm"),
            Path::new("/rt.a"),
            17179869184,
            8,
        );
        assert!(t.starts_with("# Generated by beringia toolchain setup"));
        assert!(t.contains("override XCRUN := /tc/binx86/xcrun\n"));
        assert!(t.contains("override LD_KERNEL_LIBS := /rt.a\n"));
        assert!(t.contains("override MEMORY_SIZE := 17179869184\noverride SYSCTL_HW_PHYSICALCPU := 8\n"));
        assert!(t.contains("-I/tc/cctools-work/cctools/include -idirafter /tc/cctools-work/cctools/include/foreign"));
        assert!(t.ends_with("override PYTHON := /usr/bin/python3\n"));
        assert_eq!(t.lines().count(), 43);
    }

    #[test]
    fn the_adapter_s_configuration_keeps_its_key_order() {
        let c = Config {
            sdk: "/s".into(),
            sdk_version: serde_json::json!("26.1"),
            clang: "c".into(),
            clangxx: "cx".into(),
            ld: "ld".into(),
            tools: Tools(vec![("clang++".into(), Some("x".into())), ("ninja".into(), None)]),
            python_deps: "p".into(),
            sdk_settings_sha256: "h".into(),
            native_compile: true,
            drop_args: vec!["-a"],
            extra_args: vec![],
        };
        let j = serde_json::to_string_pretty(&c).unwrap();
        assert!(
            j.starts_with("{\n  \"sdk\": \"/s\",\n  \"sdk_version\": \"26.1\","),
            "{j}"
        );
        assert!(
            j.contains("\"tools\": {\n    \"clang++\": \"x\",\n    \"ninja\": null\n  },"),
            "{j}"
        );
        assert!(
            j.ends_with("\"drop_args\": [\n    \"-a\"\n  ],\n  \"extra_args\": []\n}"),
            "{j}"
        );
    }
}
