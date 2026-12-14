// SPDX-License-Identifier: GPL-2.0-only
//! The configuration every script sees: what `scripts/lib/env.sh` makes of the environment, `local.env` (or the file
//! `BERINGIA_LOCAL_ENV` names) and the user's configuration (`~/.config/beringia/config.toml`, read through
//! `tools/beringia/config.py`).
//!
//! env.sh is the one definition of those rules until the migration's step 5 moves it here
//! (docs/superpowers/plans/2026-12-13-rust-migration.md): [`Env::load`] runs it, with every assignment exported
//! (`set -a`), and keeps the environment it leaves. Two definitions side by side could drift; one cannot.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variables env.sh leaves, and the repository they were read for.
#[derive(Debug, Clone)]
pub struct Env {
    root: PathBuf,
    vars: BTreeMap<String, String>,
}

#[derive(Debug)]
pub enum EnvError {
    /// bash could not be started.
    Spawn(std::io::Error),
    /// env.sh failed (its message: an invalid setting, a missing file).
    Script(String),
    /// A variable the caller needs is unset or empty.
    Unset(&'static str),
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnvError::Spawn(e) => write!(f, "cannot run bash for scripts/lib/env.sh: {e}"),
            EnvError::Script(msg) => write!(f, "scripts/lib/env.sh: {msg}"),
            EnvError::Unset(name) => write!(f, "{name} is not set (local.env, docs/usage.md)"),
        }
    }
}

impl std::error::Error for EnvError {}

impl Env {
    /// The configuration for the repository at `root`, from this process's environment.
    pub fn load(root: &Path) -> Result<Env, EnvError> {
        Env::load_with(root, std::env::vars_os())
    }

    /// The configuration for the repository at `root`, from exactly the environment `vars` (nothing else of this
    /// process's is seen).
    pub fn load_with(root: &Path, vars: impl IntoIterator<Item = (OsString, OsString)>) -> Result<Env, EnvError> {
        let out = Command::new("bash")
            .arg("-c")
            .arg(r#"set -a && . "$BERINGIA_ROOT/scripts/lib/env.sh" >&2 && env -0"#)
            .env_clear()
            .envs(vars)
            .env("BERINGIA_ROOT", root)
            .output()
            .map_err(EnvError::Spawn)?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr);
            let msg = msg.trim().trim_start_matches("error: ");
            return Err(EnvError::Script(if msg.is_empty() {
                format!("exit {}", out.status)
            } else {
                msg.into()
            }));
        }
        let vars = out
            .stdout
            .split(|&b| b == 0)
            .filter_map(|kv| {
                let kv = String::from_utf8_lossy(kv);
                let (k, v) = kv.split_once('=')?;
                Some((k.to_string(), v.to_string()))
            })
            .collect();
        Ok(Env {
            root: root.to_path_buf(),
            vars,
        })
    }

    /// A variable's value, if it is set.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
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
}
