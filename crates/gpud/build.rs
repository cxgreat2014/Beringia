// SPDX-License-Identifier: GPL-2.0-or-later
//! With the `server` feature: xnulinux's server.c through c/server_glue.c, linked with the bridge (libxnu_m2v.so).
//! The inputs are prepared by the builder (BERINGIA_XNULINUX_REMOTE: xnulinux's gpu/xnu-m2v-remote with
//! patches/xnulinux applied and gen_server.inc made by its gen.py; BERINGIA_M2V_BRIDGE: the directory of
//! libxnu_m2v.so built for Linux). Without the feature nothing of this is needed. Always: c/reference.c, the C side's
//! definitions for the tests (src/cref.rs).
use std::path::PathBuf;

fn need(var: &str, what: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => panic!("beringia-gpud's server feature needs {var}: {what}"),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=BERINGIA_XNULINUX_REMOTE");
    println!("cargo:rerun-if-env-changed=BERINGIA_M2V_BRIDGE");
    for f in ["c/server_glue.c", "c/hooks.h", "c/glue.h", "c/reference.c"] {
        println!("cargo:rerun-if-changed={f}");
    }
    // the manifest's directory as cargo gives it to this run, not as it was when the script was compiled: worktrees
    // that share a target directory share this script's binary, and a compiled-in path names another tree
    let root =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR")).join("../..");
    // the C side's definitions, for the tests that check the Rust against them (src/cref.rs)
    for h in [
        "native/include/beringia/ring.h",
        "native/include/beringia/gpu_dev.h",
        "tests/gpu/kmod/gputest.h",
    ] {
        println!("cargo:rerun-if-changed={}", root.join(h).display());
    }
    cc::Build::new()
        .file("c/reference.c")
        .include(root.join("native/include"))
        .include(root.join("tests/gpu/kmod"))
        .opt_level(2)
        .compile("bgr_reference");
    if std::env::var_os("CARGO_FEATURE_SERVER").is_none() {
        return;
    }
    let remote = need(
        "BERINGIA_XNULINUX_REMOTE",
        "xnulinux's gpu/xnu-m2v-remote, patched, with gen_server.inc",
    );
    let bridge = need(
        "BERINGIA_M2V_BRIDGE",
        "the directory of libxnu_m2v.so (gpu/dxg/scripts/test-m2v-remote.sh)",
    );
    for f in ["server.c", "proto.h", "gen_server.inc"] {
        let p = remote.join(f);
        assert!(p.is_file(), "no {}: prepare the xnulinux checkout first", p.display());
        println!("cargo:rerun-if-changed={}", p.display());
    }
    assert!(
        bridge.join("libxnu_m2v.so").is_file(),
        "no libxnu_m2v.so in {}",
        bridge.display()
    );
    cc::Build::new()
        .file("c/server_glue.c")
        .include("c")
        .include(&remote)
        .include(root.join("gpu/cpu-metal/src/m2v-bridge/include"))
        .flag("-pthread")
        .flag("-Wno-discarded-qualifiers") // xnulinux's own flags (its build.sh)
        .flag("-Wno-unused-function")
        .opt_level(2)
        .debug(true)
        .compile("bgr_server");
    println!("cargo:rustc-link-search=native={}", bridge.display());
    println!("cargo:rustc-link-lib=dylib=xnu_m2v");
    // beside the program: cargo xtask gpud puts libxnu_m2v.so in BERINGIA_GPUD_OUT with it, which goes whole into a
    // release; a path of the building machine would not be there on a user's
    println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
}
