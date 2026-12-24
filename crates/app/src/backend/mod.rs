// SPDX-License-Identifier: GPL-2.0-only
//! Where the model's events come from and where its actions go. The real backend (task G2) runs `beringia … --json`
//! in WSL and the Windows modules; the scripted one (fake.rs) plays a JSON script, for the tests and the screens'
//! development. An event has the shape of the command output it stands for (`beringia start --json`: phase lines).
use serde::Deserialize;

use crate::model::machine::Phase;
use crate::model::queue::Queue;
use crate::model::settings::Config;
use crate::model::updates::Updates;
use crate::model::Action;

pub mod fake;
pub mod install;
pub mod wsl;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseState {
    Done,
    Failed,
}

/// Processor and memory, as the overview's cards show them; a figure the source did not give is None ("—").
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Figures {
    pub cpu_user: Option<f32>,
    pub cpu_system: Option<f32>,
    #[serde(default)]
    pub cores: Vec<f32>,
    pub mem_used: Option<u64>,
    pub mem_app: Option<u64>,
    pub mem_wired: Option<u64>,
    pub mem_compressed: Option<u64>,
    pub mem_cached: Option<u64>,
    pub swap_used: Option<u64>,
    /// "normal", "warn" or "critical" (memory_pressure)
    pub pressure: Option<String>,
}

/// A host Vulkan GPU adapter reported by `beringia gpus --json` (v0.4.0).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct GpuOption {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
}

/// An installed macOS application bundle discovered via `beringia apps list --json` (v0.5.0).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct GuestApp {
    pub name: String,
    pub bundle_id: String,
    #[serde(default)]
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub icon_path: String,
}

/// A connected Windows USB device reported by `beringia usb list --json` (v0.6.0).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UsbDevice {
    pub busid: String,
    pub vid_pid: String,
    pub description: String,
    pub state: String,
    #[serde(default)]
    pub apple_mobile: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// an installer download (G5): "idle", "running", "paused", "done" or "failed" (`error` then says why)
    Download {
        name: String,
        state: String,
        done: u64,
        total: u64,
        #[serde(default)]
        error: String,
    },
    /// what Windows says about the machine: WSL, the panel's distribution, the kernel, the reservation
    Host(crate::model::install::Host),
    /// one line of the first-run install (backend/install.rs)
    Install(crate::model::install::Line),
    /// the active output devices of Windows, by name (the configuration page's list)
    AudioOutputs {
        names: Vec<String>,
    },
    /// the active capture (microphone) devices of Windows, by name (the configuration page's list)
    AudioInputs {
        names: Vec<String>,
    },
    /// beringia in WSL answers (or not); `cli_missing`: WSL answered but has no beringia (exit 127)
    Wsl {
        up: bool,
        #[serde(default)]
        cli_missing: bool,
    },
    /// `beringia status --json`
    Status {
        state: String,
        run_id: String,
    },
    /// SSV, SIP/AMFI and built-in Apple OTA rollback status from `beringia status --json` (v1.1.0)
    SystemIntegrity(crate::model::machine::SystemIntegrity),
    /// `beringia start --json`'s setup line: macOS's own setup is on the screen and waits for the person at the window
    /// (an install whose user sets macOS up, at its first start); `hint` says what they do
    Setup {
        t: f32,
        #[serde(default)]
        hint: String,
    },
    /// one line of `beringia start --json`
    Phase {
        phase: Phase,
        state: PhaseState,
        t: f32,
        #[serde(default)]
        run_id: Option<String>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        help: Option<String>,
    },
    /// the desktop's picture (not in the scripts: made by the WSL backend from the VAIL section)
    #[serde(skip)]
    Preview(crate::preview::Thumb),
    /// lines of the system log
    Log {
        lines: Vec<String>,
    },
    /// the system disk (a VHDX)
    Disk {
        path: String,
        present: bool,
        sparse: bool,
        size_bytes: u64,
        used_bytes: u64,
    },
    /// the Windows drive the disk is on
    HostDisk {
        drive: String,
        free_bytes: u64,
        growth_last_hour: u64,
    },
    Figures(Figures),
    /// macOS's own report (sw_vers)
    Version {
        product: String,
        build: String,
    },
    Config(Config),
    Network {
        connected: bool,
        via: String,
    },
    Updates(Updates),
    /// a macOS update's install (`beringia macos install --json`)
    MacosInstall(crate::model::updates::MacosInstall),
    Queue(Queue),
    Snapshots {
        auto: bool,
        list: Vec<Snapshot>,
    },
    /// what macOS uses its disk for, in bytes (system, applications, documents, other, free)
    DiskUsage {
        system: u64,
        apps: u64,
        docs: u64,
        other: u64,
        free: u64,
    },
    /// the run before this one: how long it ran, its boot to the desktop, how it ended
    /// `beringia doctor --json`: the checks before a start
    Doctor {
        checks: Vec<wsl::Check>,
    },
    /// available host Vulkan GPU adapters (`beringia gpus --json`, v0.4.0)
    Gpus {
        list: Vec<GpuOption>,
    },
    /// result of exporting a redacted diagnostic bundle (`beringia diagnostics export`, v0.4.0)
    DiagnosticsExport {
        ok: bool,
        detail: String,
    },
    /// discovered macOS applications (`beringia apps list --json`, v0.5.0)
    Apps {
        list: Vec<GuestApp>,
    },
    /// status message from launching, installing, or syncing macOS apps (v0.5.0)
    AppsStatus {
        ok: bool,
        detail: String,
    },
    /// cached macOS app icons on disk were refreshed (triggers UI texture reload)
    AppIconsReady,
    /// connected Windows USB devices (`beringia usb list --json`, v0.6.0)
    UsbDevices {
        list: Vec<UsbDevice>,
    },
    /// status message from USB attach / detach operations (v0.6.0)
    UsbStatus {
        ok: bool,
        detail: String,
    },
    LastRun {
        ran_s: u64,
        desktop_s: Option<f32>,
        clean: bool,
        when: String,
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Snapshot {
    /// a demo's name; the backend leaves it empty and the page names it by `kind`
    #[serde(default)]
    pub name: String,
    pub when: String,
    pub size_bytes: u64,
    /// the snapshot's id (snapshots.rs: YYYYMMDD-HHMMSS)
    #[serde(default)]
    pub id: String,
    /// "manual", "daily" or "update"
    #[serde(default)]
    pub kind: String,
}

pub trait Backend {
    /// What happened since the last poll (in order).
    fn poll(&mut self) -> Vec<Event>;
    /// Carry out an action; its effects come back as events.
    fn act(&mut self, action: Action);
    /// The actions carried out so far, where the backend keeps them (the scripted one does, for tests).
    fn acted(&self) -> Vec<Action> {
        Vec::new()
    }
}
