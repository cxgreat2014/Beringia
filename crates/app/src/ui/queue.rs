// SPDX-License-Identifier: GPL-2.0-only
//! 测试队列 (canvas: DevQueue), developer mode only: r0's run queue. The running job (a picture 136 × 85, its name,
//! line and progress, 查看), the waiting ones by priority (60-high rows: position, name, line, 上移, 取消), the
//! machine's events (44-high rows: a dot, the text, the time).
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::form;
use super::icons::{self, Icon};
use super::kit::{self, rich, Weight};
use crate::app::App;
use crate::i18n::t;
use crate::theme::Palette;

/// What 查看 does for the running job: its machine's desktop window when macOS runs; None when there is no screen.
pub fn view_action(m: &crate::model::Model) -> Option<crate::model::Action> {
    matches!(m.machine.power, crate::model::machine::Power::Running { .. }).then_some(crate::model::Action::OpenDesktop)
}

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let q = app.model.queue.clone().unwrap_or_default();
    let sub = format!(
        "{} · {} {} · {} {}",
        s.dev_mode,
        q.running.is_some() as u32,
        s.q_n_running,
        q.waiting.len(),
        s.q_n_waiting
    );
    form::head(ui, p, &sub, s.queue_title, |ui, head| {
        let (_, r) = form::head_button(ui, p, head.right(), head.center().y, s.submit, true, true);
        form::head_button(ui, p, r.left() - 8.0, head.center().y, s.pause_queue, false, !q.paused);
    });
    // 正在运行
    title(ui, p, s.q_running);
    card(ui, p, 20.0, |ui, x, w, y| {
        let Some(j) = &q.running else {
            let l = kit::label_at(
                ui,
                Pos2::new(x + 16.0, y + 16.0),
                rich(s.q_empty, 13.0, Weight::Regular, p.text2),
            );
            return l.bottom() + 16.0;
        };
        let pic = Rect::from_min_size(Pos2::new(x + 12.0, y + 12.0), Vec2::new(136.0, 85.0));
        super::overview::paint_gradient(ui, pic, 12.0);
        ui.painter()
            .circle_filled(pic.center(), 12.0, Color32::from_white_alpha(224));
        let view = rich(s.view, 13.0, Weight::Semibold, p.tint_text);
        let vw = kit::measure(ui, view).x + 28.0;
        let vr = Rect::from_min_size(Pos2::new(x + w - 12.0 - vw, pic.center().y - 16.0), Vec2::new(vw, 32.0));
        let clicked = kit::named(
            ui.interact(vr, ui.scope_id().with("queue-view"), Sense::click()),
            egui::Role::Link,
            true,
            s.view,
        )
        .clicked();
        if clicked {
            match view_action(&app.model) {
                Some(a) => app.act(a),
                None => app.state.notice = Some(s.q_no_screen.to_string()),
            }
        }
        ui.painter().rect_filled(vr, CornerRadius::same(16), p.tint_bg);
        ui.painter().text(
            vr.center(),
            egui::Align2::CENTER_CENTER,
            s.view,
            egui::FontId::new(13.0, kit::family(Weight::Semibold)),
            p.tint_text,
        );
        let tx = pic.right() + 16.0;
        let tw = vr.left() - 16.0 - tx;
        let n = rich(j.name.as_str(), 16.0, Weight::Semibold, p.text);
        let l = rich(j.sub.as_str(), 12.0, Weight::Regular, p.text2);
        let (nh, lh) = (kit::measure(ui, n.clone()).y, kit::measure(ui, l.clone()).y);
        let ph = if j.progress.is_some() { 6.0 + lh } else { 0.0 };
        let mut ty = pic.center().y - (nh + 6.0 + lh + ph) / 2.0;
        let nr = kit::label_clipped(ui, Pos2::new(tx, ty), tw, n);
        ty = nr.bottom() + 6.0;
        let lr = kit::label_clipped(ui, Pos2::new(tx, ty), tw, l);
        if let Some(pr) = &j.progress {
            // what the job reports of itself (no fraction: no bar)
            kit::label_at(
                ui,
                Pos2::new(tx, lr.bottom() + 6.0),
                rich(pr.as_str(), 12.0, Weight::Semibold, p.tint_text),
            );
        }
        pic.bottom() + 12.0
    });
    // 等待中 · 按优先级
    title(ui, p, s.q_waiting);
    card(ui, p, 20.0, |ui, x, w, y| {
        if q.waiting.is_empty() {
            let l = kit::label_at(
                ui,
                Pos2::new(x + 16.0, y + 16.0),
                rich(s.q_empty, 13.0, Weight::Regular, p.text2),
            );
            return l.bottom() + 16.0;
        }
        let mut yy = y;
        let n = q.waiting.len();
        for (i, j) in q.waiting.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, yy), Vec2::new(w, 60.0));
            let disc = Pos2::new(r.left() + 16.0 + 13.0, r.center().y);
            ui.painter().circle_filled(disc, 13.0, p.inset);
            ui.painter().text(
                disc,
                egui::Align2::CENTER_CENTER,
                (i + 1).to_string(),
                egui::FontId::new(12.0, kit::family(Weight::Bold)),
                p.text2,
            );
            // at the right: 取消 (red), 上移; 30 round, gap 14
            let close = Rect::from_center_size(Pos2::new(r.right() - 16.0 - 15.0, r.center().y), Vec2::splat(30.0));
            let up = close.translate(Vec2::new(-44.0, 0.0));
            for (rect, icon, name, ok, ink) in [
                (up, Icon::Up, s.move_up, i > 0, p.text),
                (close, Icon::Close, s.cancel_job, true, p.red_text),
            ] {
                kit::named(
                    ui.interact(
                        rect,
                        ui.scope_id().with(("queue", name, &j.id)),
                        if ok { Sense::click() } else { Sense::hover() },
                    ),
                    egui::Role::Button,
                    ok,
                    name,
                );
                ui.painter().circle_filled(rect.center(), 15.0, p.inset);
                icons::paint_at(ui, icon, 2.2, rect.center(), 14.0, if ok { ink } else { p.text3 });
            }
            let tx = disc.x + 13.0 + 14.0;
            let tw = up.left() - 14.0 - tx;
            let nl = rich(j.name.as_str(), 14.0, Weight::Semibold, p.text);
            let sl = rich(j.sub.as_str(), 12.0, Weight::Regular, p.text2);
            let (nh, sh) = (kit::measure(ui, nl.clone()).y, kit::measure(ui, sl.clone()).y);
            let ty = r.center().y - (nh + 2.0 + sh) / 2.0;
            let nr = kit::label_clipped(ui, Pos2::new(tx, ty), tw, nl);
            kit::label_clipped(ui, Pos2::new(tx, nr.bottom() + 2.0), tw, sl);
            if i + 1 < n {
                ui.painter().line_segment(
                    [Pos2::new(r.left(), r.bottom()), Pos2::new(r.right(), r.bottom())],
                    Stroke::new(0.5, p.separator),
                );
            }
            yy += 60.0;
        }
        yy
    });
    // 机器事件
    title(ui, p, s.q_events);
    card(ui, p, 20.0, |ui, x, w, y| {
        if q.events.is_empty() {
            let l = kit::label_at(
                ui,
                Pos2::new(x + 16.0, y + 14.0),
                rich(s.q_empty, 13.0, Weight::Regular, p.text2),
            );
            return l.bottom() + 14.0;
        }
        let mut yy = y;
        let n = q.events.len();
        for (i, (what, when)) in q.events.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, yy), Vec2::new(w, 44.0));
            // the dot: how it ended (rc=0 green, cancelled orange, else red)
            let dot = if what.contains("rc=0") {
                p.green
            } else if what.contains("cancel") {
                p.orange
            } else {
                p.red
            };
            kit::dot(ui, Pos2::new(r.left() + 16.0 + 4.0, r.center().y), 8.0, dot);
            let wl = rich(when.as_str(), 12.0, Weight::Regular, p.text2);
            let wsz = kit::measure(ui, wl.clone());
            kit::label_at(ui, Pos2::new(r.right() - 16.0 - wsz.x, r.center().y - wsz.y / 2.0), wl);
            let tl = rich(what.as_str(), 13.0, Weight::Regular, p.text);
            let th = kit::measure(ui, tl.clone()).y;
            kit::label_clipped(
                ui,
                Pos2::new(r.left() + 16.0 + 8.0 + 12.0, r.center().y - th / 2.0),
                r.width() - 16.0 - 20.0 - 12.0 - wsz.x - 16.0,
                tl,
            );
            if i + 1 < n {
                ui.painter().line_segment(
                    [Pos2::new(r.left(), r.bottom()), Pos2::new(r.right(), r.bottom())],
                    Stroke::new(0.5, p.separator),
                );
            }
            yy += 44.0;
        }
        yy
    });
}

/// A section's title: 13/600 secondary, padding-left 4, then 8.
fn title(ui: &mut Ui, p: &Palette, text: &str) {
    let top = ui.cursor().min;
    let r = kit::label_at(
        ui,
        top + Vec2::new(4.0, 0.0),
        rich(text, 13.0, Weight::Semibold, p.text2),
    );
    ui.allocate_rect(
        Rect::from_min_max(top, Pos2::new(top.x + ui.available_width(), r.bottom() - 6.0)),
        Sense::hover(),
    );
}

/// A card (radius `radius`, the card ground and shadow) whose content `draw` lays out from (x, y) in width w and
/// returns its bottom.
fn card(ui: &mut Ui, p: &Palette, radius: f32, draw: impl FnOnce(&mut Ui, f32, f32, f32) -> f32) {
    let top = ui.cursor().min;
    let w = ui.available_width();
    let bg = kit::slot(ui);
    let bottom = draw(ui, top.x, w, top.y);
    let rect = Rect::from_min_max(top, Pos2::new(top.x + w, bottom));
    kit::fill_slot(ui, bg, rect, radius, p.card, Some(kit::shadow(2, 16, p.card_shadow)));
    ui.allocate_rect(rect, Sense::hover());
}
