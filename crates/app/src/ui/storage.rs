// SPDX-License-Identifier: GPL-2.0-only
//! 存储 (canvas: Storage, NewDisk): the system disk (a VHDX), where it is and what it takes, snapshots; the sheet that
//! makes a new blank disk for Apple's installer. Task G3 carries the actions out (virtdisk, `wsl --mount`).
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::form::{self, Row};
use super::icons::{self, Icon};
use super::kit::{self, Weight};
use super::widgets::bytes;
use crate::app::App;
use crate::i18n::{t, Strings};
use crate::model::Action;
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let win_disk_path = app
        .model
        .storage
        .disk
        .as_ref()
        .filter(|d| !d.path.ends_with("(WSL)"))
        .map(|d| d.path.clone());
    let has_win_disk = win_disk_path.is_some();
    form::head(ui, p, s.storage_sub, s.nav_storage, |ui, head| {
        let (r, rect) = form::head_button(ui, p, head.right(), head.center().y, s.new_disk, true, true);
        if r.clicked() {
            app.state.new_disk = true;
        }
        let (exp, _) = form::head_button(
            ui,
            p,
            rect.left() - 8.0,
            head.center().y,
            s.show_in_explorer,
            false,
            has_win_disk,
        );
        if exp.clicked() {
            if let Some(path) = win_disk_path.as_deref() {
                reveal_in_explorer(path);
            }
        }
    });
    disk_card(ui, app, p, s);
    let m = &app.model;
    let d = m.storage.disk.as_ref();
    let is_vhdx = d.is_some_and(|d| !d.path.ends_with("(WSL)"));
    let mut auto = m.snapshots.as_ref().map(|x| x.0).unwrap_or(false);
    let off = matches!(m.machine.power, crate::model::machine::Power::Off { .. });
    let mut act: Option<Action> = None;
    let mut grow = false;
    let mut cols = form::columns(ui, 1.15 / 2.15);
    cols.left(ui, |ui| {
        form::section(ui, p, s.disk_file, None, |l| {
            let dir = d.map(|d| d.path.rsplit_once('\\').map(|x| x.0).unwrap_or(&d.path).to_string());
            l.row(s.location, Some(s.move_hint), |r: &mut Row| {
                if r.tinted(s.move_, is_vhdx && off) {
                    if let Some(dir) = pick_folder() {
                        act = Some(Action::MoveDisk(dir));
                    }
                }
                r.value(dir.as_deref().unwrap_or(s.unknown), 12.0, Weight::Regular, p.text2);
            });
            l.row(s.kind, Some(s.kind_hint), |r: &mut Row| {
                let sel = if d.map(|d| d.sparse).unwrap_or(true) { 0 } else { 1 };
                r.segmented(s.kind, &[s.sparse, s.fixed], sel);
            });
            let host = m
                .storage
                .host
                .as_ref()
                .map(|h| format!("{} {} {}", h.drive, s.free_on, bytes(h.free_bytes)));
            l.row(s.on_windows, host.as_deref(), |r: &mut Row| {
                let v = d.map(|d| bytes(d.used_bytes)).unwrap_or_else(|| s.unknown.into());
                r.value(&v, 13.0, Weight::Semibold, p.text);
            });
            l.row(s.max_size, None, |r: &mut Row| {
                if r.tinted(s.grow, is_vhdx && off) {
                    grow = true;
                }
                let v = d.map(|d| bytes(d.size_bytes)).unwrap_or_else(|| s.unknown.into());
                r.value(&v, 13.0, Weight::Semibold, p.text);
            });
            l.row(s.reclaim, Some(s.reclaim_hint), |r: &mut Row| {
                if r.tinted(s.compact, is_vhdx && off && d.map(|d| d.sparse).unwrap_or(false)) {
                    act = Some(Action::CompactDisk);
                }
            });
        });
        if let Some(w) = m.storage.host_warning() {
            let text = match w {
                crate::model::storage::DiskWarning::Full { drive } => format!("{drive} {}", s.disk_full),
                crate::model::storage::DiskWarning::Low { drive, free_bytes } => {
                    format!("{drive} {} {}", s.free_on, bytes(free_bytes))
                }
            };
            ui.label(kit::rich(text, 12.0, Weight::Semibold, p.red_text));
        }
    });
    cols.right(ui, |ui| {
        form::section(ui, p, s.snapshots, Some(s.snapshot_note), |l| {
            if let Some((_, list)) = &m.snapshots {
                for snap in list {
                    let name = snapshot_name(s, snap);
                    let sub = if snap.kind == "manual" {
                        snap.when.clone()
                    } else {
                        format!("{} · {}", snap.when, s.auto_tag)
                    };
                    // the canvas's row: name, when, size, 恢复; 删除 is in its context menu
                    let resp = l.row_with(&name, Some(&sub), Weight::Semibold, |r: &mut Row| {
                        if r.tinted(s.restore, off) {
                            act = Some(Action::RestoreSnapshot(snap.id.clone()));
                        }
                        r.value(&bytes(snap.size_bytes), 12.0, Weight::Regular, p.text2);
                    });
                    resp.context_menu(|ui| {
                        let b = ui.add_enabled(off, egui::Button::new(s.delete));
                        if !off {
                            b.clone().on_disabled_hover_text(s.off_only);
                        }
                        if b.clicked() {
                            act = Some(Action::DeleteSnapshot(snap.id.clone()));
                            ui.close();
                        }
                    });
                }
            }
            // a snapshot is taken with macOS off: the row is there only then (the canvas's running storage has none)
            if off {
                l.row(s.take_snapshot, Some(s.snapshot_note_short), |r: &mut Row| {
                    if r.tinted(s.take, is_vhdx) {
                        act = Some(Action::TakeSnapshot);
                    }
                });
            }
            l.row(s.auto_snapshots, Some(s.auto_snapshots_hint), |r: &mut Row| {
                if r.switch(s.auto_snapshots, &mut auto) {
                    act = Some(Action::SetAutoSnapshots(auto));
                }
            });
        });
    });
    cols.end(ui);
    if grow {
        app.state.grow = app.model.storage.disk.as_ref().map(|d| (d.size_bytes >> 30).max(128));
    }
    match act {
        // restoring discards what was written since: the sheet asks first
        Some(Action::RestoreSnapshot(id)) => app.state.confirm_restore = Some(id),
        Some(a) => app.act(a),
        None => {}
    }
    if app.state.new_disk {
        new_disk_sheet(ui, app, p);
    }
    if app.state.confirm_restore.is_some() {
        restore_sheet(ui, app, p);
    }
    if app.state.grow.is_some() {
        grow_sheet(ui, app, p);
    }
}

/// 扩容: the new size (from the disk's up to 2 TB, 32 GB steps), refused while there are snapshots.
fn grow_sheet(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let Some(mut gib) = app.state.grow else { return };
    let now = app.model.storage.disk.as_ref().map(|d| d.size_bytes >> 30).unwrap_or(0);
    let snaps = app.model.snapshots.as_ref().is_some_and(|(_, l)| !l.is_empty());
    let screen = ui.ctx().content_rect();
    let width = 560.0;
    egui::Area::new(egui::Id::unique("grow-sheet"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_CENTER)
        .fixed_pos(screen.center())
        .show(ui.ctx(), |ui| {
            ui.painter().with_clip_rect(screen).rect_filled(
                screen,
                CornerRadius::same(26),
                Color32::from_rgba_unmultiplied(30, 30, 40, 71),
            );
            let top = ui.cursor().min;
            let bg = kit::slot(ui);
            let inner = Rect::from_min_size(top + Vec2::new(24.0, 22.0), Vec2::new(width - 48.0, 2_000.0));
            let bottom = kit::place(ui, inner, |ui| {
                ui.response()
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, s.grow_title));
                let a = kit::label_at(ui, ui.cursor().min, kit::rich(s.grow_title, 20.0, Weight::Bold, p.text));
                let b = kit::label_wrapped(
                    ui,
                    Pos2::new(a.left(), a.bottom() + 4.0),
                    inner.width(),
                    kit::rich(
                        if snaps { s.grow_has_snapshots } else { s.grow_body },
                        12.0,
                        Weight::Regular,
                        if snaps { p.red_text } else { p.text2 },
                    ),
                );
                ui.allocate_rect(
                    Rect::from_min_max(a.min, Pos2::new(inner.right(), b.bottom() + 14.0)),
                    Sense::hover(),
                );
                form::list(ui, p, |l| {
                    l.row(
                        s.new_size,
                        Some(&format!("{} {}", s.max_size, size_text(now))),
                        |r: &mut Row| {
                            // from the disk's size up to 2 TB, 32 GB steps
                            let lo = now.max(64) as f32;
                            let hi = 2048f32.max(lo + 32.0);
                            let mut v = (gib as f32 - lo) / (hi - lo);
                            if r.slider(s.new_size, &mut v, 0, &size_text(gib)) {
                                gib = ((((lo + v * (hi - lo)) / 32.0).round() * 32.0) as u64).clamp(now, 2048);
                            }
                        },
                    );
                });
                ui.add_space(16.0);
                let row = Rect::from_min_size(ui.cursor().min, Vec2::new(inner.width(), 32.0));
                let ok = !snaps && gib > now;
                let (yes, yr) = form::sheet_button(ui, p, row.right(), row.center().y, s.grow_do, ok);
                if yes.clicked() && ok {
                    app.act(Action::GrowDisk(gib << 30));
                    app.state.grow = None;
                    return row.bottom();
                }
                let (no, _) = form::head_button(ui, p, yr.left() - 10.0, row.center().y, s.cancel, false, true);
                if no.clicked() {
                    app.state.grow = None;
                    return row.bottom();
                }
                ui.allocate_rect(row, Sense::hover());
                app.state.grow = Some(gib);
                row.bottom()
            });
            let card = Rect::from_min_max(top, Pos2::new(top.x + width, bottom + 22.0));
            // the area is centred by its size: the whole card's, padding included
            ui.expand_to_include_rect(card);
            kit::fill_slot(
                ui,
                bg,
                card,
                22.0,
                p.sheet,
                Some(kit::shadow(30, 70, Color32::from_black_alpha(77))),
            );
            ui.painter().rect_stroke(
                card,
                CornerRadius::same(22),
                Stroke::new(0.5, p.control_ring),
                egui::StrokeKind::Outside,
            );
        });
}

/// A snapshot's name: a demo's own, else by its kind.
fn snapshot_name(s: &Strings, snap: &crate::backend::Snapshot) -> String {
    if !snap.name.is_empty() {
        return snap.name.clone();
    }
    match snap.kind.as_str() {
        "daily" => s.snap_daily,
        "update" => s.snap_update,
        _ => s.snap_manual,
    }
    .to_string()
}

/// 恢复: what it discards, and the user's yes.
fn restore_sheet(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let Some(id) = app.state.confirm_restore.clone() else {
        return;
    };
    let name = app
        .model
        .snapshots
        .as_ref()
        .and_then(|(_, l)| l.iter().find(|x| x.id == id))
        .map(|x| format!("{} {}", snapshot_name(s, x), x.when))
        .unwrap_or_default();
    let title = s.restore_title.replace("{}", &name);
    let screen = ui.ctx().content_rect();
    let width = 520.0;
    egui::Area::new(egui::Id::unique("restore-sheet"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_CENTER)
        .fixed_pos(screen.center())
        .show(ui.ctx(), |ui| {
            ui.painter().with_clip_rect(screen).rect_filled(
                screen,
                CornerRadius::same(26),
                Color32::from_rgba_unmultiplied(30, 30, 40, 71),
            );
            let top = ui.cursor().min;
            let bg = kit::slot(ui);
            let inner = Rect::from_min_size(top + Vec2::new(24.0, 22.0), Vec2::new(width - 48.0, 2_000.0));
            let bottom = kit::place(ui, inner, |ui| {
                ui.response()
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, &title));
                let a = kit::label_wrapped(
                    ui,
                    ui.cursor().min,
                    inner.width(),
                    kit::rich(&title, 18.0, Weight::Bold, p.text),
                );
                let b = kit::label_wrapped(
                    ui,
                    Pos2::new(a.left(), a.bottom() + 6.0),
                    inner.width(),
                    kit::rich(s.restore_body, 12.0, Weight::Regular, p.text2),
                );
                let row = Rect::from_min_size(
                    Pos2::new(inner.left(), b.bottom() + 18.0),
                    Vec2::new(inner.width(), 32.0),
                );
                let (yes, yr) = form::sheet_button(ui, p, row.right(), row.center().y, s.restore, true);
                if yes.clicked() {
                    app.act(Action::RestoreSnapshot(id.clone()));
                    app.state.confirm_restore = None;
                }
                let (no, _) = form::head_button(ui, p, yr.left() - 10.0, row.center().y, s.cancel, false, true);
                if no.clicked() {
                    app.state.confirm_restore = None;
                }
                ui.allocate_rect(Rect::from_min_max(a.min, row.max), Sense::hover());
                row.bottom()
            });
            let card = Rect::from_min_max(top, Pos2::new(top.x + width, bottom + 22.0));
            // the area is centred by its size: the whole card's, padding included
            ui.expand_to_include_rect(card);
            kit::fill_slot(
                ui,
                bg,
                card,
                22.0,
                p.sheet,
                Some(kit::shadow(30, 70, Color32::from_black_alpha(77))),
            );
            ui.painter().rect_stroke(
                card,
                CornerRadius::same(22),
                Stroke::new(0.5, p.control_ring),
                egui::StrokeKind::Outside,
            );
        });
}

/// The system disk (canvas section 系统盘: padding 18 22, gap 12): its icon, name and file, the kind chip and
/// what macOS uses, the usage bar (20 high, radius 6, 2 apart) and its legend.
fn disk_card(ui: &mut Ui, app: &App, p: &Palette, s: &Strings) {
    let m = &app.model;
    let d = m.storage.disk.as_ref();
    let w = ui.available_width();
    let top = ui.cursor().min;
    let bg = kit::slot(ui);
    let inner_x = top.x + 22.0;
    let inner_w = w - 44.0;
    let mut y = top.y + 18.0;
    // the head row: icon 44, gap 14, name 17/700 and the path 12
    let icon = Rect::from_min_size(Pos2::new(inner_x, y), Vec2::splat(44.0));
    ui.painter().rect_filled(icon, CornerRadius::same(12), p.drive_icon_bg);
    icons::paint_at(ui, Icon::Drive, 1.8, icon.center(), 22.0, p.drive_icon);
    let name = kit::label_at(
        ui,
        Pos2::new(icon.right() + 14.0, icon.center().y - 18.0),
        kit::rich("Macintosh HD", 17.0, Weight::Bold, p.text),
    );
    let path = d.map(|d| d.path.clone()).unwrap_or_else(|| s.unknown.into());
    kit::label_at(
        ui,
        Pos2::new(name.left(), name.bottom() + 2.0),
        kit::rich(path, 12.0, Weight::Regular, p.text2),
    );
    // at the right: what macOS uses, then the kind chip
    let usage = m.disk_usage.or_else(|| {
        d.filter(|d| d.size_bytes > 0).map(|d| {
            let used = d.used_bytes.min(d.size_bytes);
            [used, 0, 0, 0, d.size_bytes.saturating_sub(used)]
        })
    });
    let mut right = inner_x + inner_w;
    if let Some(u) = usage {
        let used: u64 = u[..4].iter().sum();
        let l = kit::rich(
            format!("{} {}，{} {}", s.in_macos_used, bytes(used), s.of, bytes(used + u[4])),
            13.0,
            Weight::Regular,
            p.text2,
        );
        let sz = kit::measure(ui, l.clone());
        kit::label_at(ui, Pos2::new(right - sz.x, icon.center().y - sz.y / 2.0), l);
        right -= sz.x + 14.0;
    }
    if let Some(d) = d {
        let l = kit::rich(
            if d.sparse { s.sparse_chip } else { s.fixed_chip },
            12.0,
            Weight::Semibold,
            p.tint_text,
        );
        let sz = kit::measure(ui, l.clone());
        let chip = Rect::from_min_size(
            Pos2::new(right - sz.x - 20.0, icon.center().y - 12.0),
            Vec2::new(sz.x + 20.0, 24.0),
        );
        ui.painter().rect_filled(chip, CornerRadius::same(12), p.tint_bg);
        kit::label_at(ui, Pos2::new(chip.left() + 10.0, chip.center().y - sz.y / 2.0), l);
    }
    y = icon.bottom() + 12.0;
    if let Some(u) = usage {
        let total = u.iter().sum::<u64>().max(1) as f32;
        let bar = Rect::from_min_size(Pos2::new(inner_x, y), Vec2::new(inner_w, 20.0));
        ui.painter().rect_filled(bar, CornerRadius::same(6), p.track);
        let colors = [p.text3, p.accent, p.orange, p.purple];
        let painter = ui.painter_at(bar);
        let mut x = bar.left();
        let clip = egui::epaint::RectShape::filled(bar, CornerRadius::same(6), Color32::TRANSPARENT);
        let _ = clip;
        for (i, c) in colors.iter().enumerate() {
            let w = bar.width() * u[i] as f32 / total;
            if w <= 0.0 {
                continue;
            }
            let seg = Rect::from_min_size(Pos2::new(x, bar.top()), Vec2::new(w, 20.0));
            let rounding = CornerRadius {
                nw: if i == 0 { 6 } else { 0 },
                sw: if i == 0 { 6 } else { 0 },
                ne: 0,
                se: 0,
            };
            painter.rect_filled(seg, rounding, *c);
            x += w + 2.0;
        }
        y = bar.bottom() + 12.0;
        // the legend: gap 22, dots 9
        let mut lx = inner_x;
        let names = [
            ("macOS", colors[0]),
            (s.apps, colors[1]),
            (s.docs, colors[2]),
            (s.other, colors[3]),
            (s.free, p.track),
        ];
        let mut lh: f32 = 0.0;
        for (i, (n, c)) in names.iter().enumerate() {
            let nl = kit::rich(*n, 12.0, Weight::Regular, p.text);
            let nsz = kit::measure(ui, nl.clone());
            kit::dot(ui, Pos2::new(lx + 4.5, y + nsz.y / 2.0), 9.0, *c);
            ui.painter().circle_stroke(
                Pos2::new(lx + 4.5, y + nsz.y / 2.0),
                4.5,
                Stroke::new(0.5, p.control_ring),
            );
            let nr = kit::label_at(ui, Pos2::new(lx + 15.0, y), nl);
            let vr = kit::label_at(
                ui,
                Pos2::new(nr.right() + 6.0, y),
                kit::rich(bytes(u[i]), 12.0, Weight::Regular, p.text2),
            );
            lx = vr.right() + 22.0;
            lh = lh.max(nsz.y);
        }
        y += lh;
    }
    let card = Rect::from_min_max(top, Pos2::new(top.x + w, y + 18.0));
    kit::fill_slot(ui, bg, card, 22.0, p.card, Some(kit::shadow(2, 16, p.card_shadow)));
    ui.allocate_rect(card, Sense::hover());
}

/// The sheet over the window (canvas NewDisk: the window dimmed, a 600-wide dialog in its middle, padding 22 24,
/// gap 16): the place, the file's name and its size; the two kinds as cards; the check, 取消 and 创建.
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
    let screen = ui.ctx().content_rect();
    // 600 of content, padding 24 at the sides: centred on the window
    let width = 648.0;
    egui::Area::new(egui::Id::unique("new-disk-sheet"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_CENTER)
        .fixed_pos(screen.center())
        .show(ui.ctx(), |ui| {
            // the dim over the window, under the sheet (same layer, painted first)
            ui.painter().with_clip_rect(screen).rect_filled(
                screen,
                CornerRadius::same(26),
                Color32::from_rgba_unmultiplied(30, 30, 40, 71),
            );
            let top = ui.cursor().min;
            let bg = kit::slot(ui);
            let inner = Rect::from_min_size(top + Vec2::new(24.0, 22.0), Vec2::new(width - 48.0, 2_000.0));
            let bottom = kit::place(ui, inner, |ui| {
                ui.response()
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, s.new_disk));
                let a = kit::label_at(ui, ui.cursor().min, kit::rich(s.new_disk, 20.0, Weight::Bold, p.text));
                let b = kit::label_wrapped(
                    ui,
                    Pos2::new(a.left(), a.bottom() + 4.0),
                    inner.width(),
                    kit::rich(s.new_disk_intro, 12.0, Weight::Regular, p.text2),
                );
                ui.allocate_rect(
                    Rect::from_min_max(a.min, Pos2::new(inner.right(), b.bottom() + 16.0)),
                    Sense::hover(),
                );
                let sub = problem.clone();
                let mut size_gib = f.size_gib;
                form::list(ui, p, |l| {
                    l.row(s.location, sub.as_deref(), |r: &mut Row| {
                        if r.plain(s.choose, true) {
                            if let Some(d) = pick_folder() {
                                app.state.new_disk_form.dir = d;
                            }
                        }
                        r.value(&f.dir, 12.0, Weight::Regular, p.text_list);
                    });
                    l.row(s.file_name, None, |r: &mut Row| {
                        r.value(&name, 12.0, Weight::Regular, p.text_list);
                    });
                    l.row(s.size, Some(s.size_hint), |r: &mut Row| {
                        // 128 GB to 2 TB on a doubling scale, 32 GB steps
                        let lo = 128f32.log2();
                        let hi = 2048f32.log2();
                        let mut v = ((size_gib as f32).log2() - lo) / (hi - lo);
                        if r.slider(s.size, &mut v, 0, &size_text(size_gib)) {
                            let g = 2f32.powf(lo + v * (hi - lo));
                            size_gib = (((g / 32.0).round() * 32.0) as u64).clamp(128, 2048);
                        }
                    });
                });
                app.state.new_disk_form.size_gib = size_gib;
                ui.add_space(16.0);
                let k = kit::label_at(ui, ui.cursor().min, kit::rich(s.kind, 13.0, Weight::Semibold, p.text));
                ui.allocate_rect(
                    Rect::from_min_max(k.min, Pos2::new(inner.right(), k.bottom() + 8.0)),
                    Sense::hover(),
                );
                kind_cards(ui, app, p, s, &f);
                ui.add_space(16.0);
                // the check and the buttons
                let row = Rect::from_min_size(ui.cursor().min, Vec2::new(inner.width(), 32.0));
                let ok = !f.dir.is_empty()
                    && app
                        .state
                        .new_disk_form
                        .checked
                        .as_ref()
                        .is_some_and(|(_, why)| why.is_none());
                let disc = Pos2::new(row.left() + 9.0, row.center().y);
                ui.painter().circle_filled(disc, 9.0, if ok { p.green } else { p.red });
                icons::paint_at(
                    ui,
                    if ok { Icon::Check } else { Icon::Close },
                    4.0,
                    disc,
                    10.0,
                    Color32::WHITE,
                );
                let msg = match (&problem, &app.model.storage.host) {
                    (Some(why), _) if !ok => why.clone(),
                    (_, Some(h)) => format!(
                        "{} {} {}，{}；{} {}",
                        h.drive,
                        s.free_on,
                        bytes(h.free_bytes),
                        s.enough_room,
                        s.macos_takes,
                        bytes(GOLDEN_BYTES)
                    ),
                    _ => String::new(),
                };
                let ml = kit::rich(msg, 12.0, Weight::Regular, p.text_list);
                let mh = kit::measure(ui, ml.clone()).y;
                kit::label_clipped(
                    ui,
                    Pos2::new(row.left() + 28.0, row.center().y - mh / 2.0),
                    row.width() - 200.0,
                    ml,
                );
                let (create, cr) = form::sheet_button(ui, p, row.right(), row.center().y, s.create, ok);
                if create.clicked() {
                    let path = format!("{}\\{}", f.dir.trim_end_matches('\\'), name);
                    if app.state.install.asked {
                        app.state.install.disk = Some(path.clone());
                    }
                    app.act(Action::CreateDisk {
                        path,
                        size: app.state.new_disk_form.size_gib << 30,
                        sparse: app.state.new_disk_form.sparse,
                    });
                    app.state.new_disk = false;
                }
                let (cancel, _) = cancel_button(ui, p, cr.left() - 10.0, row.center().y, s.cancel);
                if cancel.clicked() {
                    app.state.new_disk = false;
                    app.state.install.asked = false;
                }
                ui.allocate_rect(row, Sense::hover());
                row.bottom()
            });
            let card = Rect::from_min_max(top, Pos2::new(top.x + width, bottom + 22.0));
            // the area is centred by its size: the whole card's, padding included
            ui.expand_to_include_rect(card);
            kit::fill_slot(
                ui,
                bg,
                card,
                22.0,
                p.sheet,
                Some(kit::shadow(30, 70, Color32::from_black_alpha(77))),
            );
            ui.painter().rect_stroke(
                card,
                CornerRadius::same(22),
                Stroke::new(0.5, p.control_ring),
                egui::StrokeKind::Outside,
            );
        });
}

fn size_text(gib: u64) -> String {
    if gib >= 1024 && gib.is_multiple_of(1024) {
        format!("{} TB", gib / 1024)
    } else {
        format!("{gib} GB")
    }
}

/// 取消: the neutral capsule of the sheet (32 high, padding 0 16, the fill).
fn cancel_button(ui: &mut Ui, p: &Palette, right: f32, cy: f32, label: &str) -> (egui::Response, Rect) {
    let l = kit::rich(label, 13.0, Weight::Regular, p.text);
    let sz = kit::measure(ui, l);
    let r = Rect::from_min_size(Pos2::new(right - sz.x - 32.0, cy - 16.0), Vec2::new(sz.x + 32.0, 32.0));
    let resp = kit::named(
        ui.interact(r, ui.scope_id().with(("cancel", label)), Sense::click()),
        egui::Role::Button,
        true,
        label,
    );
    ui.painter().rect_filled(r, CornerRadius::same(16), p.fill);
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        label,
        kit::font(13.0, Weight::Regular, label),
        p.text,
    );
    (resp, r)
}

/// The two kinds side by side (gap 12): radius 14, padding 14; the chosen one with a 2 px accent border and a
/// tint, its radio filled; the name 14/700 and the kind 11, then the pros (+, green) and the con (−, orange).
fn kind_cards(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings, f: &crate::app::NewDiskForm) {
    let w = ui.available_width();
    let top = ui.cursor().min;
    let size = size_text(app.state.new_disk_form.size_gib);
    let mut bottom = top.y;
    let cards = [
        (
            true,
            s.sparse,
            s.sparse_title,
            [s.sparse_p1.to_string(), s.sparse_p2.to_string()],
            s.sparse_m1,
        ),
        (
            false,
            s.fixed,
            s.fixed_title,
            [
                s.fixed_p1.replace("一次占满", &format!("一次占满 {size}")),
                s.fixed_p2.to_string(),
            ],
            s.fixed_m1,
        ),
    ];
    // the canvas's cards (content-box): border 2 when chosen, else 1, inside it padding 14; flex: 1 shares the content
    // width, so the chosen card is 2 wider; both as tall as the taller (stretch). The pros' line-height is 1.45.
    const LH: f32 = 12.0 * 1.45;
    let border = |sparse: bool| if f.sparse == sparse { 2.0 } else { 1.0 };
    let pad = |sparse: bool| 14.0 + border(sparse);
    let inner = (w - 12.0 - 2.0 * (pad(true) + pad(false))) / 2.0;
    let line = |t: &str, c: Color32| kit::rich(t, 12.0, Weight::Regular, c).line_height(Some(LH));
    let mut heights = [0.0f32; 2];
    for (i, (sparse, _, _, pros, con)) in cards.iter().enumerate() {
        // the head: the radio 18 and the name's line 20
        let mut h = 20.0;
        for l in pros.iter().map(String::as_str).chain([*con]) {
            h += 8.0 + kit::galley(ui, line(l, p.text_list), Some(inner - 14.0)).size().y;
        }
        heights[i] = h + 2.0 * pad(*sparse);
    }
    let ch = heights[0].max(heights[1]);
    let mut x = top.x;
    for (sparse, title, sub, pros, con) in cards.into_iter() {
        let pd = pad(sparse);
        let r = Rect::from_min_size(Pos2::new(x, top.y), Vec2::new(inner + 2.0 * pd, ch));
        x = r.right() + 12.0;
        let chosen = f.sparse == sparse;
        let resp = kit::named(
            ui.interact(r, ui.scope_id().with(("kind", title)), Sense::click()),
            egui::Role::RadioButton,
            true,
            title,
        );
        let r14 = CornerRadius::same(14);
        if chosen {
            ui.painter().rect_filled(r, r14, p.accent.gamma_multiply(0.04));
            ui.painter()
                .rect_stroke(r, r14, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
        } else {
            ui.painter().rect_filled(r, r14, p.control_bg);
            ui.painter()
                .rect_stroke(r, r14, Stroke::new(1.0, p.button_ring), egui::StrokeKind::Inside);
        }
        let mut y = r.top() + pd;
        let radio = Pos2::new(r.left() + pd + 9.0, y + 10.0);
        if chosen {
            ui.painter().circle_stroke(radio, 6.5, Stroke::new(5.0, p.accent));
        } else {
            ui.painter()
                .circle_stroke(radio, 8.25, Stroke::new(1.5, p.disabled_icon));
        }
        let t = kit::label_at(
            ui,
            Pos2::new(r.left() + pd + 26.0, y),
            kit::rich(title, 14.0, Weight::Bold, p.text),
        );
        let sl = kit::rich(sub, 11.0, Weight::Regular, p.text2);
        let sh = kit::measure(ui, sl.clone()).y;
        kit::label_at(ui, Pos2::new(t.right() + 8.0, t.center().y - sh / 2.0), sl);
        y += 20.0;
        for (l, sign, color) in pros
            .iter()
            .map(|x| (x.as_str(), "+", p.green_ok))
            .chain([(con, "−", p.warn_text)])
        {
            y += 8.0;
            kit::label_at(ui, Pos2::new(r.left() + pd, y), line(sign, color));
            let lr = kit::label_wrapped(
                ui,
                Pos2::new(r.left() + pd + 14.0, y),
                inner - 14.0,
                line(l, p.text_list),
            );
            y = lr.bottom();
        }
        if resp.clicked() {
            app.state.new_disk_form.sparse = sparse;
        }
        bottom = bottom.max(r.bottom());
    }
    ui.allocate_rect(Rect::from_min_max(top, Pos2::new(top.x + w, bottom)), Sense::hover());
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
pub(crate) fn pick_folder() -> Option<String> {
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
pub(crate) fn pick_folder() -> Option<String> {
    None
}

/// Windows' file picker (IFileOpenDialog); None if cancelled.
#[cfg(windows)]
pub(crate) fn pick_file() -> Option<String> {
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH};
    // SAFETY: as pick_folder
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let o = d.GetOptions().ok()?;
        d.SetOptions(o | FOS_FORCEFILESYSTEM).ok()?;
        d.Show(None).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

#[cfg(windows)]
fn reveal_in_explorer(path: &str) {
    let _ = std::process::Command::new("explorer.exe")
        .arg(format!("/select,{path}"))
        .spawn();
}

#[cfg(not(windows))]
fn reveal_in_explorer(_path: &str) {}

#[cfg(not(windows))]
pub(crate) fn pick_file() -> Option<String> {
    None
}
