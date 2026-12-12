// SPDX-License-Identifier: GPL-2.0-only
//! beringia-sound.exe: plays the sound macOS plays on the Windows machine's default output device (WASAPI, shared
//! mode), from beringia-audiod --listen-vsock PORT in WSL over an AF_HYPERV socket (docs/superpowers/plans/
//! 2026-12-12-sound.md). WSLg's own sound path crackled on the same file that played clean through Windows.
//!
//!   beringia-sound.exe --vm VM-GUID --port PORT [--target-ms 40] [--max-ms 150] [--idle-exit 10]
//!
//! VM-GUID is `wslinfo --vm-id`. It connects, and connects again, until the run ends: after a connection it exits
//! once none has been possible for --idle-exit seconds (the run is over), before the first one after 60 s.
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    std::process::exit(win::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("beringia-sound: a Windows program (it plays on the Windows machine's speakers)");
    std::process::exit(2);
}
