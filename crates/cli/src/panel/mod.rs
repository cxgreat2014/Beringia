// SPDX-License-Identifier: GPL-2.0-only
//! What the control panel (beringia-ui.exe) reads from a running instance: `beringia stats --json` (its processor and
//! memory cards) and `beringia logs --json` (its log card). Moved from tools/beringia/stats.py and logs.py, migration
//! step 5, with the same JSON.
pub mod logs;
pub mod stats;
