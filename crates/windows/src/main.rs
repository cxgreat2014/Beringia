// SPDX-License-Identifier: GPL-2.0-only
//! beringia-windows.exe: see the crate's README.
#[cfg(windows)]
fn main() {
    std::process::exit(beringia_windows::app::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("beringia-windows: a Windows program (cargo xtask windows builds it)");
    std::process::exit(2);
}
