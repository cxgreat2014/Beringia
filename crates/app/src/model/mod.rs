// SPDX-License-Identifier: GPL-2.0-only
//! What the window shows, built only from the backend's events; what the user asks for, as actions. The model
//! refuses an action that cannot be carried out now (with the reason), so the backend never sees it.
pub mod install;
pub mod machine;
pub mod queue;
pub mod settings;
pub mod storage;
pub mod updates;

use crate::backend::{Backend, Event, Figures, PhaseState, Snapshot};
use machine::{LastRun, Machine, Phase, Power};
pub use storage::{DiskWarning, Storage};

/// Samples the charts keep: one a second, a minute.
pub const HISTORY: usize = 60;
/// Lines of the system log kept for the overview (and for a failed boot's tail).
const LOG_KEEP: usize = 500;
const FAILED_TAIL: usize = 20;

/// The desktop window's mode: the configuration's display.mode, which macOS's next start takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Whole,
    Borderless,
    /// no desktop window: every macOS window a Windows window
    Windows,
}

impl WindowMode {
    /// The modes in the order the panel offers them.
    pub const ALL: [WindowMode; 3] = [WindowMode::Whole, WindowMode::Borderless, WindowMode::Windows];

    /// Its display.mode value.
    pub fn key(self) -> &'static str {
        match self {
            WindowMode::Whole => "desktop",
            WindowMode::Borderless => "borderless",
            WindowMode::Windows => "windows",
        }
    }

    /// Its place in [`WindowMode::ALL`].
    pub fn index(self) -> usize {
        WindowMode::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Start,
    Shutdown,
    Restart,
    Sleep,
    OpenDesktop,
    SetWindowMode(WindowMode),
    /// snapshots of the system disk (snapshots.rs; only while macOS is off)
    TakeSnapshot,
    /// the system disk and its snapshots into this folder (only while macOS is off)
    MoveDisk(String),
    /// the installer's downloads: start (or go on), pause
    StartDownloads,
    PauseDownloads,
    /// give back to Windows the space macOS freed (TRIM) in the disk's files (sparse only, macOS off)
    CompactDisk,
    /// the system disk to this many bytes (only while macOS is off and without snapshots)
    GrowDisk(u64),
    RestoreSnapshot(String),
    DeleteSnapshot(String),
    SetAutoSnapshots(bool),
    /// reserve `gib` GiB for macOS in .wslconfig and restart WSL (only while macOS is off; the user agreed)
    ReserveMemory(u32),
    /// write configuration keys (`beringia config set KEY VALUE`, in order); the model already shows them
    Configure(Vec<(String, String)>),
    /// make the system disk: a VHDX at `path` of `size` bytes, sparse or fixed (only while macOS is off)
    CreateDisk {
        path: String,
        size: u64,
        sparse: bool,
    },
    /// ask Beringia's releases for a newer one (selfupdate.rs)
    CheckUpdates,
    /// fetch the newer release's program, check it and put it in place of this one (it runs from the next start)
    UpdateBeringia,
    /// install the downloaded macOS update over the user's system (macOS off): a snapshot first when `snapshot`
    InstallMacosUpdate {
        snapshot: bool,
    },
    /// the first-run install (backend/install.rs): everything of Beringia's under `dir`. `key`: the DSMOS key, None
    /// when a try before this one stored it; `package`: a runtime package on this PC, None for the release's
    Install {
        dir: String,
        program_dir: Option<String>,
        add_to_path: bool,
        key: Option<crate::install::Key>,
        package: Option<String>,
        /// the user agreed that .wslconfig is changed and WSL restarted, if the memory is not reserved yet
        reserve: bool,
    },
    /// the distribution this panel imported into `dir`, and everything in it, removed (macOS off; the user
    /// confirmed)
    Uninstall {
        dir: String,
    },
    /// export a redacted diagnostic bundle zip (`beringia diagnostics export`, v0.4.0)
    ExportDiagnostics,
    /// refresh installed macOS apps list (`beringia apps list --json`, v0.5.0)
    RefreshApps,
    /// launch a macOS app by bundle ID or name (`beringia launch <target>`, v0.5.0)
    LaunchGuestApp(String),
    /// zero-copy install a `.dmg` / `.pkg` / `.app` into macOS (`beringia install-app <path>`, v0.5.0)
    InstallGuestApp(String),
    /// synchronize Windows Start Menu shortcuts for installed macOS apps (`Beringia Apps`, v0.5.0)
    SyncStartMenuApps,
    /// warm-resume a suspended macOS instance (`beringia resume --json`, v0.6.0)
    Resume,
    /// refresh connected Windows USB devices (`beringia usb list --json`, v0.6.0)
    RefreshUsb,
    /// attach a Windows USB / iPhone / iPad device into WSL2/macOS (`beringia usb attach`, v0.6.0)
    AttachUsb(String),
    /// detach a USB device (`beringia usb detach`, v0.6.0)
    DetachUsb(String),
}

impl Action {
    /// The name a script lists the action's frames under.
    pub fn name(&self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Shutdown => "shutdown",
            Action::Restart => "restart",
            Action::Sleep => "sleep",
            Action::OpenDesktop => "open_desktop",
            Action::SetWindowMode(_) => "set_window_mode",
            Action::CreateDisk { .. } => "create_disk",
            Action::Configure(_) => "configure",
            Action::ReserveMemory(_) => "reserve_memory",
            Action::TakeSnapshot => "take_snapshot",
            Action::MoveDisk(_) => "move_disk",
            Action::GrowDisk(_) => "grow_disk",
            Action::CompactDisk => "compact_disk",
            Action::StartDownloads => "start_downloads",
            Action::PauseDownloads => "pause_downloads",
            Action::RestoreSnapshot(_) => "restore_snapshot",
            Action::DeleteSnapshot(_) => "delete_snapshot",
            Action::SetAutoSnapshots(_) => "set_auto_snapshots",
            Action::CheckUpdates => "check_updates",
            Action::UpdateBeringia => "update_beringia",
            Action::InstallMacosUpdate { .. } => "install_macos_update",
            Action::Install { .. } => "install",
            Action::Uninstall { .. } => "uninstall",
            Action::ExportDiagnostics => "export_diagnostics",
            Action::RefreshApps => "refresh_apps",
            Action::LaunchGuestApp(_) => "launch_guest_app",
            Action::InstallGuestApp(_) => "install_guest_app",
            Action::SyncStartMenuApps => "sync_start_menu_apps",
            Action::Resume => "resume",
            Action::RefreshUsb => "refresh_usb",
            Action::AttachUsb(_) => "attach_usb",
            Action::DetachUsb(_) => "detach_usb",
        }
    }
}

/// Why an action was not sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    WslDown,
    AlreadyRunning,
    NotRunning,
    /// the system disk is not where it should be (a USB disk unplugged, a letter changed)
    DiskMissing(String),
    /// a feature Beringia does not have yet: what is missing
    NotAvailable(&'static str),
}

#[derive(Debug, Default)]
pub struct Model {
    pub machine: Machine,
    pub storage: Storage,
    pub figures: Option<Figures>,
    pub log: Vec<String>,
    pub wsl_up: bool,
    /// WSL answers but has no beringia: the runtime is not installed (or, developing, no `cargo xtask install`)
    pub cli_missing: bool,
    pub dev_mode: bool,
    /// the figures of the last HISTORY samples, oldest first
    pub history: std::collections::VecDeque<Figures>,
    pub config: Option<settings::Config>,
    /// the installer's downloads by name: (state, done, total, error)
    pub downloads: Vec<(String, String, u64, u64, String)>,
    /// Windows' active output devices
    pub audio_outputs: Vec<String>,
    /// Windows' active capture (microphone) devices
    pub audio_inputs: Vec<String>,
    /// Available host Vulkan GPU adapters (`beringia gpus --json`, v0.4.0)
    pub gpus: Vec<crate::backend::GpuOption>,
    /// Status message from the last diagnostic bundle export (v0.4.0)
    pub diagnostics_status: Option<(bool, String)>,
    /// Installed macOS applications (`beringia apps list --json`, v0.5.0)
    pub apps: Vec<crate::backend::GuestApp>,
    /// Status feedback for app launch / install / Start Menu sync (v0.5.0)
    pub apps_status: Option<(bool, String)>,
    /// Incremented whenever app PNG icons finish exporting to `%LOCALAPPDATA%\Beringia\app-icons`
    pub app_icons_gen: u64,
    /// Connected Windows USB devices (`beringia usb list --json`, v0.6.0)
    pub usb_devices: Vec<crate::backend::UsbDevice>,
    /// Status feedback for USB attach / detach (v0.6.0)
    pub usb_status: Option<(bool, String)>,
    /// True when the hosted instance is warm-suspended via `BERINGIA_CTL_SUSPEND` (v0.6.0)
    pub suspended: bool,
    /// the configuration the running macOS started with (the first one seen while it ran)
    pub booted: Option<settings::Config>,
    pub network: Option<(bool, String)>,
    pub updates: Option<updates::Updates>,
    pub queue: Option<queue::Queue>,
    pub snapshots: Option<(bool, Vec<Snapshot>)>,
    pub disk_usage: Option<[u64; 5]>,
    pub last_run: Option<(u64, Option<f32>, bool, String)>,
    pub doctor: Vec<crate::backend::wsl::Check>,
    /// the desktop's latest picture (the last one while off), and how many have come (the texture follows it)
    pub preview: Option<crate::preview::Thumb>,
    pub preview_gen: u64,
    /// a macOS update's install, while it runs and after (its last line)
    pub macos_install: Option<updates::MacosInstall>,
    /// what Windows says about the machine (None until it was asked)
    pub host: Option<install::Host>,
    /// the first-run install's stages
    pub install: install::Install,
    /// beringia has answered on this PC (in this run, or in one before: AppState::installed): a WSL that stops
    /// answering is then WSL being down, not Beringia missing
    pub answered: bool,
}

impl Model {
    pub fn apply_all(&mut self, events: Vec<Event>) {
        for e in events {
            self.apply(e);
        }
    }

    pub fn apply(&mut self, e: Event) {
        self.apply_one(e);
        // what the running macOS started with: kept from the first configuration seen while it runs
        match self.machine.power {
            Power::Off { .. } => self.booted = None,
            Power::Running { .. } if self.booted.is_none() => self.booted = self.config.clone(),
            _ => {}
        }
    }

    fn apply_one(&mut self, e: Event) {
        match e {
            Event::Host(h) => {
                if h.removed {
                    self.answered = false;
                    self.wsl_up = false;
                }
                self.host = Some(h);
            }
            Event::Install(l) => self.install.apply(l),
            Event::Wsl { up, cli_missing } => {
                self.wsl_up = up;
                self.cli_missing = !up && cli_missing;
                // not the answer of a distribution that was removed a moment ago
                self.answered |= up && !self.host.as_ref().is_some_and(|h| h.removed);
            }
            Event::SystemIntegrity(si) => self.machine.integrity = si,
            Event::Status { state, run_id } => match (state.as_str(), &self.machine.power) {
                // Once modules & kernel are done, if status polls report "stopped" (external stop or early exit),
                // leave Power::Starting immediately instead of wedging the panel forever on "正在启动".
                ("stopped", Power::Starting { phase, .. }) if phase.index() >= Phase::WindowServer.index() => {
                    self.machine.setup = false;
                    self.machine.power = Power::Off { last: None };
                }
                (_, Power::Starting { .. }) => {} // start --json's lines lead while it runs
                ("running", _) => {
                    self.suspended = false;
                    self.machine.power = Power::Running {
                        run_id,
                        responding: true,
                    }
                }
                ("suspended", _) => {
                    self.suspended = true;
                    self.machine.power = Power::Running {
                        run_id,
                        responding: false,
                    }
                }
                ("stopping", _) => self.machine.power = Power::Stopping,
                ("stopped", Power::Running { run_id, .. }) => {
                    let run_id = run_id.clone();
                    self.machine.power = Power::Off {
                        last: Some(LastRun::Stopped { run_id }),
                    };
                }
                ("stopped", Power::Stopping) => self.machine.power = Power::Off { last: None },
                _ => {}
            },
            Event::Setup { t, .. } => {
                if let Power::Starting { phase, .. } = &self.machine.power {
                    self.machine.setup = true;
                    self.machine.power = Power::Starting { phase: *phase, t };
                }
            }
            Event::Phase {
                phase,
                state,
                t,
                run_id,
                error,
                help,
            } => match state {
                PhaseState::Done => {
                    if phase.index() >= Phase::Login.index() {
                        self.machine.setup = false;
                    }
                    self.machine.power = match phase.next() {
                        Some(next) => Power::Starting { phase: next, t },
                        None => Power::Running {
                            run_id: run_id.unwrap_or_default(),
                            responding: true,
                        },
                    }
                }
                PhaseState::Failed => {
                    self.machine.setup = false;
                    let from = self.log.len().saturating_sub(FAILED_TAIL);
                    self.machine.power = Power::Off {
                        last: Some(LastRun::Failed {
                            phase,
                            reason: error.unwrap_or_default(),
                            help,
                            log_tail: self.log[from..].to_vec(),
                        }),
                    };
                }
            },
            Event::Log { lines } => {
                self.log.extend(lines);
                if self.log.len() > LOG_KEEP {
                    let cut = self.log.len() - LOG_KEEP;
                    self.log.drain(..cut);
                }
            }
            Event::Disk {
                path,
                present,
                sparse,
                size_bytes,
                used_bytes,
            } => {
                self.storage.disk = Some(storage::Disk {
                    path,
                    present,
                    sparse,
                    size_bytes,
                    used_bytes,
                })
            }
            Event::HostDisk {
                drive,
                free_bytes,
                growth_last_hour,
            } => {
                self.storage.host = Some(storage::HostDisk {
                    drive,
                    free_bytes,
                    growth_last_hour,
                })
            }
            Event::Figures(f) => {
                self.history.push_back(f.clone());
                while self.history.len() > HISTORY {
                    self.history.pop_front();
                }
                self.figures = Some(f)
            }
            Event::Config(c) => self.config = Some(c),
            Event::AudioOutputs { names } => self.audio_outputs = names,
            Event::AudioInputs { names } => self.audio_inputs = names,
            Event::Download {
                name,
                state,
                done,
                total,
                error,
            } => match self.downloads.iter_mut().find(|d| d.0 == name) {
                Some(d) => *d = (name, state, done, total, error),
                None => self.downloads.push((name, state, done, total, error)),
            },
            Event::Network { connected, via } => self.network = Some((connected, via)),
            Event::Updates(u) => self.updates = Some(u),
            Event::MacosInstall(i) => self.macos_install = Some(i),
            Event::Queue(q) => self.queue = Some(q),
            Event::Snapshots { auto, list } => self.snapshots = Some((auto, list)),
            Event::DiskUsage {
                system,
                apps,
                docs,
                other,
                free,
            } => self.disk_usage = Some([system, apps, docs, other, free]),
            Event::Doctor { checks } => self.doctor = checks,
            Event::Gpus { list } => self.gpus = list,
            Event::DiagnosticsExport { ok, detail } => self.diagnostics_status = Some((ok, detail)),
            Event::Apps { list } => self.apps = list,
            Event::AppsStatus { ok, detail } => self.apps_status = Some((ok, detail)),
            Event::AppIconsReady => self.app_icons_gen += 1,
            Event::UsbDevices { list } => self.usb_devices = list,
            Event::UsbStatus { ok, detail } => self.usb_status = Some((ok, detail)),
            Event::Preview(t) => {
                self.preview = Some(t);
                self.preview_gen += 1;
            }
            Event::LastRun {
                ran_s,
                desktop_s,
                clean,
                when,
            } => self.last_run = Some((ran_s, desktop_s, clean, when)),
            Event::Version { product, build } => self.machine.version = Some((product, build)),
        }
    }

    /// The macOS update to offer: the build Beringia supports (manifest.rs) when the running one is older, with its
    /// download's progress; a script's own (the canvas's demo) first.
    pub fn macos_update(&self) -> Option<updates::Available> {
        if let Some(a) = self.updates.as_ref().and_then(|u| u.macos_available.clone()) {
            return Some(a);
        }
        let (version, build) = self.machine.version.as_ref()?;
        let nums = |v: &str| v.split('.').map(|n| n.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
        if build == crate::manifest::MACOS_BUILD || nums(version) >= nums(crate::manifest::MACOS_VERSION) {
            return None;
        }
        let item = crate::manifest::macos_update();
        let (done, total) = self
            .downloads
            .iter()
            .find(|d| d.0 == item.name)
            .map(|d| (d.2, d.3))
            .unwrap_or((0, item.size));
        Some(updates::Available {
            version: crate::manifest::MACOS_VERSION.into(),
            build: crate::manifest::MACOS_BUILD.into(),
            downloaded_bytes: done,
            total_bytes: total,
            eta_s: None,
        })
    }

    /// The window mode the configuration has (whole when it is not known).
    pub fn window_mode(&self) -> WindowMode {
        match self.config.as_ref().map(|c| c.mode.as_str()) {
            Some("borderless") => WindowMode::Borderless,
            Some("windows") => WindowMode::Windows,
            _ => WindowMode::Whole,
        }
    }

    /// Settings that wait for the next start: those changed since the running macOS started.
    pub fn pending_restart(&self) -> u32 {
        let Some(c) = self.config.as_ref() else { return 0 };
        let own = match (&self.machine.power, &self.booted) {
            (Power::Off { .. }, _) | (_, None) => 0,
            (_, Some(b)) => c.restart_changes(b),
        };
        own + c.pending_restart
    }

    /// Change the configuration: the model shows `new` at once, the backend writes what differs.
    pub fn configure(&mut self, new: settings::Config, backend: &mut dyn Backend) -> Result<(), Blocked> {
        let Some(old) = self.config.as_ref() else { return Ok(()) };
        let keys = old.changes(&new);
        if keys.is_empty() {
            return Ok(());
        }
        self.act(Action::Configure(keys), backend)?;
        self.config = Some(new);
        Ok(())
    }

    /// Nothing of Beringia's can run here yet: the panel's distribution is not there (and no beringia answers from
    /// WSL's default one: a development machine has none by that name), or it is and has no beringia.
    /// The model does not outlive the program: an install begun and not finished is AppState::install_pending.
    pub fn needs_install(&self) -> bool {
        self.cli_missing || (!self.wsl_up && !self.answered && self.host.as_ref().is_some_and(|h| !h.distro))
    }

    /// Why Start cannot be sent now, if it cannot.
    pub fn start_blocked(&self) -> Option<Blocked> {
        if !self.wsl_up {
            return Some(Blocked::WslDown);
        }
        if !matches!(self.machine.power, Power::Off { .. }) {
            return Some(Blocked::AlreadyRunning);
        }
        match &self.storage.disk {
            Some(d) if !d.present => Some(Blocked::DiskMissing(d.path.clone())),
            _ => None,
        }
    }

    pub fn act(&mut self, a: Action, backend: &mut dyn Backend) -> Result<(), Blocked> {
        match &a {
            Action::Start => {
                if let Some(b) = self.start_blocked() {
                    return Err(b);
                }
                self.machine.setup = false;
                self.machine.power = Power::Starting {
                    phase: Phase::Modules,
                    t: 0.0,
                };
            }
            // the window mode is display.mode, written now and taken by the next start (a running macOS keeps its own)
            Action::SetWindowMode(m) => {
                let m = *m;
                return match self.config.clone() {
                    Some(mut new) => {
                        new.mode = m.key().into();
                        self.configure(new, backend)
                    }
                    None => self.act(
                        Action::Configure(vec![("display.mode".into(), m.key().into())]),
                        backend,
                    ),
                };
            }
            // Warm RAM-resident suspend (`beringia suspend --json`, v0.6.0)
            Action::Sleep => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                if !matches!(self.machine.power, Power::Running { .. }) {
                    return Err(Blocked::NotRunning);
                }
                self.suspended = true;
            }
            Action::Resume => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                if !matches!(self.machine.power, Power::Running { .. }) {
                    return Err(Blocked::NotRunning);
                }
                self.suspended = false;
            }
            Action::RefreshUsb | Action::AttachUsb(_) | Action::DetachUsb(_) => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
            }
            // Windows' side alone: no WSL, no macOS needed
            Action::StartDownloads | Action::PauseDownloads | Action::CheckUpdates | Action::UpdateBeringia => {}
            Action::SetAutoSnapshots(on) => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                if let Some(s) = self.snapshots.as_mut() {
                    s.0 = *on;
                }
            }
            Action::TakeSnapshot
            | Action::RestoreSnapshot(_)
            | Action::DeleteSnapshot(_)
            | Action::MoveDisk(_)
            | Action::GrowDisk(_)
            | Action::CompactDisk
            | Action::ReserveMemory(_) => {
                if !matches!(self.machine.power, Power::Off { .. }) {
                    return Err(Blocked::AlreadyRunning);
                }
            }
            Action::Configure(_) => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
            }
            Action::ExportDiagnostics => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
            }
            Action::RefreshApps
            | Action::LaunchGuestApp(_)
            | Action::InstallGuestApp(_)
            | Action::SyncStartMenuApps => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                if !matches!(self.machine.power, Power::Running { .. }) {
                    return Err(Blocked::NotRunning);
                }
            }
            Action::InstallMacosUpdate { snapshot } => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                let busy = self.macos_install.as_ref().is_some_and(|i| i.busy());
                if busy || !matches!(self.machine.power, Power::Off { .. }) {
                    return Err(Blocked::AlreadyRunning);
                }
                self.macos_install = Some(updates::MacosInstall {
                    step: if *snapshot { "snapshot" } else { "unpack" }.into(),
                    state: "running".into(),
                    progress: 0.0,
                    message: String::new(),
                });
            }
            // Windows' side: it is what makes WSL answer
            Action::Install { .. } => {
                if self.install.busy() {
                    return Err(Blocked::AlreadyRunning);
                }
                self.install.begin();
            }
            Action::Uninstall { .. } => {
                if self.install.busy() || !matches!(self.machine.power, Power::Off { .. }) {
                    return Err(Blocked::AlreadyRunning);
                }
                self.install = install::Install::default();
            }
            Action::CreateDisk { .. } => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                if !matches!(self.machine.power, Power::Off { .. }) {
                    return Err(Blocked::AlreadyRunning);
                }
            }
            Action::Shutdown | Action::Restart | Action::OpenDesktop => {
                if !self.wsl_up {
                    return Err(Blocked::WslDown);
                }
                if !matches!(self.machine.power, Power::Running { .. }) {
                    return Err(Blocked::NotRunning);
                }
                if matches!(a, Action::Shutdown | Action::Restart) {
                    self.machine.power = Power::Stopping;
                }
            }
        }
        backend.act(a);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_inputs_event_updates_model() {
        let mut m = Model::default();
        m.apply(Event::AudioInputs {
            names: vec!["Mic Array".into(), "USB Mic".into()],
        });
        assert_eq!(m.audio_inputs, ["Mic Array", "USB Mic"]);
    }
}
