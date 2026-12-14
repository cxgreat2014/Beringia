// SPDX-License-Identifier: GPL-2.0-only
//! The desktop: `beringia desktop` (macOS's entry, as root), `start`/`stop`/`status` (the control panel's), the boot's
//! phases, and the display side (moved from scripts/run/desktop.sh, scripts/lib/display.sh, tools/beringia/runner.py
//! and phases.py, migration step 5).
#[allow(clippy::module_inception)]
pub mod desktop;
pub mod display;
pub mod phases;
pub mod runner;
pub mod signals;
