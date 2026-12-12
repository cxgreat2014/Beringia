// SPDX-License-Identifier: GPL-2.0-only
//! crates/abi/src/generated.rs is what `cargo xtask abi` makes of the headers now: a header changed without
//! regenerating fails here (and in CI).
use std::path::Path;

#[test]
fn abi_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let want = xtask::abi::generate(&root).expect("bindgen");
    let have = std::fs::read_to_string(root.join(xtask::abi::OUTPUT)).unwrap_or_default();
    assert!(
        have == want,
        "crates/abi/src/generated.rs is stale: run cargo xtask abi"
    );
}
