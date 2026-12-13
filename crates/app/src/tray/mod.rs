// SPDX-License-Identifier: GPL-2.0-only
//! After a boot the panel lives in the tray (user 2026-12-14): its icon (Windows), the panel it opens (the overview,
//! compact: canvas Tray and TrayOff) and the status pill (off by default).
#[cfg(windows)]
pub mod icon;
pub mod panel;
pub mod pill;
