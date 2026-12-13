// SPDX-License-Identifier: GPL-2.0-only
//! The machine's configuration (`beringia config show --json`) and what this PC has to give.
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Config {
    pub cpus: u32,
    pub host_cpus: u32,
    pub memory_gb: u32,
    pub host_memory_gb: u32,
    #[serde(default)]
    pub cpu_model: Option<String>,
    pub width: u32,
    pub height: u32,
    /// "default", "larger" or "space"
    pub scale: String,
    pub refresh: u32,
    #[serde(default)]
    pub refresh_options: Vec<u32>,
    #[serde(default)]
    pub audio_out: Option<String>,
    #[serde(default)]
    pub audio_in: Option<String>,
    pub mic_on_demand: bool,
    pub win_as_cmd: bool,
    pub natural_scroll: bool,
    /// "slow", "medium" or "fast"
    pub mouse_speed: String,
    pub autostart: bool,
    /// closing the desktop window puts macOS to sleep (else it keeps running)
    pub on_close_sleep: bool,
    /// changes that take effect at the next start
    #[serde(default)]
    pub pending_restart: u32,
}
