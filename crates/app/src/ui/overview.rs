// SPDX-License-Identifier: GPL-2.0-only
//! 概览 (canvas: Main, OverviewOff and their dark twins): the Mac with its picture, state and controls; processor,
//! memory and the system log while it runs; the checks before a start and the last run's log while it is off.
//! Laid out as the canvas: a hero card (picture 400 × 250, gap 24, the details column), then a four-column grid
//! that fills the rest of the page (gap 14).
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::icons::{self, Icon};
use super::kit::{self, rich, Weight};
use super::widgets::bytes;
use crate::app::{power_text, App};
use crate::i18n::{t, window_mode_descs, window_modes, Strings};
use crate::model::machine::{LastRun, Phase, Power};
use crate::model::{Action, Model, WindowMode};
use crate::theme::Palette;

fn phase_name(s: &Strings, ph: Phase) -> &'static str {
    match ph {
        Phase::Modules => s.phase_modules,
        Phase::Kernel => s.phase_kernel,
        Phase::WindowServer => s.phase_windowserver,
        Phase::Login => s.phase_login,
        Phase::Desktop => s.phase_desktop,
    }
}

/// The page: `area` is the main column's content box (its padding already taken).
pub fn show(ui: &mut Ui, app: &mut App, p: &Palette, area: Rect) {
    let s = t(app.state.lang);
    let on = matches!(
        app.model.machine.power,
        Power::Running { .. } | Power::Starting { .. } | Power::Stopping
    );
    let hero_h = hero(ui, app, p, s, area, on);
    let mut top = area.top() + hero_h + 14.0;
    // what stops a start, and actions refused: a line each between the hero and the grid
    let mut notes: Vec<(String, Color32)> = Vec::new();
    if !app.model.wsl_up {
        let (what, why) = if app.model.cli_missing {
            (s.cli_missing, s.cli_missing_why)
        } else {
            (s.wsl_down, s.wsl_down_why)
        };
        notes.push((format!("{what} · {why}"), p.red));
    }
    if let Some(n) = app.state.notice.clone() {
        notes.push((n, p.red));
    }
    for (n, c) in notes {
        let r = Rect::from_min_size(Pos2::new(area.left(), top), Vec2::new(area.width(), 40.0));
        kit::surface(ui, r, 14.0, p.card, Some(kit::shadow(2, 16, p.card_shadow)), None);
        kit::label_clipped(
            ui,
            r.min + Vec2::new(16.0, 12.0),
            r.width() - 32.0,
            rich(n, 12.0, Weight::Regular, c),
        );
        top += 40.0 + 14.0;
    }
    let grid = Rect::from_min_max(Pos2::new(area.left(), top), area.max);
    if grid.height() < 120.0 {
        return;
    }
    let cols = kit::columns(grid, 4, 14.0);
    if on {
        cpu_card(ui, &app.model, p, s, cols[0]);
        memory_card(ui, &app.model, p, s, cols[1]);
        log_card(ui, &app.model, p, s, kit::span(&cols, 2, 3), s.system_log, false);
    } else {
        checks_card(ui, &app.model, p, s, kit::span(&cols, 0, 1));
        log_card(ui, &app.model, p, s, kit::span(&cols, 2, 3), s.last_run_log, true);
    }
}

/// The hero card; returns its height.
fn hero(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings, area: Rect, on: bool) -> f32 {
    let bg = kit::slot(ui);
    let inner = area.shrink(18.0);
    let pic = Rect::from_min_size(inner.min, Vec2::new(400.0, 250.0));
    preview(ui, app, p, s, pic, on);
    // the details column: gap 14, padding-top 4
    let x = pic.right() + 24.0;
    let w = inner.right() - x;
    let mut y = inner.top() + 4.0;
    let title = kit::label_at(ui, Pos2::new(x, y), rich(s.mac_name, 30.0, Weight::Bold, p.text));
    y = title.bottom() + 4.0;
    let version = app
        .model
        .machine
        .version
        .as_ref()
        .map(|(v, b)| format!("macOS {} {v} ({b}) · {}", macos_name(v), s.reported_by_macos))
        .unwrap_or_else(|| s.unknown.to_string());
    let sub = kit::label_clipped(ui, Pos2::new(x, y), w, rich(version, 13.0, Weight::Regular, p.text2));
    y = sub.bottom() + 14.0;
    y = state_row(ui, app, p, s, Pos2::new(x, y)) + 14.0;
    y = controls(ui, app, p, s, Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 36.0))) + 14.0;
    ui.painter()
        .line_segment([Pos2::new(x, y), Pos2::new(x + w, y)], Stroke::new(0.5, p.separator));
    y += 0.5 + 14.0;
    y = info_grid(
        ui,
        &app.model,
        p,
        s,
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 0.0)),
    );
    let bottom = y.max(pic.bottom()) + 18.0;
    let card = Rect::from_min_max(area.min, Pos2::new(area.right(), bottom));
    kit::fill_slot(ui, bg, card, 22.0, p.card, Some(kit::shadow(2, 16, p.card_shadow)));
    card.height()
}

/// "Tahoe" for 26.x: the name macOS gives itself in About This Mac.
fn macos_name(version: &str) -> &'static str {
    match version.split('.').next() {
        Some("26") => "Tahoe",
        Some("15") => "Sequoia",
        _ => "",
    }
}

/// The picture: the live desktop while it runs, its last frame while it is off (dimmed, with the start button); the
/// canvas's gradient until there is one.
fn preview(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings, rect: Rect, on: bool) {
    let r16 = CornerRadius::same(16);
    ui.painter()
        .add(kit::shadow(6, 24, Color32::from_black_alpha(46)).as_shape(rect, r16));
    if let Some(t) = &app.model.preview {
        let gen = app.model.preview_gen;
        if app.preview_tex.as_ref().map(|(g, _)| *g) != Some(gen) {
            let img = egui::ColorImage::from_rgba_unmultiplied([t.width as usize, t.height as usize], &t.rgba);
            let tex = ui
                .ctx()
                .load_texture("beringia-preview", img, egui::TextureOptions::LINEAR);
            app.preview_tex = Some((gen, tex));
        }
    } else {
        app.preview_tex = None;
    }
    let painter = ui.painter_at(rect);
    if let Some((_, tex)) = &app.preview_tex {
        // cover the frame, centred, keeping the picture's aspect
        let [w, h] = tex.resolution().map(|v| v as f32);
        let scale = (rect.width() / w).max(rect.height() / h);
        let shown = Vec2::new(rect.width() / (w * scale), rect.height() / (h * scale));
        let uv = Rect::from_center_size(Pos2::new(0.5, 0.5), shown);
        painter.add(egui::epaint::RectShape::filled(rect, r16, Color32::WHITE).with_texture(tex.id(), uv));
    } else {
        gradient(&painter, rect, r16);
        if on {
            // the canvas's stand-in desktop: menu bar, four icons, the Dock
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(rect.width(), 12.0)),
                CornerRadius {
                    nw: 16,
                    ne: 16,
                    sw: 0,
                    se: 0,
                },
                Color32::from_white_alpha(51),
            );
            for (i, a) in [191u8, 128, 128, 191].iter().enumerate() {
                let o = rect.min + Vec2::new(18.0 + (i % 2) as f32 * 48.0, 28.0 + (i / 2) as f32 * 48.0);
                painter.rect_filled(
                    Rect::from_min_size(o, Vec2::splat(34.0)),
                    CornerRadius::same(9),
                    Color32::from_white_alpha(*a),
                );
            }
            painter.rect_filled(
                Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.bottom() - 14.0 - 17.0),
                    Vec2::new(200.0, 34.0),
                ),
                CornerRadius::same(11),
                Color32::from_white_alpha(77),
            );
        }
    }
    if on {
        // "实时" tag: right 10, top 20, 22 high, a green dot
        let label = rich(s.live, 11.0, Weight::Regular, Color32::WHITE);
        let size = kit::measure(ui, label.clone());
        let tag = Rect::from_min_size(
            Pos2::new(rect.right() - 10.0 - (size.x + 18.0 + 12.0), rect.top() + 20.0),
            Vec2::new(size.x + 18.0 + 12.0, 22.0),
        );
        painter.rect_filled(tag, CornerRadius::same(11), Color32::from_black_alpha(102));
        kit::dot(ui, Pos2::new(tag.left() + 12.0, tag.center().y), 6.0, p.green_live);
        kit::label_at(ui, Pos2::new(tag.left() + 21.0, tag.center().y - size.y / 2.0), label);
    } else {
        painter.rect_filled(rect, r16, Color32::from_rgba_unmultiplied(20, 20, 24, 140));
        // the start button over the picture: 76, white 90 %
        let c = rect.center();
        let b = Rect::from_center_size(c, Vec2::splat(76.0));
        let ok = app.model.start_blocked().is_none() && matches!(app.model.machine.power, Power::Off { .. });
        let resp = kit::named(
            ui.interact(
                b,
                ui.scope_id().with("preview-start"),
                if ok { Sense::click() } else { Sense::hover() },
            ),
            egui::Role::Button,
            ok,
            s.start,
        );
        ui.painter()
            .add(kit::shadow(8, 24, Color32::from_black_alpha(77)).as_shape(b, CornerRadius::same(38)));
        ui.painter().circle_filled(
            c,
            38.0,
            Color32::from_white_alpha(if resp.hovered() { 250 } else { 230 }),
        );
        icons::paint_at(
            ui,
            Icon::Play,
            0.0,
            c + Vec2::new(1.5, 0.0),
            30.0,
            Color32::from_rgb(0x1D, 0x1D, 0x1F),
        );
        if resp.clicked() {
            app.act(Action::Start);
        }
        let when = app.model.last_run.as_ref().map(|r| r.3.clone());
        let caption = match when {
            Some(w) => format!("{} · {w}", s.last_screen),
            None => s.last_screen.to_string(),
        };
        let text = rich(caption, 11.0, Weight::Regular, Color32::from_white_alpha(204));
        let h = kit::measure(ui, text.clone()).y;
        kit::label_at(ui, Pos2::new(rect.left() + 12.0, rect.bottom() - 12.0 - h), text);
    }
}

/// The canvas's picture gradient in a rounded rect (also the sidebar's avatar).
pub fn paint_gradient(ui: &Ui, rect: Rect, radius: f32) {
    gradient(ui.painter(), rect, CornerRadius::same(radius as u8));
}

/// linear-gradient(160deg, #1b2a4a, #3a2f5c 55%, #7a4a6a), as a mesh over the rounded rect's box.
fn gradient(painter: &egui::Painter, rect: Rect, r: CornerRadius) {
    let stops = [
        (0.0, Color32::from_rgb(0x1B, 0x2A, 0x4A)),
        (0.55, Color32::from_rgb(0x3A, 0x2F, 0x5C)),
        (1.0, Color32::from_rgb(0x7A, 0x4A, 0x6A)),
    ];
    // 160deg: from the top (slightly left) to the bottom (slightly right)
    let dir = Vec2::new((20f32).to_radians().sin(), (20f32).to_radians().cos());
    let half = (rect.width() * dir.x.abs() + rect.height() * dir.y.abs()) / 2.0;
    let color_at = |pt: Pos2| {
        let tt = (((pt - rect.center()).dot(dir) / half) + 1.0) / 2.0;
        let tt = tt.clamp(0.0, 1.0);
        let (mut a, mut b) = (stops[0], stops[2]);
        for w in stops.windows(2) {
            if tt >= w[0].0 && tt <= w[1].0 {
                (a, b) = (w[0], w[1]);
            }
        }
        let f = (tt - a.0) / (b.0 - a.0).max(1e-6);
        a.1.lerp_to_gamma(b.1, f)
    };
    // the rounded outline as a fan, each vertex its own color
    let path = egui::epaint::PathShape::closed_line(rounded_points(rect, r.nw as f32), Stroke::NONE);
    let mut mesh = egui::Mesh::default();
    let c = rect.center();
    mesh.colored_vertex(c, color_at(c));
    for pt in &path.points {
        mesh.colored_vertex(*pt, color_at(*pt));
    }
    let n = path.points.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn rounded_points(rect: Rect, r: f32) -> Vec<Pos2> {
    let mut pts = Vec::new();
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -90.0f32),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 90.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 180.0),
    ];
    for (c, start) in corners {
        for k in 0..=8 {
            let a = (start + k as f32 * 90.0 / 8.0).to_radians();
            pts.push(c + r * Vec2::new(a.cos(), a.sin()));
        }
    }
    pts
}

/// The state chip and the line beside it; returns the row's bottom.
fn state_row(ui: &mut Ui, app: &App, p: &Palette, s: &Strings, at: Pos2) -> f32 {
    let (state, lit) = power_text(s, &app.model);
    let (dot, text, fill) = if lit {
        (p.green, p.green_text, p.green.gamma_multiply(0.14))
    } else {
        (p.text3, p.chip_off_text, p.fill)
    };
    let label = rich(state, 12.0, Weight::Semibold, text);
    let size = kit::measure(ui, label.clone());
    let chip = Rect::from_min_size(at, Vec2::new(11.0 + 7.0 + 6.0 + size.x + 11.0, 26.0));
    ui.painter().rect_filled(chip, CornerRadius::same(13), fill);
    kit::dot(ui, Pos2::new(chip.left() + 11.0 + 3.5, chip.center().y), 7.0, dot);
    kit::label_at(ui, Pos2::new(chip.left() + 24.0, chip.center().y - size.y / 2.0), label);
    let side = match &app.model.machine.power {
        Power::Running { responding, .. } => {
            Some(if *responding { s.responding } else { s.not_responding }.to_string())
        }
        Power::Starting { .. } if app.model.machine.setup => Some(s.setup_waiting.to_string()),
        Power::Starting { phase, t } => Some(format!(
            "{} {}/5 · {:.0} s",
            phase_name(s, *phase),
            phase.index() + 1,
            t
        )),
        Power::Off {
            last: Some(LastRun::Failed { phase, .. }),
        } => Some(format!("{} · {} {}", s.last_failed, s.failed_at, phase_name(s, *phase))),
        Power::Off { .. } => app.model.last_run.as_ref().map(|(_, _, clean, when)| {
            let how = if *clean { s.last_normal_shutdown } else { s.last_failed };
            format!("{how} · {when}")
        }),
        Power::Stopping => None,
    };
    if let Some(side) = side {
        let l = rich(side, 12.0, Weight::Regular, p.text2);
        let h = kit::measure(ui, l.clone()).y;
        kit::label_at(ui, Pos2::new(chip.right() + 10.0, chip.center().y - h / 2.0), l);
    }
    chip.bottom()
}

/// Start or open the desktop, the window mode, sleep, restart and shut down; returns the row's bottom.
fn controls(ui: &mut Ui, app: &mut App, p: &Palette, s: &Strings, row: Rect) -> f32 {
    let running = matches!(app.model.machine.power, Power::Running { .. });
    let off = matches!(app.model.machine.power, Power::Off { .. });
    let mut x = row.left();
    // the three round buttons take the right (36 each, 10 apart); the middle keeps 12 from them
    let middle_end = row.right() - 3.0 * 36.0 - 2.0 * 10.0 - 12.0;
    if off {
        let ok = app.model.start_blocked().is_none();
        let r = capsule(ui, p, Pos2::new(x, row.top()), s.start, Some(Icon::Play), ok, 22.0);
        if r.0.clicked() {
            app.act(Action::Start);
        }
        x = r.1.right() + 8.0;
    } else {
        let r = capsule(ui, p, Pos2::new(x, row.top()), s.open_desktop, None, running, 16.0);
        if r.0.clicked() {
            app.act(Action::OpenDesktop);
        }
        x = r.1.right() + 8.0;
    }
    if let Some(i) = segmented_within_tips(
        ui,
        p,
        Pos2::new(x, row.top() + 2.0),
        s.window_mode,
        &window_modes(s),
        Some(&window_mode_descs(s)),
        app.model.window_mode().index(),
        (middle_end - x).max(120.0),
    ) {
        app.act(Action::SetWindowMode(WindowMode::ALL[i]));
    }
    // sleep, restart, shut down at the right: 36 round, gap 10
    let mut bx = row.right() - 36.0;
    for (icon, name, action) in [
        (Icon::Power, s.shutdown, Action::Shutdown),
        (Icon::Restart, s.restart, Action::Restart),
        (Icon::Moon, s.sleep, Action::Sleep),
    ] {
        let rect = Rect::from_min_size(Pos2::new(bx, row.top()), Vec2::splat(36.0));
        if round_button(ui, p, rect, icon, name, running).clicked() {
            app.act(action);
        }
        bx -= 46.0;
    }
    row.bottom()
}

/// The accent capsule: 36 high, radius 18, 14/600 white, optional leading icon (13, gap 8). Returns the response
/// and its rect.
pub fn capsule(
    ui: &mut Ui,
    p: &Palette,
    at: Pos2,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
    pad: f32,
) -> (egui::Response, Rect) {
    let text = rich(label, 14.0, Weight::Semibold, Color32::WHITE);
    let size = kit::measure(ui, text.clone());
    let icon_w = if icon.is_some() { 13.0 + 8.0 } else { 0.0 };
    let rect = Rect::from_min_size(at, Vec2::new(pad * 2.0 + icon_w + size.x, 36.0));
    let resp = kit::named(
        ui.interact(
            rect,
            ui.scope_id().with(("capsule", label)),
            if enabled { Sense::click() } else { Sense::hover() },
        ),
        egui::Role::Button,
        enabled,
        label,
    );
    let fill = if !enabled {
        p.accent.gamma_multiply(0.45)
    } else if resp.is_pointer_button_down_on() {
        p.accent_pressed
    } else {
        p.accent
    };
    ui.painter().rect_filled(rect, CornerRadius::same(18), fill);
    let mut x = rect.left() + pad;
    if let Some(i) = icon {
        icons::paint_at(ui, i, 0.0, Pos2::new(x + 6.5, rect.center().y), 13.0, Color32::WHITE);
        x += icon_w;
    }
    ui.painter().text(
        Pos2::new(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        kit::font(14.0, Weight::Semibold, label),
        Color32::WHITE,
    );
    (resp, rect)
}

/// The segmented control: track 2 px around 30-high segments (padding 0 12, radius 8), the chosen one white with a
/// shadow and semibold. Returns the index chosen this frame.
pub fn segmented(ui: &mut Ui, p: &Palette, at: Pos2, group: &str, items: &[&str], selected: usize) -> Option<usize> {
    segmented_within(ui, p, at, group, items, selected, f32::INFINITY)
}

/// The same within `max_w`: the segments' side padding (12) narrows, down to 6, where the texts need it.
pub fn segmented_within(
    ui: &mut Ui,
    p: &Palette,
    at: Pos2,
    group: &str,
    items: &[&str],
    selected: usize,
    max_w: f32,
) -> Option<usize> {
    segmented_within_tips(ui, p, at, group, items, None, selected, max_w)
}

#[allow(clippy::too_many_arguments)]
fn segmented_within_tips(
    ui: &mut Ui,
    p: &Palette,
    at: Pos2,
    group: &str,
    items: &[&str],
    tips: Option<&[&str]>,
    selected: usize,
    max_w: f32,
) -> Option<usize> {
    let texts: Vec<f32> = items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            let w = if i == selected {
                Weight::Semibold
            } else {
                Weight::Regular
            };
            kit::measure(ui, rich(*it, 12.0, w, p.text)).x
        })
        .collect();
    let n = items.len().max(1) as f32;
    let pad = ((max_w - 4.0 - texts.iter().sum::<f32>()) / n).clamp(10.0, 24.0);
    let widths: Vec<f32> = texts.iter().map(|t| t + pad).collect();
    let track = Rect::from_min_size(
        at - Vec2::new(0.0, 2.0),
        Vec2::new(widths.iter().sum::<f32>() + 4.0, 34.0),
    );
    let resp = ui.interact(track, ui.scope_id().with(("seg", group)), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::RadioGroup, true, group));
    ui.painter().rect_filled(track, CornerRadius::same(10), p.fill);
    let mut x = track.left() + 2.0;
    let mut chosen = None;
    for (i, it) in items.iter().enumerate() {
        let seg = Rect::from_min_size(Pos2::new(x, track.top() + 2.0), Vec2::new(widths[i], 30.0));
        let sel = i == selected;
        let mut r = ui.interact(seg, ui.scope_id().with(("seg", group, i)), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, *it));
        if let Some(tip) = tips.and_then(|t| t.get(i)) {
            r = r.on_hover_text(*tip);
        }
        if sel {
            ui.painter()
                .add(kit::shadow(1, 3, Color32::from_black_alpha(31)).as_shape(seg, CornerRadius::same(8)));
            ui.painter().rect_filled(seg, CornerRadius::same(8), p.segment_selected);
        }
        ui.painter().text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            *it,
            kit::font(12.0, if sel { Weight::Semibold } else { Weight::Regular }, it),
            p.text,
        );
        if r.clicked() && !sel {
            chosen = Some(i);
        }
        x += widths[i];
    }
    chosen
}

/// A 36 round button with an icon (16, stroke 2.2); dimmed when it can't act.
pub fn round_button(ui: &mut Ui, p: &Palette, rect: Rect, icon: Icon, name: &str, enabled: bool) -> egui::Response {
    let resp = kit::named(
        ui.interact(
            rect,
            ui.scope_id().with(("round", name)),
            if enabled { Sense::click() } else { Sense::hover() },
        ),
        egui::Role::Button,
        enabled,
        name,
    )
    .on_hover_text(name);
    let fill = if enabled && resp.hovered() {
        p.fill.gamma_multiply(1.8)
    } else {
        p.fill
    };
    ui.painter().circle_filled(rect.center(), 18.0, fill);
    let ink = if enabled { p.text } else { p.disabled_icon };
    icons::paint_at(ui, icon, 2.2, rect.center(), 16.0, ink);
    resp
}

/// The six details: three columns (gap 14 18), label 11, value 13/600 (clipped), sub-line 11. Returns the bottom.
fn info_grid(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings, area: Rect) -> f32 {
    let dash = s.unknown.to_string();
    let c = m.config.as_ref();
    let cpu = c.map(|c| format!("{} {}", c.cpus, s.cores)).unwrap_or(dash.clone());
    let mem = c.map(|c| format!("{} GB", c.memory_gb)).unwrap_or(dash.clone());
    let disp = c.map(|c| format!("{} × {}", c.width, c.height)).unwrap_or(dash.clone());
    let disp_sub = c.map(|c| format!("{} Hz · {} {}", c.refresh, s.scale, scale_name(s, &c.scale)));
    let disk = m.storage.disk.as_ref();
    let disk_v = disk.map(|d| bytes(d.size_bytes)).unwrap_or(dash.clone());
    let disk_sub = disk.map(|d| {
        format!(
            "{} VHDX · {} {}",
            if d.sparse { s.sparse } else { s.fixed },
            s.occupies,
            bytes(d.used_bytes)
        )
    });
    let running = matches!(m.machine.power, Power::Running { .. });
    let (net, net_sub) = match (&m.network, running) {
        (Some((on, via)), true) => (
            if *on { s.connected } else { s.disconnected }.to_string(),
            Some(via.clone()),
        ),
        _ => (s.via_windows.to_string(), Some(s.connects_after_start.to_string())),
    };
    let snd = c.and_then(|c| c.audio_out.clone()).unwrap_or(dash);
    let snd_sub = c.and_then(|c| c.mic_on_demand.then(|| s.mic_short.to_string()));
    let cells: [(&str, String, Option<String>); 6] = [
        (s.processor, cpu, c.and_then(|c| c.cpu_model.clone())),
        (s.memory, mem, None),
        (s.display, disp, disp_sub),
        (s.system_disk, disk_v, disk_sub),
        (s.network, net, net_sub),
        (s.sound, snd, snd_sub),
    ];
    let col_w = (area.width() - 2.0 * 18.0) / 3.0;
    let mut y = area.top();
    for row in cells.chunks(3) {
        let mut bottom = y;
        for (i, (label, value, sub)) in row.iter().enumerate() {
            let x = area.left() + i as f32 * (col_w + 18.0);
            let a = kit::label_at(ui, Pos2::new(x, y), rich(*label, 11.0, Weight::Regular, p.text2));
            let b = kit::label_clipped(
                ui,
                Pos2::new(x, a.bottom() + 2.0),
                col_w,
                rich(value, 13.0, Weight::Semibold, p.text),
            );
            let mut end = b.bottom();
            if let Some(sub) = sub {
                end = kit::label_wrapped(
                    ui,
                    Pos2::new(x, end + 2.0),
                    col_w,
                    rich(sub, 11.0, Weight::Regular, p.text2),
                )
                .bottom();
            }
            bottom = bottom.max(end);
        }
        y = bottom + 14.0;
    }
    y - 14.0
}

fn scale_name(s: &Strings, scale: &str) -> &'static str {
    match scale {
        "larger" => s.scale_larger,
        "space" => s.scale_space,
        _ => s.scale_default,
    }
}

/// A card of the grid: background, padding 14 16; returns the content box.
fn grid_card(ui: &Ui, p: &Palette, rect: Rect) -> Rect {
    kit::surface(ui, rect, 22.0, p.card, Some(kit::shadow(2, 16, p.card_shadow)), None);
    Rect::from_min_max(rect.min + Vec2::new(16.0, 14.0), rect.max - Vec2::new(16.0, 14.0))
}

/// Title (13/600) at the left, caption (11) at the right on the same baseline; returns the bottom.
fn card_head(ui: &mut Ui, p: &Palette, at: Rect, title: &str, caption: Option<&str>) -> f32 {
    let t = kit::label_at(ui, at.min, rich(title, 13.0, Weight::Semibold, p.text));
    if let Some(c) = caption {
        let l = rich(c, 11.0, Weight::Regular, p.text2);
        let size = kit::measure(ui, l.clone());
        kit::label_at(ui, Pos2::new(at.right() - size.x, t.bottom() - size.y - 1.0), l);
    }
    t.bottom()
}

/// The big figure: value 28/700 (tabular figures) and its unit 13/500 on one baseline; returns the bottom.
fn big(ui: &mut Ui, p: &Palette, at: Pos2, value: &str, unit: &str) -> f32 {
    let v = kit::label_at(ui, at, kit::num(value, 28.0, Weight::Bold, p.text));
    // the unit is a span inside the figure's: it inherits the figure's letter-spacing, -0.02em of 28 px
    let u = rich(format!(" {unit}"), 13.0, Weight::Medium, p.text2).extra_letter_spacing(-0.02 * 28.0);
    let size = kit::measure(ui, u.clone());
    kit::label_at(ui, Pos2::new(v.right(), v.bottom() - size.y - 4.0), u);
    v.bottom()
}

fn cpu_card(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings, rect: Rect) {
    let c = grid_card(ui, p, rect);
    let f = m.figures.as_ref();
    let cores = m.config.as_ref().map(|c| c.cpus).unwrap_or(0);
    let mut y = card_head(
        ui,
        p,
        c,
        s.processor,
        Some(&format!("{cores} {} · 60 {}", s.cores, s.seconds)),
    ) + 8.0;
    let (u, sy) = (f.and_then(|f| f.cpu_user), f.and_then(|f| f.cpu_system));
    let total = u
        .zip(sy)
        .map(|(u, s)| format!("{:.1}", u + s))
        .unwrap_or_else(|| s.unknown.into());
    y = big(ui, p, Pos2::new(c.left(), y), &total, s.load) + 8.0;
    let cores_now = f.map(|f| f.cores.clone()).unwrap_or_default();
    let core_count = cores_now.len().max(cores as usize).max(1);
    let core_rows = core_count.div_ceil(4);
    let main_chart_h = match core_rows {
        0 | 1 => 82.0,
        2 => 64.0,
        _ => 52.0,
    };
    let chart = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), main_chart_h));
    let user: Vec<f32> = m.history.iter().map(|f| f.cpu_user.unwrap_or(0.0)).collect();
    let both: Vec<f32> = m
        .history
        .iter()
        .map(|f| f.cpu_user.unwrap_or(0.0) + f.cpu_system.unwrap_or(0.0))
        .collect();
    area_chart(
        ui,
        p,
        chart,
        &[(both, p.red.gamma_multiply(0.75)), (user, p.accent.gamma_multiply(0.8))],
        None,
        true,
    );
    y = chart.bottom() + 8.0;
    let pct = |v: Option<f32>| v.map(|v| format!("{v:.1}%")).unwrap_or_else(|| s.unknown.into());
    let lw = (c.width() - 8.0) / 3.0;
    let mut legend_bottom = y;
    for (i, (color, name, v)) in [
        (p.accent, s.user, pct(u)),
        (p.red, s.system, pct(sy)),
        (p.idle, s.idle, pct(u.zip(sy).map(|(u, s)| 100.0 - u - s))),
    ]
    .into_iter()
    .enumerate()
    {
        let x = c.left() + i as f32 * (lw + 4.0);
        let n = kit::label_at(ui, Pos2::new(x + 11.0, y), rich(name, 10.0, Weight::Regular, p.text2));
        kit::swatch(ui, Pos2::new(x + 3.5, n.center().y), 7.0, color);
        let vr = kit::label_at(
            ui,
            Pos2::new(x, n.bottom() + 1.0),
            kit::num(v, 13.0, Weight::Semibold, p.text),
        );
        legend_bottom = legend_bottom.max(vr.bottom());
    }
    // "每个核心": mini per-core line charts arranged at most 4 per row, wrapping onto additional rows
    let section_top = legend_bottom + 8.0;
    if cores_now.is_empty() {
        // not read (no run, or its CPUs' placement unreadable): a dash with the reason, not flat lines
        let lab = rich(format!("{} {}", s.per_core, s.unknown), 10.0, Weight::Regular, p.text2);
        let r = kit::label_at(ui, Pos2::new(c.left(), section_top), lab);
        ui.interact(r, ui.scope_id().with("per-core-why"), Sense::hover())
            .on_hover_text(s.per_core_why);
        return;
    }
    let lab = rich(s.per_core, 10.0, Weight::Regular, p.text2);
    let lr = kit::label_at(ui, Pos2::new(c.left(), section_top), lab);
    let grid_top = lr.bottom() + 4.0;
    let avail_h = (c.bottom() - grid_top).max(20.0);
    let cols = core_count.min(4);
    let gap_x = 5.0;
    let gap_y = 5.0;
    let cell_w = (c.width() - gap_x * (cols - 1) as f32) / cols as f32;
    let cell_h = ((avail_h - gap_y * (core_rows - 1) as f32) / core_rows as f32).clamp(18.0, 38.0);
    let total_grid_h = cell_h * core_rows as f32 + gap_y * (core_rows - 1) as f32;
    let start_y = (c.bottom() - total_grid_h).max(grid_top);
    for i in 0..core_count {
        let row = i / 4;
        let col = i % 4;
        let x = c.left() + col as f32 * (cell_w + gap_x);
        let cy = start_y + row as f32 * (cell_h + gap_y);
        let cell = Rect::from_min_size(Pos2::new(x, cy), Vec2::new(cell_w, cell_h));
        let vals: Vec<f32> = m
            .history
            .iter()
            .map(|f| f.cores.get(i).copied().unwrap_or(0.0).clamp(0.0, 100.0))
            .collect();
        let now_v = cores_now.get(i).copied().unwrap_or(0.0).clamp(0.0, 100.0);
        core_line_chart(ui, p, cell, &vals, i + 1, now_v);
    }
}

/// A compact per-core sparkline chart (0-100) with subtle area fill, crisp polyline, core index badge, and hover readout.
fn core_line_chart(ui: &mut Ui, p: &Palette, rect: Rect, vals: &[f32], core_num: usize, now: f32) {
    let r5 = CornerRadius::same(5);
    ui.painter().rect_filled(rect, r5, p.core_track);
    let painter = ui.painter_at(rect.shrink(1.0));
    let inner = rect.shrink2(Vec2::new(1.5, 2.0));
    let cap = 60usize;
    let dx = inner.width() / (cap - 1) as f32;
    let pts: Vec<Pos2> = if vals.is_empty() {
        Vec::new()
    } else if vals.len() == 1 {
        let y = inner.bottom() - inner.height() * vals[0] / 100.0;
        vec![Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)]
    } else {
        let off = cap.saturating_sub(vals.len());
        vals.iter()
            .rev()
            .take(cap)
            .rev()
            .enumerate()
            .map(|(k, v)| {
                Pos2::new(
                    inner.left() + (off + k) as f32 * dx,
                    inner.bottom() - inner.height() * v.clamp(0.0, 100.0) / 100.0,
                )
            })
            .collect()
    };
    if pts.len() >= 2 {
        let fill_color = p.accent.gamma_multiply(0.22);
        let mut mesh = egui::Mesh::default();
        for (i, pt) in pts.iter().enumerate() {
            mesh.colored_vertex(*pt, fill_color);
            mesh.colored_vertex(Pos2::new(pt.x, inner.bottom()), fill_color);
            if i > 0 {
                let k = (i * 2) as u32;
                mesh.add_triangle(k - 2, k - 1, k);
                mesh.add_triangle(k - 1, k + 1, k);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.add(egui::Shape::line(pts, Stroke::new(1.4, p.accent)));
    }
    ui.painter()
        .rect_stroke(rect, r5, Stroke::new(0.5, p.chart_edge), egui::StrokeKind::Inside);
    let font = egui::FontId::new(8.5, crate::fonts::family(Weight::Regular, false, true));
    painter.text(
        rect.min + Vec2::new(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        format!("C{core_num}"),
        font,
        p.text3,
    );
    ui.interact(rect, ui.scope_id().with(("core-spark", core_num)), Sense::hover())
        .on_hover_text(format!("CPU {core_num} · {now:.1}%"));
}

fn memory_card(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings, rect: Rect) {
    let c = grid_card(ui, p, rect);
    let f = m.figures.as_ref();
    let alloc = m.config.as_ref().map(|c| format!("{} {} GB", s.allocated, c.memory_gb));
    let mut y = card_head(ui, p, c, s.memory, alloc.as_deref()) + 8.0;
    let used = f
        .and_then(|f| f.mem_used)
        .map(|b| format!("{:.2}", b as f64 / 1e9))
        .unwrap_or_else(|| s.unknown.into());
    y = big(ui, p, Pos2::new(c.left(), y), &used, &format!("GB {}", s.used)) + 8.0;
    let chart = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), 86.0));
    let total = m.config.as_ref().map(|c| c.memory_gb as f32 * 1e9).unwrap_or(0.0);
    let line: Vec<f32> = m
        .history
        .iter()
        .map(|f| {
            if total > 0.0 {
                f.mem_used.unwrap_or(0) as f32 / total * 100.0
            } else {
                0.0
            }
        })
        .collect();
    area_chart(
        ui,
        p,
        chart,
        &[(line.clone(), p.green.gamma_multiply(0.55))],
        Some((&line, p.green_line)),
        false,
    );
    let (pressure, pc) = match f.and_then(|f| f.pressure.as_deref()) {
        Some("normal") => (s.pressure_low, p.green_text),
        Some("warn") => (s.pressure_mid, p.orange),
        Some("critical") => (s.pressure_high, p.red),
        _ => (s.unknown, p.text2),
    };
    kit::label_at(
        ui,
        chart.min + Vec2::new(8.0, 6.0),
        rich(format!("{} · {pressure}", s.pressure), 10.0, Weight::Semibold, pc),
    );
    y = chart.bottom() + 8.0;
    let rows = [
        (p.accent, s.app_memory, f.and_then(|f| f.mem_app)),
        (p.orange, s.wired, f.and_then(|f| f.mem_wired)),
        (p.purple, s.compressed, f.and_then(|f| f.mem_compressed)),
        (p.idle, s.cached, f.and_then(|f| f.mem_cached)),
        (p.text3, s.swap, f.and_then(|f| f.swap_used)),
    ];
    for (i, (color, name, v)) in rows.into_iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), 19.0));
        kit::swatch(ui, Pos2::new(r.left() + 3.5, r.center().y), 7.0, color);
        let n = rich(name, 11.5, Weight::Regular, p.text_list);
        let h = kit::measure(ui, n.clone()).y;
        kit::label_at(ui, Pos2::new(r.left() + 13.0, r.center().y - h / 2.0), n);
        let v = kit::num(
            v.map(gb).unwrap_or_else(|| s.unknown.into()),
            11.5,
            Weight::Semibold,
            p.text,
        );
        let size = kit::measure(ui, v.clone());
        kit::label_at(ui, Pos2::new(r.right() - size.x, r.center().y - size.y / 2.0), v);
        if i < 4 {
            ui.painter().line_segment(
                [Pos2::new(r.left(), r.bottom()), Pos2::new(r.right(), r.bottom())],
                Stroke::new(0.5, p.row_line),
            );
        }
        y += 19.0;
    }
}

/// Memory as the canvas's list writes it: GB with two decimals, KB for nothing.
fn gb(b: u64) -> String {
    if b == 0 {
        "0 KB".into()
    } else {
        format!("{:.2} GB", b as f64 / 1e9)
    }
}

/// An area chart of up to 60 samples (0-100) in `rect` (radius 8, hairline, grid at 25/50/75), series stacked back to
/// front: `series[0]` is drawn first; with `scale` the 100/50/0 labels at the right.
fn area_chart(
    ui: &Ui,
    p: &Palette,
    rect: Rect,
    series: &[(Vec<f32>, Color32)],
    line: Option<(&[f32], Color32)>,
    scale: bool,
) {
    let r8 = CornerRadius::same(8);
    ui.painter().rect_filled(rect, r8, p.chart_bg);
    let painter = ui.painter_at(rect);
    for k in 1..4 {
        let y = rect.top() + rect.height() * k as f32 / 4.0;
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, p.chart_grid),
        );
    }
    let n = 60usize;
    let dx = rect.width() / (n - 1) as f32;
    let pts = |vals: &[f32]| -> Vec<Pos2> {
        let off = n.saturating_sub(vals.len());
        vals.iter()
            .rev()
            .take(n)
            .rev()
            .enumerate()
            .map(|(i, v)| {
                Pos2::new(
                    rect.left() + (off + i) as f32 * dx,
                    rect.bottom() - rect.height() * v.clamp(0.0, 100.0) / 100.0,
                )
            })
            .collect()
    };
    for (vals, color) in series {
        let top = pts(vals);
        if top.len() < 2 {
            continue;
        }
        // one quad per step: from the line down to the bottom
        let mut mesh = egui::Mesh::default();
        for (i, pt) in top.iter().enumerate() {
            mesh.colored_vertex(*pt, *color);
            mesh.colored_vertex(Pos2::new(pt.x, rect.bottom()), *color);
            if i > 0 {
                let k = (i * 2) as u32;
                mesh.add_triangle(k - 2, k - 1, k);
                mesh.add_triangle(k - 1, k + 1, k);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    if let Some((vals, color)) = line {
        let pl = pts(vals);
        if pl.len() > 1 {
            painter.add(egui::Shape::line(pl, Stroke::new(1.5, color)));
        }
    }
    ui.painter()
        .rect_stroke(rect, r8, Stroke::new(0.5, p.chart_edge), egui::StrokeKind::Inside);
    if scale {
        // the canvas's scale: a column at right 4, as wide as "100", its labels left-aligned, spread top to bottom
        let font = egui::FontId::new(9.0, crate::fonts::family(Weight::Regular, false, true));
        let w = ui.fonts_mut(|f| f.layout_no_wrap("100".into(), font.clone(), p.text3).size().x);
        let x = rect.right() - 4.0 - w;
        for (l, at, align) in [
            ("100", rect.top(), egui::Align2::LEFT_TOP),
            ("50", rect.center().y, egui::Align2::LEFT_CENTER),
            ("0", rect.bottom(), egui::Align2::LEFT_BOTTOM),
        ] {
            painter.text(Pos2::new(x, at), align, l, font.clone(), p.text3);
        }
    }
}

/// The dark log card (span 2): title, "全部日志", for the last run its summary line, then the lines in JetBrains
/// Mono 11.5 / 1.65 that fit.
fn log_card(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings, rect: Rect, title: &str, last: bool) {
    kit::surface(ui, rect, 22.0, p.log_bg, None, None);
    let c = rect.shrink(16.0);
    let t = kit::label_at(ui, c.min, rich(title, 13.0, Weight::Semibold, p.log_title));
    let l = rich(s.all_logs, 12.0, Weight::Regular, p.link_on_log);
    let size = kit::measure(ui, l.clone());
    kit::label_at(ui, Pos2::new(c.right() - size.x, t.center().y - size.y / 2.0), l);
    let mut y = t.bottom() + 8.0;
    if last {
        if let Some((ran_s, desktop_s, clean, _)) = &m.last_run {
            let mut x = c.left();
            let mut parts = vec![(format!("{} {}:{:02}", s.ran, ran_s / 3600, ran_s / 60 % 60), p.log_dim)];
            if let Some(d) = desktop_s {
                parts.push((format!("{} {d:.1} s", s.boot_to_desktop), p.log_dim));
            }
            parts.push(if *clean {
                (s.normal_shutdown.to_string(), p.green_live)
            } else {
                (s.last_failed.to_string(), p.red)
            });
            let mut bottom = y;
            for (text, color) in parts {
                let r = kit::label_at(ui, Pos2::new(x, y), rich(text, 11.0, Weight::Regular, color));
                x = r.right() + 16.0;
                bottom = r.bottom();
            }
            y = bottom + 8.0;
        }
    }
    let lh = 11.5 * 1.65;
    let rows = ((c.bottom() - y) / lh).floor().max(0.0) as usize;
    let lines: Vec<&String> = match &m.machine.power {
        Power::Off {
            last: Some(LastRun::Failed { log_tail, .. }),
        } if last => log_tail.iter().collect(),
        _ => m.log.iter().collect(),
    };
    let from = lines.len().saturating_sub(rows);
    for l in &lines[from..] {
        let r = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), lh));
        kit::put_left(
            ui,
            r,
            egui::Label::new(kit::mono(l.as_str(), 11.5, p.log_text)).truncate(),
        );
        y += lh;
    }
}

/// Before a start: whether it can, and each check with its finding (a green or red disc, the name 13/600 in 96 px,
/// the detail 12).
fn checks_card(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings, rect: Rect) {
    let c = grid_card(ui, p, Rect::from_min_max(rect.min, rect.max));
    let c = Rect::from_min_max(c.min + Vec2::new(0.0, 2.0), c.max);
    let t = kit::label_at(ui, c.min, rich(s.prestart, 13.0, Weight::Semibold, p.text));
    let (verdict, vc) = match m.start_blocked() {
        None => (s.can_start, p.green_ok),
        Some(_) => (s.cannot_start, p.red),
    };
    let v = rich(verdict, 12.0, Weight::Semibold, vc);
    let size = kit::measure(ui, v.clone());
    // the canvas's head row has no alignment of its own: both lines start at its top
    kit::label_at(ui, Pos2::new(c.right() - size.x, t.top()), v);
    let mut y = t.bottom() + 6.0;
    let cfg = m.config.as_ref();
    let mut rows: Vec<(bool, String, String)> = Vec::new();
    rows.push((
        true,
        s.memory.into(),
        cfg.map(|c| format!("{} {} GB，{} {} GB", s.host_free, c.host_memory_gb, s.need, c.memory_gb))
            .unwrap_or_else(|| s.unknown.into()),
    ));
    if let Some(d) = m.storage.disk.as_ref() {
        rows.push((
            d.present,
            s.system_disk.into(),
            format!("{} {}", d.path, if d.present { s.accessible } else { s.disk_missing }),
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
    // what `beringia doctor` found wrong, as it says it
    for d in m.doctor.iter().filter(|d| !d.ok()) {
        rows.push((false, d.id.clone(), d.detail.clone()));
    }
    // the names' column: as wide as the widest name on one line (English's are long), at most 45 % of the card
    let nw = rows
        .iter()
        .map(|(_, n, _)| kit::measure(ui, rich(n.as_str(), 13.0, Weight::Semibold, p.text)).x)
        .fold(96.0f32, f32::max)
        .min(c.width() * 0.45);
    for (ok, name, detail) in rows {
        if y + 34.0 > c.bottom() {
            break;
        }
        let r = Rect::from_min_size(Pos2::new(c.left(), y), Vec2::new(c.width(), 34.0));
        let disc = Pos2::new(r.left() + 9.0, r.center().y);
        ui.painter().circle_filled(disc, 9.0, if ok { p.green } else { p.red });
        icons::paint_at(
            ui,
            if ok { Icon::Check } else { Icon::Close },
            4.0,
            disc,
            10.0,
            Color32::WHITE,
        );
        let n = rich(name, 13.0, Weight::Semibold, p.text);
        let nh = kit::measure(ui, n.clone()).y;
        kit::label_clipped(ui, Pos2::new(r.left() + 28.0, r.center().y - nh / 2.0), nw, n);
        let d = rich(detail, 12.0, Weight::Regular, p.text2);
        let h = kit::measure(ui, d.clone()).y;
        kit::label_clipped(
            ui,
            Pos2::new(r.left() + 28.0 + nw + 10.0, r.center().y - h / 2.0),
            r.width() - 38.0 - nw,
            d,
        );
        // the card is a flex column with gap 6: between the rows too
        y += 34.0 + 6.0;
    }
    if let Power::Off {
        last: Some(LastRun::Failed { reason, help, .. }),
    } = &m.machine.power
    {
        let mut yy = y + 6.0;
        for (text, color) in [(Some(reason.clone()), p.red), (help.clone(), p.text2)] {
            if let Some(t) = text {
                yy = kit::label_wrapped(
                    ui,
                    Pos2::new(c.left(), yy),
                    c.width(),
                    rich(t, 12.0, Weight::Regular, color),
                )
                .bottom()
                    + 4.0;
            }
        }
    }
}
