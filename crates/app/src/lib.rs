// SPDX-License-Identifier: GPL-2.0-only
//! beringia.exe's library: everything but the window's creation, so that the screens are tested without a window.
pub mod app;
pub mod autostart;
pub mod backend;
pub mod chrome;
pub mod disk;
pub mod fonts;
pub mod i18n;
pub mod instance;
pub mod model;
pub mod prefs_file;
pub mod preview;
pub mod theme;
pub mod tray;
pub mod ui;
pub mod vhdx;
pub mod wslconfig;
