// SPDX-License-Identifier: GPL-2.0-only
//! The canvas's building blocks: card, value cell, switch, segmented control, capsule and round buttons, charts, the
//! log terminal. Every one takes its colors from the palette and says what it is to the accessibility tree.
use egui::{
    Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Pos2, Rect, Response, RichText, Role, Sense,
    Stroke, Ui, Vec2, WidgetInfo,
};

use crate::fonts;
use crate::theme::Palette;

pub fn text(ui: &mut Ui, s: impl Into<String>, size: f32, color: Color32) -> Response {
    ui.label(RichText::new(s).size(size).color(color))
}

pub fn strong(ui: &mut Ui, s: impl Into<String>, size: f32, color: Color32) -> Response {
    ui.label(RichText::new(s).size(size).color(color).family(fonts::semibold()))
}

pub fn title(ui: &mut Ui, s: impl Into<String>, size: f32, color: Color32) -> Response {
    ui.label(RichText::new(s).size(size).color(color).family(fonts::bold()))
}

/// A card: white 86 % (light) or 7 % (dark), radius 22, padding 14-18.
pub fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(p.card)
        .corner_radius(CornerRadius::same(22))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A titled card: 13/600 title, an optional caption at the right.
pub fn titled_card<R>(
    ui: &mut Ui,
    p: &Palette,
    title_text: &str,
    caption: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    card(ui, p, |ui| {
        ui.horizontal(|ui| {
            strong(ui, title_text, 13.0, p.text);
            if let Some(c) = caption {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    text(ui, c, 11.0, p.text2);
                });
            }
        });
        ui.add_space(6.0);
        add(ui)
    })
}

/// Label (11, secondary), value (13/600), optional sub-line (11, secondary).
pub fn value_cell(ui: &mut Ui, p: &Palette, label: &str, value: &str, sub: Option<&str>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        text(ui, label, 11.0, p.text2);
        strong(ui, value, 13.0, p.text);
        if let Some(s) = sub {
            text(ui, s, 11.0, p.text2);
        }
    });
}

/// A row of a grouped list: label (and hint) at the left, `right` at the right.
pub fn row(ui: &mut Ui, p: &Palette, label: &str, hint: Option<&str>, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            text(ui, label, 13.0, p.text);
            if let Some(h) = hint {
                text(ui, h, 11.0, p.text2);
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    ui.add_space(4.0);
}

/// An on/off switch (role switch, its label as its name).
pub fn switch(ui: &mut Ui, p: &Palette, label: &str, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let value = *on;
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, true, value, label));
    let t = ui.ctx().animate_bool(resp.id, value);
    let fill = if value { p.green } else { p.fill.gamma_multiply(2.0) };
    ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter()
        .circle_filled(Pos2::new(x, rect.center().y), 9.0, Color32::WHITE);
    resp
}

/// A segmented control; returns the index chosen this frame.
pub fn segmented(ui: &mut Ui, p: &Palette, group: &str, items: &[&str], selected: usize) -> Option<usize> {
    let mut chosen = None;
    Frame::new()
        .fill(p.fill)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, item) in items.iter().enumerate() {
                    let sel = i == selected;
                    let rich = RichText::new(*item).size(12.0).color(p.text);
                    let rich = if sel { rich.family(fonts::semibold()) } else { rich };
                    let b = egui::Button::new(rich)
                        .fill(if sel { p.segment_selected } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(8)
                        .min_size(Vec2::new(0.0, 28.0));
                    let r = ui.add(b);
                    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, sel, *item));
                    if r.clicked() && !sel {
                        chosen = Some(i);
                    }
                }
            });
        })
        .response
        .widget_info(|| WidgetInfo::labeled(Role::RadioGroup, true, group));
    chosen
}

/// A capsule button: filled with the accent (primary) or the neutral fill.
pub fn capsule(ui: &mut Ui, p: &Palette, label: &str, primary: bool, enabled: bool) -> Response {
    let (fill, color) = if primary {
        (p.accent, Color32::WHITE)
    } else {
        (p.fill, p.text)
    };
    let b = egui::Button::new(RichText::new(label).size(14.0).color(color).family(fonts::semibold()))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(18)
        .min_size(Vec2::new(0.0, 36.0));
    ui.add_enabled(enabled, b)
}

/// A small capsule (12/600) for secondary actions inside cards.
pub fn small_button(ui: &mut Ui, p: &Palette, label: &str, enabled: bool) -> Response {
    let b = egui::Button::new(RichText::new(label).size(12.0).color(p.text).family(fonts::semibold()))
        .fill(p.fill)
        .stroke(Stroke::NONE)
        .corner_radius(14)
        .min_size(Vec2::new(0.0, 28.0));
    ui.add_enabled(enabled, b)
}

#[derive(Clone, Copy)]
pub enum Icon {
    Sleep,
    Restart,
    Power,
    Up,
    Down,
    Close,
}

/// A round 36 px button with a drawn icon; `label` is its accessible name and tooltip.
pub fn icon_button(ui: &mut Ui, p: &Palette, icon: Icon, label: &str, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(36.0), sense);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let resp = resp.on_hover_text(label);
    let fill = if resp.hovered() && enabled {
        p.fill.gamma_multiply(1.8)
    } else {
        p.fill
    };
    ui.painter().circle_filled(rect.center(), 18.0, fill);
    let ink = if enabled { p.text } else { p.text3 };
    let c = rect.center();
    let s = Stroke::new(2.0, ink);
    let painter = ui.painter();
    match icon {
        Icon::Sleep => {
            painter.circle_stroke(c, 6.0, s);
            painter.circle_filled(c + Vec2::new(3.5, -3.0), 5.0, fill);
        }
        Icon::Restart => {
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -2.3 + i as f32 * 0.27;
                    c + 6.5 * Vec2::new(a.cos(), a.sin())
                })
                .collect();
            painter.add(egui::Shape::line(pts, s));
            painter.line_segment([c + Vec2::new(-6.0, -6.5), c + Vec2::new(-6.0, -2.0)], s);
        }
        Icon::Power => {
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -0.9 - i as f32 * 0.235;
                    c + 6.5 * Vec2::new(a.cos(), -a.sin())
                })
                .collect();
            painter.add(egui::Shape::line(pts, s));
            painter.line_segment([c + Vec2::new(0.0, -8.0), c + Vec2::new(0.0, -1.0)], s);
        }
        Icon::Up | Icon::Down => {
            let d = if matches!(icon, Icon::Up) { -1.0 } else { 1.0 };
            painter.line_segment([c + Vec2::new(-4.0, -2.0 * d), c + Vec2::new(0.0, 2.0 * d)], s);
            painter.line_segment([c + Vec2::new(0.0, 2.0 * d), c + Vec2::new(4.0, -2.0 * d)], s);
        }
        Icon::Close => {
            painter.line_segment([c + Vec2::new(-4.0, -4.0), c + Vec2::new(4.0, 4.0)], s);
            painter.line_segment([c + Vec2::new(-4.0, 4.0), c + Vec2::new(4.0, -4.0)], s);
        }
    }
    resp
}

/// A status chip: a dot and the text on a tint of the color.
pub fn chip(ui: &mut Ui, text_color: Color32, dot: Color32, s: &str) -> Response {
    Frame::new()
        .fill(dot.gamma_multiply(0.16))
        .corner_radius(CornerRadius::same(13))
        .inner_margin(Margin::symmetric(11, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 3.5, dot);
                ui.label(RichText::new(s).size(12.0).color(text_color).family(fonts::semibold()));
            });
        })
        .response
}

/// An area chart of up to 60 samples (0-100), stacked series drawn back to front: `series[0]` is the top one.
pub fn area_chart(
    ui: &mut Ui,
    p: &Palette,
    height: f32,
    series: &[(Vec<f32>, Color32)],
    line: Option<(&[f32], Color32)>,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(8), p.chart_bg);
    for k in 1..4 {
        let y = rect.top() + rect.height() * k as f32 / 4.0;
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, p.chart_grid),
        );
    }
    let n = 60usize;
    let dx = rect.width() / (n - 1) as f32;
    let at = |vals: &[f32], i: usize| -> Option<f32> {
        let off = n.saturating_sub(vals.len());
        (i >= off).then(|| vals[i - off].clamp(0.0, 100.0))
    };
    for (vals, color) in series {
        for i in 0..n {
            if let Some(v) = at(vals, i) {
                let x = rect.left() + i as f32 * dx;
                let y = rect.bottom() - rect.height() * v / 100.0;
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(x - dx / 2.0, y), Pos2::new(x + dx / 2.0, rect.bottom())),
                    0.0,
                    *color,
                );
            }
        }
    }
    if let Some((vals, color)) = line {
        let pts: Vec<Pos2> = (0..n)
            .filter_map(|i| {
                at(vals, i).map(|v| Pos2::new(rect.left() + i as f32 * dx, rect.bottom() - rect.height() * v / 100.0))
            })
            .collect();
        if pts.len() > 1 {
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
        }
    }
    for (i, l) in ["100", "50", "0"].iter().enumerate() {
        let y = rect.top() + 6.0 + i as f32 * (rect.height() - 12.0) / 2.0;
        painter.text(
            Pos2::new(rect.right() - 4.0, y),
            Align2::RIGHT_CENTER,
            *l,
            FontId::new(9.0, FontFamily::Proportional),
            p.text3,
        );
    }
}

/// Per-core bars (0-100 each).
pub fn core_bars(ui: &mut Ui, p: &Palette, cores: &[f32]) {
    let n = cores.len().max(1);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    let w = (rect.width() - 3.0 * (n - 1) as f32) / n as f32;
    for (i, v) in cores.iter().enumerate() {
        let x = rect.left() + i as f32 * (w + 3.0);
        let bar = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w, 22.0));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(3), p.idle.gamma_multiply(0.6));
        let h = 22.0 * v.clamp(0.0, 100.0) / 100.0;
        ui.painter().rect_filled(
            Rect::from_min_max(Pos2::new(x, bar.bottom() - h), bar.max),
            CornerRadius::same(3),
            p.accent,
        );
    }
}

/// A legend entry: a 7 px square of the color, the name, the value under it.
pub fn legend(ui: &mut Ui, p: &Palette, color: Color32, name: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(2), color);
            text(ui, name, 10.0, p.text2);
        });
        strong(ui, value, 13.0, p.text);
    });
}

/// The log terminal: dark, JetBrains Mono 11.5, the last lines that fit.
pub fn log_lines(ui: &mut Ui, p: &Palette, lines: &[String]) {
    let rows = ((ui.available_height() / 19.0).floor() as usize).clamp(3, 40);
    let from = lines.len().saturating_sub(rows);
    for l in &lines[from..] {
        ui.label(
            RichText::new(l)
                .size(11.5)
                .color(p.log_text)
                .family(FontFamily::Monospace),
        );
    }
}

/// Bytes as the canvas writes them: GB with two decimals under 10, whole above; MB and KB below a GB.
pub fn bytes(b: u64) -> String {
    let gb = b as f64 / 1e9;
    if b == 0 {
        "0 KB".into()
    } else if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.2} GB")
    } else if b >= 1_000_000 {
        format!("{:.0} MB", b as f64 / 1e6)
    } else {
        format!("{:.0} KB", (b as f64 / 1e3).max(1.0))
    }
}
