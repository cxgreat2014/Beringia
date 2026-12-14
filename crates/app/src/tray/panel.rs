// SPDX-License-Identifier: GPL-2.0-only
//! The tray's panel (canvas: Tray, TrayOff and their dark twins): 424 wide, radius 24, padding 12, blocks 10 apart.
//! The Mac and 打开 Beringia; the picture (186 high) with the window mode and 打开桌面, or dimmed with 启动; while it
//! runs sleep, restart and shut down as three tiles, processor and memory; while it is off the checks; the log.
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::app::{power_text, App};
use crate::i18n::{t, Strings};
use crate::model::machine::Power;
use crate::model::{Action, WindowMode};
use crate::theme::Palette;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, rich, Weight};
use crate::ui::overview::paint_gradient;

/// The panel's size: the viewport's (main.rs) and the canvas's: its box is width 400 with padding 12 (content-box), so
/// 424 wide; 518 high (Tray's, the log filling what is left).
pub const SIZE: [f32; 2] = [424.0, 518.0];

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let on = !matches!(app.model.machine.power, Power::Off { .. });
    let full = ui.max_rect();
    let fill = if app.state.backdrop {
        p.panel
    } else {
        p.panel.to_opaque()
    };
    let r24 = CornerRadius::same(24);
    ui.painter().rect_filled(full, r24, fill);
    ui.painter()
        .rect_stroke(full, r24, Stroke::new(0.5, p.control_ring), egui::StrokeKind::Inside);
    let x = full.left() + 12.0;
    let w = full.width() - 24.0;
    let mut y = full.top() + 12.0;
    // the head: padding 2 4; tile 34, gap 10; the name 14/700 and the state 11; 打开 Beringia
    let (state, lit) = power_text(s, &app.model);
    let line = match &app.model.machine.power {
        Power::Running { responding, .. } => format!(
            "● {state} · {}",
            if *responding {
                s.responding_short
            } else {
                s.not_responding
            }
        ),
        Power::Off { .. } => match &app.model.last_run {
            Some((_, _, clean, when)) => format!(
                "○ {state} · {} {when}",
                if *clean { s.last_normal_shutdown } else { s.last_failed }
            ),
            None => format!("○ {state}"),
        },
        _ => format!("● {state}"),
    };
    let n = rich(s.mac_name, 14.0, Weight::Bold, p.text);
    let l = rich(line, 11.0, Weight::Regular, if lit { p.green_ok } else { p.text2 });
    let (nh, lh) = (kit::measure(ui, n.clone()).y, kit::measure(ui, l.clone()).y);
    // the row (align-items center) is as tall as the taller of the tile and the two lines, plus its padding
    let row_h = (nh + lh).max(34.0);
    let cy = y + 2.0 + row_h / 2.0;
    let tile = Rect::from_min_size(Pos2::new(x + 4.0, cy - 17.0), Vec2::splat(34.0));
    paint_gradient(ui, tile, 9.0);
    let open = rich(s.tray_open, 12.0, Weight::Semibold, p.text);
    let ow = kit::measure(ui, open).x + 24.0;
    let orect = Rect::from_min_size(Pos2::new(x + w - 4.0 - ow, tile.center().y - 14.0), Vec2::new(ow, 28.0));
    if pill_button(ui, orect, p.fill, s.tray_open, p.text, 12.0).clicked() {
        app.state.show_main = true;
    }
    let ty = cy - (nh + lh) / 2.0;
    let tx = tile.right() + 10.0;
    kit::label_at(ui, Pos2::new(tx, ty), n);
    kit::label_clipped(ui, Pos2::new(tx, ty + nh), orect.left() - 10.0 - tx, l);
    y = cy + row_h / 2.0 + 2.0 + 10.0;
    // the picture
    let pic = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 186.0));
    screen(ui, app, p, s, pic, on);
    y = pic.bottom() + 10.0;
    if on {
        y = power_tiles(ui, app, p, s, Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 62.0))) + 10.0;
        y = figures(ui, app, p, s, Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 74.0))) + 10.0;
    } else {
        y = checks(ui, app, p, s, Pos2::new(x, y), w) + 10.0;
    }
    // the log: what fits to the bottom
    let log = Rect::from_min_max(Pos2::new(x, y), Pos2::new(x + w, full.bottom() - 12.0));
    if log.height() > 40.0 {
        log_block(ui, app, p, s, log, on);
    }
}

/// A capsule that answers clicks: `fill`, radius half its height, its text centred.
fn pill_button(ui: &mut Ui, r: Rect, fill: Color32, label: &str, ink: Color32, size: f32) -> egui::Response {
    let resp = kit::named(
        ui.interact(r, ui.scope_id().with(("tray", label)), Sense::click()),
        egui::Role::Button,
        true,
        label,
    );
    ui.painter()
        .rect_filled(r, CornerRadius::same((r.height() / 2.0) as u8), fill);
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        label,
        kit::font(size, Weight::Semibold, label),
        ink,
    );
    resp
}

/// The picture (radius 16): live with the window mode (dark track, the chosen one white) and 打开桌面; off, dimmed,
/// with the start disc (60) and 启动.
fn screen(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings, r: Rect, on: bool) {
    paint_gradient(ui, r, 16.0);
    let painter = ui.painter_at(r);
    if on {
        painter.rect_filled(
            Rect::from_min_size(r.min, Vec2::new(r.width(), 9.0)),
            CornerRadius {
                nw: 16,
                ne: 16,
                sw: 0,
                se: 0,
            },
            Color32::from_white_alpha(51),
        );
        for (i, a) in [191u8, 128, 128, 191].iter().enumerate() {
            let o = r.min + Vec2::new(14.0 + (i % 2) as f32 * 34.0, 22.0 + (i / 2) as f32 * 34.0);
            painter.rect_filled(
                Rect::from_min_size(o, Vec2::splat(24.0)),
                CornerRadius::same(6),
                Color32::from_white_alpha(*a),
            );
        }
        // the window mode, bottom left
        let items = [s.whole, s.borderless];
        let ws: Vec<f32> = items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                kit::measure(
                    ui,
                    rich(
                        *it,
                        11.0,
                        if i == 0 { Weight::Semibold } else { Weight::Regular },
                        p.text,
                    ),
                )
                .x + 20.0
            })
            .collect();
        let track = Rect::from_min_size(
            Pos2::new(r.left() + 10.0, r.bottom() - 10.0 - 28.0),
            Vec2::new(ws.iter().sum::<f32>() + 4.0, 28.0),
        );
        painter.rect_filled(track, CornerRadius::same(9), Color32::from_black_alpha(102));
        let mut sx = track.left() + 2.0;
        for (i, it) in items.iter().enumerate() {
            let seg = Rect::from_min_size(Pos2::new(sx, track.top() + 2.0), Vec2::new(ws[i], 24.0));
            let sel = i == (app.model.window_mode() == WindowMode::Borderless) as usize;
            let resp = ui.interact(seg, ui.scope_id().with(("tray-mode", i)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, *it));
            if sel {
                painter.rect_filled(seg, CornerRadius::same(7), Color32::from_white_alpha(230));
            }
            painter.text(
                seg.center(),
                egui::Align2::CENTER_CENTER,
                *it,
                kit::font(11.0, if sel { Weight::Semibold } else { Weight::Regular }, it),
                if sel {
                    Color32::from_rgb(0x1D, 0x1D, 0x1F)
                } else {
                    Color32::WHITE
                },
            );
            if resp.clicked() && !sel {
                app.act(Action::SetWindowMode(if i == 0 {
                    WindowMode::Whole
                } else {
                    WindowMode::Borderless
                }));
            }
            sx += ws[i];
        }
        let running = matches!(app.model.machine.power, Power::Running { .. });
        let l = rich(s.open_desktop, 12.0, Weight::Semibold, Color32::WHITE);
        let bw = kit::measure(ui, l).x + 28.0;
        let b = Rect::from_min_size(
            Pos2::new(r.right() - 10.0 - bw, r.bottom() - 10.0 - 30.0),
            Vec2::new(bw, 30.0),
        );
        let fill = if running {
            p.accent
        } else {
            p.accent.gamma_multiply(0.45)
        };
        if pill_button(ui, b, fill, s.open_desktop, Color32::WHITE, 12.0).clicked() && running {
            app.act(Action::OpenDesktop);
        }
    } else {
        painter.rect_filled(
            r,
            CornerRadius::same(16),
            Color32::from_rgba_unmultiplied(20, 20, 24, 140),
        );
        let ok = app.model.start_blocked().is_none();
        let c = Pos2::new(r.center().x, r.top() + r.height() * 0.44);
        let disc = Rect::from_center_size(c, Vec2::splat(60.0));
        let resp = kit::named(
            ui.interact(
                disc,
                ui.scope_id().with("tray-start-disc"),
                if ok { Sense::click() } else { Sense::hover() },
            ),
            egui::Role::Button,
            ok,
            s.start,
        );
        ui.painter()
            .add(kit::shadow(6, 18, Color32::from_black_alpha(77)).as_shape(disc, CornerRadius::same(30)));
        ui.painter().circle_filled(c, 30.0, Color32::from_white_alpha(235));
        icons::paint_at(
            ui,
            Icon::Play,
            0.0,
            c + Vec2::new(1.5, 0.0),
            24.0,
            Color32::from_rgb(0x1D, 0x1D, 0x1F),
        );
        let l = rich(s.start, 12.0, Weight::Semibold, Color32::WHITE);
        let bw = kit::measure(ui, l).x + 32.0;
        let b = Rect::from_min_size(
            Pos2::new(r.right() - 10.0 - bw, r.bottom() - 10.0 - 30.0),
            Vec2::new(bw, 30.0),
        );
        let fill = if ok { p.accent } else { p.accent.gamma_multiply(0.45) };
        let b_resp = pill_button(ui, b, fill, s.start, Color32::WHITE, 12.0);
        if ok && (resp.clicked() || b_resp.clicked()) {
            app.act(Action::Start);
        }
        let when = app.model.last_run.as_ref().map(|r| r.3.clone());
        let cap = match when {
            Some(w) => format!("{} · {w}", s.last_screen),
            None => s.last_screen.to_string(),
        };
        let cl = rich(cap, 11.0, Weight::Regular, Color32::from_white_alpha(204));
        let ch = kit::measure(ui, cl.clone()).y;
        kit::label_at(ui, Pos2::new(r.left() + 12.0, b.center().y - ch / 2.0), cl);
    }
}

/// 睡眠, 重启, 关机: three tiles (62 high, radius 14, gap 8), a colored disc 28 with the icon and the name 11/600.
fn power_tiles(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings, row: Rect) -> f32 {
    let running = matches!(app.model.machine.power, Power::Running { .. });
    let cols = kit::columns(row, 3, 8.0);
    for (r, (icon, name, color, action)) in cols.iter().zip([
        (Icon::Moon, s.sleep, p.indigo, Action::Sleep),
        (Icon::Restart, s.restart, p.orange, Action::Restart),
        (Icon::Power, s.shutdown, p.red, Action::Shutdown),
    ]) {
        let resp = kit::named(
            ui.interact(
                *r,
                ui.scope_id().with(("tray-power", name)),
                if running { Sense::click() } else { Sense::hover() },
            ),
            egui::Role::Button,
            running,
            name,
        );
        ui.painter().rect_filled(*r, CornerRadius::same(14), p.tile);
        let l = rich(name, 11.0, Weight::Semibold, p.text);
        let lh = kit::measure(ui, l.clone()).y;
        let top = r.center().y - (28.0 + 5.0 + lh) / 2.0;
        let c = Pos2::new(r.center().x, top + 14.0);
        ui.painter()
            .circle_filled(c, 14.0, if running { color } else { p.disabled_icon });
        icons::paint_at(ui, icon, 2.4, c, 14.0, Color32::WHITE);
        let lw = kit::measure(ui, l.clone()).x;
        kit::label_at(ui, Pos2::new(r.center().x - lw / 2.0, top + 28.0 + 5.0), l);
        if resp.clicked() {
            app.act(action);
        }
    }
    row.bottom()
}

/// Processor (its share now, 18/800, and the last 20 samples as bars) and memory (used of allocated, and a bar of
/// app memory and wired), two tiles side by side (padding 10 12, gap 6).
fn figures(ui: &mut Ui, app: &App, p: &Palette, s: &Strings, row: Rect) -> f32 {
    let cols = kit::columns(row, 2, 8.0);
    let f = app.model.figures.as_ref();
    for (i, r) in cols.iter().enumerate() {
        ui.painter().rect_filled(*r, CornerRadius::same(14), p.tile);
        let c = Rect::from_min_max(r.min + Vec2::new(12.0, 10.0), r.max - Vec2::new(12.0, 10.0));
        let (name, big, unit) = if i == 0 {
            let v = f
                .and_then(|f| f.cpu_user.zip(f.cpu_system))
                .map(|(u, s)| format!("{:.0}", u + s))
                .unwrap_or_else(|| s.unknown.into());
            (s.processor, v, " %".to_string())
        } else {
            let v = f
                .and_then(|f| f.mem_used)
                .map(|b| format!("{:.1}", b as f64 / 1e9))
                .unwrap_or_else(|| s.unknown.into());
            let total = app
                .model
                .config
                .as_ref()
                .map(|c| format!(" / {} GB", c.memory_gb))
                .unwrap_or_default();
            (s.memory, v, total)
        };
        // the name 12/600 and the figure 18/800 (its unit a span inside it: 11, the figure's weight) on one baseline
        let asc = |size: f32, t: &str| crate::fonts::ascent(size, crate::fonts::needs_cjk(t));
        let base = c.top() + asc(12.0, name).max(asc(18.0, &big)).max(asc(11.0, &unit));
        kit::label_at(
            ui,
            Pos2::new(c.left(), base - asc(12.0, name)),
            rich(name, 12.0, Weight::Semibold, p.text2),
        );
        let u = rich(unit.as_str(), 11.0, Weight::ExtraBold, p.text2);
        let usz = kit::measure(ui, u.clone());
        let b = rich(big.as_str(), 18.0, Weight::ExtraBold, p.text);
        let bsz = kit::measure(ui, b.clone());
        kit::label_at(ui, Pos2::new(c.right() - usz.x, base - asc(11.0, &unit)), u);
        kit::label_at(ui, Pos2::new(c.right() - usz.x - bsz.x, base - asc(18.0, &big)), b);
        if i == 0 {
            // the last 20 samples: bars from the bottom, gap 2, green
            let area = Rect::from_min_max(Pos2::new(c.left(), c.bottom() - 26.0), c.max);
            let hist: Vec<f32> = app
                .model
                .history
                .iter()
                .rev()
                .take(20)
                .rev()
                .map(|f| f.cpu_user.unwrap_or(0.0) + f.cpu_system.unwrap_or(0.0))
                .collect();
            let bw = (area.width() - 2.0 * 19.0) / 20.0;
            let off = 20 - hist.len();
            for (k, v) in hist.iter().enumerate() {
                let h = (area.height() * (v / 50.0).clamp(0.05, 1.0)).max(2.0);
                let bx = area.left() + (off + k) as f32 * (bw + 2.0);
                ui.painter().rect_filled(
                    Rect::from_min_max(Pos2::new(bx, area.bottom() - h), Pos2::new(bx + bw, area.bottom())),
                    CornerRadius::same(1),
                    p.green,
                );
            }
        } else {
            let bar = Rect::from_min_max(Pos2::new(c.left(), c.bottom() - 8.0), c.max);
            ui.painter().rect_filled(bar, CornerRadius::same(4), p.track);
            let total = app
                .model
                .config
                .as_ref()
                .map(|c| c.memory_gb as f32 * 1e9)
                .unwrap_or(0.0);
            if total > 0.0 {
                let painter = ui.painter_at(bar);
                let mut bx = bar.left();
                for (v, color) in [
                    (f.and_then(|f| f.mem_app), p.accent),
                    (f.and_then(|f| f.mem_wired), p.orange),
                ] {
                    let ww = bar.width() * v.unwrap_or(0) as f32 / total;
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(bx, bar.top()), Vec2::new(ww, 8.0)),
                        CornerRadius {
                            nw: if bx == bar.left() { 4 } else { 0 },
                            sw: if bx == bar.left() { 4 } else { 0 },
                            ne: 0,
                            se: 0,
                        },
                        color,
                    );
                    bx += ww;
                }
            }
        }
    }
    row.bottom()
}

/// Off: the checks (padding 10 12, gap 2; rows 26 high: disc 16, the name 12/600 in 92, the detail 11).
fn checks(ui: &mut Ui, app: &App, p: &Palette, s: &Strings, at: Pos2, w: f32) -> f32 {
    let m = &app.model;
    let mut rows: Vec<(bool, String, String)> = Vec::new();
    let cfg = m.config.as_ref();
    rows.push((
        true,
        s.memory.into(),
        cfg.map(|c| format!("{} {} GB，{} {} GB", s.host_free, c.host_memory_gb, s.need, c.memory_gb))
            .unwrap_or_else(|| s.unknown.into()),
    ));
    if let Some(d) = m.storage.disk.as_ref() {
        let file = d.path.rsplit('\\').next().unwrap_or(&d.path).to_string();
        rows.push((
            d.present,
            s.system_disk.into(),
            format!("{file} {}", if d.present { s.accessible } else { s.disk_missing }),
        ));
    }
    rows.push((
        m.wsl_up,
        s.wsl.into(),
        if m.wsl_up {
            s.ready
        } else if m.cli_missing {
            s.cli_missing
        } else {
            s.wsl_down
        }
        .into(),
    ));
    for d in m.doctor.iter().filter(|d| !d.ok()) {
        rows.push((false, d.id.clone(), d.detail.clone()));
    }
    // the canvas's card: padding 10 12; the head (its margin-bottom 2), then rows of 26, all 2 apart
    let title = rich(s.prestart, 12.0, Weight::Semibold, p.text2);
    let th = kit::measure(ui, title.clone()).y;
    let n = rows.len() as f32;
    let h = 10.0 + th + 2.0 + 2.0 + n * 26.0 + (n - 1.0).max(0.0) * 2.0 + 10.0;
    let r = Rect::from_min_size(at, Vec2::new(w, h));
    ui.painter().rect_filled(r, CornerRadius::same(14), p.tile);
    let c = Rect::from_min_max(r.min + Vec2::new(12.0, 10.0), r.max - Vec2::new(12.0, 10.0));
    let t = kit::label_at(ui, c.min, title);
    let (verdict, vc) = match m.start_blocked() {
        None => (s.can_start, p.green_ok),
        Some(_) => (s.cannot_start, p.red_text),
    };
    let v = rich(verdict, 11.0, Weight::Semibold, vc);
    let vsz = kit::measure(ui, v.clone());
    // the head row has no alignment of its own: both start at its top
    kit::label_at(ui, Pos2::new(c.right() - vsz.x, t.top()), v);
    let mut y = t.bottom() + 4.0;
    // the names' column: the widest name on one line, at most 45 % (English's are long)
    let nw = rows
        .iter()
        .map(|(_, n, _)| kit::measure(ui, rich(n.as_str(), 12.0, Weight::Semibold, p.text)).x)
        .fold(92.0f32, f32::max)
        .min(c.width() * 0.45);
    for (ok, name, detail) in rows {
        let row = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), 26.0));
        let disc = Pos2::new(row.left() + 8.0, row.center().y);
        ui.painter().circle_filled(disc, 8.0, if ok { p.green } else { p.red });
        icons::paint_at(
            ui,
            if ok { Icon::Check } else { Icon::Close },
            4.0,
            disc,
            9.0,
            Color32::WHITE,
        );
        let nl = rich(name, 12.0, Weight::Semibold, p.text);
        let nh = kit::measure(ui, nl.clone()).y;
        kit::label_clipped(ui, Pos2::new(row.left() + 24.0, row.center().y - nh / 2.0), nw, nl);
        let dl = rich(detail, 11.0, Weight::Regular, p.text2);
        let dh = kit::measure(ui, dl.clone()).y;
        kit::label_clipped(
            ui,
            Pos2::new(row.left() + 24.0 + nw + 8.0, row.center().y - dh / 2.0),
            row.width() - 32.0 - nw,
            dl,
        );
        y += 28.0;
    }
    r.bottom()
}

/// The log (radius 14, padding 10 12, gap 6): its title 12/600, 全部日志 11, the last lines (mono 10.5).
fn log_block(ui: &mut Ui, app: &App, p: &Palette, s: &Strings, r: Rect, on: bool) {
    ui.painter().rect_filled(r, CornerRadius::same(14), p.log_bg);
    if let Some(e) = p.log_edge {
        ui.painter()
            .rect_stroke(r, CornerRadius::same(14), Stroke::new(0.5, e), egui::StrokeKind::Inside);
    }
    let c = Rect::from_min_max(r.min + Vec2::new(12.0, 10.0), r.max - Vec2::new(12.0, 10.0));
    let t = kit::label_at(
        ui,
        c.min,
        rich(
            if on { s.system_log } else { s.last_run_log },
            12.0,
            Weight::Semibold,
            p.log_title,
        ),
    );
    let a = rich(s.all_logs, 11.0, Weight::Regular, p.link_on_log);
    let asz = kit::measure(ui, a.clone());
    kit::label_at(ui, Pos2::new(c.right() - asz.x, t.center().y - asz.y / 2.0), a);
    let lh = 10.5 * 1.6;
    let mut y = t.bottom() + 6.0;
    let rows = ((c.bottom() - y) / lh).floor().max(0.0) as usize;
    let from = app.model.log.len().saturating_sub(rows);
    for l in &app.model.log[from..] {
        let lr = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), lh));
        kit::put_left(
            ui,
            lr,
            egui::Label::new(kit::mono(l.as_str(), 10.5, p.log_text)).truncate(),
        );
        y += lh;
    }
}
