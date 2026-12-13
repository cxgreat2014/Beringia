// SPDX-License-Identifier: GPL-2.0-only
//! Every generated binding (xtask::bindings::BINDINGS) is what `cargo xtask bindings` makes of its headers now: a
//! header changed without regenerating fails here (and in CI).
use std::path::Path;
use xtask::bindings::{generate, generate_c, BINDINGS, CBINDINGS};

fn current(name: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let b = BINDINGS
        .iter()
        .find(|b| b.name == name)
        .expect("a binding of that name");
    let want = generate(&root, b).expect("bindgen");
    let have = std::fs::read_to_string(root.join(b.output)).unwrap_or_default();
    assert!(have == want, "{} is stale: run cargo xtask bindings", b.output);
}

#[test]
fn abi_is_current() {
    current("abi");
}

#[test]
fn wire_is_current() {
    current("wire");
}

#[test]
fn m2v_is_current() {
    current("m2v");
}

#[test]
fn hooks_are_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for b in &CBINDINGS {
        let want = generate_c(&root, b).expect("cbindgen");
        let have = std::fs::read_to_string(root.join(b.output)).unwrap_or_default();
        assert!(have == want, "{} is stale: run cargo xtask bindings", b.output);
    }
}
