// SPDX-License-Identifier: GPL-2.0-only
//! 安装与更新 (canvas: Updates): macOS comes from Apple and Apple's installer installs it; Beringia runs it. The
//! update card, Beringia's and macOS's grouped lists side by side, and the three steps of a reinstall. Task G5
//! carries the actions out.
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Ui, Vec2};

use super::form::{self, Row};
use super::icons::{self, Icon};
use super::kit::{self, rich, Weight};
use super::widgets::bytes;
use crate::app::App;
use crate::i18n::{t, Strings};
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    form::head(ui, p, s.updates_sub, s.nav_updates, |_, _| {});
    if let Some(a) = app.model.macos_update() {
        let item = crate::manifest::macos_update().name;
        // its download's state; an update known with a time left (a script's) is one downloading
        let dl = app.model.downloads.iter().find(|d| d.0 == item).map(|d| d.1.clone());
        let dl = dl.unwrap_or_else(|| if a.eta_s.is_some() { "running" } else { "" }.to_string());
        let install = app.model.macos_install.clone();
        let snapshot = app.state.update_switches.snapshot_before;
        if let Some(act) = update_card(ui, p, s, &a, &dl, install.as_ref(), snapshot) {
            app.act(act);
        }
    }
    let u = app.model.updates.clone();
    let mut sw = app.state.update_switches;
    let mut act = None;
    let macos = app
        .model
        .machine
        .version
        .as_ref()
        .map(|(v, b)| format!("{v} ({b})"))
        .unwrap_or_else(|| s.unknown.into());
    let mut cols = form::columns(ui, 0.5);
    cols.left(ui, |ui| {
        form::section(ui, p, "Beringia", None, |l| {
            // this program's own version is known here; the release's comes from the backend
            let v = u
                .as_ref()
                .map(|u| u.beringia_version.clone())
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
            l.row(s.current_version, None, |r: &mut Row| {
                r.value(&v, 13.0, Weight::Regular, p.text2);
            });
            let new = u.as_ref().and_then(|u| u.beringia_new.clone());
            let progress = u.as_ref().map(|u| u.beringia_progress.clone()).unwrap_or_default();
            let (st, color) = match (progress.as_str(), &new, u.as_ref().map(|u| u.beringia_up_to_date)) {
                ("ready", _, _) => (s.update_ready.to_string(), p.green_ok),
                ("downloading", _, _) => (s.update_downloading.to_string(), p.accent),
                ("", Some(n), _) => (format!("{} {n}", s.new_version), p.accent),
                ("", None, Some(true)) => (s.up_to_date.to_string(), p.green_ok),
                ("", None, _) => (s.unknown.to_string(), p.text2),
                (e, _, _) => (e.to_string(), p.red_text),
            };
            l.row(s.status, None, |r: &mut Row| {
                r.value(&st, 13.0, Weight::Semibold, color);
                if new.is_some() && progress.is_empty() && r.tinted(s.update_now, true) {
                    act = Some(crate::model::Action::UpdateBeringia);
                }
            });
            l.row(s.auto_check, None, |r: &mut Row| {
                r.switch(s.auto_check, &mut sw.auto_check);
                if progress != "downloading" && r.plain(s.check_now, true) {
                    act = Some(crate::model::Action::CheckUpdates);
                }
            });
        });
    });
    let integrity = app.model.machine.integrity.clone();
    cols.right(ui, |ui| {
        form::section(ui, p, "macOS", None, |l| {
            l.row(s.current_version, None, |r: &mut Row| {
                r.value(&macos, 13.0, Weight::Regular, p.text2);
            });
            if integrity.sealed_root && integrity.sip_enabled && integrity.amfi_enforced {
                l.row(s.system_integrity, None, |r: &mut Row| {
                    r.value(s.ssv_sip_active, 13.0, Weight::Semibold, p.green_ok);
                });
            }
            if let Some(ref notice) = integrity.ota_notice {
                l.row(s.ota_rollback_title, Some(notice.as_str()), |r: &mut Row| {
                    r.value("OTA", 12.0, Weight::Semibold, p.red_text);
                });
            }
            l.row(s.auto_download, None, |r: &mut Row| {
                r.switch(s.auto_download, &mut sw.auto_download);
            });
            l.row(s.snapshot_before, None, |r: &mut Row| {
                r.switch(s.snapshot_before, &mut sw.snapshot_before);
            });
        });
    });
    cols.end(ui);
    // the switches are this program's settings (kept by App::save_prefs)
    app.state.update_switches = sw;
    if let Some(a) = act.take() {
        app.act(a);
    }
    reinstall(ui, app, p, s);
    uninstall(ui, app, p, s);
}

/// 移除: the distribution removed from WSL, asked twice; only while macOS is off and no install runs.
fn uninstall(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings) {
    // only what this panel installed (the folder is known from its first run)
    let dir = app.state.install_form.dir.clone();
    if dir.is_empty() {
        return;
    }
    let name = app.model.host.as_ref().map_or("Beringia", |h| h.name.as_str());
    let sure = s.uninstall_confirm.replace("{n}", name);
    let off = matches!(app.model.machine.power, crate::model::machine::Power::Off { .. });
    let confirm = app.state.uninstall_confirm;
    let (mut ask, mut cancel, mut go) = (false, false, false);
    form::section(ui, p, s.uninstall, Some(s.uninstall_hint), |l| {
        l.row(s.uninstall, if off { None } else { Some(s.off_only) }, |r: &mut Row| {
            if confirm {
                go = r.tinted(&sure, off);
                cancel = r.plain(s.cancel, true);
            } else {
                ask = r.plain(s.uninstall_button, off);
            }
        });
    });
    if ask {
        app.state.uninstall_confirm = true;
    }
    if cancel || go {
        app.state.uninstall_confirm = false;
    }
    if go {
        app.state.install_pending = false;
        app.state.install_closed = false;
        app.act(crate::model::Action::Uninstall { dir });
    }
}

/// The update (padding 20 22, gap 20): the macOS tile 64, the line "有可用更新" (12/600 accent), the version
/// (20/700), the progress (6 high, at most 420) and its figures, the note; 暂停 and 更新内容 at the right.
fn update_card(
    ui: &mut Ui,
    p: &Palette,
    s: &Strings,
    a: &crate::model::updates::Available,
    dl: &str,
    install: Option<&crate::model::updates::MacosInstall>,
    snapshot: bool,
) -> Option<crate::model::Action> {
    use crate::model::Action;
    let whole = a.total_bytes > 0 && a.downloaded_bytes >= a.total_bytes;
    // the right column's button: what can be done now (none while the install runs)
    let (button, action) = match (install.filter(|i| i.busy()), dl, whole) {
        (Some(_), _, _) => (None, None),
        (None, "running", _) => (Some(s.pause), Some(Action::PauseDownloads)),
        (None, _, true) => (Some(s.install_update), Some(Action::InstallMacosUpdate { snapshot })),
        (None, _, false) => (Some(s.resume), Some(Action::StartDownloads)),
    };
    let w = ui.available_width();
    let top = ui.cursor().min;
    let bg = kit::slot(ui);
    let tile = Rect::from_min_size(top + Vec2::new(22.0, 20.0), Vec2::splat(64.0));
    // the right column first: its width bounds the middle
    let label = button.unwrap_or(s.pause);
    let pw = kit::measure(ui, rich(label, 13.0, Weight::Regular, p.text)).x + 32.0;
    let x = tile.right() + 20.0;
    let right = top.x + w - 22.0;
    let mid_w = right - pw - 20.0 - x;
    let mut y = top.y + 20.0;
    let l1 = kit::label_at(
        ui,
        Pos2::new(x, y),
        rich(s.update_available, 12.0, Weight::Semibold, p.accent),
    );
    y = l1.bottom() + 6.0;
    let l2 = kit::label_at(
        ui,
        Pos2::new(x, y),
        rich(format!("macOS {} ({})", a.version, a.build), 20.0, Weight::Bold, p.text),
    );
    y = l2.bottom() + 6.0;
    // the install's progress once it started, else the download's
    let frac = match install {
        Some(i) => i.progress,
        None if a.total_bytes > 0 => a.downloaded_bytes as f32 / a.total_bytes as f32,
        None => 0.0,
    };
    let eta = a
        .eta_s
        .map(|e| format!(" · {} {}", e.div_ceil(60), s.minutes))
        .unwrap_or_default();
    let figures = rich(
        format!("{} / {}{eta}", gb1(a.downloaded_bytes), bytes(a.total_bytes)),
        12.0,
        Weight::Regular,
        p.text2,
    );
    let fsz = kit::measure(ui, figures.clone());
    let bar_w = (mid_w - 12.0 - fsz.x).clamp(60.0, 420.0);
    let bar = Rect::from_min_size(Pos2::new(x, y + fsz.y / 2.0 - 3.0), Vec2::new(bar_w, 6.0));
    ui.painter().rect_filled(bar, CornerRadius::same(3), p.track);
    ui.painter().with_clip_rect(bar).rect_filled(
        Rect::from_min_size(bar.min, Vec2::new(bar_w * frac.clamp(0.0, 1.0), 6.0)),
        CornerRadius::same(3),
        p.accent,
    );
    kit::label_at(ui, Pos2::new(bar.right() + 12.0, y), figures);
    y += fsz.y + 6.0;
    let (note_text, note_color) = match install {
        Some(i) if i.finished() => (s.install_finished.to_string(), p.green_ok),
        Some(i) if i.failed() => (format!("{}{}", s.install_failed, i.message), p.red_text),
        Some(i) => {
            let step = match i.step.as_str() {
                "snapshot" => s.step_snapshot,
                "unpack" => s.step_unpack,
                "cryptexes" => s.step_cryptexes,
                _ => s.step_system,
            };
            (step.to_string(), p.accent)
        }
        None => (s.update_note.to_string(), p.text2),
    };
    let note = kit::label_wrapped(
        ui,
        Pos2::new(x, y),
        mid_w,
        rich(note_text, 12.0, Weight::Regular, note_color),
    );
    let bottom = note.bottom().max(tile.bottom()) + 20.0;
    let card = Rect::from_min_max(top, Pos2::new(top.x + w, bottom));
    // the tile, and the right column centred on the card
    super::overview::paint_gradient(ui, tile.translate(Vec2::new(0.0, (card.height() - 104.0) / 2.0)), 16.0);
    let link = rich(s.whats_new, 12.0, Weight::Regular, p.accent);
    let lsz = kit::measure(ui, link.clone());
    let col_h = 32.0 + 8.0 + lsz.y;
    let cy = card.center().y - col_h / 2.0 + 16.0;
    let pr = Rect::from_min_size(Pos2::new(right - pw, cy - 16.0), Vec2::new(pw, 32.0));
    let mut clicked = None;
    if let Some(label) = button {
        let resp = kit::named(
            ui.interact(pr, ui.scope_id().with("update-button"), Sense::click()),
            egui::Role::Button,
            true,
            label,
        );
        if resp.clicked() {
            clicked = action;
        }
        // 安装 is the card's call to act: tinted; 暂停 and 继续 plain
        let (fill, text) = if whole {
            (p.accent, Color32::WHITE)
        } else {
            (p.fill, p.text)
        };
        ui.painter().rect_filled(pr, CornerRadius::same(16), fill);
        ui.painter().text(
            pr.center(),
            egui::Align2::CENTER_CENTER,
            label,
            kit::font(13.0, Weight::Regular, label),
            text,
        );
    }
    kit::label_at(ui, Pos2::new(pr.center().x - lsz.x / 2.0, pr.bottom() + 8.0), link);
    kit::fill_slot(ui, bg, card, 22.0, p.card, Some(kit::shadow(2, 16, p.card_shadow)));
    ui.allocate_rect(card, Sense::hover());
    clicked
}

/// 13.2 GB: one decimal, as the canvas writes the downloaded part.
fn gb1(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1e9)
}

/// 重新安装 macOS: the title and its line, then a card (radius 16, padding 14, gap 12) of three steps (padding
/// 16, radius 16, the inset ground: a 28 disc, the name 14/600, the line 12) and 继续.
/// 重新安装 macOS: three steps; the first is the downloads (Apple's package and the KDK), whose progress shows in
/// its card, and 继续 starts or resumes them (暂停 while they run). The action the button asks for.
fn reinstall(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings) {
    use crate::model::machine::Power;
    use crate::model::Action;
    // step 2 is done when the disk the sheet made for it is the system disk and there; step 3 when macOS ran from it
    // and the snapshot after that was asked for
    let ins = app.state.install.clone();
    let disk_ready = ins.disk.as_ref().is_some_and(|path| {
        app.model
            .storage
            .disk
            .as_ref()
            .is_some_and(|d| &d.path == path && d.present)
    });
    let power = app.model.machine.power.clone();
    let off = matches!(power, Power::Off { .. });
    if disk_ready && matches!(power, Power::Running { .. }) {
        app.state.install.booted = true;
    }
    let dl = &app.model.downloads;
    let (done, total): (u64, u64) = dl.iter().fold((0, 0), |(d, t), x| (d + x.2, t + x.3));
    let running = dl.iter().any(|x| x.1 == "running");
    let all_done = !dl.is_empty() && dl.iter().all(|x| x.1 == "done");
    let failed = dl.iter().find(|x| x.1 == "failed").map(|x| x.4.clone());
    let started = dl.iter().any(|x| x.1 != "idle");
    let gb = |b: u64| format!("{:.1}", b as f64 / 1e9);
    let step1_line: String = match (&failed, all_done, started) {
        (Some(e), _, _) => format!("{}：{e}", s.download_failed),
        (None, true, _) => format!("{} · {} {} GB", s.verified, s.downloaded, gb(total)),
        (None, false, true) => format!("{} {} / {} GB", s.downloaded, gb(done), gb(total)),
        _ => s.step1_hint.to_string(),
    };
    let current = if !all_done {
        0
    } else if !disk_ready {
        1
    } else if !(ins.booted && ins.snapshot) {
        2
    } else {
        3
    };
    // what the button says and does at each step; None: nothing to do now (macOS is running, or all is done)
    let (label, act): (&str, Option<u8>) = match current {
        0 if running => (s.pause, Some(0)),
        0 | 1 => (s.continue_, Some(current as u8)),
        2 if !ins.booted && off => (s.start, Some(2)),
        2 if ins.booted && off => (s.take, Some(3)),
        2 => (s.running, None),
        _ => (s.install_done, None),
    };
    let step2_line = match &ins.disk {
        Some(path) if disk_ready => path.clone(),
        _ => s.step2_hint.to_string(),
    };
    let step3_line = match current {
        3 => s.install_done_line,
        2 if ins.booted => s.step3_after,
        _ => s.step3_hint,
    };
    let w = ui.available_width();
    let top = ui.cursor().min;
    let t = kit::label_at(
        ui,
        top + Vec2::new(6.0, 0.0),
        rich(s.reinstall, 13.0, Weight::Semibold, p.text2),
    );
    let hint = rich(s.reinstall_hint, 12.0, Weight::Regular, p.text2);
    let hsz = kit::measure(ui, hint.clone());
    kit::label_at(ui, Pos2::new(top.x + w - 6.0 - hsz.x, t.center().y - hsz.y / 2.0), hint);
    let card_top = t.bottom() + 6.0;
    let bg = kit::slot(ui);
    let cont = rich(label, 13.0, Weight::Semibold, Color32::WHITE);
    let cw = kit::measure(ui, cont).x + 36.0;
    let inner = Rect::from_min_max(
        Pos2::new(top.x + 14.0, card_top + 14.0),
        Pos2::new(top.x + w - 14.0, card_top + 14.0),
    );
    let steps_w = inner.width() - 12.0 - (cw + 12.0);
    let sw = (steps_w - 2.0 * 12.0) / 3.0;
    let steps = [
        (s.step1, step1_line.as_str()),
        (s.step2, step2_line.as_str()),
        (s.step3, step3_line),
    ];
    // the tallest step sets the row
    let mut h: f32 = 0.0;
    for (name, line) in steps {
        let nh = kit::galley(ui, rich(name, 14.0, Weight::Semibold, p.text), Some(sw - 32.0))
            .size()
            .y;
        // the canvas's step line: line-height 1.45
        let lh = kit::galley(ui, step_line(line, p.text2), Some(sw - 32.0)).size().y;
        h = h.max(16.0 + 28.0 + 8.0 + nh + 8.0 + lh + 16.0);
    }
    for (i, (name, line)) in steps.into_iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(inner.left() + i as f32 * (sw + 12.0), inner.top()),
            Vec2::new(sw, h),
        );
        ui.painter().rect_filled(r, CornerRadius::same(16), p.inset2);
        // the step under way is blue, a finished one green, the ones after it wait
        let disc = Pos2::new(r.left() + 16.0 + 14.0, r.top() + 16.0 + 14.0);
        let fill = if i < current {
            p.green
        } else if i == current {
            p.accent
        } else {
            p.disabled_icon
        };
        ui.painter().circle_filled(disc, 14.0, fill);
        ui.painter().text(
            disc,
            egui::Align2::CENTER_CENTER,
            (i + 1).to_string(),
            kit::font(13.0, Weight::Bold, &(i + 1).to_string()),
            Color32::WHITE,
        );
        let n = kit::label_wrapped(
            ui,
            Pos2::new(r.left() + 16.0, r.top() + 16.0 + 28.0 + 8.0),
            sw - 32.0,
            rich(name, 14.0, Weight::Semibold, p.text),
        );
        let lr = kit::label_wrapped(
            ui,
            Pos2::new(r.left() + 16.0, n.bottom() + 8.0),
            sw - 32.0,
            step_line(
                line,
                if i == 0 && failed.is_some() {
                    p.red_text
                } else {
                    p.text2
                },
            ),
        );
        // the downloads' bar, under the first step's line
        if i == 0 && started && total > 0 {
            let bar = Rect::from_min_size(
                Pos2::new(r.left() + 16.0, (lr.bottom() + 6.0).min(r.bottom() - 10.0)),
                Vec2::new(sw - 32.0, 4.0),
            );
            ui.painter().rect_filled(bar, CornerRadius::same(2), p.track);
            let f = (done as f32 / total as f32).clamp(0.0, 1.0);
            ui.painter().rect_filled(
                Rect::from_min_size(bar.min, Vec2::new(bar.width() * f, 4.0)),
                CornerRadius::same(2),
                if all_done { p.green } else { p.accent },
            );
        }
    }
    let _ = icons::paint_at;
    let _ = Icon::Check;
    let cr = Rect::from_min_size(
        Pos2::new(inner.right() - 6.0 - cw, inner.top() + h / 2.0 - 18.0),
        Vec2::new(cw, 36.0),
    );
    let resp = kit::named(
        ui.interact(
            cr,
            ui.scope_id().with("reinstall-continue"),
            if act.is_some() { Sense::click() } else { Sense::hover() },
        ),
        egui::Role::Button,
        act.is_some(),
        label,
    );
    ui.painter().rect_filled(
        cr,
        CornerRadius::same(18),
        if act.is_some() { p.accent } else { p.fill },
    );
    ui.painter().text(
        cr.center(),
        egui::Align2::CENTER_CENTER,
        label,
        kit::font(13.0, Weight::Semibold, label),
        if act.is_some() { Color32::WHITE } else { p.text2 },
    );
    let card = Rect::from_min_max(Pos2::new(top.x, card_top), Pos2::new(top.x + w, inner.top() + h + 14.0));
    kit::fill_slot(ui, bg, card, 16.0, p.card, Some(kit::shadow(2, 16, p.card_shadow)));
    ui.allocate_rect(Rect::from_min_max(top, card.max), Sense::hover());
    if !resp.clicked() {
        return;
    }
    // what is written into the disk is the system Beringia's builder made (questions.md Q-G5b)
    match act {
        Some(0) if running => app.act(Action::PauseDownloads),
        Some(0) => app.act(Action::StartDownloads),
        Some(1) => {
            app.state.install.asked = true;
            app.state.new_disk = true;
            app.state.page = crate::app::Page::Storage;
        }
        Some(2) => app.act(Action::Start),
        Some(3) => {
            app.state.install.snapshot = true;
            app.act(Action::TakeSnapshot);
        }
        _ => {}
    }
}

/// A step's line: 12, line-height 1.45 (the canvas's).
fn step_line(text: &str, color: Color32) -> egui::RichText {
    rich(text, 12.0, Weight::Regular, color).line_height(Some(12.0 * 1.45))
}
