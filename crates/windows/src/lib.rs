// SPDX-License-Identifier: GPL-2.0-only
//! beringia-windows.exe (crates/windows/README.md): macOS's desktop in a Windows window, the windows the capture agent
//! streams in windows of their own, the keyboard and pointer back to macOS, and the sound macOS plays. What does not
//! depend on Windows is here for every platform and tested on Linux: the section's reading ([`vail`]), the input's
//! mapping ([`input`]), the frame rate's line ([`fps`]), the sound stream ([`sound`]).
pub mod borderless;
pub mod chrome;
pub mod clipboard;
pub mod drop;
pub mod fps;
pub mod input;
pub mod link;
pub mod live_config;
pub mod pairing;
pub mod sound;
pub mod vail;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod control;
#[cfg(windows)]
pub mod desktop;
#[cfg(windows)]
pub mod dropzone;
#[cfg(windows)]
pub mod dump;
#[cfg(windows)]
pub mod events;
#[cfg(windows)]
pub mod hvsock;
#[cfg(windows)]
pub mod keyhook;
#[cfg(windows)]
pub mod pieces;
#[cfg(windows)]
pub mod render;
#[cfg(windows)]
pub mod section;
#[cfg(windows)]
pub mod surfaces;
