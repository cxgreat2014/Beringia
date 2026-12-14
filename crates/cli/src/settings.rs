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
}

/// The repository's root: BERINGIA_ROOT, else the tree this program was built in or shipped with (the first parent
/// of its own path that holds scripts/lib/env.sh), else the working directory.
pub fn repo_root() -> PathBuf {
    if let Some(r) = std::env::var_os("BERINGIA_ROOT").filter(|r| !r.is_empty()) {
        return PathBuf::from(r);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.ancestors()
                .find(|d| d.join("scripts/lib/env.sh").is_file())
                .map(Path::to_path_buf)
        })
        .unwrap_or_else(|| PathBuf::from("."))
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
    }
    Ok(ExitCode::SUCCESS)
}
