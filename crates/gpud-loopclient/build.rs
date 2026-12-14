// SPDX-License-Identifier: GPL-2.0-or-later
//! With the `client` feature: xnulinux's client.c through c/client_glue.c (BERINGIA_XNULINUX_REMOTE: xnulinux's
//! gpu/xnu-m2v-remote, patched, with gen.py's output; the same checkout beringia-gpud's server feature uses).
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=BERINGIA_XNULINUX_REMOTE");
    for f in ["c/client_glue.c", "c/hooks.h"] {
        println!("cargo:rerun-if-changed={f}");
    }
    if std::env::var_os("CARGO_FEATURE_CLIENT").is_none() {
        return;
    }
    let remote = match std::env::var_os("BERINGIA_XNULINUX_REMOTE") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => panic!("the client feature needs BERINGIA_XNULINUX_REMOTE: xnulinux's gpu/xnu-m2v-remote, patched"),
    };
    let client = remote.join("client.c");
    assert!(
        client.is_file(),
        "no {}: prepare the xnulinux checkout first",
        client.display()
    );
    println!("cargo:rerun-if-changed={}", client.display());
    // the manifest's directory as cargo gives it to this run, not as it was when the script was compiled: worktrees
    // that share a target directory share this script's binary, and a compiled-in path names another tree
    let root =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR")).join("../..");
    cc::Build::new()
        .file("c/client_glue.c")
        .include("c")
        .include(&remote)
        .include(root.join("gpu/cpu-metal/src/m2v-bridge/include"))
        .flag("-pthread")
        .flag("-Wno-discarded-qualifiers") // xnulinux's own flags (its build.sh)
        .flag("-Wno-unused-function")
        .opt_level(2)
        .debug(true)
        .compile("bgr_client");
}
