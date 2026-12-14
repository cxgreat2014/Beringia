// SPDX-License-Identifier: GPL-2.0-only
//! beringia-displays-agent [--ctl] (crates/displays-agent/Cargo.toml).
use std::process::ExitCode;

const USAGE: &str = "usage: beringia-displays-agent [--ctl]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => daemon(),
        [c] if c == "--ctl" => ctl(),
        [h] if h == "-h" || h == "--help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(unix)]
fn ctl() -> ExitCode {
    let path = std::path::Path::new(beringia_displays_agent::SOCKET);
    match beringia_displays_agent::ctl::run(path, std::io::stdin(), &mut std::io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("beringia-displays-agent --ctl: {}: {e}", path.display());
            ExitCode::from(1)
        }
    }
}

#[cfg(not(unix))]
fn ctl() -> ExitCode {
    eprintln!("beringia-displays-agent --ctl: unix only");
    ExitCode::from(2)
}

#[cfg(target_os = "macos")]
fn daemon() -> ExitCode {
    beringia_displays_agent::mac::run()
}

#[cfg(not(target_os = "macos"))]
fn daemon() -> ExitCode {
    eprintln!("beringia-displays-agent: the agent runs in macOS (--ctl works anywhere)");
    ExitCode::from(2)
}
