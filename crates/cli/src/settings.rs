// SPDX-License-Identifier: GPL-2.0-only
//! `beringia env` and `beringia config`: the configuration a run sees, and the user's file (docs/config.md).
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beringia_core::config::{self, Value};
use beringia_core::env::{config_path, linux_cpus};
use beringia_core::Env;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum ConfigCommand {
    /// Print the whole configuration
    Show {
        /// As JSON
        #[arg(long)]
        json: bool,
    },
    /// Print one key (a dotted name, e.g. display.width)
    Get {
        key: String,
        /// As JSON: {"key": ..., "value": ...}
        #[arg(long)]
        json: bool,
    },
    /// Set one key
    Set {
        key: String,
        value: String,
        /// Print {"key": ..., "value": ...}
        #[arg(long)]
        json: bool,
    },
    /// The variables a run takes from it, as shell lines that fill only unset variables
    #[command(hide = true)]
    Env,
    /// Memory and CPUs this machine allows, as JSON (the control panel's configuration page)
    Limits,
}

/// What this machine allows the configuration: the memory macOS can have without a change to .wslconfig
/// (BERINGIA_CARVE's ranges that the WSL kernel's command line reserves, `memmap=SIZE$BASE`) and Linux's CPUs (the
/// hosted CPUs are Linux CPUs 1.., docs/adr/0009). (carve_gib, linux_cpus)
pub fn limits(carve: &str, cmdline: &str, cpus: u64) -> (u64, u64) {
    let ranges = |spec: &str| -> Vec<(u64, u64)> {
        spec.replace(',', " ")
            .split_whitespace()
            .filter_map(|r| {
                let (b, n) = r.split_once(':')?;
                let num = |t: &str| match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                    Some(h) => u64::from_str_radix(h, 16).ok(),
                    None => t.parse().ok(),
                };
                Some((num(b)?, num(n)?))
            })
            .collect()
    };
    let reserved = ranges(&beringia_core::rules::cmdline_carve(cmdline));
    let gib: u64 = ranges(carve)
        .into_iter()
        .filter(|(b, n)| reserved.iter().any(|(rb, rn)| rb <= b && b + n <= rb + rn))
        .map(|(_, n)| n)
        .sum();
    (gib >> 30, cpus)
}

/// The repository's root: BERINGIA_ROOT, else the tree this program was built in or shipped with (the first parent
/// of its own path that holds scripts/lib/env.sh), else the tree the working directory is in (the same test), else the
/// working directory. Always absolute: commands run git and make in other directories with paths under it (xnu
/// prepare's patches). A build root outside the tree (`BERINGIA_BUILD`, as local.env sets it) leaves the program's
/// own path outside the tree too, which once fell back to ".".
pub fn repo_root() -> PathBuf {
    root_from(
        std::env::var_os("BERINGIA_ROOT"),
        std::env::current_exe().ok(),
        std::env::current_dir().ok(),
    )
}

fn root_from(var: Option<std::ffi::OsString>, exe: Option<PathBuf>, cwd: Option<PathBuf>) -> PathBuf {
    let cwd = cwd.unwrap_or_else(|| PathBuf::from("/"));
    let tree = |p: &Path| {
        p.ancestors()
            .find(|d| d.join("scripts/lib/env.sh").is_file())
            .map(Path::to_path_buf)
    };
    if let Some(r) = var.filter(|r| !r.is_empty()) {
        return cwd.join(r);
    }
    exe.as_deref().and_then(tree).or_else(|| tree(&cwd)).unwrap_or(cwd)
}

/// `beringia env --shell`: the variables as shell lines (scripts/lib/env.sh evaluates them); without `--shell`,
/// `NAME=value` lines. Errors as env.sh died with them: "error: ...", exit 1.
pub fn env(shell: bool) -> Result<ExitCode, (u8, String)> {
    let env = Env::load(&repo_root()).map_err(|e| (1, format!("error: {e}")))?;
    if shell {
        print!("{}", env.shell());
    } else {
        for n in env.assigned() {
            println!("{n}={}", env.get(n).unwrap_or(""));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `beringia config [--config FILE] ...`; a key or value it does not take exits 2.
pub fn config(file: Option<&Path>, command: ConfigCommand) -> Result<ExitCode, (u8, String)> {
    let path = file.map_or_else(config_path, Path::to_path_buf);
    let err = |e: config::ConfigError| (2, format!("beringia config: {e}"));
    let cpus = linux_cpus();
    let kv = |key: &str, v: &Value| {
        format!(
            "{{\"key\": {}, \"value\": {}}}",
            Value::Str(key.into()).json(),
            v.json()
        )
    };
    match command {
        ConfigCommand::Show { json } => {
            let c = config::load(&path, cpus).map_err(err)?;
            if json {
                println!("{}", c.to_json());
            } else {
                print!("{}", c.to_toml());
            }
        }
        ConfigCommand::Get { key, json } => {
            let c = config::load(&path, cpus).map_err(err)?;
            let v = c.get(&key).map_err(err)?;
            if json {
                println!("{}", kv(&key, v));
            } else {
                println!("{v}");
            }
        }
        ConfigCommand::Set { key, value, json } => {
            // the key and the value first: a refused one changes nothing, even with a file that does not read
            let mut c = config::Config::defaults(cpus);
            c.set_text(&key, &value).map_err(err)?;
            let mut c = config::load(&path, cpus).map_err(err)?;
            let v = c.set_text(&key, &value).map_err(err)?;
            config::save(&c, &path).map_err(err)?;
            if json {
                println!("{}", kv(&key, &v));
            }
        }
        ConfigCommand::Env => {
            let c = config::load(&path, cpus).map_err(err)?;
            print!("{}", c.env_shell());
        }
        ConfigCommand::Limits => {
            // the carve a run reads: the configuration's (local.env, this file), as `beringia env` gives it
            if let Some(f) = file {
                std::env::set_var("BERINGIA_CONFIG", f);
            }
            let carve = Env::load(&repo_root())
                .ok()
                .and_then(|e| e.get("BERINGIA_CARVE").map(str::to_string))
                .unwrap_or_else(|| std::env::var("BERINGIA_CARVE").unwrap_or_default());
            let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
            // SAFETY: sysconf has no side effects
            let online = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as u64;
            let (gib, n) = limits(&carve, &cmdline, online);
            println!("{{\"carve_gib\": {gib}, \"linux_cpus\": {n}}}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod root_tests {
    use super::root_from;
    use std::path::{Path, PathBuf};

    fn tree(at: &Path) {
        std::fs::create_dir_all(at.join("scripts/lib")).unwrap();
        std::fs::write(at.join("scripts/lib/env.sh"), "").unwrap();
    }

    #[test]
    fn the_root_is_absolute_wherever_the_program_is() {
        let t = std::env::temp_dir().join(format!("beringia-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let repo = t.join("repo");
        tree(&repo);
        let outside = t.join("work/build/target/release/beringia");
        let sub = repo.join("crates/cli");
        std::fs::create_dir_all(&sub).unwrap();
        // built inside the tree
        assert_eq!(
            root_from(None, Some(repo.join("target/release/beringia")), Some(t.clone())),
            repo
        );
        // built outside it (BERINGIA_BUILD elsewhere): the working directory's tree, from any of its directories
        assert_eq!(root_from(None, Some(outside.clone()), Some(repo.clone())), repo);
        assert_eq!(root_from(None, Some(outside.clone()), Some(sub.clone())), repo);
        // neither: the working directory, as it is (absolute), never "."
        assert_eq!(root_from(None, Some(outside), Some(t.clone())), t.clone());
        // BERINGIA_ROOT wins; a relative one is taken from the working directory
        assert_eq!(root_from(Some("repo".into()), None, Some(t.clone())), repo);
        assert_eq!(
            root_from(Some("/x/y".into()), None, Some(t.clone())),
            PathBuf::from("/x/y")
        );
        assert_eq!(root_from(Some("".into()), None, Some(repo.clone())), repo);
        std::fs::remove_dir_all(&t).unwrap();
    }
}

#[cfg(test)]
mod limits_tests {
    use super::limits;

    #[test]
    fn the_memory_macos_can_have_is_the_carve_the_kernel_reserves() {
        let cmdline = "console=hvc0 memmap=3G$0x20000000 memmap=5G$0x200000000 nopti";
        assert_eq!(
            limits("0x20000000:0xc0000000,0x200000000:0x140000000", cmdline, 16),
            (8, 16)
        );
        // a range the kernel does not reserve is not macOS's
        assert_eq!(
            limits("0x20000000:0xc0000000,0x400000000:0x140000000", cmdline, 16).0,
            3
        );
        assert_eq!(limits("", cmdline, 16).0, 0);
    }
}
