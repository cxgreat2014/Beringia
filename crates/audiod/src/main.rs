// SPDX-License-Identifier: GPL-2.0-only
//! beringia-audiod (migration step 4): a placeholder until Task 4.2; the tests run on the C daemon meanwhile.
fn main() {
    eprintln!("usage: beringia-audiod [--instance N] [--device PATH] [--tee FILE] [--null] [--latency-ms MS] [--listen-vsock PORT | --listen-unix PATH]");
    std::process::exit(2);
}
