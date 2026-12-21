// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask check`: single local preflight command matching CI's non-hardware checks.
//!
//! Runs in order:
//! 1. `cargo fmt --check`
//! 2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
//! 3. `cargo test --workspace --locked`
//! 4. `cargo xtask bindings --check`
//! 5. `cargo xtask docs`
//! 6. `scripts/check-spdx.sh`
//! 7. `scripts/ci/shellcheck.sh` (skipped with a notice if `shellcheck` is not installed)
//! 8. No `.py` files tracked in git (ADR 0015)
use std::env;
use std::path::Path;
use std::process::Command;

fn run_cmd(root: &Path, label: &str, prog: &str, args: &[&str]) -> bool {
    eprintln!("==> {label}");
    match Command::new(prog).args(args).current_dir(root).status() {
        Ok(s) if s.success() => true,
        Ok(s) => {
            eprintln!("xtask check: FAILED ({label}, exit {:?})", s.code());
            false
        }
        Err(e) => {
            eprintln!("xtask check: FAILED ({label}: {e})");
            false
        }
    }
}

pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut offline = false;
    for a in args {
        match a.as_str() {
            "-h" | "--help" => {
                println!("usage: cargo xtask check [--offline]");
                println!("  Runs fmt, clippy, workspace tests, bindings --check, docs, SPDX, shellcheck, and no-python guard.");
                return 0;
            }
            "--offline" => offline = true,
            other => {
                eprintln!("xtask check: unknown argument: {other}");
                return 2;
            }
        }
    }

    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    if !run_cmd(root, "cargo fmt --check", &cargo, &["fmt", "--check"]) {
        return 1;
    }

    let mut clippy = vec!["clippy", "--workspace", "--all-targets", "--locked"];
    if offline {
        clippy.push("--offline");
    }
    clippy.extend(["--", "-D", "warnings"]);
    if !run_cmd(root, "cargo clippy --workspace --all-targets", &cargo, &clippy) {
        return 1;
    }

    let mut test = vec!["test", "--workspace", "--locked"];
    if offline {
        test.push("--offline");
    }
    if !run_cmd(root, "cargo test --workspace", &cargo, &test) {
        return 1;
    }

    eprintln!("==> cargo xtask bindings --check");
    if crate::bindings::run(root, true) != 0 {
        eprintln!("xtask check: FAILED (bindings --check)");
        return 1;
    }

    eprintln!("==> cargo xtask docs");
    if crate::docs::run(root) != 0 {
        eprintln!("xtask check: FAILED (docs)");
        return 1;
    }

    if !run_cmd(root, "scripts/check-spdx.sh", "bash", &["scripts/check-spdx.sh"]) {
        return 1;
    }

    let has_shellcheck = Command::new("shellcheck")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if has_shellcheck {
        if !run_cmd(root, "scripts/ci/shellcheck.sh", "bash", &["scripts/ci/shellcheck.sh"]) {
            return 1;
        }
    } else {
        eprintln!("==> scripts/ci/shellcheck.sh (skipped: shellcheck not installed)");
    }

    eprintln!("==> no-python guard (ADR 0015)");
    match Command::new("git")
        .args(["-c", "safe.directory=*", "ls-files", "*.py"])
        .current_dir(root)
        .output()
    {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            if !text.trim().is_empty() {
                eprintln!("xtask check: unexpected Python files:\n{text}");
                return 1;
            }
        }
        Ok(o) => {
            eprintln!("xtask check: git ls-files failed ({})", o.status);
            return 1;
        }
        Err(e) => {
            eprintln!("xtask check: git ls-files failed: {e}");
            return 1;
        }
    }

    eprintln!("xtask check: ALL PASSED");
    0
}
