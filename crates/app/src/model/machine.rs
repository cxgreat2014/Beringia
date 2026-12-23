// SPDX-License-Identifier: GPL-2.0-only
//! The macOS instance's power state, as `beringia start --json` and `status --json` tell it.
use serde::Deserialize;

/// The phases `beringia start --json` reports, in their order (`beringia phases`, crates/cli/src/desktop/phases.rs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Modules,
    Kernel,
    #[serde(rename = "windowserver")]
    WindowServer,
    Login,
    Desktop,
}

impl Phase {
    pub const ALL: [Phase; 5] = [
        Phase::Modules,
        Phase::Kernel,
        Phase::WindowServer,
        Phase::Login,
        Phase::Desktop,
    ];

    pub fn next(self) -> Option<Phase> {
        let i = Phase::ALL.iter().position(|p| *p == self).expect("listed");
        Phase::ALL.get(i + 1).copied()
    }

    pub fn index(self) -> usize {
        Phase::ALL.iter().position(|p| *p == self).expect("listed")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LastRun {
    /// the last boot failed: Start works again, the overview shows why
    Failed {
        phase: Phase,
        reason: String,
        help: Option<String>,
        log_tail: Vec<String>,
    },
    Stopped {
        run_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Power {
    Off {
        last: Option<LastRun>,
    },
    /// `phase` is the one being waited for; `t` seconds since Start
    Starting {
        phase: Phase,
        t: f32,
    },
    Running {
        run_id: String,
        responding: bool,
    },
    Stopping,
}

impl Default for Power {
    fn default() -> Self {
        Power::Off { last: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    pub power: Power,
    /// macOS's own setup is on the screen and waits for the person at the window (`beringia start --json`'s setup
    /// line); the login, or the start's end, clears it
    pub setup: bool,
    /// macOS's own report (sw_vers): product version and build
    pub version: Option<(String, String)>,
    pub integrity: SystemIntegrity,
}

/// macOS System Volume seal (SSV), SIP/AMFI status, and built-in OTA rollback status (`v1.1.0`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SystemIntegrity {
    #[serde(default = "default_true")]
    pub sealed_root: bool,
    #[serde(default = "default_true")]
    pub sip_enabled: bool,
    #[serde(default = "default_true")]
    pub amfi_enforced: bool,
    #[serde(default)]
    pub ota_status: String,
    #[serde(default)]
    pub ota_notice: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Default for SystemIntegrity {
    fn default() -> Self {
        Self {
            sealed_root: true,
            sip_enabled: true,
            amfi_enforced: true,
            ota_status: "ok".to_string(),
            ota_notice: None,
        }
    }
}
