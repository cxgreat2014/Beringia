// SPDX-License-Identifier: GPL-2.0-or-later
//! Standalone capture-ring-test binary (for tests/gpu/route-c-chain.sh and BERINGIA_GPUD_OUT).
//! Replaces tools/macos/test/capture_ring_test.c.

fn main() {
    match beringia_guest_capture::ring::run_self_tests() {
        Ok(()) => println!("capture-ring-test: all as expected"),
        Err(e) => {
            eprintln!("capture-ring-test: FAIL: {e}");
            std::process::exit(1);
        }
    }
}
