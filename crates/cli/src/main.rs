// SPDX-License-Identifier: GPL-2.0-only
//! The `beringia` command. In WSL (Unix) it is `cli.rs`: the image, the runs, the desktop, the channel, setup. On
//! Windows (beringia.exe) it is `windows.rs`: what has to run while WSL is down — WSL's restart with its console log,
//! and the logon task of the watchdog (beringiad.exe, crates/winhost).
//!
//! Started under the name of a Darwin build tool (`target-clang`, `xcrun`, `plutil`, ...: the links of `beringia
//! toolchain setup`), it is that tool instead (`darwin/mod.rs`), decided before anything else is read.
#[cfg(unix)]
mod apps;
#[cfg(unix)]
mod chan;
#[cfg(unix)]
mod cli;
#[cfg(unix)]
mod darwin;
#[cfg(unix)]
mod debug;
#[cfg(unix)]
mod desktop;
#[cfg(unix)]
mod diagnostics;
#[cfg(unix)]
mod host_check;
#[cfg(unix)]
mod input;
#[cfg(unix)]
mod install;
#[cfg(unix)]
mod jobs;
#[cfg(unix)]
mod panel;
#[cfg(unix)]
mod run;
#[cfg(unix)]
mod settings;
#[cfg(unix)]
mod usb;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    if let Some(code) = darwin::dispatch() {
        return code;
    }
    cli::main()
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows::main()
}
