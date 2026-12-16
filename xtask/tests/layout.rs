// SPDX-License-Identifier: GPL-2.0-only
//! The repository's layout (docs/adr/0015-rust-first-layout.md; was tests/tools/test_layout.py): one Cargo workspace
//! at the root, and no current file that still names a place things moved away from. Dated records (docs/research,
//! the plans, the ADRs), the record of moved paths (docs/paths-moved.txt, which lists the old places on purpose) and
//! the patches (upstream diffs, made by beringia xnu export and the like) keep the paths of their time and are not
//! checked. The checks are over the files' text: a path a file names is what they protect.
use std::path::{Path, PathBuf};
use std::process::Command;

use regex::Regex;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap()
}

/// Lines of tracked, current files that match the extended regex `pattern`, as "path:line:text".
fn current_matches(pattern: &str) -> Vec<String> {
    let records = Regex::new(
        r"^(docs/research/|docs/superpowers/plans/|docs/adr/|docs/paths-moved\.txt:|patches/|xtask/tests/layout\.rs:)",
    )
    .unwrap();
    let o = Command::new("git")
        .args(["-c", "safe.directory=*", "grep", "-n", "-I", "-E", pattern])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(
        matches!(o.status.code(), Some(0 | 1)),
        "git grep: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter(|l| !records.is_match(l))
        .map(String::from)
        .collect()
}

#[test]
fn workspace_at_the_root() {
    let manifest: toml::Table = std::fs::read_to_string(root().join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let members: Vec<&str> = manifest["workspace"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    assert!(members.contains(&"crates/*"));
    assert!(members.contains(&"xtask"));
    assert!(!root().join("app").exists());
}

#[test]
fn scripts_find_the_new_binary() {
    assert_eq!(
        current_matches(r"BERINGIA_BUILD/app\b|app/build\.sh|(^|[^A-Za-z0-9_./-])app/(Cargo|beringia|README)"),
        Vec::<String>::new()
    );
}

/// Nothing current names a place native code and patches moved away from (the table of ADR 0015).
#[test]
fn no_old_paths() {
    // not after `{`: a shell expansion such as ${host/_host/} (two-instances.sh) is no path; b589363's move turned it
    // into ${native/linux/host/_host/}, an empty string (fixed in 336fd06)
    let old = concat!(
        r#"(^|[^A-Za-z0-9_./${-])(host|loader|kexts)/|(ROOT|root)\}?"?/(host|loader|kexts)\b"#,
        r"|(^|[^A-Za-z0-9_.-])xnu/(include|patches)|(^|[^A-Za-z0-9_./-])xnu/series",
        r"|gpu/dxg/patches|gpu/cpu-metal/patches|(^|[^A-Za-z0-9_.-])src/bundle\b|(^|[^A-Za-z0-9_./-])xnu/README"
    );
    assert_eq!(current_matches(old), Vec::<String>::new());
}

#[test]
fn native_and_patches_in_place() {
    let r = root();
    for d in [
        "native/linux/host",
        "native/linux/loader",
        "native/macos/kexts",
        "native/macos/metal-plugin",
        "native/include/beringia",
        "patches/xnu",
        "patches/mesa-dzn",
        "patches/mesa-lavapipe",
        "patches/metal2vulkan",
        "patches/xnulinux",
    ] {
        assert!(r.join(d).is_dir(), "{d}");
    }
    assert!(r.join("patches/xnu/series").is_file());
    assert!(!r.join("xnu").exists()); // its README is patches/xnu/README.md
}
