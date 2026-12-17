// SPDX-License-Identifier: GPL-2.0-only
//! The configuration every program and script sees: [`crate::rules`] applied to this process's environment,
//! `local.env` (or the file `BERINGIA_LOCAL_ENV` names; set and empty: none), the user's `config.toml` and the
//! machine. `scripts/lib/env.sh` gets the same through `beringia env --shell` ([`Env::shell`]).
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::localenv::LocalEnvError;
use crate::rules::{self, Inputs, RulesError};

/// The variables, and the repository they were read for.
#[derive(Debug, Clone)]
pub struct Env {
    root: PathBuf,
    resolved: rules::Resolved,
}

#[derive(Debug)]
pub enum EnvError {
    /// local.env has a line it cannot read.
    LocalEnv(LocalEnvError),
    /// A setting is invalid (the message env.sh died with).
    Script(String),
    /// A variable the caller needs is unset or empty.
    Unset(&'static str),
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvError::LocalEnv(e) => write!(f, "{e}"),
            EnvError::Script(msg) => f.write_str(msg),
            EnvError::Unset(name) => write!(f, "{name} is not set (local.env, docs/usage.md)"),
        }
    }
}

impl std::error::Error for EnvError {}

impl From<RulesError> for EnvError {
    fn from(e: RulesError) -> EnvError {
        match e {
            RulesError::LocalEnv(e) => EnvError::LocalEnv(e),
            RulesError::Invalid(m) => EnvError::Script(m),
        }
    }
}

/// The variable a shell that sources env.sh sets to the names it has exported (so that its own variables stay its
/// own after `eval "$(beringia env --shell)"`).
pub const SHELL_EXPORTED: &str = "BERINGIA_SHELL_EXPORTED";

/// The caller's home: the user's who ran sudo when this runs as root through it (sudo sets HOME to root's; the
/// configuration and BERINGIA_WORK are the user's), else HOME. `passwd_home` looks a user's home up.
pub fn caller_home(euid: u32, vars: &BTreeMap<String, String>, passwd_home: impl Fn(&str) -> Option<String>) -> String {
    let sudo_user = vars.get("SUDO_USER").map(String::as_str).unwrap_or("");
    if euid == 0 && !sudo_user.is_empty() && sudo_user != "root" {
        if let Some(h) = passwd_home(sudo_user).filter(|h| !h.is_empty()) {
            return h;
        }
    }
    vars.get("HOME").cloned().unwrap_or_default()
}

#[cfg(unix)]
mod machine {
    use std::ffi::{CStr, CString};

    pub fn euid() -> u32 {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() }
    }

    pub fn passwd_home(user: &str) -> Option<String> {
        let name = CString::new(user).ok()?;
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut buf = vec![0 as libc::c_char; 16384];
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is to memory owned here, sized as passed.
        let rc = unsafe { libc::getpwnam_r(name.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
        if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
            return None;
        }
        // SAFETY: getpwnam_r filled pw_dir with a NUL-terminated string in buf.
        Some(unsafe { CStr::from_ptr(pw.pw_dir) }.to_string_lossy().into_owned())
    }

    /// `nproc --all`: the configured CPUs.
    pub fn nproc_all() -> u32 {
        // SAFETY: sysconf has no preconditions.
        let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) };
        n.max(1) as u32
    }

    /// `nproc`: the CPUs this process may run on, or what OMP_NUM_THREADS and OMP_THREAD_LIMIT say (GNU nproc).
    pub fn nproc(vars: &std::collections::BTreeMap<String, String>) -> u32 {
        let omp = |n: &str| {
            vars.get(n)
                .and_then(|v| v.split(',').next())
                .and_then(|v| v.trim().parse::<u32>().ok())
                .filter(|&v| v > 0)
        };
        let mut n = omp("OMP_NUM_THREADS").unwrap_or_else(|| {
            // SAFETY: a zeroed cpu_set_t is valid; sched_getaffinity writes at most its size.
            let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
            if unsafe { libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) } == 0 {
                (unsafe { libc::CPU_COUNT(&set) }).max(1) as u32
            } else {
                nproc_all()
            }
        });
        if let Some(limit) = omp("OMP_THREAD_LIMIT") {
            n = n.min(limit);
        }
        n
    }

    /// `uname -r`.
    pub fn kernel_release() -> String {
        // SAFETY: a zeroed utsname is valid for uname to fill.
        let mut u: libc::utsname = unsafe { std::mem::zeroed() };
        if unsafe { libc::uname(&mut u) } != 0 {
            return String::new();
        }
        // SAFETY: uname NUL-terminates release.
        unsafe { CStr::from_ptr(u.release.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(not(unix))]
mod machine {
    pub fn euid() -> u32 {
        1
    }
    pub fn passwd_home(_: &str) -> Option<String> {
        None
    }
    pub fn nproc_all() -> u32 {
        std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
    }
    pub fn nproc(_: &std::collections::BTreeMap<String, String>) -> u32 {
        nproc_all()
    }
    pub fn kernel_release() -> String {
        String::new()
    }
}

impl Env {
    /// The configuration for the repository at `root`, from this process's environment.
    pub fn load(root: &Path) -> Result<Env, EnvError> {
        let vars: BTreeMap<String, String> = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        Env::load_with(root, vars)
    }

    /// The configuration for the repository at `root` from exactly the variables `vars` (none of this process's
    /// environment is seen), with this machine's facts and files.
    pub fn load_with(root: &Path, mut vars: BTreeMap<String, String>) -> Result<Env, EnvError> {
        vars.insert("BERINGIA_ROOT".into(), root.display().to_string());
        // a sourcing shell says which of its variables are exported; anything else came from an environment
        let exported: BTreeSet<String> = match vars.remove(SHELL_EXPORTED) {
            Some(list) => list
                .split_whitespace()
                .filter(|n| vars.contains_key(*n))
                .map(str::to_string)
                .collect(),
            None => vars.keys().cloned().collect(),
        };
        let home = caller_home(machine::euid(), &vars, machine::passwd_home);
        let local_path = match vars.get("BERINGIA_LOCAL_ENV") {
            Some(p) if p.is_empty() => None,
            Some(p) => Some(PathBuf::from(p)),
            None => Some(root.join("local.env")),
        };
        let local_env = local_path.and_then(|p| fs::read_to_string(p).ok());
        let config_path = crate::config::path(vars.get("BERINGIA_CONFIG").map(String::as_str), &home);
        let config = fs::read_to_string(config_path).ok();
        let nproc = machine::nproc(&vars);
        let is_dir = |p: &str| Path::new(p).is_dir();
        let is_file = |p: &str| Path::new(p).is_file();
        let inputs = Inputs {
            vars,
            exported,
            root: root.display().to_string(),
            local_env,
            home,
            config,
            nproc_all: machine::nproc_all(),
            nproc,
            kernel_release: machine::kernel_release(),
            cmdline: fs::read_to_string("/proc/cmdline").unwrap_or_default(),
            wsl_shared_tmpfs: fs::read_to_string("/proc/mounts").is_ok_and(|m| m.contains(" /mnt/wsl ")),
            is_dir: &is_dir,
            is_file: &is_file,
        };
        Env::resolve(&inputs)
    }

    /// The rules on given inputs (no file or machine is read).
    pub fn resolve(inputs: &Inputs) -> Result<Env, EnvError> {
        let resolved = rules::resolve(inputs)?;
        let root = PathBuf::from(resolved.vars.get("BERINGIA_ROOT").cloned().unwrap_or_default());
        Ok(Env { root, resolved })
    }

    /// A variable's value, if it is set.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.resolved.vars.get(name).map(String::as_str)
    }

    /// Whether a variable is exported (a child process gets it).
    pub fn exported(&self, name: &str) -> bool {
        self.resolved.exported.contains(name)
    }

    /// Every variable the rules assigned.
    pub fn assigned(&self) -> impl Iterator<Item = &str> {
        self.resolved.assigned.iter().map(String::as_str)
    }

    /// The repository's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A variable that names a directory: set and not empty.
    pub fn path(&self, name: &'static str) -> Result<PathBuf, EnvError> {
        self.get(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or(EnvError::Unset(name))
    }

    /// The build root (`BERINGIA_BUILD`): every artifact is built under it.
    pub fn build(&self) -> Result<PathBuf, EnvError> {
        self.path("BERINGIA_BUILD")
    }

    /// The variables the rules assigned as shell lines (`beringia env --shell`, which env.sh evaluates):
    /// `export NAME='value'` for the exported ones, `NAME='value'` for the rest.
    pub fn shell(&self) -> String {
        let mut out = String::new();
        for n in &self.resolved.assigned {
            let v = &self.resolved.vars[n];
            if self.resolved.exported.contains(n) {
                out.push_str("export ");
            }
            out.push_str(&format!("{n}='{}'\n", v.replace('\'', "'\\''")));
        }
        out
    }
}

/// Linux's CPUs (`nproc --all`), which the configuration's default for `cpus` is made from.
pub fn linux_cpus() -> u32 {
    machine::nproc_all()
}

/// Where this process's user keeps the configuration: `BERINGIA_CONFIG`, else the caller's home's (under sudo, the
/// user's who ran it).
pub fn config_path() -> PathBuf {
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    let home = caller_home(machine::euid(), &vars, machine::passwd_home);
    crate::config::path(vars.get("BERINGIA_CONFIG").map(String::as_str), &home)
}
