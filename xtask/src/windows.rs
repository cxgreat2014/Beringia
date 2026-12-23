// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask windows`: the programs of the Windows side, into $BERINGIA_BUILD/windows: beringia-ui.exe (crates/app,
//! the control panel), beringia.exe (crates/cli: WSL's restart, the watchdog's task), beringiad.exe (crates/winhost:
//! the watchdog), beringia-windows.exe and poke.exe (crates/windows; x86_64-pc-windows-gnu, MinGW-w64's linker: apt
//! install gcc-mingw-w64-x86-64) and beringia-relay (crates/relay, x86_64-unknown-linux-musl, static: it runs in WSLg's
//! system distribution).
//!
//! `cargo xtask test-windows`: the tests of crates/windows, crates/winhost and crates/cli built for Windows, copied
//! with beringia-windows.exe, beringia.exe, beringiad.exe and poke.exe to $BERINGIA_WIN_DIR/test-windows (a Windows
//! disk: Windows programs run from there) and run there through WSL's interop, one test at a time (some open windows
//! on the desktop of the user logged in).
use beringia_core::Env;
use std::path::{Path, PathBuf};
use std::process::Command;

const WIN: &str = "x86_64-pc-windows-gnu";
const MUSL: &str = "x86_64-unknown-linux-musl";
const LINKER: &str = "target.x86_64-pc-windows-gnu.linker=\"x86_64-w64-mingw32-gcc\"";

fn env(root: &Path, k: &str) -> Result<PathBuf, String> {
    let e = Env::load(root).map_err(|e| e.to_string())?;
    e.get(k)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{k} is not set (scripts/lib/env.sh)"))
}

fn cargo(root: &Path, target: &Path, args: &[&str]) -> Result<String, String> {
    let c = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(c)
        .args(args)
        .env("CARGO_TARGET_DIR", target)
        .current_dir(root)
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo {}: {}", args.join(" "), out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(to);
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
}

pub fn build(root: &Path) -> i32 {
    match try_build(root) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("xtask windows: {e}");
            1
        }
    }
}

fn try_build(root: &Path) -> Result<(), String> {
    let build = env(root, "BERINGIA_BUILD")?;
    let target = build.join("target");
    let out = build.join("windows");
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    cargo(
        root,
        &target,
        &[
            "build",
            "--locked",
            "--release",
            "--target",
            WIN,
            "--config",
            LINKER,
            "-p",
            "beringia-app",
            "-p",
            "beringia",
            "-p",
            "beringia-winhost",
            "--bins",
        ],
    )?;
    cargo(
        root,
        &target,
        &[
            "build",
            "--locked",
            "--release",
            "--target",
            WIN,
            "--config",
            LINKER,
            "-p",
            "beringia-windows",
            "--example",
            "poke",
        ],
    )?;
    cargo(
        root,
        &target,
        &[
            "build",
            "--locked",
            "--release",
            "--target",
            MUSL,
            "-p",
            "beringia-relay",
        ],
    )?;
    let rel = |t: &str| target.join(t).join("release");
    // ADR 0020: no standalone beringia-windows.exe; remove any stale copy from prior builds.
    let _ = std::fs::remove_file(out.join("beringia-windows.exe"));
    copy(&rel(WIN).join("examples/poke.exe"), &out.join("poke.exe"))?;
    for exe in ["beringia-ui.exe", "beringia.exe", "beringiad.exe"] {
        copy(&rel(WIN).join(exe), &out.join(exe))?;
    }
    copy(&rel(MUSL).join("beringia-relay"), &out.join("beringia-relay"))?;
    println!(
        "==> {}: beringia-ui.exe, beringia.exe, beringiad.exe, poke.exe, beringia-relay",
        out.display()
    );
    Ok(())
}

/// The test executables cargo reports in its JSON messages: artifacts whose profile is a test's (the target's own
/// "test" field says only that the target has tests).
fn test_executables(json: &str) -> Vec<PathBuf> {
    let profile_test = |l: &str| {
        l.find("\"profile\":{")
            .and_then(|i| l[i..].find('}').map(|j| l[i..i + j].contains("\"test\":true")))
            .unwrap_or(false)
    };
    json.lines()
        .filter(|l| profile_test(l) && l.contains("\"executable\":\""))
        .filter_map(|l| {
            let at = l.find("\"executable\":\"")? + "\"executable\":\"".len();
            let end = l[at..].find('"')?;
            Some(PathBuf::from(&l[at..at + end]))
        })
        .collect()
}

pub fn test(root: &Path) -> i32 {
    match try_test(root) {
        Ok(0) => 0,
        Ok(n) => {
            eprintln!("xtask test-windows: {n} test program(s) failed");
            1
        }
        Err(e) => {
            eprintln!("xtask test-windows: {e}");
            2
        }
    }
}

fn try_test(root: &Path) -> Result<u32, String> {
    let build = env(root, "BERINGIA_BUILD")?;
    let win = env(root, "BERINGIA_WIN_DIR")?;
    let target = build.join("target");
    let json = cargo(
        root,
        &target,
        &[
            "test",
            "--locked",
            "--no-run",
            "--target",
            WIN,
            "--config",
            LINKER,
            "-p",
            "beringia-windows",
            "-p",
            "beringia-winhost",
            "-p",
            "beringia",
            "--message-format",
            "json",
        ],
    )?;
    cargo(
        root,
        &target,
        &[
            "build",
            "--locked",
            "--target",
            WIN,
            "--config",
            LINKER,
            "-p",
            "beringia-app",
            "-p",
            "beringia-winhost",
            "-p",
            "beringia",
            "--bins",
        ],
    )?;
    cargo(
        root,
        &target,
        &[
            "build",
            "--locked",
            "--target",
            WIN,
            "--config",
            LINKER,
            "-p",
            "beringia-windows",
            "--example",
            "poke",
        ],
    )?;
    let dir = win.join("test-windows");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    copy(&target.join(WIN).join("debug/examples/poke.exe"), &dir.join("poke.exe"))?;
    for exe in ["beringia-ui.exe", "beringia.exe", "beringiad.exe"] {
        copy(&target.join(WIN).join("debug").join(exe), &dir.join(exe))?;
    }
    let mut failed = 0;
    for exe in test_executables(&json) {
        let name = exe.file_name().unwrap().to_owned();
        let to = dir.join(&name);
        copy(&exe, &to)?;
        println!("==> {}", to.display());
        let ok = Command::new(&to)
            .arg("--test-threads=1")
            .current_dir(&dir)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            failed += 1;
        }
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cargo_json_names_the_test_executables() {
        let json = r#"{"reason":"compiler-artifact","profile":{"test":true},"executable":"/t/x86_64-pc-windows-gnu/debug/deps/section-0a1b.exe"}
{"reason":"compiler-artifact","target":{"test":true},"profile":{"test":false},"executable":"/t/debug/beringia-windows.exe"}
{"reason":"compiler-artifact","profile":{"test":true},"executable":null}"#;
        assert_eq!(
            super::test_executables(json),
            vec![std::path::PathBuf::from(
                "/t/x86_64-pc-windows-gnu/debug/deps/section-0a1b.exe"
            )]
        );
    }
}
