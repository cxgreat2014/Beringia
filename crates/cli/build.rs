// SPDX-License-Identifier: GPL-2.0-only
//! Names the tree's commit for `beringia --version`: BERINGIA_COMMIT when the build sets it (a build outside git),
//! else what git says, else "unknown". Windows' beringia.exe also carries the programs' icon (crates/icon).
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn main() {
    println!("cargo:rerun-if-env-changed=BERINGIA_COMMIT");
    // every commit and every checkout appends to HEAD's log (a worktree has its own)
    if let Some(log) = git(&["rev-parse", "--path-format=absolute", "--git-path", "logs/HEAD"]) {
        println!("cargo:rerun-if-changed={log}");
    }
    let commit = std::env::var("BERINGIA_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| git(&["rev-parse", "--short", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=BERINGIA_COMMIT={commit}");
    beringia_icon::embed();
}
