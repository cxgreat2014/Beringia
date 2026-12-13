// SPDX-License-Identifier: GPL-2.0-only
//! 安装与更新 (canvas: Updates): macOS comes from Apple and Apple's installer installs it; Beringia runs it. Task G5
//! carries the actions out.
use egui::Ui;

use super::widgets::{self, bytes};
use crate::app::App;
use crate::i18n::t;
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    widgets::text(ui, s.updates_sub, 13.0, p.text2);
    widgets::title(ui, s.nav_updates, 26.0, p.text);
    ui.add_space(8.0);
    let u = app.model.updates.clone();
    if let Some(a) = u.as_ref().and_then(|u| u.macos_available.as_ref()) {
        widgets::card(ui, p, |ui| {
            widgets::strong(ui, s.update_available, 12.0, p.accent);
            widgets::title(ui, format!("macOS {} ({})", a.version, a.build), 20.0, p.text);
            let eta = a
                .eta_s
                .map(|e| format!(" · {} min", e.div_ceil(60)))
                .unwrap_or_default();
            widgets::text(
                ui,
                format!("{} / {}{eta}", bytes(a.downloaded_bytes), bytes(a.total_bytes)),
                12.0,
                p.text2,
            );
            let frac = if a.total_bytes > 0 {
                a.downloaded_bytes as f32 / a.total_bytes as f32
            } else {
                0.0
            };
            ui.add(egui::ProgressBar::new(frac).fill(p.accent).desired_height(6.0));
            widgets::text(ui, s.update_note, 11.5, p.text2);
            ui.horizontal(|ui| {
                widgets::small_button(ui, p, s.pause, true);
                widgets::text(ui, s.whats_new, 12.0, p.link);
            });
        });
        ui.add_space(10.0);
    }
    let mut toggles = u.clone();
    ui.columns(2, |cols| {
        widgets::titled_card(&mut cols[0], p, "Beringia", None, |ui| {
            let v = u
                .as_ref()
                .map(|u| u.beringia_version.clone())
                .unwrap_or_else(|| s.unknown.into());
            widgets::row(ui, p, s.current_version, None, |ui| {
                widgets::strong(ui, v, 13.0, p.text);
            });
            let st = u
                .as_ref()
                .map(|u| {
                    if u.beringia_up_to_date {
                        s.up_to_date
                    } else {
                        s.update_available
                    }
                })
                .unwrap_or(s.unknown);
            widgets::row(ui, p, s.status, None, |ui| {
                widgets::strong(ui, st, 13.0, p.text);
            });
            if let Some(t) = toggles.as_mut() {
                widgets::row(ui, p, s.auto_check, None, |ui| {
                    widgets::switch(ui, p, s.auto_check, &mut t.auto_check);
                });
            }
        });
        widgets::titled_card(&mut cols[1], p, "macOS", None, |ui| {
            let v = app
                .model
                .machine
                .version
                .as_ref()
                .map(|(v, b)| format!("{v} ({b})"))
                .unwrap_or_else(|| s.unknown.into());
            widgets::row(ui, p, s.current_version, None, |ui| {
                widgets::strong(ui, v, 13.0, p.text);
            });
            if let Some(t) = toggles.as_mut() {
                widgets::row(ui, p, s.auto_download, None, |ui| {
                    widgets::switch(ui, p, s.auto_download, &mut t.auto_download);
                });
                widgets::row(ui, p, s.snapshot_before, None, |ui| {
                    widgets::switch(ui, p, s.snapshot_before, &mut t.snapshot_before);
                });
            }
        });
    });
    ui.add_space(10.0);
    widgets::titled_card(ui, p, s.reinstall, Some(s.reinstall_hint), |ui| {
        for (n, (title, hint)) in [
            (s.step1, s.step1_hint),
            (s.step2, s.step2_hint),
            (s.step3, s.step3_hint),
        ]
        .iter()
        .enumerate()
        {
            ui.horizontal(|ui| {
                widgets::strong(ui, format!("{}", n + 1), 13.0, p.accent);
                ui.vertical(|ui| {
                    widgets::strong(ui, *title, 13.0, p.text);
                    widgets::text(ui, *hint, 11.5, p.text2);
                });
            });
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::capsule(ui, p, s.continue_, true, true);
        });
    });
}
