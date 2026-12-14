// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask <task>`: the repository's build and developer tasks (docs/adr/0015-rust-first-layout.md).
//!
//! - `build [ARGS]...`: `cargo build --locked ARGS` with the build root's target directory,
//!   `$BERINGIA_BUILD/target` (all targets share it; cargo keeps each triple apart). The build root is the
//!   configuration's (beringia-core: the environment, local.env, the user's configuration), as every script's.
//! - `bindings [--check]`: what is generated across the C/Rust line (xtask::bindings).
//! - `gpud`: beringia-gpud, its loopback client's library and the C programs that test it, into BERINGIA_GPUD_OUT
//!   (xtask::gpud).
//! - `windows`: beringia-windows.exe, poke.exe and beringia-relay into $BERINGIA_BUILD/windows (xtask::windows).
//! - `test-windows`: crates/windows' tests, run on Windows through WSL's interop (xtask::windows).
//! - `release --version VER [--kernel KVER] [--out DIR]`: the runtime package and beringia.exe with SHA256SUMS, as root
//! - `release --check PACKAGE`: a runtime package checked as the release pipeline checks it, as root
//!   (xtask::release, docs/release.md).
use beringia_core::Env;
use std::env;
use std::path::PathBuf;
use std::process::{exit, Command};

const USAGE: &str = "usage: cargo xtask build [cargo build arguments] | cargo xtask bindings [--check] | \
cargo xtask gpud | cargo xtask windows | cargo xtask test-windows | cargo xtask release --version VER [--kernel KVER] \
[--out DIR] | cargo xtask release --check PACKAGE";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("build") => exit(build(&args[1..])),
        Some("bindings") if args.len() == 1 => exit(xtask::bindings::run(&root(), false)),
        Some("bindings") if args.len() == 2 && args[1] == "--check" => exit(xtask::bindings::run(&root(), true)),
        Some("gpud") if args.len() == 1 => exit(xtask::gpud::build(&root())),
        Some("windows") if args.len() == 1 => exit(xtask::windows::build(&root())),
        Some("test-windows") if args.len() == 1 => exit(xtask::windows::test(&root())),
        Some("release") => exit(xtask::release::run(&root(), &args[1..])),
        Some("-h" | "--help") => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            exit(2);
        }
    }
}

/// The repository's root: xtask's own directory's parent.
fn root() -> PathBuf {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.parent().map(PathBuf::from).unwrap_or(here)
}

fn build(rest: &[String]) -> i32 {
    let build = match Env::load(&root()).and_then(|e| e.build()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("xtask: {e}");
            return 2;
        }
    };
    let target = build.join("target");
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .arg("build")
        .arg("--locked")
        .args(rest)
        .env("CARGO_TARGET_DIR", &target)
        .current_dir(root())
        .status();
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("xtask: cargo: {e}");
            1
        }
    }
}
