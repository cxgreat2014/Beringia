// SPDX-License-Identifier: GPL-2.0-only
//! Beringia's and macOS's versions and what is available (task G5 fills it from the real sources).
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Available {
    pub version: String,
    pub build: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    #[serde(default)]
    pub eta_s: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Updates {
    pub beringia_version: String,
    pub beringia_up_to_date: bool,
    pub auto_check: bool,
    #[serde(default)]
    pub macos_available: Option<Available>,
    pub auto_download: bool,
    pub snapshot_before: bool,
}
