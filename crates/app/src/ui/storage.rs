// SPDX-License-Identifier: GPL-2.0-only
//! 存储 (canvas: Storage, NewDisk): the system disk (a VHDX), where it is and what it takes, snapshots; the sheet that
//! makes a new blank disk for Apple's installer. Task G3 carries the actions out (virtdisk, `wsl --mount`).
use egui::{CornerRadius, Frame, Margin, Ui};

use super::widgets::{self, bytes};
use crate::app::App;
use crate::i18n::{t, Strings};
use crate::model::Action;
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
    if app.state.new_disk_form.dir.is_empty() {
        // the current disk's folder, else the user's Beringia folder
        app.state.new_disk_form.dir = app
            .model
            .storage
            .disk
            .as_ref()
            .and_then(|d| d.path.rsplit_once('\\').map(|x| x.0.to_string()))
            .or_else(|| std::env::var("USERPROFILE").ok().map(|h| format!("{h}\\Beringia")))
            .unwrap_or_default();
    }
    let f = app.state.new_disk_form.clone();
    let name = new_disk_name(&f.dir, s);
    let problem = check_new_disk(app, &f);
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
            widgets::row(ui, p, s.location, problem.as_deref(), |ui| {
                if widgets::small_button(ui, p, s.choose, true).clicked() {
                    if let Some(d) = pick_folder() {
                        app.state.new_disk_form.dir = d;
                    }
                }
                widgets::text(ui, &f.dir, 12.0, p.text);
            });
            widgets::row(ui, p, s.file_name, None, |ui| {
                widgets::text(ui, &name, 12.0, p.text);
            });
            widgets::row(ui, p, s.size, Some(s.size_hint), |ui| {
                for gib in [1024u64, 512, 256, 128] {
                    let label = if gib >= 1024 {
                        format!("{} TB", gib / 1024)
                    } else {
                        format!("{gib} GB")
                    };
                    if widgets::small_button(ui, p, &label, f.size_gib != gib).clicked() {
                        app.state.new_disk_form.size_gib = gib;
                    }
                }
            });
            ui.columns(2, |cols| {
                for (col, (sparse, title, sub, pros, con)) in cols.iter_mut().zip([
                    (true, s.sparse, s.sparse_title, [s.sparse_p1, s.sparse_p2], s.sparse_m1),
                    (false, s.fixed, s.fixed_title, [s.fixed_p1, s.fixed_p2], s.fixed_m1),
                ]) {
                    let chosen = f.sparse == sparse;
                    let r = widgets::card(col, p, |ui| {
                        widgets::strong(
                            ui,
                            if chosen {
                                format!("✓ {title}")
                            } else {
                                title.to_string()
                            },
                            13.0,
                            p.text,
                        );
                        widgets::text(ui, sub, 11.0, p.text2);
                        for pro in pros {
                            widgets::text(ui, format!("+ {pro}"), 11.5, p.green_text);
                        }
                        widgets::text(ui, format!("− {con}"), 11.5, p.red);
                        ui.interact(ui.min_rect(), ui.scope_id().with(title), egui::Sense::click())
                    });
                    if r.clicked() {
                        app.state.new_disk_form.sparse = sparse;
                    }
                }
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = !f.dir.is_empty()
                    && app
                        .state
                        .new_disk_form
                        .checked
                        .as_ref()
                        .is_some_and(|(_, why)| why.is_none());
                if widgets::capsule(ui, p, s.create, true, ok).clicked() {
                    let path = format!("{}\\{}", f.dir.trim_end_matches('\\'), name);
                    app.act(Action::CreateDisk {
                        path,
                        size: f.size_gib << 30,
                        sparse: f.sparse,
                    });
                    app.state.new_disk = false;
                }
                if widgets::capsule(ui, p, s.cancel, false, true).clicked() {
                    app.state.new_disk = false;
                }
            });
        });
}

/// "macOS.vhdx", or "macOS 2.vhdx" … when that file is there already.
fn new_disk_name(dir: &str, s: &Strings) -> String {
    let base = s.mac_name;
    (1..100)
        .map(|n| {
            if n == 1 {
                format!("{base}.vhdx")
            } else {
                format!("{base} {n}.vhdx")
            }
        })
        .find(|f| !std::path::Path::new(dir).join(f).exists())
        .unwrap_or_else(|| format!("{base}.vhdx"))
}

/// The folder's check (disk::check_location) when the choices changed; the text the location row shows.
fn check_new_disk(app: &mut App, f: &crate::app::NewDiskForm) -> Option<String> {
    let s = t(app.state.lang);
    let key = (f.dir.clone(), f.size_gib, f.sparse);
    if app.state.new_disk_form.checked.as_ref().map(|(k, _)| k) != Some(&key) {
        let why = location_problem(&f.dir, f.size_gib << 30, f.sparse, s);
        app.state.new_disk_form.checked = Some((key, why));
    }
    match &app.state.new_disk_form.checked {
        Some((_, Some(why))) => Some(why.clone()),
        _ => app
            .model
            .storage
            .host
            .as_ref()
            .map(|h| format!("{} {}", s.loc_ok, bytes(h.free_bytes))),
    }
}

/// What the golden image holds (the sparse disk's first size): 37 GiB for 26.0's and 26.5.1's.
#[cfg(windows)]
const GOLDEN_BYTES: u64 = 37 << 30;

#[cfg(windows)]
fn location_problem(dir: &str, size: u64, sparse: bool, s: &Strings) -> Option<String> {
    use crate::disk::{check_location, location, Problem};
    let p = std::path::Path::new(dir);
    // a folder still to be made is checked where it would be made
    let at = p.ancestors().find(|a| a.exists()).unwrap_or(p);
    location(at)
        .and_then(|l| {
            check_location(&l, size, sparse, GOLDEN_BYTES).map_err(|e| match e {
                Problem::FileSystem(fs) => format!("{} {fs}", s.loc_fs),
                Problem::Compressed => s.loc_compressed.to_string(),
                Problem::Encrypted => s.loc_encrypted.to_string(),
                Problem::NoRoom { need, free } => {
                    format!("{} {}, {} {}", s.loc_no_room, bytes(need), s.free_on, bytes(free))
                }
            })
        })
        .err()
}

#[cfg(not(windows))]
fn location_problem(_dir: &str, _size: u64, _sparse: bool, _s: &Strings) -> Option<String> {
    None
}

/// Windows' folder picker (IFileOpenDialog, folders only); None if cancelled.
#[cfg(windows)]
fn pick_folder() -> Option<String> {
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    // SAFETY: COM is initialized on the window's thread (winit, OLE); the dialog is modal to it
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let o = d.GetOptions().ok()?;
        d.SetOptions(o | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        d.Show(None).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

#[cfg(not(windows))]
fn pick_folder() -> Option<String> {
    None
}
