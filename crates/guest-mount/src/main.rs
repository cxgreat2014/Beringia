// SPDX-License-Identifier: GPL-2.0-only
//! Standalone `beringia-mount` binary (logic lives in `lib.rs` so `beringia-agent` shares it directly).
fn main() {
    std::process::exit(beringia_guest_mount::run_args(std::env::args().skip(1)));
}
