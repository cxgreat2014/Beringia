// SPDX-License-Identifier: GPL-2.0-only
//! `beringia toolchain setup [STEP...]` (was scripts/toolchain/setup.sh with make-shims.py): the Darwin cross toolchain
//! for building x86_64 XNU on a Linux host. Steps: deps droidvm refs cctools shims appleclang makeconfig (default:
//! all, in that order).
//!
//! Built on macOS-DroidVM's Linux toolchain support (pinned in the rules: DROIDVM_GIT, DROIDVM_COMMIT), from its lock
//! files and without its Python (no step runs Python): what its setup-env.py, setup-linux.py and setup-appleclang.py
//! fetched, this module fetches from the same locks ([`EnvLock`], [`Sources`], [`AppleClang`]): the macOS SDK and the
//! iPhoneOS SDK checkout, the Linux tool sources (cctools-port, MIG) and the reference sources `beringia xnu fakeroot`
//! builds from, each git checkout at its pinned commit ([`pinned`]), and of AppleClang's CommandLineTools package only
//! the kext runtime (`libclang_rt.cc_kext*.a`, [`extract_kext_runtime`]; Darling, which DroidVM runs that compiler in,
//! is not used). Its darwin-tool.py, the Darwin tools' adapter, is `beringia` itself (`crate::darwin`): the shims step
//! links the tools to this program. Beringia adds cctools/MIG for the x86_64-apple-darwin target, the tools configured
//! for x86_64, and the make configuration XNU's build reads. The SDK and the package are downloaded with a pinned static
//! aria2c ([`aria2c_from`]; the pin is in the rules), itself fetched with curl.
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use beringia_core::{rules, Env};
use serde::{Deserialize, Serialize};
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
/// compile. curl: the pinned aria2c's archive, which then downloads the rest ([`download`]); no system aria2c is
/// used. No Python, CMake or Ninja: nothing of the toolchain runs them (AvailabilityVersions is
/// crates/cli/src/darwin/availability.rs).
pub const PACKAGES: &str = "git make clang-21 llvm-21 lld-21 autoconf automake libtool bison flex m4 \
gawk tcsh pax unifdef uuid-dev libbsd-dev libmd-dev libssl-dev xz-utils cpio curl";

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

/// The parts of DroidVM's configs/env.lock.json the toolchain reads.
#[derive(Debug, Deserialize)]
pub struct EnvLock {
    pub downloads: BTreeMap<String, Download>,
    pub git: BTreeMap<String, GitPin>,
}

/// A file to fetch: its URL and sha256, where it goes (relative to DroidVM's checkout) and, for an archive, where it
/// unpacks.
#[derive(Debug, Deserialize)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    pub to: String,
    pub extract: Option<String>,
}

/// A git checkout: its URL, commit and path (relative to DroidVM's checkout); `sparse`: only these directories
/// (fetched without blobs until checked out); `check`: files whose sha256 must match.
#[derive(Debug, Deserialize)]
pub struct GitPin {
    pub url: String,
    pub commit: String,
    pub path: String,
    #[serde(default)]
    pub sparse: Vec<String>,
    #[serde(default)]
    pub check: BTreeMap<String, String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(flatten)]
    pub rest: BTreeMap<String, serde_json::Value>,
}

/// DroidVM's compat/xnu-linux/linux/sources.json: the Linux tools' sources by name.
pub type Sources = BTreeMap<String, Source>;

#[derive(Debug, Deserialize)]
pub struct Source {
    pub url: String,
    pub commit: String,
    /// an SDK mirror's directory: such an entry is fetched only for an SDK mirror, which Beringia does not use
    pub sparse_path: Option<String>,
}

/// DroidVM's compat/xnu-linux/linux/appleclang-sources.json; of it only `apple`, the CommandLineTools package.
#[derive(Debug, Deserialize)]
pub struct AppleClang {
    pub apple: Package,
}

/// A flat package: its URL, file name, size and sha256, and where its PBZX payload lies in it.
#[derive(Debug, Deserialize)]
pub struct Package {
    pub url: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub payload_offset: u64,
    pub payload_length: u64,
}

/// A JSON file of DroidVM's checkout.
fn read_lock<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

impl EnvLock {
    fn git(&self, name: &str) -> Result<&GitPin, String> {
        self.git
            .get(name)
            .ok_or_else(|| format!("env.lock.json: no git.{name}"))
    }
}

impl GitPin {
    /// The checkout as [`pinned`] makes it. What setup-env.py also did for some entries (more commits fetched,
    /// submodules, patches applied, a descendant accepted) is refused: no entry Beringia fetches has it.
    pub fn pin(&self) -> Result<Pin, String> {
        for key in ["also", "submodules", "am", "apply", "ancestor"] {
            if self.rest.contains_key(key) {
                return Err(format!("{}: \"{key}\" is not supported", self.path));
            }
        }
        Ok(Pin {
            url: self.url.clone(),
            commit: self.commit.clone(),
            sparse: self.sparse.clone(),
            blobless: !self.sparse.is_empty(),
            clean: false,
            check: self.check.clone(),
        })
    }
}

/// A git checkout at a pinned commit.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub url: String,
    pub commit: String,
    /// `git sparse-checkout set` these first (on a new checkout)
    pub sparse: Vec<String>,
    /// fetched with `--filter=blob:none`
    pub blobless: bool,
    /// no tracked file changed
    pub clean: bool,
    /// these files' sha256
    pub check: BTreeMap<String, String>,
}

fn head(path: &Path) -> String {
    git(path)
        .args(["rev-parse", "-q", "--verify", "HEAD"])
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// `path` checked out at the pin's commit, and checked: a new checkout is made (init, the remote, the sparse
/// directories, a fetch of that commit alone, a detached checkout), one at another commit is moved to it; then HEAD
/// must be the commit, and the tree clean and the files' sha256 as the pin says. A directory that is not empty and
/// not a checkout is refused.
pub fn pinned(path: &Path, p: &Pin) -> Result<(), String> {
    if !path.join(".git").exists() {
        if fs::read_dir(path).is_ok_and(|mut d| d.next().is_some()) {
            return Err(format!(
                "{} exists but is not a git checkout; move it aside",
                path.display()
            ));
        }
        fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
        status(git(path).args(["init", "-q"]), "git init")?;
        status(git(path).args(["remote", "add", "origin", &p.url]), "git remote add")?;
        if !p.sparse.is_empty() {
            status(
                git(path).args(["sparse-checkout", "set"]).args(&p.sparse),
                "git sparse-checkout",
            )?;
        }
    }
    if head(path) != p.commit {
        let filter: &[&str] = if p.blobless { &["--filter=blob:none"] } else { &[] };
        status(
            git(path)
                .args(["fetch", "-q", "--depth", "1"])
                .args(filter)
                .args(["origin", &p.commit]),
            &format!("git fetch {} {}", p.url, p.commit),
        )?;
        status(
            git(path).args([
                "-c",
                "advice.detachedHead=false",
                "checkout",
                "-q",
                "--detach",
                &p.commit,
            ]),
            &format!("git checkout {}", p.commit),
        )?;
    }
    let at = head(path);
    if at != p.commit {
        return Err(format!("{}: at {at}, the lock wants {}", path.display(), p.commit));
    }
    if p.clean {
        let dirty = git(path)
            .args(["status", "--porcelain", "--untracked-files=no"])
            .output()
            .map_err(|e| e.to_string())?;
        if !dirty.status.success() || !dirty.stdout.is_empty() {
            return Err(format!("{}: changed files in a pinned checkout", path.display()));
        }
    }
    for (name, digest) in &p.check {
        if sha256_file(&path.join(name)).as_deref() != Ok(digest.as_str()) {
            return Err(format!("{}: sha256 differs from the lock", path.join(name).display()));
        }
    }
    Ok(())
}

/// A file's sha256, as hex.
fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect())
}

/// Whether `path` is the file the lock names: its size (when the lock has one) and sha256.
fn verified(path: &Path, sha256: &str, size: Option<u64>) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && size.is_none_or(|s| m.len() == s))
        && sha256_file(path).as_deref() == Ok(sha256)
}

/// `to`, the file the lock names: kept when it is that file already, else fetched by `get` into `to.download`,
/// checked, and renamed into place.
pub fn fetch(
    url: &str,
    to: &Path,
    sha256: &str,
    size: Option<u64>,
    get: &dyn Fn(&str, &Path) -> Result<(), String>,
) -> Result<(), String> {
    if verified(to, sha256, size) {
        return Ok(());
    }
    let dir = to.parent().ok_or("no directory")?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut name = to.file_name().ok_or("no file name")?.to_os_string();
    name.push(".download");
    let partial = dir.join(name);
    get(url, &partial)?;
    if !verified(&partial, sha256, size) {
        return Err(format!("{url}: size or sha256 differs from the lock"));
    }
    fs::rename(&partial, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// DroidVM at its commit, then what its `setup-env.py sdks` and `setup-linux.py fetch` fetched: the macOS SDK
/// (downloads.macosx-sdk, unpacked unless it is), the iPhoneOS SDK checkout (git.ios-sdks) and the Linux tools'
/// sources (sources.json without the SDK mirror) under toolchains/linux-sources, each at its pinned commit with no
/// tracked file changed.
fn droidvm(c: &Ctx, url: &str, commit: &str) -> Result<(), String> {
    log(&format!("macOS-DroidVM at {commit}"));
    if !c.dv.join(".git").is_dir() {
        if let Some(p) = c.dv.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        status(Command::new("git").args(["clone", "-q", url]).arg(&c.dv), "git clone")?;
    }
    status(git(&c.dv).args(["checkout", "-q", commit]), "git checkout")?;
    let lock: EnvLock = read_lock(&c.dv.join("configs/env.lock.json"))?;
    let sdk = lock
        .downloads
        .get("macosx-sdk")
        .ok_or("env.lock.json: no downloads.macosx-sdk")?;
    println!("macOS SDK: {}", sdk.url);
    macos_sdk(&c.dv, sdk, &|url, to| download(&c.tc, url, to))?;
    let ios = lock.git("ios-sdks")?;
    println!("iPhoneOS SDK: {} at {}", ios.url, ios.commit);
    pinned(&c.dv.join(&ios.path), &ios.pin()?)?;
    let sources: Sources = read_lock(&c.dv.join("compat/xnu-linux/linux/sources.json"))?;
    for (name, p) in linux_sources(&sources) {
        println!("{name}: {} at {}", p.url, p.commit);
        pinned(&c.dv.join("toolchains/linux-sources").join(name), &p)?;
    }
    if !c.sdk.is_dir() {
        return Err(format!("no SDK at {}", c.sdk.display()));
    }
    Ok(())
}

/// The Linux tools' sources to fetch: every entry but an SDK mirror's (`sparse_path`), fetched without blobs, checked
/// clean.
pub fn linux_sources(sources: &Sources) -> Vec<(&str, Pin)> {
    sources
        .iter()
        .filter(|(_, s)| s.sparse_path.is_none())
        .map(|(name, s)| {
            let pin = Pin {
                url: s.url.clone(),
                commit: s.commit.clone(),
                sparse: vec![],
                blobless: true,
                clean: true,
                check: BTreeMap::new(),
            };
            (name.as_str(), pin)
        })
        .collect()
}

/// The SDK an archive download unpacks to: its file name less `.tar.xz` (or `.tar.gz`, `.tar`).
pub fn unpacked_name(to: &str) -> &str {
    let name = to.rsplit('/').next().unwrap_or(to);
    [".tar.xz", ".tar.gz", ".tar"]
        .iter()
        .find_map(|x| name.strip_suffix(x))
        .unwrap_or(name)
}

/// The macOS SDK: the archive fetched and checked, and unpacked into its directory unless the SDK's SDKSettings.json
/// is there already.
pub fn macos_sdk(dv: &Path, d: &Download, get: &dyn Fn(&str, &Path) -> Result<(), String>) -> Result<(), String> {
    let archive = dv.join(&d.to);
    fetch(&d.url, &archive, &d.sha256, None, get)?;
    let into = dv.join(d.extract.as_deref().ok_or("macosx-sdk: no \"extract\"")?);
    if into.join(unpacked_name(&d.to)).join("SDKSettings.json").exists() {
        return Ok(());
    }
    fs::create_dir_all(&into).map_err(|e| format!("{}: {e}", into.display()))?;
    status(
        Command::new("tar").arg("-C").arg(&into).arg("-xf").arg(&archive),
        &format!("unpacking {}", archive.display()),
    )
}

/// libdispatch, libplatform and AvailabilityVersions at the commits DroidVM's lock (configs/env.lock.json) pins,
/// where `beringia xnu fakeroot` looks for them. DroidVM's own "setup-env.py x12377" would fetch them too, but it also
/// builds DroidVM's arm64 kernel environment, which Beringia does not use.
fn refs(c: &Ctx) -> Result<(), String> {
    log("reference sources (libdispatch, libplatform, AvailabilityVersions) at DroidVM's pins");
    let lock: EnvLock = read_lock(&c.dv.join("configs/env.lock.json"))?;
    for name in REFS {
        let entry = lock.git(name)?;
        pinned(&c.dv.join(&entry.path), &entry.pin()?)?;
        println!(
            "{name} at {} ({})",
            &entry.commit[..12.min(entry.commit.len())],
            entry.tag.as_deref().unwrap_or_default()
        );
    }
    Ok(())
}

/// The reference sources of `beringia xnu fakeroot` (env.lock.json's git entries).
pub const REFS: [&str; 3] = ["refer-libdispatch", "refer-libplatform", "refer-AvailabilityVersions"];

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

/// The pinned aria2c ([`rules::ARIA2C_URL`]) under `dir`, its archive fetched with curl when it is not there already,
/// checked (size and sha256) and unpacked.
fn aria2c(dir: &Path) -> Result<PathBuf, String> {
    aria2c_from(
        dir,
        (rules::ARIA2C_URL, rules::ARIA2C_SIZE, rules::ARIA2C_SHA256),
        &curl,
    )
}

/// The aria2c of the archive `(url, size, sha256)` under `dir`: the archive kept when it is that file, else fetched
/// by `get` and checked; its `aria2c` (the archive's only program) unpacked anew, executable, beside it.
pub fn aria2c_from(
    dir: &Path,
    (url, size, sha256): (&str, u64, &str),
    get: &dyn Fn(&str, &Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let archive = dir.join(url.rsplit('/').next().ok_or("no file name")?);
    fetch(url, &archive, sha256, Some(size), get)?;
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", archive.display());
    let f = fs::File::open(&archive).map_err(|e| err(&e))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| err(&e))?;
    let mut entry = z.by_name("aria2c").map_err(|e| err(&e))?;
    let (bin, partial) = (dir.join("aria2c"), dir.join("aria2c.new"));
    let mut out = fs::File::create(&partial).map_err(|e| format!("{}: {e}", partial.display()))?;
    std::io::copy(&mut entry, &mut out).map_err(|e| err(&e))?;
    drop(out);
    fs::set_permissions(&partial, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    fs::rename(&partial, &bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    Ok(bin)
}

/// A file fetched with curl (the pinned aria2c's archive).
fn curl(url: &str, to: &Path) -> Result<(), String> {
    status(
        Command::new("curl")
            .args(["-fsSL", "--retry", "3", "-o"])
            .arg(to)
            .arg(url),
        &format!("downloading {url}"),
    )
}

/// A download to `to` with the pinned aria2c (TOOLCHAIN/aria2/aria2c).
fn download(tc: &Path, url: &str, to: &Path) -> Result<(), String> {
    let aria2c = aria2c(&tc.join("aria2"))?;
    let dir = to.parent().ok_or("no directory")?;
    let name = to.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
    let _ = fs::remove_file(to);
    status(
        Command::new(&aria2c)
            .args([
                "-q",
                "-x4",
                "--allow-overwrite=true",
                "--auto-file-renaming=false",
                "-d",
            ])
            .arg(dir)
            .args(["-o", &name, url]),
        &format!("downloading {url}"),
    )
}

/// The Darwin tools' configuration (`crate::darwin` reads it), keys in this order (darwin-tool.py's).
#[derive(Serialize)]
struct Config {
    sdk: String,
    sdk_version: serde_json::Value,
    clang: String,
    clangxx: String,
    ld: String,
    tools: Tools,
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

/// The Darwin tools configured for x86_64-apple-darwin (was make-shims.py with DroidVM's darwin-tool.py):
/// TOOLCHAIN/binx86/{xcrun,target-clang,target-clang++,target-iig,plutil,ditto} -> this program, which is the tool
/// its link names (`crate::darwin`), and the linux-toolchain.json beside them.
fn shims(c: &Ctx) -> Result<(), String> {
    log("Darwin tool shims (target-clang, xcrun, plutil, ...) for x86_64");
    let binpath = c.tc.join("binx86");
    fs::create_dir_all(&binpath).map_err(|e| e.to_string())?;
    let me = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
    link_tools(&binpath, &me)?;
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
    for name in ["git", "unifdef"] {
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
    fs::write(binpath.join(crate::darwin::CONFIG), json).map_err(|e| e.to_string())?;
    println!("shims ready: {}", binpath.display());
    Ok(())
}

/// DIR/NAME -> `program` for each Darwin tool, replacing what is there (darwin-tool.py's links of before).
pub fn link_tools(dir: &Path, program: &Path) -> Result<(), String> {
    for name in crate::darwin::TOOLS {
        let p = dir.join(name);
        if fs::symlink_metadata(&p).is_ok() {
            fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        std::os::unix::fs::symlink(program, &p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// AppleClang's kext runtime, from the CommandLineTools package DroidVM's appleclang-sources.json pins (its `apple`
/// entry): the package fetched and checked (size and sha256), then only `libclang_rt.cc_kext*.a` taken out of its
/// payload. Nothing is done when the runtime is there.
fn appleclang(c: &Ctx) -> Result<(), String> {
    log("AppleClang kext runtime (libclang_rt.cc_kext.a)");
    if let Some(rt) = kext_runtime(&c.dv) {
        println!("present: {}", rt.display());
        return Ok(());
    }
    let d = c.dv.join("toolchains/linux/appleclang");
    let lock: AppleClang = read_lock(&c.dv.join("compat/xnu-linux/linux/appleclang-sources.json"))?;
    let pkg = &lock.apple;
    let file = d.join(&pkg.file);
    println!("CommandLineTools package: {} ({} bytes)", pkg.url, pkg.size);
    fetch(&pkg.url, &file, &pkg.sha256, Some(pkg.size), &|url, to| {
        download(&c.tc, url, to)
    })?;
    let n = extract_kext_runtime(&file, pkg.payload_offset, pkg.payload_length, &d.join("apple-tools"))?;
    println!("{n} files taken out");
    kext_runtime(&c.dv)
        .map(|_| ())
        .ok_or_else(|| format!("{}: no libclang_rt.cc_kext.a in it", file.display()))
}

/// Whether a path of the package's payload is a kext runtime of its clang:
/// `[./]Library/Developer/CommandLineTools/usr/lib/clang/<version>/lib/darwin/libclang_rt.cc_kext*.a`.
pub fn is_kext_runtime(name: &str) -> bool {
    let name = name.strip_prefix("./").unwrap_or(name);
    let Some(rest) = name.strip_prefix("Library/Developer/CommandLineTools/usr/lib/clang/") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    matches!(parts[..], [version, "lib", "darwin", file]
        if !version.is_empty() && file.starts_with("libclang_rt.cc_kext") && file.ends_with(".a"))
}

/// The kext runtimes of a flat package's payload (a PBZX stream of a cpio archive, `length` bytes at `offset`) into
/// `out`, by their paths in it; a file is written beside its place and renamed into it. Returns how many.
pub fn extract_kext_runtime(pkg: &Path, offset: u64, length: u64, out: &Path) -> Result<usize, String> {
    use beringia_formats::{cpio, pbzx};
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", pkg.display());
    let mut f = fs::File::open(pkg).map_err(|e| err(&e))?;
    f.seek(SeekFrom::Start(offset)).map_err(|e| err(&e))?;
    let payload = pbzx::Reader::new(std::io::BufReader::new(f).take(length)).map_err(|e| err(&e))?;
    let mut archive = cpio::Reader::new(payload);
    let mut n = 0;
    while let Some(h) = archive.next_entry().map_err(|e| err(&e))? {
        if !is_kext_runtime(&h.name) || !(h.is_file() || h.is_symlink()) {
            continue;
        }
        let rel = h.name.strip_prefix("./").unwrap_or(&h.name);
        let to = out.join(rel);
        let dir = to.parent().expect("a path under out");
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut tmp = to.clone().into_os_string();
        tmp.push(".partial");
        let tmp = PathBuf::from(tmp);
        let _ = fs::remove_file(&tmp);
        if h.is_symlink() {
            let mut target = Vec::new();
            archive.data().read_to_end(&mut target).map_err(|e| err(&e))?;
            std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(&target), &tmp)
                .map_err(|e| format!("{}: {e}", tmp.display()))?;
        } else {
            let mut w = fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::io::copy(&mut archive.data(), &mut w).map_err(|e| err(&e))?;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(h.mode & 0o777))
                .map_err(|e| format!("{}: {e}", tmp.display()))?;
        }
        fs::rename(&tmp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        n += 1;
    }
    Ok(n)
}

/// The first libclang_rt.cc_kext.a of AppleClang's runtimes (by version directory name).
fn kext_runtime(dv: &Path) -> Option<PathBuf> {
    kext_runtime_in(&dv.join("toolchains/linux/appleclang/apple-tools"))
}

fn kext_runtime_in(tools: &Path) -> Option<PathBuf> {
    let base = tools.join("Library/Developer/CommandLineTools/usr/lib/clang");
    let mut v: Vec<PathBuf> = fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path().join("lib/darwin/libclang_rt.cc_kext.a"))
        .filter(|p| p.is_file())
        .collect();
    v.sort();
    v.into_iter().next()
}

/// XNU's make configuration: the host and target tool selection for its build on Linux. `prog` is this program: the
/// one `$(PYTHON)` rule XNU's kernel build runs, osfmk/mach's MIG server check (`$(PYTHON)
/// $(VM_SANITIZE_ADOPTION_CHECK) X_server.c ...`), is `prog xnu vm-sanitize-check X_server.c ...`; any other
/// `$(PYTHON)` rule would fail, there being no such subcommand, rather than run Python.
#[allow(clippy::too_many_arguments)]
pub fn makeconfig_text(
    tc: &Path,
    dv: &Path,
    sdk: &Path,
    llvm: &Path,
    rt: &Path,
    prog: &Path,
    memory: u64,
    cpus: u32,
) -> String {
    let (tc, dv, sdk, llvm, rt, prog) = (
        tc.display(),
        dv.display(),
        sdk.display(),
        llvm.display(),
        rt.display(),
        prog.display(),
    );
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
override PYTHON := {prog}
override VM_SANITIZE_ADOPTION_CHECK := xnu vm-sanitize-check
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
    let me = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
    fs::write(
        &c.mk,
        makeconfig_text(&c.tc, &c.dv, &c.sdk, &c.llvm, &rt, &me, memory, cpus),
    )
    .map_err(|e| format!("{}: {e}", c.mk.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("beringia-toolchain-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// git in a test's repository: no signing, no background maintenance (newer git detaches it after a commit)
    fn g(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args([
                "-c",
                "maintenance.auto=false",
                "-c",
                "gc.auto=0",
                "-c",
                "init.defaultBranch=main",
            ])
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    }

    /// A repository with two commits: a/x and b/y, then a/x changed. Returns (file:// URL, first, second).
    fn upstream(d: &Path) -> (String, String, String) {
        let up = d.join("up");
        fs::create_dir_all(up.join("a")).unwrap();
        fs::create_dir_all(up.join("b")).unwrap();
        g(&up, &["init", "-q"]);
        fs::write(up.join("a/x"), "one").unwrap();
        fs::write(up.join("b/y"), "why").unwrap();
        g(&up, &["add", "a", "b"]);
        g(&up, &["commit", "-q", "-m", "1"]);
        let first = g(&up, &["rev-parse", "HEAD"]);
        fs::write(up.join("a/x"), "two").unwrap();
        g(&up, &["commit", "-q", "-am", "2"]);
        let second = g(&up, &["rev-parse", "HEAD"]);
        // a fetch by commit (and a filtered one) from a local repository needs the server to allow them
        g(&up, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        g(&up, &["config", "uploadpack.allowFilter", "true"]);
        (format!("file://{}", up.display()), first, second)
    }

    fn pin(url: &str, commit: &str) -> Pin {
        Pin {
            url: url.into(),
            commit: commit.into(),
            sparse: vec![],
            blobless: false,
            clean: true,
            check: BTreeMap::new(),
        }
    }

    /// Lock files of the shape DroidVM 524d27b's have (configs/env.lock.json, compat/xnu-linux/linux/sources.json,
    /// appleclang-sources.json): every key its entries use, with made-up values. The names the toolchain looks up
    /// (macosx-sdk, ios-sdks, the reference sources, apple) are the real ones; the rest are made up.
    fn locks(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let env = serde_json::json!({
            "comment": "made up",
            "host": {"apt": ["make"], "python": {"version": "0.0", "pip": ["x"], "comment": "c"}, "llvm": {"version": "0", "bin": "/l"}, "rust": {"toolchain": "t", "components": ["c"]}},
            "downloads": {
                "macosx-sdk": {"url": "https://example.invalid/sdk/MacOSX1.2.sdk.tar.xz", "sha256": "11".repeat(32), "to": "tc/sdks/MacOSX1.2.sdk.tar.xz", "extract": "tc/sdks"},
                "a-file": {"url": "https://example.invalid/a.py", "sha256": "22".repeat(32), "to": "out/a.py"}
            },
            "git": {
                "ios-sdks": {"url": "https://example.invalid/sdks.git", "commit": "a1".repeat(20), "path": "tc/sdks/ios", "sparse": ["iPhoneOS9.9.sdk"], "check": {"iPhoneOS9.9.sdk/SDKSettings.json": "33".repeat(32)}},
                "refer-libdispatch": {"url": "https://example.invalid/d.git", "commit": "b1".repeat(20), "tag": "d-1", "path": "out/refer-libdispatch"},
                "refer-libplatform": {"url": "https://example.invalid/p.git", "commit": "b2".repeat(20), "tag": "p-1", "path": "out/refer-libplatform"},
                "refer-AvailabilityVersions": {"url": "https://example.invalid/v.git", "commit": "b3".repeat(20), "tag": "v-1", "path": "out/refer-AvailabilityVersions"},
                "with-comment": {"url": "u", "commit": "c1".repeat(20), "path": "p1", "comment": "c"},
                "with-sparse": {"url": "u", "commit": "c2".repeat(20), "path": "p2", "sparse": ["a", "b"], "comment": "c"},
                "with-patched": {"url": "u", "commit": "c3".repeat(20), "path": "p3", "patched": true, "comment": "c"},
                "with-ancestor": {"url": "u", "commit": "c4".repeat(20), "path": "p4", "ancestor": true, "comment": "c"},
                "with-also": {"url": "u", "commit": "c5".repeat(20), "path": "p5", "also": ["d1".repeat(20)], "comment": "c"},
                "with-submodules": {"url": "u", "commit": "c6".repeat(20), "path": "p6", "submodules": ["m"], "comment": "c"},
                "with-am": {"url": "u", "commit": "c7".repeat(20), "path": "p7", "am": "patches/x", "ancestor": true, "comment": "c"},
                "with-apply": {"url": "u", "commit": "c8".repeat(20), "path": "p8", "apply": "patches/y", "comment": "c"}
            },
            "toolchain": {"linux": "tc/linux", "sdk": "tc/sdks/ios/iPhoneOS9.9.sdk", "container": "c", "image": "c:1", "bin26": {"native_compile": true, "drop_args": ["-x"], "extra_args": ["-y"]}},
            "x12377": {"comment": "c", "patches": "p", "k27_tree": "e1".repeat(20), "series": ["s"]}
        });
        let sources = serde_json::json!({
            "tool-b": {"url": "https://example.invalid/b.git", "commit": "f2".repeat(20)},
            "tool-a": {"url": "https://example.invalid/a.git", "commit": "f1".repeat(20)},
            "a-sdk-mirror": {"url": "https://example.invalid/m.git", "commit": "f3".repeat(20), "sparse_path": "X.sdk", "provenance": "p"}
        });
        let apple = serde_json::json!({
            "apple": {"url": "https://example.invalid/pkg/Tools.pkg", "file": "Tools-1.pkg", "size": 123456789u64, "sha256": "44".repeat(32), "version": "1.0", "compiler_version": "clang 1", "catalog_toc_sha1": "55".repeat(20), "payload_offset": 4096u64, "payload_length": 123400000u64},
            "darling": {"url": "https://example.invalid/d.zip", "file": "d.zip", "size": 1u64, "sha256": "66".repeat(32), "commit": "f4".repeat(20), "package_version": "0"}
        });
        let paths = (
            dir.join("env.lock.json"),
            dir.join("sources.json"),
            dir.join("appleclang-sources.json"),
        );
        for (p, v) in [(&paths.0, &env), (&paths.1, &sources), (&paths.2, &apple)] {
            fs::write(p, serde_json::to_string_pretty(v).unwrap()).unwrap();
        }
        paths
    }

    /// The keys 524d27b's lock files use, by kind of entry; each is read by the toolchain or deliberately not.
    const READ: [(&str, &[&str]); 6] = [
        ("env.lock.json", &["downloads", "git"]),
        ("downloads.*", &["url", "sha256", "to", "extract"]),
        (
            "git.*",
            &[
                "url",
                "commit",
                "path",
                "sparse",
                "check",
                "tag",
                "also",
                "submodules",
                "am",
                "apply",
                "ancestor",
            ],
        ),
        ("sources.json *", &["url", "commit", "sparse_path"]),
        ("appleclang-sources.json", &["apple"]),
        (
            "apple",
            &["url", "file", "size", "sha256", "payload_offset", "payload_length"],
        ),
    ];
    const NOT_READ: [(&str, &[&str]); 6] = [
        ("env.lock.json", &["comment", "host", "toolchain", "x12377"]),
        ("downloads.*", &[]),
        ("git.*", &["comment", "patched"]),
        ("sources.json *", &["provenance"]),
        ("appleclang-sources.json", &["darling"]),
        ("apple", &["version", "compiler_version", "catalog_toc_sha1"]),
    ];

    #[test]
    fn the_synthetic_locks_use_every_key_524d27b_s_do_and_no_other() {
        let d = tmp("lockshape");
        let (env, sources, apple) = locks(&d);
        let json = |p: &Path| -> serde_json::Value { serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap() };
        let (env, sources, apple) = (json(&env), json(&sources), json(&apple));
        let keys = |vs: Vec<&serde_json::Value>| -> std::collections::BTreeSet<String> {
            vs.iter().flat_map(|v| v.as_object().unwrap().keys().cloned()).collect()
        };
        fn all(m: &serde_json::Value) -> Vec<&serde_json::Value> {
            m.as_object().unwrap().values().collect()
        }
        let seen = [
            keys(vec![&env]),
            keys(all(&env["downloads"])),
            keys(all(&env["git"])),
            keys(all(&sources)),
            keys(vec![&apple]),
            keys(vec![&apple["apple"]]),
        ];
        for ((kind, read), ((_, not_read), seen)) in READ.iter().zip(NOT_READ.iter().zip(seen)) {
            let want: std::collections::BTreeSet<String> =
                read.iter().chain(not_read.iter()).map(|k| k.to_string()).collect();
            assert_eq!(seen, want, "{kind}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn droidvm_s_locks_read_as_its_scripts_read_them() {
        let d = tmp("locks");
        let (env, sources, apple) = locks(&d);
        let lock: EnvLock = read_lock(&env).unwrap();
        let sdk = &lock.downloads["macosx-sdk"];
        assert_eq!(sdk.url, "https://example.invalid/sdk/MacOSX1.2.sdk.tar.xz");
        assert_eq!(sdk.sha256, "11".repeat(32));
        assert_eq!(
            (sdk.to.as_str(), sdk.extract.as_deref()),
            ("tc/sdks/MacOSX1.2.sdk.tar.xz", Some("tc/sdks"))
        );
        assert_eq!(unpacked_name(&sdk.to), "MacOSX1.2.sdk");
        assert_eq!(lock.downloads["a-file"].extract, None);
        let ios = lock.git("ios-sdks").unwrap().pin().unwrap();
        assert_eq!(ios.commit, "a1".repeat(20));
        assert_eq!(
            (ios.sparse.clone(), ios.blobless, ios.clean),
            (vec!["iPhoneOS9.9.sdk".to_string()], true, false)
        );
        assert_eq!(ios.check["iPhoneOS9.9.sdk/SDKSettings.json"], "33".repeat(32));
        assert_eq!(lock.git["ios-sdks"].path, "tc/sdks/ios");
        for name in REFS {
            let e = lock.git(name).unwrap();
            assert!(e.tag.is_some() && e.path.ends_with(name), "{name}");
            let p = e.pin().unwrap();
            assert!(p.sparse.is_empty() && !p.blobless && p.check.is_empty(), "{name}");
            assert_eq!(p.commit.len(), 40, "{name}");
        }
        assert!(lock.git("nope").is_err());
        // a comment or patched: checked out as pinned
        for name in ["with-comment", "with-patched"] {
            assert!(lock.git(name).unwrap().pin().is_ok(), "{name}");
        }
        assert_eq!(lock.git("with-sparse").unwrap().pin().unwrap().sparse, ["a", "b"]);
        // what setup-env.py would also do and Beringia does not: refused, not ignored
        for (name, key) in [
            ("with-ancestor", "\"ancestor\""),
            ("with-also", "\"also\""),
            ("with-submodules", "\"submodules\""),
            ("with-am", "\"am\""),
            ("with-apply", "\"apply\""),
        ] {
            assert!(lock.git(name).unwrap().pin().unwrap_err().contains(key), "{name}");
        }

        let sources: Sources = read_lock(&sources).unwrap();
        let fetched: Vec<(&str, Pin)> = linux_sources(&sources);
        assert_eq!(
            fetched
                .iter()
                .map(|(n, p)| (*n, p.url.as_str(), p.commit.clone()))
                .collect::<Vec<_>>(),
            [
                ("tool-a", "https://example.invalid/a.git", "f1".repeat(20)),
                ("tool-b", "https://example.invalid/b.git", "f2".repeat(20))
            ]
        );
        assert!(fetched
            .iter()
            .all(|(_, p)| p.blobless && p.clean && p.sparse.is_empty()));

        let apple: AppleClang = read_lock(&apple).unwrap();
        let a = &apple.apple;
        assert_eq!(a.url, "https://example.invalid/pkg/Tools.pkg");
        assert_eq!((a.file.as_str(), a.size), ("Tools-1.pkg", 123456789));
        assert_eq!((a.payload_offset, a.payload_length), (4096, 123400000));
        assert_eq!(a.sha256, "44".repeat(32));
        // a lock that is not JSON, or lacks what is read
        fs::write(d.join("bad.json"), "{").unwrap();
        assert!(read_lock::<EnvLock>(&d.join("bad.json")).is_err());
        fs::write(d.join("bad.json"), r#"{"downloads": {}}"#).unwrap();
        assert!(read_lock::<EnvLock>(&d.join("bad.json")).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_pinned_checkout_is_made_moved_and_checked() {
        let d = tmp("pinned");
        let (url, first, second) = upstream(&d);
        let co = d.join("co");
        pinned(&co, &pin(&url, &first)).unwrap();
        assert_eq!(head(&co), first);
        assert_eq!(fs::read_to_string(co.join("a/x")).unwrap(), "one");
        // shallow: only that commit is there
        assert_eq!(g(&co, &["rev-list", "--count", "HEAD"]), "1");
        // again: nothing to do; then to the other commit
        pinned(&co, &pin(&url, &first)).unwrap();
        pinned(&co, &pin(&url, &second)).unwrap();
        assert_eq!(fs::read_to_string(co.join("a/x")).unwrap(), "two");
        // a changed tracked file: refused (when clean is asked for), an untracked one is not
        fs::write(co.join("new"), "untracked").unwrap();
        pinned(&co, &pin(&url, &second)).unwrap();
        fs::write(co.join("a/x"), "changed").unwrap();
        assert!(pinned(&co, &pin(&url, &second)).unwrap_err().contains("changed files"));
        assert!(pinned(
            &co,
            &Pin {
                clean: false,
                ..pin(&url, &second)
            }
        )
        .is_ok());
        // a commit the remote does not have
        let missing = pin(&url, "0123456789012345678901234567890123456789");
        assert!(pinned(&d.join("co2"), &missing).is_err());
        // a directory with something in it that is no checkout
        fs::create_dir_all(d.join("busy")).unwrap();
        fs::write(d.join("busy/f"), "").unwrap();
        assert!(pinned(&d.join("busy"), &pin(&url, &first))
            .unwrap_err()
            .contains("not a git checkout"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_sparse_checkout_has_only_its_directories_and_its_files_are_checked() {
        let d = tmp("sparse");
        let (url, first, _) = upstream(&d);
        let mut p = pin(&url, &first);
        p.sparse = vec!["a".into()];
        p.blobless = true;
        p.check = BTreeMap::from([("a/x".to_string(), sha256_hex(b"one"))]);
        pinned(&d.join("co"), &p).unwrap();
        assert!(d.join("co/a/x").is_file());
        assert!(!d.join("co/b").exists());
        assert_eq!(
            g(&d.join("co"), &["config", "remote.origin.partialclonefilter"]),
            "blob:none"
        );
        p.check = BTreeMap::from([("a/x".to_string(), sha256_hex(b"other"))]);
        assert!(pinned(&d.join("co"), &p).unwrap_err().contains("sha256 differs"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_download_is_kept_when_it_is_the_locked_file_and_checked_before_it_is() {
        let d = tmp("fetch");
        let to = d.join("sub/file.bin");
        let body = b"the payload".to_vec();
        let digest = sha256_hex(&body);
        let gets = std::cell::Cell::new(0);
        let serve = |bytes: Vec<u8>| {
            let gets = &gets;
            move |_: &str, p: &Path| -> Result<(), String> {
                gets.set(gets.get() + 1);
                fs::write(p, &bytes).map_err(|e| e.to_string())
            }
        };
        fetch("u", &to, &digest, Some(body.len() as u64), &serve(body.clone())).unwrap();
        assert_eq!((fs::read(&to).unwrap(), gets.get()), (body.clone(), 1));
        assert!(!d.join("sub/file.bin.download").exists());
        // there and right: not fetched again
        fetch("u", &to, &digest, Some(body.len() as u64), &serve(body.clone())).unwrap();
        assert_eq!(gets.get(), 1);
        // there and wrong: fetched again; a wrong download is refused and not put in place
        fs::write(&to, "stale").unwrap();
        fetch("u", &to, &digest, None, &serve(body.clone())).unwrap();
        assert_eq!((fs::read(&to).unwrap(), gets.get()), (body.clone(), 2));
        fs::remove_file(&to).unwrap();
        assert!(fetch("u", &to, &digest, None, &serve(b"tampered".to_vec())).is_err());
        assert!(!to.exists());
        // the right digest at the wrong size
        assert!(fetch("u", &to, &digest, Some(3), &serve(body.clone())).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    /// A zip of these files, as the static aria2 builds' release assets are.
    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            let o = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o644);
            z.start_file(*name, o).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn the_pinned_aria2c_is_checked_before_it_is_unpacked() {
        let d = tmp("aria2c");
        let program = b"#!/bin/sh\necho aria2 version 0.0\n";
        let good = zip_of(&[("aria2c", program)]);
        let (size, digest) = (good.len() as u64, sha256_hex(&good));
        let url = "https://example.invalid/r/aria2-static.zip";
        let gets = std::cell::Cell::new(0);
        let serve = |bytes: Vec<u8>| {
            let gets = &gets;
            move |u: &str, p: &Path| -> Result<(), String> {
                assert_eq!(u, url);
                gets.set(gets.get() + 1);
                fs::write(p, &bytes).map_err(|e| e.to_string())
            }
        };
        // the wrong size, the wrong sha256: refused, nothing unpacked
        let other = zip_of(&[("aria2c", b"#!/bin/sh\necho tampered\n")]);
        let e = aria2c_from(&d, (url, size + 1, &digest), &serve(good.clone())).unwrap_err();
        assert!(e.contains("size or sha256"), "{e}");
        let e = aria2c_from(&d, (url, other.len() as u64, &digest), &serve(other)).unwrap_err();
        assert!(e.contains("size or sha256"), "{e}");
        assert!(!d.join("aria2c").exists() && !d.join("aria2-static.zip").exists());
        // the pinned one: kept beside its archive, executable
        let bin = aria2c_from(&d, (url, size, &digest), &serve(good.clone())).unwrap();
        assert_eq!(bin, d.join("aria2c"));
        assert_eq!(fs::read(&bin).unwrap(), program);
        assert_eq!(fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        // through sh: another test's fork may still hold the file open for writing (ETXTBSY on exec)
        let out = Command::new("sh").arg(&bin).output().unwrap();
        assert_eq!(out.stdout, b"aria2 version 0.0\n");
        // again: the archive is not fetched again, the program is unpacked anew
        fs::write(&bin, "changed").unwrap();
        aria2c_from(&d, (url, size, &digest), &serve(vec![])).unwrap();
        assert_eq!((fs::read(&bin).unwrap(), gets.get()), (program.to_vec(), 3));
        // an archive without the program
        let none = zip_of(&[("README", b"x")]);
        let e = aria2c_from(&d.join("n"), (url, none.len() as u64, &sha256_hex(&none)), &serve(none)).unwrap_err();
        assert!(e.contains("aria2-static.zip"), "{e}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_aria2c_pin_is_one_release_asset() {
        assert!(rules::ARIA2C_URL.starts_with("https://github.com/abcfy2/aria2-static-build/releases/download/"));
        assert!(rules::ARIA2C_URL.contains(&format!("/{}/", rules::ARIA2C_VERSION)));
        assert!(rules::ARIA2C_URL.ends_with("/aria2-x86_64-linux-musl_static.zip"));
        assert_eq!(rules::ARIA2C_SHA256.len(), 64);
        assert!(rules::ARIA2C_SHA256
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
        const { assert!(rules::ARIA2C_SIZE > 1_000_000) };
        // no system aria2c: the host packages do not bring one
        assert!(!PACKAGES.split_whitespace().any(|p| p == "aria2"));
        assert!(PACKAGES.split_whitespace().any(|p| p == "curl"));
        for gone in ["cmake", "ninja-build", "python3"] {
            assert!(!PACKAGES.split_whitespace().any(|p| p == gone), "{gone}");
        }
    }

    #[test]
    fn the_macos_sdk_is_unpacked_once() {
        let d = tmp("sdk");
        let src = d.join("src/MacOSX9.9.sdk");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SDKSettings.json"), r#"{"Version": "9.9"}"#).unwrap();
        let archive = d.join("made.tar.xz");
        status(
            Command::new("tar")
                .arg("-C")
                .arg(d.join("src"))
                .arg("-cJf")
                .arg(&archive)
                .arg("MacOSX9.9.sdk"),
            "tar",
        )
        .unwrap();
        let bytes = fs::read(&archive).unwrap();
        let dl = Download {
            url: "u".into(),
            sha256: sha256_hex(&bytes),
            to: "toolchains/sdks/MacOSX9.9.sdk.tar.xz".into(),
            extract: Some("toolchains/sdks".into()),
        };
        let dv = d.join("dv");
        let get = |_: &str, p: &Path| fs::write(p, &bytes).map_err(|e| e.to_string());
        macos_sdk(&dv, &dl, &get).unwrap();
        let settings = dv.join("toolchains/sdks/MacOSX9.9.sdk/SDKSettings.json");
        assert_eq!(fs::read_to_string(&settings).unwrap(), r#"{"Version": "9.9"}"#);
        // unpacked already: left as it is
        fs::write(&settings, "kept").unwrap();
        macos_sdk(&dv, &dl, &get).unwrap();
        assert_eq!(fs::read_to_string(&settings).unwrap(), "kept");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_the_kext_runtimes_come_out_of_the_package_s_payload() {
        for (name, want) in [
            (
                "./Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/darwin/libclang_rt.cc_kext.a",
                true,
            ),
            (
                "Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/darwin/libclang_rt.cc_kext_ios.a",
                true,
            ),
            (
                "./Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/darwin/libclang_rt.osx.a",
                false,
            ),
            (
                "./Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/darwin/libclang_rt.cc_kext.a.txt",
                false,
            ),
            (
                "./Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/libclang_rt.cc_kext.a",
                false,
            ),
            (
                "./Library/Developer/CommandLineTools/usr/lib/clang//lib/darwin/libclang_rt.cc_kext.a",
                false,
            ),
            ("./Library/Developer/CommandLineTools/usr/bin/clang", false),
            ("./usr/lib/clang/15.0.0/lib/darwin/libclang_rt.cc_kext.a", false),
        ] {
            assert_eq!(is_kext_runtime(name), want, "{name}");
        }
        let d = tmp("pbzx");
        let base = "./Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/darwin";
        let kext = beringia_testdata::noise(3000, 1);
        let ios = beringia_testdata::noise(2000, 2);
        let cpio = beringia_testdata::cpio_odc(&[
            ("./Library", 0o40755, b""),
            (
                "./Library/Developer/CommandLineTools/usr/bin/clang",
                0o100755,
                b"not taken",
            ),
            (&format!("{base}/libclang_rt.osx.a"), 0o100644, b"not taken"),
            (&format!("{base}/libclang_rt.cc_kext.a"), 0o100644, &kext),
            (&format!("{base}/libclang_rt.cc_kext_ios.a"), 0o100600, &ios),
            (
                &format!("{base}/libclang_rt.cc_kext_link.a"),
                0o120755,
                b"libclang_rt.cc_kext.a",
            ),
        ]);
        // the payload in chunks, xz and stored, inside a package: bytes before it and after it
        let (a, b) = cpio.split_at(cpio.len() / 3);
        let payload = beringia_testdata::pbzx(&[(a, true), (b, false)]);
        let pkg = d.join("CLTools.pkg");
        let head = b"xar!".repeat(100);
        fs::write(&pkg, [&head[..], &payload, b"the rest of the package"].concat()).unwrap();
        let out = d.join("apple-tools");
        let n = extract_kext_runtime(&pkg, head.len() as u64, payload.len() as u64, &out).unwrap();
        assert_eq!(n, 3);
        let dir = out.join("Library/Developer/CommandLineTools/usr/lib/clang/15.0.0/lib/darwin");
        assert_eq!(fs::read(dir.join("libclang_rt.cc_kext.a")).unwrap(), kext);
        assert_eq!(fs::read(dir.join("libclang_rt.cc_kext_ios.a")).unwrap(), ios);
        assert_eq!(
            fs::metadata(dir.join("libclang_rt.cc_kext_ios.a"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::read_link(dir.join("libclang_rt.cc_kext_link.a")).unwrap(),
            PathBuf::from("libclang_rt.cc_kext.a")
        );
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "libclang_rt.cc_kext.a",
                "libclang_rt.cc_kext_ios.a",
                "libclang_rt.cc_kext_link.a"
            ]
        );
        assert!(!out.join("Library/Developer/CommandLineTools/usr/bin").exists());
        assert_eq!(kext_runtime_in(&out), Some(dir.join("libclang_rt.cc_kext.a")));
        // the wrong offset is no pbzx stream; a payload cut short is an error
        assert!(extract_kext_runtime(&pkg, 1, payload.len() as u64, &d.join("x")).is_err());
        assert!(extract_kext_runtime(&pkg, head.len() as u64, payload.len() as u64 - 9, &d.join("y")).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_tools_are_links_to_this_program() {
        let d = tmp("links");
        fs::write(d.join("xcrun"), "an old file").unwrap();
        std::os::unix::fs::symlink("/old/darwin-tool.py", d.join("plutil")).unwrap();
        link_tools(&d, Path::new("/opt/beringia/target/release/beringia")).unwrap();
        for t in crate::darwin::TOOLS {
            assert_eq!(
                fs::read_link(d.join(t)).unwrap(),
                PathBuf::from("/opt/beringia/target/release/beringia")
            );
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_make_configuration_names_the_toolchain_s_tools() {
        let t = makeconfig_text(
            Path::new("/tc"),
            Path::new("/dv"),
            Path::new("/sdk"),
            Path::new("/llvm"),
            Path::new("/rt.a"),
            Path::new("/opt/beringia/bin/beringia"),
            17179869184,
            8,
        );
        assert!(t.starts_with("# Generated by beringia toolchain setup"));
        assert!(t.contains("override XCRUN := /tc/binx86/xcrun\n"));
        assert!(t.contains("override LD_KERNEL_LIBS := /rt.a\n"));
        assert!(t.contains("override MEMORY_SIZE := 17179869184\noverride SYSCTL_HW_PHYSICALCPU := 8\n"));
        assert!(t.contains("-I/tc/cctools-work/cctools/include -idirafter /tc/cctools-work/cctools/include/foreign"));
        assert!(t.ends_with(
            "override PYTHON := /opt/beringia/bin/beringia\noverride VM_SANITIZE_ADOPTION_CHECK := xnu vm-sanitize-check\n"
        ));
        assert_eq!(t.lines().count(), 44);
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
