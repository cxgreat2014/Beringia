// SPDX-License-Identifier: GPL-2.0-only
//! 应用 (macOS App Subsystem page, v0.5.0): discover installed `.app` bundles, launch directly into
//! Hybrid/Coherence windows, sync shortcuts into Windows Start Menu (`Beringia Apps`), and zero-copy
//! install `.dmg` / `.pkg` packages straight from Windows drives.

use egui::{Ui, Vec2};

use super::form::{self, Row};
use super::kit::{self, rich, Weight};
use crate::app::App;
use crate::i18n::t;
use crate::model::machine::Power;
use crate::model::Action;
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let running = matches!(app.model.machine.power, Power::Running { .. });
    let mut want_refresh = false;
    let mut want_sync = false;
    #[allow(unused_mut)]
    let mut want_install: Option<String> = None;

    form::head(ui, p, s.apps_sub, s.nav_apps, |ui, head| {
        let (sync_r, sync_rect) = form::head_button(
            ui,
            p,
            head.right(),
            head.center().y,
            s.apps_sync_start,
            true,
            running && !app.model.apps.is_empty(),
        );
        if sync_r.clicked() {
            want_sync = true;
        }
        let (inst_r, inst_rect) = form::head_button(
            ui,
            p,
            sync_rect.left() - 10.0,
            head.center().y,
            s.apps_install_pkg,
            false,
            running,
        );
        if inst_r.clicked() {
            #[cfg(windows)]
            if let Some(file) = pick_installer_file() {
                want_install = Some(file);
            }
        }
        let (ref_r, _) = form::head_button(
            ui,
            p,
            inst_rect.left() - 10.0,
            head.center().y,
            s.apps_refresh,
            false,
            running,
        );
        if ref_r.clicked() {
            want_refresh = true;
        }
    });

    if let Some((ok, msg)) = &app.model.apps_status {
        let color = if *ok { p.green_ok } else { p.red_text };
        ui.add(egui::Label::new(rich(msg, 12.0, Weight::Regular, color)).wrap());
    }

    if !running {
        form::list(ui, p, |l| {
            l.row(s.apps_start_first, Some(s.apps_start_first_hint), |_| {});
        });
        return;
    }

    let apps = app.model.apps.clone();
    let mut launch_target: Option<String> = None;

    if apps.is_empty() {
        form::list(ui, p, |l| {
            l.row(s.apps_empty, Some(s.apps_empty_hint), |r: &mut Row| {
                if r.tinted(s.apps_refresh, true) {
                    want_refresh = true;
                }
            });
        });
    } else {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 12.0);
        form::list(ui, p, |l| {
            for a in &apps {
                let sub = if a.version.is_empty() {
                    a.bundle_id.clone()
                } else {
                    format!("{} · v{}", a.bundle_id, a.version)
                };
                let target = if a.bundle_id.is_empty() {
                    a.path.clone()
                } else {
                    a.bundle_id.clone()
                };
                l.row(&a.name, Some(&sub), |r: &mut Row| {
                    if r.tinted(s.apps_launch, true) {
                        launch_target = Some(target.clone());
                    }
                });
            }
        });
    }

    if want_refresh {
        app.act(Action::RefreshApps);
    }
    if want_sync {
        app.act(Action::SyncStartMenuApps);
    }
    if let Some(path) = want_install {
        app.act(Action::InstallGuestApp(path));
    }
    if let Some(target) = launch_target {
        app.act(Action::LaunchGuestApp(target));
    }
    let _ = kit::Weight::Regular;
}

/// Native Windows file picker for `.dmg` / `.pkg` macOS installers.
#[cfg(windows)]
fn pick_installer_file() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let ps = "Add-Type -AssemblyName System.Windows.Forms;\
              $d = New-Object System.Windows.Forms.OpenFileDialog;\
              $d.Title = 'Select macOS Installer (.dmg / .pkg)';\
              $d.Filter = 'macOS Installers (*.dmg;*.pkg)|*.dmg;*.pkg|All files (*.*)|*.*';\
              if ($d.ShowDialog() -eq 'OK') { [Console]::Out.Write($d.FileName) }";
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-STA", "-WindowStyle", "Hidden", "-Command", ps])
        .creation_flags(NO_WINDOW)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}
