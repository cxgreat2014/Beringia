// SPDX-License-Identifier: GPL-2.0-only
//! beringia-displays-agent's parts that do not touch macOS: [`logic`] (which windows are reported, the pointer's
//! events, matching an AX window to a CG one), [`agent`] (what each message does, over a [`agent::Platform`]),
//! [`server`] (the socket and its clients) and [`ctl`] (`--ctl`, the socket to stdin and stdout).
pub mod agent;
#[cfg(unix)]
pub mod ctl;
pub mod logic;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(unix)]
pub mod server;

/// The agent's socket, the user's own (0600).
pub const SOCKET: &str = "/var/tmp/beringia-displays.sock";
/// What the CPU Metal plugin reads to know display 2's canvases: "D2W D2H ID".
pub const DISPLAY_FILE: &str = "/var/tmp/beringia-displays";
