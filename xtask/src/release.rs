// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask release --version VER [--kernel KVER] [--out DIR]`: the runtime package, the WSL distribution a user's
//! `beringia-ui.exe` imports (`wsl --import Beringia … beringia-runtime-<VER>-wsl<KVER>.tar.zst`; docs/release.md,
//! docs/adr/0014-distribution.md), and beringia-ui.exe beside it, with SHA256SUMS over both.
//!
//! The package is Canonical's Ubuntu 24.04 WSL root file system (pinned by SHA-256, [`BASE_URL`]) with:
//! - the packages Beringia's scripts and its local builds need ([`PACKAGES`]; LLVM 21 from apt.llvm.org, as on the
//!   development machine), installed in a chroot;
//! - `/opt/beringia`: `git archive` of the commit being released (a clean tree only) without its Python (a user's
//!   machine runs no Python of Beringia's), and under `prebuilt/` the
//!   display path's artifacts as the display gate checks them (their manifests with them), laid out as under
//!   `BERINGIA_WORK` (`prebuilt/work/…`) and `BERINGIA_BUILD` (`prebuilt/build/…`) — `beringia setup` links them into the
//!   user's own (`beringia setup`, step runtime.link);
//! - `/opt/beringia/kernel/<KVER>/`: what out-of-tree modules build against (the kernel tree's headers, scripts and
//!   Module.symvers, [`kernel_header`]) and linux-apfs-rw's `apfs.ko` for that kernel (scripts/lib/env.sh takes both
//!   from there when present);
//! - a user `beringia` (uid 1000, sudo without a password), the default user, and systemd (`/etc/wsl.conf`).
//!
//! Nothing of Apple's and nothing built from the KDK enters it: the scan ([`forbidden`]) refuses the package
//! otherwise. XNU, the kernel collection and the system image are built on the user's machine from what the user's
//! machine downloads (`beringia setup`).
//!
//! It runs as root (a chroot, its mounts): `sudo -E env PATH="$PATH" cargo xtask release --version 1.0.0`.
//!
//! `cargo xtask release --check PACKAGE` (root) checks a package someone else built, as the release pipeline does
//! (.github/workflows/release.yml): unpacked, the scan, no Python of Beringia's ([`python_files`]), its RELEASE
//! against its name, the same smoke test.
use beringia_core::Env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Canonical's Ubuntu 24.04 WSL root file system: the release of 2024-04-23, pinned (`apt-get dist-upgrade` in the
/// chroot brings it up to date).
pub const BASE_URL: &str =
    "https://cloud-images.ubuntu.com/wsl/releases/24.04/20240423/ubuntu-noble-wsl-amd64-wsl.rootfs.tar.gz";
pub const BASE_SHA256: &str = "8251e27ffff381a4af5f41dcb94d867de3e0d9774a9241908ab34555d99315ea";
/// apt.llvm.org: LLVM 21 for XNU's and the macOS programs' builds (beringia toolchain setup, LLVM_BIN)
pub const LLVM_SOURCE: &str = "deb https://apt.llvm.org/noble/ llvm-toolchain-noble-21 main";
pub const LLVM_KEY_URL: &str = "https://apt.llvm.org/llvm-snapshot.gpg.key";

/// What the scripts run (a run, the image builder, the diagnostics) and what `beringia setup` builds with on the
/// user's machine (beringia toolchain setup's deps step, tools/disk/build-apfsprogs.sh, tools/kc, the modules). No
/// Python: nothing on a user's machine runs Beringia's (Ubuntu's own python3 stays in the base).
pub const PACKAGES: &[&str] = &[
    // a run: the modules, the display side, the network, the evidence
    "kmod",
    "openssh-client",
    "iproute2",
    "iptables",
    "nftables",
    "dnsmasq-base", // the instance's DHCP and DNS (beringia net), without dnsmasq's own service
    "samba",        // Windows folders in macOS (tools/net/beringia-share.sh: an smbd of each instance's own)
    "jq",
    "rsync",
    "zstd",
    "xz-utils",
    "cpio",
    "file",
    "util-linux",
    "e2fsprogs",
    "dosfstools",
    "sudo",
    // beringia setup's kdk.import: the KDK's disk image, its package's signature (`beringia setup`, crates/cli/src/install/kdk.rs)
    "7zip",
    "openssl",
    "ca-certificates",
    "curl",
    "libvulkan1",
    "libpulse0",
    "libdrm2",
    "libexpat1",
    "libzstd1",
    "libelf1t64", // noble's name (the t64 transition): "libelf1" is only a name apt resolves, never installed
    "pciutils",
    // the builds on the user's machine: XNU, the kernel collection, apfsprogs, the modules
    "git",
    "make",
    "gcc",
    "g++",
    "libc6-dev",
    "bc",
    "bison",
    "flex",
    "m4",
    "gawk",
    "tcsh",
    "pax",
    "unifdef",
    "uuid-dev",
    "libbsd-dev",
    "libmd-dev",
    "libssl-dev",
    "libelf-dev",
    "dwarves", // pahole: BTF kernel config match when wsl-kernel.sh builds for a non-bundled WSL2 kernel
    "autoconf",
    "automake",
    "libtool",
    "pkg-config",
    "clang-21",
    "llvm-21",
    "lld-21",
];

/// Services of those packages that must not run: Beringia starts an smbd of its own for each instance, bound to that
/// instance's link (tools/net/beringia-share.sh); Samba's own would hold port 445 on every address first. Masked in
/// the runtime before the packages are installed (so their installation does not start them), and by an update of the
/// runtime from /opt/beringia/MASKED (crates/app/src/selfupdate.rs, runtime_script).
pub const MASKED: &[&str] = &["smbd", "nmbd", "samba-ad-dc"];

/// /opt/beringia/MASKED: [`MASKED`], one a line.
pub fn masked_file() -> String {
    MASKED.iter().map(|u| format!("{u}\n")).collect()
}

/// /opt/beringia/PACKAGES: the packages this runtime needs, one a line; the control panel's update of the runtime
/// installs those a distribution lacks (crates/app/src/selfupdate.rs, runtime_script).
pub fn packages_file() -> String {
    PACKAGES.iter().map(|p| format!("{p}\n")).collect()
}

/// Beringia's Python files under an `/opt/beringia` (relative to it), which it must not carry: every `*.py`
/// outside `prebuilt/` and `kernel/` (other projects' files: the Linux tree's scripts have Python).
pub fn python_files(opt: &Path) -> Vec<String> {
    files_under(opt)
        .into_iter()
        .filter(|r| r.ends_with(".py"))
        .filter(|r| !r.starts_with("prebuilt/") && !r.starts_with("kernel/"))
        .collect()
}

/// Short kernel tag used in runtime package file names (strips the redundant `-microsoft-standard-WSL2` suffix).
pub fn short_kernel(kernel: &str) -> &str {
    kernel.strip_suffix("-microsoft-standard-WSL2").unwrap_or(kernel)
}

/// Expand a short kernel tag from a runtime package name back to `uname -r` form.
pub fn expand_kernel(k: &str) -> String {
    if k.contains('-') {
        k.to_string()
    } else {
        format!("{k}-microsoft-standard-WSL2")
    }
}

/// The Windows GUI executable's file name in a release.
pub fn gui_exe_name(version: &str) -> String {
    format!("Beringia-{version}-windows-x64.exe")
}

/// The Windows CLI executable's file name in a release.
pub fn cli_exe_name(version: &str) -> String {
    format!("beringia-cli-{version}-windows-x64.exe")
}

/// The runtime package's file name.
pub fn package_name(version: &str, kernel: &str) -> String {
    format!("beringia-wsl-runtime-{version}-{}.tar.zst", short_kernel(kernel))
}

/// A release's version must be the workspace's (crates/app's, the version a running beringia-ui.exe reports): a panel
/// at another version than its release's tag would offer that release again on every check.
pub fn check_version(release: &str, workspace: &str) -> Result<(), String> {
    if release == workspace {
        return Ok(());
    }
    Err(format!(
        "--version {release} is not the workspace's version {workspace} (Cargo.toml [workspace.package]): set it there first"
    ))
}

/// The version and the full WSL kernel a runtime package's file name names ([`package_name`]'s inverse, plus
/// backwards-compatible support for v0.1.0's `beringia-runtime-<ver>-wsl<kernel>.tar.zst`).
pub fn parse_package_name(name: &str) -> Option<(String, String)> {
    if let Some(rest) = name
        .strip_prefix("beringia-wsl-runtime-")
        .and_then(|s| s.strip_suffix(".tar.zst"))
    {
        // Split version and kernel at the `-` preceding the first 4-part kernel version (`N.N.N.N...`), or the last `-`
        // for simple numeric short kernels like `6.18.58.1`.
        for (idx, _) in rest.match_indices('-') {
            let ver = &rest[..idx];
            let k = &rest[idx + 1..];
            if !ver.is_empty() && !k.is_empty() && k.as_bytes()[0].is_ascii_digit() && k.contains('.') {
                let first_part = k.split('-').next().unwrap_or("");
                if first_part.split('.').count() >= 3
                    && first_part
                        .split('.')
                        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                {
                    return Some((ver.to_string(), expand_kernel(k)));
                }
            }
        }
        return None;
    }
    let rest = name.strip_prefix("beringia-runtime-")?.strip_suffix(".tar.zst")?;
    let (version, kernel) = rest.split_once("-wsl")?;
    (!version.is_empty() && !kernel.is_empty()).then(|| (version.to_string(), kernel.to_string()))
}

/// Why a file must not be in the package (a path relative to the package's root), or None. Apple's files and what is
/// built from the KDK (ADR 0014 D2): kexts of Apple's, kernel collections, packages and disk images, kernels, the
/// system images, the dyld cache, the KDK's own tree, Apple's internal headers, the DSMOS key.
pub fn forbidden(rel: &str) -> Option<&'static str> {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    let lower = base.to_ascii_lowercase();
    if base.starts_with("Apple") && base.ends_with(".kext") {
        return Some("an Apple kext");
    }
    for (suffix, why) in [
        (".kc", "a kernel collection"),
        (".pkg", "an Apple package"),
        (".dmg", "a disk image"),
        (".ipsw", "a restore image"),
        (".osk", "a DSMOS key"),
    ] {
        if lower.ends_with(suffix) {
            return Some(why);
        }
    }
    if base.starts_with("kernel.development") || base.starts_with("kernel.release") {
        // v1.1.0 Option A (ADR 0014 amendment): pure open-source zero-KDK XNU built with KDKROOT=""
        // is permitted ONLY at the explicit prebuilt/build/xnu path; any other kernel binary is forbidden.
        let allowed_prebuilt_xnu = matches!(
            rel,
            "opt/beringia/prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development"
                | "opt/beringia/prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"
                | "beringia/prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development"
                | "beringia/prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"
                | "prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development"
                | "prebuilt/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"
                | "build/xnu/obj/DEVELOPMENT_X86_64/kernel.development"
                | "build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"
        );
        if !allowed_prebuilt_xnu {
            return Some("an XNU kernel");
        }
    }
    if base.starts_with("system.") && base.ends_with(".img") || base == "system.warm.img" {
        return Some("a system image");
    }
    if base.starts_with("dyld_shared_cache") {
        return Some("the dyld cache");
    }
    if base.contains("Dont Steal Mac OS X") {
        return Some("the DSMOS key");
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| *p == "KDK" || p.starts_with("KernelDebugKit") || *p == "AppleInternal")
    {
        return Some("the KDK's files");
    }
    if rel.contains("PrivateHeaders/platform/") {
        return Some("the KDK's private headers");
    }
    None
}

/// Whether a file of a built kernel tree (relative to it) is one an out-of-tree module build needs: the build system
/// (every Makefile, Kbuild and Kconfig), the configuration and Module.symvers, the headers (`include/`, x86's), the
/// scripts with their built host programs, objtool and resolve_btfids. Not the sources, objects or vmlinux.
pub fn kernel_header(rel: &str) -> bool {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    if base.starts_with("Makefile") || base.starts_with("Kbuild") || base.starts_with("Kconfig") {
        return true;
    }
    if matches!(
        rel,
        ".config" | "Module.symvers" | "tools/objtool/objtool" | "tools/bpf/resolve_btfids/resolve_btfids"
    ) {
        return true;
    }
    ["include/", "arch/x86/include/", "scripts/"]
        .iter()
        .any(|d| rel.starts_with(d))
        && !rel.ends_with(".o")
        && !rel.ends_with(".cmd")
}

/// The prebuilt artifacts: (where they are on this machine, where they go under `/opt/beringia/prebuilt`). Each
/// artifact's directory goes whole, its manifest.json with it (the gate checks them where they land).
pub fn prebuilt(work: &Path, build: &Path, gpud: &Path) -> Vec<(PathBuf, String)> {
    let mut v = vec![
        (
            work.join("gpu/dist/XnuCpuMetal.bundle"),
            "work/gpu/dist/XnuCpuMetal.bundle".to_string(),
        ),
        (work.join("gpu/dzn/remote-client"), "work/gpu/dzn/remote-client".into()),
        (
            work.join("gpu/dzn/m2v-bridge/manifest.json"),
            "work/gpu/dzn/m2v-bridge/manifest.json".into(),
        ),
        (
            work.join("gpu/dzn/m2v-bridge/target/release/libxnu_m2v.so"),
            "work/gpu/dzn/m2v-bridge/target/release/libxnu_m2v.so".into(),
        ),
        (work.join("gpu/dzn/install"), "work/gpu/dzn/install".into()),
        (gpud.to_path_buf(), "build/gpud".into()),
        (build.join("tools/macos"), "build/tools/macos".into()),
        (build.join("windows"), "build/windows".into()),
        (
            build.join("tools/beringia/beringia-chand"),
            "build/tools/beringia/beringia-chand".into(),
        ),
        (
            build.join("tools/audio/BeringiaAudio.driver"),
            "build/tools/audio/BeringiaAudio.driver".into(),
        ),
        // the agent in macOS beringia desktop writes into the run's disk (cargo xtask macos); without it the desktop
        // does not start (a fresh install from 0.1.0's first package, 2026-12-17)
        (
            build.join("macos/beringia-displays-agent"),
            "build/macos/beringia-displays-agent".into(),
        ),
        (build.join("agent/beringia-agent"), "build/agent/beringia-agent".into()),
        // the daemons a run starts on Linux (crates/audiod, crates/fsd; cargo xtask build --release), where
        // scripts/lib/env.sh's BERINGIA_AUDIOD and BERINGIA_FSD look for them
        (
            build.join("target/release/beringia-audiod"),
            "build/target/release/beringia-audiod".into(),
        ),
        (
            build.join("target/release/beringia-fsd"),
            "build/target/release/beringia-fsd".into(),
        ),
        (build.join("fs/beringia-mount"), "build/fs/beringia-mount".into()),
        // mkapfs and apfsck with their sources (tools/disk/build-apfsprogs.sh), for the image builder
        (work.join("deps/apfsprogs"), "work/deps/apfsprogs".into()),
        // the unified log's decoder (tools/debug/build-unifiedlog.sh), which the warm-up judges its boots with, and
        // its licence (Apache-2.0): a program of its own, its sources at the commit scripts/lib/env.sh pins
        (
            work.join("deps/macos-UnifiedLogs/unifiedlog_iterator"),
            "work/deps/macos-UnifiedLogs/unifiedlog_iterator".into(),
        ),
        (
            work.join("deps/macos-UnifiedLogs/LICENSE"),
            "work/deps/macos-UnifiedLogs/LICENSE".into(),
        ),
        // v1.1.0 Option A: zero-KDK pure open-source XNU (KDKROOT="", 0 Apple KDK bytes) + Beringia self-authored kexts
        (
            build.join("xnu/obj/DEVELOPMENT_X86_64/kernel.development"),
            "build/xnu/obj/DEVELOPMENT_X86_64/kernel.development".into(),
        ),
        (
            build.join("xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"),
            "build/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped".into(),
        ),
        (build.join("kexts"), "build/kexts".into()),
    ];
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

/// From `readelf -d`'s output: the first RUNPATH or RPATH directory that is not under `$ORIGIN`. A path of the
/// building machine (/home/<builder>/...) is not on a user's, and leaks the builder's name besides.
pub fn foreign_runpath(dynamic: &str) -> Option<String> {
    dynamic
        .lines()
        .filter(|l| l.contains("(RUNPATH)") || l.contains("(RPATH)"))
        .filter_map(|l| Some(l.split_once('[')?.1.split_once(']')?.0.to_string()))
        .flat_map(|p| p.split(':').map(str::to_string).collect::<Vec<_>>())
        .find(|d| !d.is_empty() && !d.starts_with("$ORIGIN"))
}

/// SHA256SUMS's line for a file (sha256sum's text form).
pub fn sums_line(digest: &str, name: &str) -> String {
    format!("{digest}  {name}\n")
}

/// Every file under `dir`, relative to it, sorted.
pub fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(dir) {
                out.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

/// Whether a file is a Mach-O (thin or universal): what an XNU kernel is, as opposed to a text file of the same name
/// (a Linux tree's include/config/kernel.release).
pub fn is_macho(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok()
        && matches!(
            magic,
            [0xcf, 0xfa, 0xed, 0xfe] | [0xce, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe]
        )
}

/// The scan: every forbidden file under `dir`, with why. A file named as an XNU kernel is one only if it is a Mach-O.
pub fn scan(dir: &Path) -> Vec<String> {
    files_under(dir)
        .into_iter()
        .filter_map(|rel| {
            let why = forbidden(&rel)?;
            if why == "an XNU kernel" && !is_macho(&dir.join(&rel)) {
                return None;
            }
            Some(format!("{rel}: {why}"))
        })
        .collect()
}

struct Args {
    version: String,
    kernel: String,
    out: Option<PathBuf>,
    fresh: bool,
    allow_unverified: bool,
}

/// The packages layer's name: what it is made of, so that a change of either makes a new one.
pub fn layer_key(base: &str, packages: &[&str]) -> String {
    let mut h: u64 = 0xcbf29ce484222325; // FNV-1a
    for b in base.bytes().chain(packages.join(" ").bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut version, mut kernel, mut out, mut fresh, mut allow_unverified) = (None, None, None, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--version" => version = Some(val()?),
            "--kernel" => kernel = Some(val()?),
            "--out" => out = Some(PathBuf::from(val()?)),
            "--fresh" => fresh = true,
            "--allow-unverified" => allow_unverified = true,
            _ => return Err(format!("unknown argument {a}")),
        }
    }
    let version = version.ok_or("--version is required")?;
    check_version(&version, env!("CARGO_PKG_VERSION"))?;
    if version.is_empty()
        || !version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return Err(format!("--version {version:?}: letters, digits, '.', '-' and '+' only"));
    }
    let kernel = match kernel {
        Some(k) => k,
        None => String::from_utf8_lossy(&cmd_out("uname", &["-r"])?).trim().to_string(),
    };
    Ok(Args {
        version,
        kernel,
        out,
        fresh,
        allow_unverified,
    })
}

fn cmd_out(prog: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "{prog} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ));
    }
    Ok(o.stdout)
}

fn sh(script: &str) -> Result<(), String> {
    let s = Command::new("bash")
        .arg("-euo")
        .arg("pipefail")
        .arg("-c")
        .arg(script)
        .status();
    match s {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{s}: {}", script.lines().next().unwrap_or(""))),
        Err(e) => Err(format!("bash: {e}")),
    }
}

fn q(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"))
}

/// A file's SHA-256, as hex.
pub fn sha256(path: &Path) -> Result<String, String> {
    let out = cmd_out("sha256sum", &[&path.to_string_lossy()])?;
    Ok(String::from_utf8_lossy(&out)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string())
}

/// The chroot's mounts, undone however the build ends.
struct Mounts(PathBuf);
impl Mounts {
    fn new(root: &Path) -> Result<Mounts, String> {
        let m = Mounts(root.to_path_buf());
        sh(&format!(
            "r={r}; mount -t proc proc $r/proc && mount --rbind /sys $r/sys && mount --make-rslave $r/sys && \
             mount --rbind /dev $r/dev && mount --make-rslave $r/dev",
            r = q(root)
        ))?;
        Ok(m)
    }
}
impl Drop for Mounts {
    fn drop(&mut self) {
        let r = q(&self.0);
        let _ = sh(&format!(
            "umount -R {r}/dev 2>/dev/null; umount -R {r}/sys 2>/dev/null; umount {r}/proc 2>/dev/null; true"
        ));
    }
}

fn chroot(root: &Path, script: &str) -> Result<(), String> {
    let s = Command::new("chroot")
        .arg(root)
        .args(["/bin/bash", "-euo", "pipefail", "-c", script])
        .env_clear()
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("HOME", "/root")
        .env("LANG", "C.UTF-8")
        .status()
        .map_err(|e| format!("chroot: {e}"))?;
    if !s.success() {
        return Err(format!("in the chroot ({s}): {}", script.lines().next().unwrap_or("")));
    }
    Ok(())
}

/// The package's checks inside its root file system: Beringia's CLI answers as the distribution's user.
fn smoke(rootfs: &Path) -> Result<(), String> {
    let _m = Mounts::new(rootfs)?;
    chroot(
        rootfs,
        "runuser -u beringia -- env HOME=/home/beringia beringia config show --json >/dev/null",
    )
}

/// `cargo xtask release --check PACKAGE`: a package as a user's beringia-ui.exe gets it.
fn check(pkg: &Path) -> Result<(), String> {
    if String::from_utf8_lossy(&cmd_out("id", &["-u"])?).trim() != "0" {
        return Err("run as root (a chroot)".into());
    }
    let name = pkg
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (version, kernel) = parse_package_name(&name).ok_or(format!(
        "{name}: not a runtime package's name ({})",
        package_name("VER", "KVER")
    ))?;
    let dir = std::env::temp_dir().join(format!("beringia-release-check-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let r = (|| {
        sh(&format!(
            "tar --numeric-owner --xattrs --acls --zstd -xpf {} -C {}",
            q(pkg),
            q(&dir)
        ))?;
        let bad = scan(&dir.join("opt"));
        if !bad.is_empty() {
            return Err(format!("the scan refused the package:\n  {}", bad.join("\n  ")));
        }
        let rel =
            fs::read_to_string(dir.join("opt/beringia/RELEASE")).map_err(|e| format!("opt/beringia/RELEASE: {e}"))?;
        for want in [format!("version={version}"), format!("kernel={kernel}")] {
            if !rel.lines().any(|l| l == want) {
                return Err(format!("opt/beringia/RELEASE has no {want}"));
            }
        }
        if !dir.join("opt/beringia/PACKAGES").is_file() {
            return Err("no opt/beringia/PACKAGES".into());
        }
        let py = python_files(&dir.join("opt/beringia"));
        if !py.is_empty() {
            return Err(format!("Python in the package:\n  {}", py.join("\n  ")));
        }
        // every program and library of the package finds its libraries on a user's machine
        let elfs = cmd_out(
            "find",
            &[
                &dir.join("opt/beringia/prebuilt").to_string_lossy(),
                "-type",
                "f",
                "-size",
                "+1k",
            ],
        )?;
        for f in String::from_utf8_lossy(&elfs).lines() {
            let mut magic = [0u8; 4];
            let is_elf = fs::File::open(f)
                .and_then(|mut h| std::io::Read::read_exact(&mut h, &mut magic))
                .is_ok()
                && magic == *b"\x7fELF";
            if !is_elf {
                continue;
            }
            let d = cmd_out("readelf", &["-d", f]).unwrap_or_default();
            if let Some(p) = foreign_runpath(&String::from_utf8_lossy(&d)) {
                return Err(format!(
                    "{f}: its libraries are looked for in {p}, a path of the building machine"
                ));
            }
        }
        if !dir
            .join("opt/beringia/kernel")
            .join(&kernel)
            .join("build/Module.symvers")
            .is_file()
        {
            return Err(format!("no opt/beringia/kernel/{kernel}/build/Module.symvers"));
        }
        smoke(&dir)
    })();
    let _ = sh(&format!("rm -rf --one-file-system {}", q(&dir)));
    r?;
    eprintln!("xtask release --check: {name} ok (version {version}, kernel {kernel})");
    Ok(())
}

/// `cargo xtask release …`
pub fn run(root: &Path, args: &[String]) -> i32 {
    let r = match args {
        [flag, pkg] if flag == "--check" => check(Path::new(pkg)),
        _ => release(root, args),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("xtask release: {e}");
            1
        }
    }
}

fn release(repo: &Path, args: &[String]) -> Result<(), String> {
    let a = parse(args)?;
    if !a.allow_unverified {
        let receipt_p = crate::e2e::receipt_path(repo);
        let receipt = crate::e2e::load_receipt(&receipt_p).map_err(|e| {
            format!(
                "missing Tier B E2E receipt at {} ({e}); run `cargo xtask e2e --tier full` first (or pass --allow-unverified for dev-only dry runs)",
                receipt_p.display()
            )
        })?;
        let (head, dirty) = crate::deploy::git_head_and_dirty(repo);
        if dirty {
            return Err(
                "working tree has uncommitted changes; commit before running `cargo xtask e2e --tier full` and `cargo xtask release`"
                    .into(),
            );
        }
        crate::e2e::verify_release_receipt(&receipt, &head)?;
        eprintln!(
            "xtask release: verified Tier B E2E receipt for HEAD {head} ({} suites PASS)",
            receipt.suites.len()
        );
    }
    if String::from_utf8_lossy(&cmd_out("id", &["-u"])?).trim() != "0" {
        return Err("run as root (a chroot): sudo -E env PATH=\"$PATH\" cargo xtask release …".into());
    }
    let env = Env::load(repo).map_err(|e| e.to_string())?;
    let work = env.path("BERINGIA_WORK").map_err(|e| e.to_string())?;
    let build = env.build().map_err(|e| e.to_string())?;
    let gpud = env.path("BERINGIA_GPUD_OUT").map_err(|e| e.to_string())?;
    let kdir = env.path("LINUX_KDIR").map_err(|e| e.to_string())?;
    let apfs = env.path("BERINGIA_APFS_KO").map_err(|e| e.to_string())?;
    let out = a.out.clone().unwrap_or_else(|| build.join("release"));
    let git = |args: &[&str]| -> Result<Vec<u8>, String> {
        let mut v = vec!["-c", "safe.directory=*", "-C"];
        let r = repo.to_string_lossy().into_owned();
        v.push(&r);
        v.extend_from_slice(args);
        cmd_out("git", &v)
    };

    // 1. what goes in is current: a clean tree, fresh artifacts, a kernel tree and apfs.ko for KVER
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"])?;
    if !dirty.is_empty() {
        return Err("the tree has uncommitted changes: a release is a commit".into());
    }
    let commit = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"])?)
        .trim()
        .to_string();
    // with the configuration's directories, as `cargo xtask artifacts check --gate display-acceptance`
    let paths = crate::artifact_paths(repo)?;
    let stale = beringia_artifacts::check(
        &beringia_artifacts::gate("display-acceptance")?,
        &paths,
        &beringia_artifacts::builtin(),
    )?;
    for (artifact, error) in &stale {
        eprintln!("STALE {artifact}: {error}");
        eprintln!("fix: {}", beringia_artifacts::fix(artifact));
    }
    if !stale.is_empty() {
        return Err(
            "the display gate's artifacts are stale (cargo xtask artifacts build --gate display-acceptance)".into(),
        );
    }
    let release_of = fs::read_to_string(kdir.join("include/config/kernel.release"))
        .map_err(|e| format!("{}: {e}", kdir.display()))?;
    if release_of.trim() != a.kernel {
        return Err(format!(
            "LINUX_KDIR {} is {} , not {}",
            kdir.display(),
            release_of.trim(),
            a.kernel
        ));
    }
    // the Rust `beringia` (image extract, dyld-cache), where `cargo xtask build --release` puts it: the build root's
    // target, $BERINGIA_BUILD/target/release (a build root outside the tree leaves only the target/beringia link here)
    let cli = build.join("target/release/beringia");
    let mut missing: Vec<String> = prebuilt(&work, &build, &gpud)
        .into_iter()
        .map(|(p, _)| p)
        .chain([
            apfs.clone(),
            cli.clone(),
            work.join("gpu/dzn/dzn_icd.json"),
            build.join("windows/beringia-ui.exe"),
            build.join("windows/beringia.exe"),
        ])
        .filter(|p| !p.exists())
        .map(|p| p.display().to_string())
        .collect();
    missing.sort();
    if !missing.is_empty() {
        return Err(format!("not built: {}", missing.join(", ")));
    }

    // 2. the base, fetched once and checked every time
    let base = work
        .join("release/base")
        .join(BASE_URL.rsplit('/').next().unwrap_or("base.tar.gz"));
    if !base.is_file() {
        fs::create_dir_all(base.parent().unwrap()).map_err(|e| e.to_string())?;
        sh(&format!(
            "aria2c -q -x4 -c -d {} -o {} '{BASE_URL}'",
            q(base.parent().unwrap()),
            q(Path::new(base.file_name().unwrap()))
        ))?;
    }
    let got = sha256(&base)?;
    if got != BASE_SHA256 {
        return Err(format!("{}: SHA-256 {got}, not {BASE_SHA256}", base.display()));
    }

    // 3. the root file system and its packages: a layer kept by what it is made of (the base and the package list),
    // so that a second build does not fetch them again; --fresh makes it anew (a release: today's updates)
    let rootfs = build.join("release/rootfs");
    if rootfs.exists() {
        sh(&format!(
            "findmnt -R -n -o TARGET {r} >/dev/null 2>&1 && umount -R {r}/dev {r}/sys {r}/proc 2>/dev/null; \
             rm -rf --one-file-system {r}",
            r = q(&rootfs)
        ))?;
    }
    fs::create_dir_all(&rootfs).map_err(|e| e.to_string())?;
    let layer = work.join("release").join(format!(
        "layer-{}.tar.zst",
        layer_key(BASE_SHA256, &[PACKAGES, MASKED].concat())
    ));
    if layer.is_file() && !a.fresh {
        eprintln!("xtask release: the packages layer {}", layer.display());
        sh(&format!(
            "zstd -q -d -c {} | tar -x -C {} --numeric-owner",
            q(&layer),
            q(&rootfs)
        ))?;
    } else {
        eprintln!("xtask release: the base {}", base.display());
        sh(&format!("tar -xzf {} -C {} --numeric-owner", q(&base), q(&rootfs)))?;
        let _ = fs::remove_file(rootfs.join("etc/resolv.conf"));
        fs::copy("/etc/resolv.conf", rootfs.join("etc/resolv.conf")).map_err(|e| format!("resolv.conf: {e}"))?;
        let key = cmd_out("curl", &["-fsSL", "--retry", "3", LLVM_KEY_URL])?;
        fs::write(rootfs.join("etc/apt/trusted.gpg.d/apt.llvm.org.asc"), key).map_err(|e| e.to_string())?;
        fs::write(
            rootfs.join("etc/apt/sources.list.d/llvm21.list"),
            format!("{LLVM_SOURCE}\n"),
        )
        .map_err(|e| e.to_string())?;
        {
            let _m = Mounts::new(&rootfs)?;
            eprintln!("xtask release: packages");
            chroot(
                &rootfs,
                &format!(
                    "mkdir -p /etc/systemd/system && for u in {}; do ln -sf /dev/null /etc/systemd/system/$u.service; done && \
                     apt-get update -q && apt-get -y -q dist-upgrade && apt-get install -y -q --no-install-recommends {} && \
                     apt-get clean && rm -rf /var/lib/apt/lists/*",
                    MASKED.join(" "),
                    PACKAGES.join(" ")
                ),
            )?;
            chroot(
                &rootfs,
                "id beringia >/dev/null 2>&1 || useradd -m -u 1000 -s /bin/bash -G sudo beringia; \
                 echo 'beringia ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/beringia; chmod 440 /etc/sudoers.d/beringia",
            )?;
        }
        fs::write(
            rootfs.join("etc/wsl.conf"),
            "[boot]\nsystemd=true\n\n[user]\ndefault=beringia\n",
        )
        .map_err(|e| e.to_string())?;
        let _ = fs::remove_file(rootfs.join("etc/resolv.conf"));
        sh(&format!(
            "tar --numeric-owner --xattrs --acls -C {} -cf - . | zstd -q -T0 -3 -f -o {}",
            q(&rootfs),
            q(&layer)
        ))?;
    }
    // 4. /opt/beringia: the commit, the prebuilt artifacts, the kernel's part
    let opt = rootfs.join("opt/beringia");
    fs::create_dir_all(&opt).map_err(|e| e.to_string())?;
    sh(&format!(
        "git -c safe.directory='*' -C {} archive --format=tar {commit} | tar -x -C {}",
        q(repo),
        q(&opt)
    ))?;
    for rel in python_files(&opt) {
        fs::remove_file(opt.join(&rel)).map_err(|e| format!("{rel}: {e}"))?;
    }
    let mut links = String::new();
    for (from, to) in prebuilt(&work, &build, &gpud) {
        let dst = opt.join("prebuilt").join(&to);
        fs::create_dir_all(dst.parent().unwrap()).map_err(|e| e.to_string())?;
        sh(&format!("cp -a {} {}", q(&from), q(&dst)))?;
        links.push_str(&to);
        links.push('\n');
    }
    // what `beringia setup` links into the user's BERINGIA_WORK and BERINGIA_BUILD (step runtime.link)
    fs::write(opt.join("prebuilt/LINKS"), links).map_err(|e| e.to_string())?;
    fs::create_dir_all(opt.join("target/release")).map_err(|e| e.to_string())?;
    sh(&format!(
        "cp -a {} {}",
        q(&cli),
        q(&opt.join("target/release/beringia"))
    ))?;
    let kout = opt.join("kernel").join(&a.kernel);
    fs::create_dir_all(kout.join("build")).map_err(|e| e.to_string())?;
    let headers: Vec<String> = files_under(&kdir).into_iter().filter(|r| kernel_header(r)).collect();
    let list = build.join("release/kernel-files.txt");
    fs::write(&list, headers.join("\n") + "\n").map_err(|e| e.to_string())?;
    sh(&format!(
        "cd {} && tar -cf - -T {} | tar -x -C {}",
        q(&kdir),
        q(&list),
        q(&kout.join("build"))
    ))?;
    fs::copy(&apfs, kout.join("apfs.ko")).map_err(|e| format!("apfs.ko: {e}"))?;
    let mut rel = fs::File::create(opt.join("RELEASE")).map_err(|e| e.to_string())?;
    write!(
        rel,
        "version={}\ncommit={commit}\nkernel={}\nbase={BASE_SHA256}\n",
        a.version, a.kernel
    )
    .map_err(|e| e.to_string())?;
    fs::write(opt.join("PACKAGES"), packages_file()).map_err(|e| format!("PACKAGES: {e}"))?;
    fs::write(opt.join("MASKED"), masked_file()).map_err(|e| format!("MASKED: {e}"))?;
    sh(&format!(
        "ln -sfn /opt/beringia/target/release/beringia {}/usr/local/bin/beringia && chown -R 1000:1000 {}",
        q(&rootfs),
        q(&opt)
    ))?;

    // 5. the scan, a smoke test, the package
    let bad = scan(&rootfs.join("opt"));
    if !bad.is_empty() {
        return Err(format!("the scan refused the package:\n  {}", bad.join("\n  ")));
    }
    smoke(&rootfs)?;
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let name = package_name(&a.version, &a.kernel);
    eprintln!("xtask release: {}", out.join(&name).display());
    sh(&format!(
        "tar --numeric-owner --xattrs --acls -C {} -cf - . | zstd -q -T0 -12 -f -o {}",
        q(&rootfs),
        q(&out.join(&name))
    ))?;
    // Windows GUI & CLI executables, as `cargo xtask windows` built them from the same commit
    let gui_name = gui_exe_name(&a.version);
    let cli_name = cli_exe_name(&a.version);
    fs::copy(build.join("windows/beringia-ui.exe"), out.join(&gui_name)).map_err(|e| format!("{gui_name}: {e}"))?;
    fs::copy(build.join("windows/beringia.exe"), out.join(&cli_name)).map_err(|e| format!("{cli_name}: {e}"))?;
    let mut sums = String::new();
    for f in [gui_name.as_str(), cli_name.as_str(), name.as_str()] {
        let p = out.join(f);
        if p.is_file() {
            sums.push_str(&sums_line(&sha256(&p)?, f));
        }
    }
    fs::write(out.join("SHA256SUMS"), &sums).map_err(|e| e.to_string())?;
    let mut s = String::new();
    fs::File::open(out.join("SHA256SUMS"))
        .and_then(|mut f| f.read_to_string(&mut s))
        .map_err(|e| e.to_string())?;
    eprint!("{s}");
    Ok(())
}
