// SPDX-License-Identifier: GPL-2.0-only
//! Beringia's and macOS's versions and what is available (G5): Beringia's own releases (selfupdate.rs), the macOS
//! build Beringia supports (manifest.rs, Model::macos_update), and this program's update switches.
use serde::{Deserialize, Serialize};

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
    /// a newer release's version, when there is one
    #[serde(default)]
    pub beringia_new: Option<String>,
    /// "" (nothing under way), "downloading", "ready" (the new program runs from the next start) or why it failed
    #[serde(default)]
    pub beringia_progress: String,
    /// a script's macOS update (the canvas's demo); the real one comes from the manifest (Model::macos_update)
    #[serde(default)]
    pub macos_available: Option<Available>,
}

/// `beringia macos install --json`'s progress: the step (snapshot, unpack, cryptexes, system), its state (running,
/// done, skipped, failed), how far (0..1) and its last line.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MacosInstall {
    pub step: String,
    pub state: String,
    pub progress: f32,
    pub message: String,
}

impl MacosInstall {
    /// the last step done: the update is on the disk
    pub fn finished(&self) -> bool {
        self.step == "system" && self.state == "done"
    }
    pub fn failed(&self) -> bool {
        self.state == "failed"
    }
    pub fn busy(&self) -> bool {
        !self.finished() && !self.failed()
    }
}

/// This program's update switches, kept with its settings (prefs_file.rs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switches {
    pub auto_check: bool,
    pub auto_download: bool,
    pub snapshot_before: bool,
}

impl Default for Switches {
    /// checks and a snapshot before an install; nothing large is fetched unasked
    fn default() -> Self {
        Switches {
            auto_check: true,
            auto_download: false,
            snapshot_before: true,
        }
    }
}
