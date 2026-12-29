// SPDX-License-Identifier: GPL-2.0-only
//! The Windows side's care of WSL: `restart` (beringia.exe wsl restart / archive-logs), `watchdog` (beringiad.exe),
//! `install` (its scheduled task), over `host::Host` (the machine, or a test's stand-in) and `sys` (the Win32 calls).
pub mod disk;
pub mod host;
pub mod install;
pub mod restart;
pub mod sys;
pub mod time;
pub mod usb;
pub mod vhdx;
pub mod watchdog;
pub mod wslconfig;
