// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask macos`: the Rust programs that run in macOS, for x86_64-apple-darwin, into $BERINGIA_BUILD/macos:
//! beringia-displays-agent (crates/displays-agent). Linked by gpu/cpu-metal/scripts/darwin-cc (the host's clang, the
//! macOS SDK BERINGIA_SDK and LLVM's Mach-O linker), which ad-hoc signs every link.
use beringia_core::Env;
use std::path::Path;
use std::process::Command;

const DARWIN: &str = "x86_64-apple-darwin";

pub fn build(root: &Path) -> i32 {
    match try_build(root) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("xtask macos: {e}");
            1
        }
    }
}

fn try_build(root: &Path) -> Result<(), String> {
    let e = Env::load(root).map_err(|e| e.to_string())?;
    let get = |k: &str| {
        e.get(k)
            .map(str::to_string)
            .ok_or_else(|| format!("{k} is not set (scripts/lib/env.sh)"))
    };
    let build = Path::new(&get("BERINGIA_BUILD")?).to_path_buf();
    let sdk = get("BERINGIA_SDK")?;
    if !Path::new(&sdk).is_dir() {
        return Err(format!("no macOS SDK at {sdk} (BERINGIA_SDK)"));
    }
    let target = build.join("target");
    let out = build.join("macos");
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let cc = root.join("gpu/cpu-metal/scripts/darwin-cc");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let s = Command::new(cargo)
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            DARWIN,
            "-p",
            "beringia-displays-agent",
        ])
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER", &cc)
        .env("BERINGIA_SDK", &sdk)
        .env("SDKROOT", &sdk)
        .env("MACOSX_DEPLOYMENT_TARGET", "26.0")
        .current_dir(root)
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if !s.success() {
        return Err(format!("cargo build --target {DARWIN}: {s}"));
    }
    let name = "beringia-displays-agent";
    let from = target.join(DARWIN).join("release").join(name);
    let to = out.join(name);
    let _ = std::fs::remove_file(&to);
    std::fs::copy(&from, &to).map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))?;
    println!("{}", to.display());
    Ok(())
}
