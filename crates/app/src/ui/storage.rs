// SPDX-License-Identifier: GPL-2.0-only
//! 存储 (canvas: Storage, NewDisk): the system disk (a VHDX), where it is and what it takes, snapshots; the sheet that
//! makes a new blank disk for Apple's installer. Task G3 carries the actions out (virtdisk, `wsl --mount`).
use egui::{CornerRadius, Frame, Margin, Ui};

use super::widgets::{self, bytes};
use crate::app::App;
use crate::i18n::t;
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    widgets::text(ui, s.storage_sub, 13.0, p.text2);
    ui.horizontal(|ui| {
        widgets::title(ui, s.nav_storage, 26.0, p.text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::capsule(ui, p, s.new_disk, true, true).clicked() {
                app.state.new_disk = true;
            }
            widgets::small_button(ui, p, s.show_in_explorer, app.model.storage.disk.is_some());
        });
    });
    ui.add_space(8.0);
    if app.state.new_disk {
        new_disk_sheet(ui, app, p);
        return;
    }
    let m = &app.model;
    let d = m.storage.disk.as_ref();
    widgets::card(ui, p, |ui| {
        widgets::title(ui, "Macintosh HD", 20.0, p.text);
        widgets::text(ui, d.map(|d| d.path.as_str()).unwrap_or(s.unknown), 12.0, p.text2);
        if let Some(u) = m.disk_usage {
            let used: u64 = u[..4].iter().sum();
            widgets::text(
                ui,
                format!("{} {} · {} {}", s.in_macos_used, bytes(used), s.of, bytes(used + u[4])),
                12.0,
                p.text2,
            );
            ui.horizontal(|ui| {
                for (name, v) in [
                    ("macOS", u[0]),
                    ("Apps", u[1]),
                    ("Docs", u[2]),
                    ("…", u[3]),
                    (s.free, u[4]),
                ] {
                    widgets::value_cell(ui, p, name, &bytes(v), None);
                    ui.add_space(12.0);
                }
            });
        }
    });
    ui.add_space(10.0);
    ui.columns(2, |cols| {
        widgets::titled_card(&mut cols[0], p, s.disk_file, None, |ui| {
            let dir = d.map(|d| d.path.rsplit_once('\\').map(|x| x.0).unwrap_or(&d.path).to_string());
            widgets::row(ui, p, s.location, Some(s.move_hint), |ui| {
                widgets::small_button(ui, p, s.move_, d.is_some());
                widgets::text(ui, dir.as_deref().unwrap_or(s.unknown), 12.0, p.text);
            });
            widgets::row(ui, p, s.kind, Some(s.kind_hint), |ui| {
                let sel = if d.map(|d| d.sparse).unwrap_or(true) { 0 } else { 1 };
                widgets::segmented(ui, p, s.kind, &[s.sparse, s.fixed], sel);
            });
            let host = m
                .storage
                .host
                .as_ref()
                .map(|h| format!("{} {} {}", h.drive, s.free_on, bytes(h.free_bytes)));
            widgets::row(ui, p, s.on_windows, host.as_deref(), |ui| {
                widgets::strong(
                    ui,
                    d.map(|d| bytes(d.used_bytes)).unwrap_or_else(|| s.unknown.into()),
                    13.0,
                    p.text,
                );
            });
            widgets::row(ui, p, s.max_size, None, |ui| {
                widgets::small_button(ui, p, s.grow, d.is_some());
                widgets::strong(
                    ui,
                    d.map(|d| bytes(d.size_bytes)).unwrap_or_else(|| s.unknown.into()),
                    13.0,
                    p.text,
                );
            });
            widgets::row(ui, p, s.reclaim, Some(s.reclaim_hint), |ui| {
                widgets::small_button(ui, p, s.compact, d.map(|d| d.sparse).unwrap_or(false));
            });
            if let Some(w) = m.storage.host_warning() {
                widgets::text(ui, format!("{w:?}"), 12.0, p.red);
            }
        });
        widgets::titled_card(&mut cols[1], p, s.snapshots, None, |ui| {
            let mut auto = m.snapshots.as_ref().map(|x| x.0).unwrap_or(false);
            if let Some((_, list)) = &m.snapshots {
                for snap in list {
                    widgets::row(
                        ui,
                        p,
                        &snap.name,
                        Some(&format!("{} · {}", snap.when, bytes(snap.size_bytes))),
                        |ui| {
                            widgets::small_button(ui, p, s.restore, true);
                        },
                    );
                }
            }
            widgets::row(ui, p, s.auto_snapshots, Some(s.auto_snapshots_hint), |ui| {
                widgets::switch(ui, p, s.auto_snapshots, &mut auto);
            });
            widgets::text(ui, s.snapshot_note, 11.0, p.text2);
        });
    });
}

fn new_disk_sheet(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let host = app.model.storage.host.as_ref();
    Frame::new()
        .fill(p.card)
        .corner_radius(CornerRadius::same(22))
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.response()
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, s.new_disk));
            widgets::title(ui, s.new_disk, 20.0, p.text);
            widgets::text(ui, s.new_disk_intro, 12.0, p.text2);
            ui.add_space(8.0);
            let dir = app
                .model
                .storage
                .disk
                .as_ref()
                .map(|d| d.path.rsplit_once('\\').map(|x| x.0.to_string()).unwrap_or_default())
                .unwrap_or_default();
            let free = host.map(|h| format!("NTFS · {} {}", s.free_on, bytes(h.free_bytes)));
            widgets::row(ui, p, s.location, free.as_deref(), |ui| {
                widgets::small_button(ui, p, s.choose, true);
                widgets::text(ui, &dir, 12.0, p.text);
            });
            widgets::row(ui, p, s.file_name, None, |ui| {
                widgets::text(ui, format!("{} 2.vhdx", s.mac_name), 12.0, p.text);
            });
            widgets::row(ui, p, s.size, Some(s.size_hint), |ui| {
                widgets::strong(ui, "256 GB", 13.0, p.text);
            });
            ui.columns(2, |cols| {
                for (col, (title, sub, pros, con)) in cols.iter_mut().zip([
                    (s.sparse, s.sparse_title, [s.sparse_p1, s.sparse_p2], s.sparse_m1),
                    (s.fixed, s.fixed_title, [s.fixed_p1, s.fixed_p2], s.fixed_m1),
                ]) {
                    widgets::card(col, p, |ui| {
                        widgets::strong(ui, title, 13.0, p.text);
                        widgets::text(ui, sub, 11.0, p.text2);
                        for pro in pros {
                            widgets::text(ui, format!("+ {pro}"), 11.5, p.green_text);
                        }
                        widgets::text(ui, format!("− {con}"), 11.5, p.red);
                    });
                }
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::capsule(ui, p, s.create, true, true);
                if widgets::capsule(ui, p, s.cancel, false, true).clicked() {
                    app.state.new_disk = false;
                }
            });
        });
}
