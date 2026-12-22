// SPDX-License-Identifier: GPL-2.0-only
//! The configuration's rules: what a run's variables are, from the caller's environment, `local.env`, the user's
//! `config.toml` and a few facts of the machine. Moved from `scripts/lib/env.sh` (migration step 5), step for step and
//! in its order; `scripts/lib/env.sh` now asks `beringia env --shell` for the result. `tests/env_matches_envsh.rs`
//! holds the two together: the variables env.sh left for each recorded set of inputs are these.
//!
//! Three kinds of assignment, as env.sh wrote them: `set` (always), `fill` (`: "${X:=v}"`: when unset or empty) and
//! `fill_unset` (`${X=v}` and the configuration's `[ -n "${X+x}" ] || X=v`: only when unset).
use std::collections::{BTreeMap, BTreeSet};

use crate::config::Config;
use crate::localenv::{self, Kind, LocalEnvError};

/// Pinned upstreams (env.sh's `: "${X:=...}"` lines, in its order).
pub const PINS: &[(&str, &str)] = &[
    ("XNU_GIT", "https://github.com/apple-oss-distributions/xnu.git"),
    ("XNU_TAG", "xnu-12377.121.6"), // macOS 26.5.1, build 25F80 (its kernel: xnu-12377.121.6~2)
    ("XNU_COMMIT", "ac9718fb1af618d5ce8678d0dc6e8a58f252216f"),
    ("XNU_PROJECT_VERSION", "12377.121.6"),
    ("XNU_DARWIN_VERSION", "25.5.0"),
    ("MACOS_BUILD", "25F80"),
    ("DROIDVM_GIT", "https://github.com/Droid-VM/macOS-DroidVM"), // Linux-hosted Darwin toolchain (cctools, MIG, tool shims)
    ("DROIDVM_COMMIT", "524d27b"),
    ("LLVM_BIN", "/usr/lib/llvm-21/bin"),
    ("OPENCORE_GIT", "https://github.com/acidanthera/OpenCorePkg.git"), // OcAppleKernelLib, the kext linker (tools/kc)
    ("OPENCORE_COMMIT", "ebea824880706ac9faa8ee45604245de62be658b"),
    ("AUDK_GIT", "https://github.com/acidanthera/audk.git"), // the EDK2 headers OpenCorePkg builds against
    ("AUDK_COMMIT", "dfd5516702b4911f1fc1919a429d637b456df913"),
    ("APFSPROGS_GIT", "https://github.com/eafer/apfsprogs.git"), // mkapfs and apfsck, for the system image
    ("APFSPROGS_COMMIT", "3721463ba7f539e532907bc1d10ed5b9a97d0449"), // v0.2.1, + tools/disk/apfsprogs/*.patch
    ("UNIFIEDLOGS_GIT", "https://github.com/mandiant/macos-UnifiedLogs.git"), // unifiedlog_iterator, for beringia debug harvest
    ("UNIFIEDLOGS_COMMIT", "8d543d98acdee2ecb6aecdad7044b304f8378ec6"), // main of 2025 (docs/debugging.md); Apache-2.0
];

/// The aria2c `beringia toolchain setup` downloads the macOS SDK and the CommandLineTools package with: a static
/// x86_64 Linux build of aria2 (musl, OpenSSL), the release asset of abcfy2/aria2-static-build, checked by its size
/// and sha256 before it is unpacked. Not a variable, and never a system aria2c: one pinned tool. aria2 is
/// GPL-2.0-or-later with an OpenSSL exception (NOTICE.md).
pub const ARIA2C_VERSION: &str = "1.37.0";
pub const ARIA2C_URL: &str =
    "https://github.com/abcfy2/aria2-static-build/releases/download/1.37.0/aria2-x86_64-linux-musl_static.zip";
pub const ARIA2C_SIZE: u64 = 5_407_608;
pub const ARIA2C_SHA256: &str = "e0a09b12ef67f35f8a8e4fdddbec851d235b7c31da549d0578bff459032b499a";

/// The macOS build Beringia targets when nothing says otherwise.
pub fn macos_build() -> &'static str {
    PINS.iter()
        .find(|(n, _)| *n == "MACOS_BUILD")
        .map(|(_, v)| *v)
        .expect("pinned")
}

/// The variables env.sh exported (its `export` lines); the rest are the sourcing shell's own.
const EXPORTED: &[&str] = &[
    "BERINGIA_ROOT",
    "BERINGIA_WORK",
    "BERINGIA_BUILD",
    "BERINGIA_JOBS",
    "XNU_TAG",
    "XNU_COMMIT",
    "MACOS_BUILD",
    "BERINGIA_GOLDEN",
    "BERINGIA_GPUD_OUT",
    "BERINGIA_AUDIOD",
    "BERINGIA_FSD",
];

/// The two golden images' names under `$BERINGIA_ASSETS`.
pub const WARM_IMAGE: &str = "system.warm.img";
pub const OWN_IMAGE: &str = "system.own.img";

/// Whose account macOS has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    /// The user makes it in macOS's own Setup Assistant at the first start (system.own.img, beringia image prepare).
    Own,
    /// The ready-made account beringia of a warmed image (system.warm.img, beringia image warm).
    Ready,
}

impl Account {
    pub fn name(self) -> &'static str {
        match self {
            Account::Own => "own",
            Account::Ready => "ready",
        }
    }
    /// The mode's golden image, under `$BERINGIA_ASSETS`.
    pub fn image(self) -> &'static str {
        match self {
            Account::Own => OWN_IMAGE,
            Account::Ready => WARM_IMAGE,
        }
    }
}

/// The account mode: what is configured ("own", "ready") wins; with nothing said, `Ready` where a warmed image and
/// its provenance are, else `Own`.
pub fn account(configured: &str, warm_image: bool) -> Account {
    match configured {
        "own" => Account::Own,
        "ready" => Account::Ready,
        _ if warm_image => Account::Ready,
        _ => Account::Own,
    }
}

/// Maximum concurrent instances the host kernel module can manage (docs/adr/0019-dynamic-multi-instance.md).
pub const MAX_INSTANCES: u32 = 64;
/// Alias kept for callers that refer to the instance count limit.
pub const INSTANCES: u32 = MAX_INSTANCES;

/// What the rules read besides the variables: the machine, and the files beside the repository.
pub struct Inputs<'a> {
    /// The caller's variables.
    pub vars: BTreeMap<String, String>,
    /// Which of them the caller exported (the others were the sourcing shell's own).
    pub exported: BTreeSet<String>,
    /// The repository's root, when the caller did not say (`BERINGIA_ROOT`).
    pub root: String,
    /// The text of local.env (or `BERINGIA_LOCAL_ENV`'s file), if there is one.
    pub local_env: Option<String>,
    /// The caller's home ([`crate::env::caller_home`]).
    pub home: String,
    /// The text of the configuration file, if there is one ([`crate::config::path`]).
    pub config: Option<String>,
    /// Linux's CPUs (`nproc --all`) and those this process may run on (`nproc`).
    pub nproc_all: u32,
    pub nproc: u32,
    /// The running kernel's release (`uname -r`).
    pub kernel_release: String,
    /// The kernel's command line (`/proc/cmdline`).
    pub cmdline: String,
    /// Whether /mnt/wsl is mounted (the tmpfs every distribution of the WSL VM shares).
    pub wsl_shared_tmpfs: bool,
    /// Whether a path is a directory (the runtime package's kernel tree, `$BERINGIA_ROOT/kernel/<release>/build`).
    pub is_dir: &'a dyn Fn(&str) -> bool,
    /// Whether a path is a file (a warmed golden image's provenance, `$BERINGIA_ASSETS/system.warm.img.provenance`).
    pub is_file: &'a dyn Fn(&str) -> bool,
}

/// Why the rules gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesError {
    LocalEnv(LocalEnvError),
    /// A setting env.sh died on (its message, without "error: ").
    Invalid(String),
}

/// The result: every variable, which are exported, and which the rules assigned.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    pub vars: BTreeMap<String, String>,
    pub exported: BTreeSet<String>,
    pub assigned: BTreeSet<String>,
}

impl Resolved {
    fn get(&self, n: &str) -> &str {
        self.vars.get(n).map(String::as_str).unwrap_or("")
    }
    fn set(&mut self, n: &str, v: impl Into<String>) {
        self.vars.insert(n.to_string(), v.into());
        self.assigned.insert(n.to_string());
    }
    fn fill(&mut self, n: &str, v: impl Into<String>) {
        if self.get(n).is_empty() {
            self.set(n, v);
        }
    }
    fn fill_unset(&mut self, n: &str, v: impl Into<String>) {
        if !self.vars.contains_key(n) {
            self.set(n, v);
        }
    }
    /// Exports a variable; one that was not exported before is in the answer too (the shell's `export NAME`).
    fn export(&mut self, n: &str) {
        if self.exported.insert(n.to_string()) && self.vars.contains_key(n) {
            self.assigned.insert(n.to_string());
        }
    }
}

/// A number as the shell's arithmetic reads it: 0x... hexadecimal, 0... octal, else decimal.
fn shell_number(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else if s.len() > 1 && s.starts_with('0') {
        u64::from_str_radix(&s[1..], 8).ok()
    } else {
        s.parse().ok()
    }
}

/// The ranges a kernel command line reserves with `memmap=SIZE$BASE` (also a comma-separated list in one parameter,
/// as arch/x86/kernel/e820.c parse_memmap_opt reads it; memmap's other kinds reserve nothing), as BERINGIA_CARVE's
/// `BASE:SIZE,...`.
pub fn cmdline_carve(cmdline: &str) -> String {
    let mut out = Vec::new();
    for t in cmdline.split_whitespace() {
        let Some(list) = t.strip_prefix("memmap=") else {
            continue;
        };
        for one in list.split(',') {
            let Some((size, base)) = one.split_once('$') else {
                continue;
            };
            let (n, shift) = match size.as_bytes().last() {
                Some(b'G' | b'g') => (&size[..size.len() - 1], 30),
                Some(b'M' | b'm') => (&size[..size.len() - 1], 20),
                Some(b'K' | b'k') => (&size[..size.len() - 1], 10),
                _ => (size, 0),
            };
            let base_ok = base
                .strip_prefix("0x")
                .map_or(!base.is_empty() && base.bytes().all(|b| b.is_ascii_digit()), |h| {
                    !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())
                });
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) || !base_ok {
                continue;
            }
            let (Some(n), Some(base)) = (shell_number(n), shell_number(base)) else {
                continue;
            };
            out.push(format!("{base:#x}:{:#x}", n << shift));
        }
    }
    out.join(",")
}

/// Instance `n`'s share of a reservation (`BASE:SIZE,...`): the first range below 4 GiB gives each instance in turn
/// 256 MiB from its start (its kernel's range, which must start low enough for XNU's bootstrap page tables to reach
/// the kernel: NKPT 500 x 2 MiB), then each a half of the rest; every other range is halved. No two ranges of one
/// share are neighbours (XNU would merge them, and bh_phys cannot follow a buffer across carve-outs). None when the
/// reservation has no range below 4 GiB big enough.
pub fn share(carve: &str, n: u64) -> Option<String> {
    let k: u64 = 256 << 20;
    let mut low = false;
    let mut out = Vec::new();
    for r in carve.split(',').filter(|r| !r.is_empty()) {
        let (b, s) = r.split_once(':').unwrap_or((r, ""));
        let base = shell_number(b).unwrap_or(0);
        let size = shell_number(s).unwrap_or(0);
        if !low && base + size <= 4 << 30 {
            low = true;
            // instance 1's kernel (staged in at most 64 MiB) and its boot data must end below 1000 MiB
            if !(size >= 4 * k && base + k + (64 << 20) <= 1000 << 20) {
                return None;
            }
            let half = ((size - 2 * k) / 2) & !0x1fffff;
            out.push(format!("{:#x}:{:#x}", base + n * k, k));
            out.push(format!("{:#x}:{:#x}", base + 2 * k + n * half, half));
        } else {
            let half = (size / 2) & !0x1fffff;
            out.push(format!("{:#x}:{:#x}", base + n * half, half));
        }
    }
    low.then(|| out.join(","))
}

/// Parse a size string as `ram=` takes it (4G, 4096M, 4294967296, 512K) into bytes.
pub fn parse_size_bytes(size: &str) -> Option<u64> {
    let size = size.trim();
    if size.is_empty() {
        return None;
    }
    let (n, unit) = match size.as_bytes().last() {
        Some(b'k' | b'K' | b'm' | b'M' | b'g' | b'G') => (&size[..size.len() - 1], size.as_bytes().last().copied()),
        _ => (size, None),
    };
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = shell_number(n)?;
    match unit {
        Some(b'k' | b'K') => n.checked_shl(10),
        Some(b'm' | b'M') => n.checked_shl(20),
        Some(b'g' | b'G') => n.checked_shl(30),
        _ => Some(n),
    }
}

/// Half of a size as `ram=` takes it (4G, 4096M, 4294967296), in MiB ("2048M"); none below 512 MiB.
pub fn half(size: &str) -> Option<String> {
    let bytes = parse_size_bytes(size)?;
    let mib = bytes >> 20;
    (mib / 2 >= 512).then(|| format!("{}M", mib / 2))
}

/// Instance `n`'s Linux CPUs, (first, count): explicit `BERINGIA_LINUX_CPU_N` / `BERINGIA_NCPUS_N` win; otherwise
/// `first` is `"auto"` (the host module picks free CPUs from its pool) and `count` is half of `ncpus` (at least 1)
/// so two-instance setups split the machine evenly without extra flags.
pub fn instance_cpus(n: u64, ncpus: u64, first: Option<&str>, count: Option<&str>) -> (String, String) {
    let _ = n;
    let part = (ncpus / 2).max(1);
    (
        first.map_or_else(|| "auto".to_string(), str::to_string),
        count.map_or_else(|| part.to_string(), str::to_string),
    )
}

/// The rules (env.sh, top to bottom).
pub fn resolve(inp: &Inputs) -> Result<Resolved, RulesError> {
    let mut r = Resolved {
        vars: inp.vars.clone(),
        exported: inp.exported.clone(),
        assigned: BTreeSet::new(),
    };
    let root = if r.get("BERINGIA_ROOT").is_empty() {
        inp.root.clone()
    } else {
        r.get("BERINGIA_ROOT").to_string()
    };
    r.set("BERINGIA_ROOT", root);

    if let Some(src) = &inp.local_env {
        for e in localenv::parse(src).map_err(RulesError::LocalEnv)? {
            let v = localenv::expand(&e.value, &r.vars);
            match e.kind {
                Kind::Set => r.set(&e.name, v),
                Kind::Default => r.fill(&e.name, v),
            }
        }
    }

    // the user's configuration: fills what is still unset (a file it cannot read gives nothing, as before)
    if let Some(cfg) = inp
        .config
        .as_deref()
        .and_then(|src| Config::parse(src, inp.nproc_all).ok())
    {
        for (var, val) in cfg.env() {
            r.fill_unset(var, val);
        }
    }

    // the machine's hosted CPUs, for a caller, a local.env and a configuration that say nothing
    r.fill("BERINGIA_NCPUS", crate::config::default_cpus(inp.nproc_all).to_string());
    r.fill("BERINGIA_WORK", format!("{}/beringia-work", inp.home));
    r.fill("BERINGIA_JOBS", inp.nproc.to_string());
    for (n, v) in PINS {
        r.fill(n, *v);
    }

    // the layout under BERINGIA_WORK
    let w = r.get("BERINGIA_WORK").to_string();
    let m = r.get("MACOS_BUILD").to_string();
    r.fill("BERINGIA_DROIDVM", format!("{w}/deps/macOS-DroidVM"));
    let dvm = r.get("BERINGIA_DROIDVM").to_string();
    r.fill("BERINGIA_SDK", format!("{dvm}/toolchains/sdks/MacOSX26.1.sdk"));
    r.fill("BERINGIA_TOOLCHAIN", format!("{w}/toolchain/x86_64")); // cctools/MIG for x86_64-apple-darwin, tool shims
    r.fill("BERINGIA_KDK", format!("{w}/kdk/{m}")); // headers and libraries from Apple's KDK (not shipped here)
    let kdk = r.get("BERINGIA_KDK").to_string();
    r.fill("BERINGIA_KDK_EXTENSIONS", format!("{kdk}/System/Library/Extensions")); // its kexts
    r.fill("BERINGIA_OPENCORE", format!("{w}/deps/OpenCorePkg")); // tools/kc dependencies
    r.fill("BERINGIA_AUDK", format!("{w}/deps/audk"));
    r.fill("BERINGIA_APFSPROGS", format!("{w}/deps/apfsprogs")); // tools/disk/build-apfsprogs.sh
    r.fill("BERINGIA_UNIFIEDLOGS", format!("{w}/deps/macos-UnifiedLogs")); // tools/debug/build-unifiedlog.sh
    let ul = r.get("BERINGIA_UNIFIEDLOGS").to_string();
    r.fill("BERINGIA_UNIFIEDLOG", format!("{ul}/unifiedlog_iterator")); // beringia debug harvest's decoder (a release ships it)
    r.fill("BERINGIA_FAKEROOT", format!("{w}/fakeroot")); // the header-only SDK root XNU compiles against
    r.fill("BERINGIA_XNU_SRC", format!("{w}/src/xnu")); // pristine tag + patches/xnu/series applied
    r.fill("BERINGIA_BUILD", format!("{w}/build"));
    r.fill("BERINGIA_ASSETS", format!("{w}/assets/{m}")); // your own macOS 26 assets (never committed)
    let tc = r.get("BERINGIA_TOOLCHAIN").to_string();
    r.fill("BERINGIA_XNU_MK", format!("{tc}/xnu-linux-x86.mk"));
    r.fill("BERINGIA_IIG", format!("{dvm}/k27/iig")); // pre-generated iig outputs (Apple's iig is not public)
    let b = r.get("BERINGIA_BUILD").to_string();
    r.fill("BERINGIA_AUDIOD", format!("{b}/target/release/beringia-audiod")); // crates/audiod
    r.fill("BERINGIA_FSD", format!("{b}/target/release/beringia-fsd")); // crates/fsd
    r.fill("BERINGIA_GPUD_OUT", format!("{b}/gpud")); // beringia-gpud and its tests (cargo xtask gpud; per worktree)

    // The golden image, chosen here and nowhere else (docs/adr/0013-warm-golden.md); set and empty means none.
    let assets = r.get("BERINGIA_ASSETS").to_string();
    // Which one follows the account mode (docs/adr/0018-the-user-sets-macos-up.md): BERINGIA_ACCOUNT_MODE, which the
    // configuration's setup.account fills; said neither way, ready where a warmed image is (an install from before the
    // choice keeps its account), else own.
    let warmed =
        (inp.is_file)(&format!("{assets}/{WARM_IMAGE}")) && (inp.is_file)(&format!("{assets}/{WARM_IMAGE}.provenance"));
    let mode = account(r.get("BERINGIA_ACCOUNT_MODE"), warmed);
    r.set("BERINGIA_ACCOUNT_MODE", mode.name());
    r.export("BERINGIA_ACCOUNT_MODE");
    let golden = mode.image();
    r.fill_unset("BERINGIA_GOLDEN", format!("{assets}/{golden}"));

    // The Linux kernel tree the host modules build against, and linux-apfs-rw's module: the runtime package's for
    // the running kernel when it brings them (cargo xtask release: $BERINGIA_ROOT/kernel/<release>/), else a local
    // fallback built for the running WSL2 kernel ($BERINGIA_WORK/kernel/<release>/), else the distribution's tree and
    // `modprobe apfs`.
    let kernel = format!("{}/kernel/{}", r.get("BERINGIA_ROOT"), inp.kernel_release);
    let work_kernel = format!("{}/kernel/{}", r.get("BERINGIA_WORK"), inp.kernel_release);
    if (inp.is_dir)(&format!("{kernel}/build")) {
        r.fill("LINUX_KDIR", format!("{kernel}/build"));
        r.fill("BERINGIA_APFS_KO", format!("{kernel}/apfs.ko"));
    } else if (inp.is_dir)(&format!("{work_kernel}/build")) {
        r.fill("LINUX_KDIR", format!("{work_kernel}/build"));
        r.fill("BERINGIA_APFS_KO", format!("{work_kernel}/apfs.ko"));
    }
    r.fill("LINUX_KDIR", format!("/lib/modules/{}/build", inp.kernel_release));
    for n in EXPORTED {
        r.export(n);
    }

    // BERINGIA_CARVE unset: what the kernel's command line reserves (beringia-ui.exe writes it into .wslconfig)
    r.fill("BERINGIA_CARVE", cmdline_carve(&inp.cmdline));

    // ---- Instances (docs/adr/0019-dynamic-multi-instance.md)
    r.set("BERINGIA_INSTANCES", MAX_INSTANCES.to_string());
    let given = r.vars.get("BERINGIA_INSTANCE").cloned();
    let bi: u64 = match given.as_deref() {
        None | Some("") => 0,
        Some(v) => {
            if !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(RulesError::Invalid(format!(
                    "BERINGIA_INSTANCE={v}: want 0..{} (docs/adr/0019-dynamic-multi-instance.md)",
                    MAX_INSTANCES - 1
                )));
            }
            let n: u64 = v.parse().unwrap_or(u64::MAX);
            if n >= MAX_INSTANCES as u64 {
                return Err(RulesError::Invalid(format!(
                    "BERINGIA_INSTANCE={v}: want 0..{} (docs/adr/0019-dynamic-multi-instance.md)",
                    MAX_INSTANCES - 1
                )));
            }
            r.export("BERINGIA_INSTANCE");
            n
        }
    };
    r.set("bi", bi.to_string());
    let sfx = if bi == 0 { String::new() } else { bi.to_string() };
    r.set("BERINGIA_SFX", sfx.clone());
    r.set("BERINGIA_HOST_MOD", "beringia_host");
    r.set("BERINGIA_XNU_MOD", "beringia_xnu");
    r.set("BERINGIA_CTL_DEV", "/dev/beringia-ctl");
    r.set("BERINGIA_INST_SYSFS", format!("/sys/class/beringia/inst{bi}"));
    r.set("BERINGIA_FB_DEV", format!("/dev/beringia/{bi}/fb"));
    r.set(
        "BERINGIA_FB_GEOMETRY",
        format!("/sys/class/beringia/beringia{bi}-fb/geometry"),
    );
    r.set("BERINGIA_CHAN_DEV", format!("/dev/beringia/{bi}/chan")); // the console channel
    r.set("BERINGIA_GPU_DEV", format!("/dev/beringia/{bi}/gpu")); // remote Metal devices' rings, for beringia-gpud
    r.set("BERINGIA_FS_DEV", format!("/dev/beringia/{bi}/fs")); // BeringiaFS's server end
    r.set("BERINGIA_INPUT_DEV", format!("/dev/beringia/{bi}/input")); // keyboard and pointer, written by beringia-gpud
    r.set("BERINGIA_AUDIO_DEV", format!("/dev/beringia/{bi}/audio")); // the sound macOS plays (crates/audiod)
    r.set("BERINGIA_NETDEV", format!("beringia{bi}"));
    r.set("BERINGIA_LOG_PREFIX", format!("beringia{bi}:")); // beringia_host's per-instance lines in the kernel log
    r.set("BERINGIA_STATE", format!("/run/beringia/{bi}")); // this instance's locks and network state
                                                            // what belongs to the machine, not to one instance, in the tmpfs every distribution of the VM shares
    r.set(
        "BERINGIA_MACHINE_STATE",
        if inp.wsl_shared_tmpfs {
            "/mnt/wsl/beringia"
        } else {
            "/run/beringia"
        },
    );
    let win = r.get("BERINGIA_WIN_DIR").to_string();
    let on_win = |s: &str| {
        if win.is_empty() {
            String::new()
        } else {
            format!("{win}/{s}")
        }
    };
    r.set("BERINGIA_WIN_RUN", on_win(&format!("run{sfx}"))); // its watchdog marker (armed) and run/last
    r.set("BERINGIA_WIN_LOCK", on_win(&format!("run{sfx}.lock")));
    // run output: BERINGIA_RUNS_DIR, else the old WIN_DIR/runs, else BERINGIA_WORK/runs
    let runs = match (r.get("BERINGIA_RUNS_DIR"), win.as_str()) {
        (d, _) if !d.is_empty() => d.to_string(),
        (_, w) if !w.is_empty() => format!("{w}/runs"),
        _ => format!("{}/runs", r.get("BERINGIA_WORK")),
    };
    r.set("BERINGIA_RUNS_DIR", runs);
    r.export("BERINGIA_RUNS_DIR");

    // what this run uses: the host module holds the whole BERINGIA_CARVE/BERINGIA_RAM pool and allocates per instance
    let carve = r.get("BERINGIA_CARVE").to_string();
    let ram = r.get("BERINGIA_RAM").to_string();
    let first = r.get("BERINGIA_LINUX_CPU").to_string();
    r.set("BERINGIA_RUN_CARVE", carve.clone());
    r.set("BERINGIA_RUN_RAM", ram.clone());
    r.set(
        "BERINGIA_RUN_LINUX_CPU",
        if first.is_empty() { "auto".to_string() } else { first },
    );
    let ncpus = r.get("BERINGIA_NCPUS").to_string();
    r.set("BERINGIA_RUN_NCPUS", ncpus.clone());
    if !given.unwrap_or_default().is_empty() {
        let own = |r: &Resolved, n: &str| Some(r.get(&format!("{n}_{bi}")).to_string()).filter(|v| !v.is_empty());
        if let Some(c) = own(&r, "BERINGIA_CARVE") {
            r.set("BERINGIA_RUN_CARVE", c);
        }
        let run_ram = own(&r, "BERINGIA_RAM")
            .or_else(|| Some(r.get("BERINGIA_INST_RAM").to_string()).filter(|v| !v.is_empty()))
            .or_else(|| (!ram.is_empty()).then(|| half(&ram).unwrap_or_default()))
            .unwrap_or_default();
        r.set("BERINGIA_RUN_RAM", run_ram);
        let (f, c) = instance_cpus(
            bi,
            ncpus.trim().parse().unwrap_or(0),
            own(&r, "BERINGIA_LINUX_CPU").as_deref(),
            own(&r, "BERINGIA_NCPUS").as_deref(),
        );
        r.set("BERINGIA_RUN_LINUX_CPU", f);
        r.set("BERINGIA_RUN_NCPUS", c);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_install_sets_itself_up() {
        assert_eq!(account("", false), Account::Own);
        assert_eq!(Account::Own.image(), "system.own.img");
    }

    #[test]
    fn an_install_with_a_warm_image_stays_ready() {
        assert_eq!(account("", true), Account::Ready);
        assert_eq!(Account::Ready.image(), "system.warm.img");
    }

    #[test]
    fn the_configured_mode_wins() {
        assert_eq!(account("own", true), Account::Own);
        assert_eq!(account("ready", false), Account::Ready);
        assert_eq!((Account::Own.name(), Account::Ready.name()), ("own", "ready"));
    }

    #[test]
    fn the_carve_of_the_command_line() {
        assert_eq!(
            cmdline_carve("memmap=3G$0x20000000 memmap=5G$0x200000000"),
            "0x20000000:0xc0000000,0x200000000:0x140000000"
        );
        assert_eq!(
            cmdline_carve("memmap=1G$0x100000,4096M$0x40000000 memmap=2G!0x0 memmap=512K$1048576 memmap=x$0x1"),
            "0x100000:0x40000000,0x40000000:0x100000000,0x100000:0x80000"
        );
        assert_eq!(cmdline_carve("console=hvc0 nopti"), "");
        // moved from tests/tools/test_env_carve.py (the shell function it tested is this)
        assert_eq!(
            cmdline_carve("initrd=\\initrd.img panic=-1 memmap=3G$0x20000000 memmap=5G$0x200000000 nopti ibt=off"),
            "0x20000000:0xc0000000,0x200000000:0x140000000"
        );
        assert_eq!(
            cmdline_carve(
                "memmap=1G$0x20000000,512M$0x100000000 memmap=64K#0x1000 memmap=2G!0x300000000 memmap=4096$4096"
            ),
            "0x20000000:0x40000000,0x100000000:0x20000000,0x1000:0x1000"
        );
    }

    #[test]
    fn the_shares_of_two_instances() {
        let carve = "0x20000000:0xc0000000,0x200000000:0x140000000";
        assert_eq!(
            share(carve, 0).unwrap(),
            "0x20000000:0x10000000,0x40000000:0x50000000,0x200000000:0xa0000000"
        );
        assert_eq!(
            share(carve, 1).unwrap(),
            "0x30000000:0x10000000,0x90000000:0x50000000,0x2a0000000:0xa0000000"
        );
        assert_eq!(share("0x10000000:0x30000000", 1), None, "too small below 4 GiB");
        assert_eq!(share("0x200000000:0x140000000", 0), None, "nothing below 4 GiB");
        assert_eq!(half("8G").unwrap(), "4096M");
        assert_eq!(half("2048M").unwrap(), "1024M");
        assert_eq!(half("4294967296").unwrap(), "2048M");
        assert_eq!(half("600M"), None);
        assert_eq!(instance_cpus(1, 8, None, None), ("auto".into(), "4".into()));
        assert_eq!(instance_cpus(0, 1, None, None), ("auto".into(), "1".into()));
        assert_eq!(instance_cpus(1, 8, Some("9"), Some("3")), ("9".into(), "3".into()));
        assert_eq!(parse_size_bytes("4G"), Some(4 << 30));
        assert_eq!(parse_size_bytes("2048M"), Some(2048 << 20));
        assert_eq!(parse_size_bytes("512K"), Some(512 << 10));
        assert_eq!(parse_size_bytes("4294967296"), Some(4 << 30));
        assert_eq!(parse_size_bytes(""), None);
    }

    #[test]
    fn kernel_tree_prefers_repo_then_work_then_lib_modules() {
        let kver = "6.6.87.2-microsoft-standard-WSL2";
        let mk = |present: &'static str| {
            let inp = Inputs {
                vars: BTreeMap::new(),
                exported: BTreeSet::new(),
                root: "/opt/beringia".into(),
                local_env: None,
                home: "/home/u".into(),
                config: None,
                nproc_all: 8,
                nproc: 8,
                kernel_release: kver.into(),
                cmdline: String::new(),
                wsl_shared_tmpfs: false,
                is_dir: &move |p| p == present,
                is_file: &|_| false,
            };
            resolve(&inp).unwrap()
        };
        let repo_dir = format!("/opt/beringia/kernel/{kver}/build");
        let work_dir = format!("/home/u/beringia-work/kernel/{kver}/build");
        let r1 = mk(Box::leak(repo_dir.clone().into_boxed_str()));
        assert_eq!(r1.get("LINUX_KDIR"), repo_dir);
        assert_eq!(
            r1.get("BERINGIA_APFS_KO"),
            format!("/opt/beringia/kernel/{kver}/apfs.ko")
        );

        let r2 = mk(Box::leak(work_dir.clone().into_boxed_str()));
        assert_eq!(r2.get("LINUX_KDIR"), work_dir);
        assert_eq!(
            r2.get("BERINGIA_APFS_KO"),
            format!("/home/u/beringia-work/kernel/{kver}/apfs.ko")
        );

        let r3 = mk("");
        assert_eq!(r3.get("LINUX_KDIR"), format!("/lib/modules/{kver}/build"));
        assert_eq!(r3.get("BERINGIA_APFS_KO"), "");
    }
}
