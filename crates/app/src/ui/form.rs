// SPDX-License-Identifier: GPL-2.0-only
//! The canvas's form pages (配置, 存储, 安装与更新, 设置): the page head, grouped lists under a section title, and
//! the controls that end their rows. A row lays out right to left: its controls are measured first (a dry run of
//! the same closure), then the title takes what is left.
use egui::{Color32, CornerRadius, Pos2, Rect, Response, Role, Sense, Stroke, Ui, Vec2};

use super::icons::{self, Icon};
use super::kit::{self, rich, Weight};
use crate::theme::Palette;

/// The page head: the line above (12, secondary), the title (26/700), and at the right `right` (laid out right to
/// left from the head's right edge, vertically centred).
pub fn head(ui: &mut Ui, p: &Palette, sub: &str, title: &str, right: impl FnOnce(&mut Ui, Rect)) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        head_inner(ui, p, sub, title, right)
    });
}

fn head_inner(ui: &mut Ui, p: &Palette, sub: &str, title: &str, right: impl FnOnce(&mut Ui, Rect)) {
    let w = ui.available_width();
    let top = ui.cursor().min;
    let a = kit::label_at(ui, top, rich(sub, 12.0, Weight::Regular, p.text2));
    let b = kit::label_at(
        ui,
        Pos2::new(top.x, a.bottom() + 2.0),
        rich(title, 26.0, Weight::Bold, p.text),
    );
    let rect = Rect::from_min_max(top, Pos2::new(top.x + w, b.bottom() + 4.0));
    right(ui, rect);
    ui.allocate_rect(rect, Sense::hover());
}

/// The orange chip of the head: 28 high, radius 14, 12/600.
pub fn warn_chip(ui: &mut Ui, p: &Palette, head: Rect, text: &str) {
    let l = rich(text, 12.0, Weight::Semibold, p.warn_text);
    let size = kit::measure(ui, l.clone());
    let r = Rect::from_min_size(
        Pos2::new(head.right() - size.x - 24.0, head.center().y - 14.0),
        Vec2::new(size.x + 24.0, 28.0),
    );
    ui.painter().rect_filled(r, CornerRadius::same(14), p.warn_bg);
    kit::label_at(ui, Pos2::new(r.left() + 12.0, r.center().y - size.y / 2.0), l);
}

/// A capsule of the head (32 high, padding 0 16, radius 16): the accent one (13/600 white) or the neutral one
/// (white 85 %, hairline). `right` is its right edge; returns the response and its rect.
pub fn head_button(
    ui: &mut Ui,
    p: &Palette,
    right: f32,
    cy: f32,
    label: &str,
    primary: bool,
    enabled: bool,
) -> (Response, Rect) {
    capsule(ui, p, right, cy, label, primary, enabled, 16.0)
}

/// A sheet's own action (创建 and the like): the head's accent capsule with padding 0 18.
pub fn sheet_button(ui: &mut Ui, p: &Palette, right: f32, cy: f32, label: &str, enabled: bool) -> (Response, Rect) {
    capsule(ui, p, right, cy, label, true, enabled, 18.0)
}

#[allow(clippy::too_many_arguments)]
fn capsule(
    ui: &mut Ui,
    p: &Palette,
    right: f32,
    cy: f32,
    label: &str,
    primary: bool,
    enabled: bool,
    pad: f32,
) -> (Response, Rect) {
    let (w, color) = if primary {
        (Weight::Semibold, Color32::WHITE)
    } else {
        (Weight::Regular, p.text)
    };
    let l = rich(label, 13.0, w, color);
    let size = kit::measure(ui, l.clone());
    let r = Rect::from_min_size(
        Pos2::new(right - size.x - 2.0 * pad, cy - 16.0),
        Vec2::new(size.x + 2.0 * pad, 32.0),
    );
    let resp = kit::named(
        ui.interact(r, ui.scope_id().with(("head-button", label)), sense(enabled)),
        Role::Button,
        enabled,
        label,
    );
    let r16 = CornerRadius::same(16);
    if primary {
        let fill = if !enabled {
            p.accent.gamma_multiply(0.45)
        } else if resp.is_pointer_button_down_on() {
            p.accent_pressed
        } else {
            p.accent
        };
        ui.painter().rect_filled(r, r16, fill);
    } else {
        ui.painter().rect_filled(r, r16, p.button_bg);
        ui.painter()
            .rect_stroke(r, r16, Stroke::new(0.5, p.button_ring), egui::StrokeKind::Outside);
    }
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        label,
        kit::font(13.0, w, label),
        color,
    );
    (resp, r)
}

fn sense(enabled: bool) -> Sense {
    if enabled {
        Sense::click()
    } else {
        Sense::hover()
    }
}

/// A section: its title (13/600 secondary, padding-left 6), gap 6, then the grouped list (radius 16, the card's
/// ground and shadow, rows split by hairlines), and an optional footnote (11, padding 0 6).
pub fn section(ui: &mut Ui, p: &Palette, title: &str, foot: Option<&str>, rows: impl FnOnce(&mut List)) {
    ui.push_id(("section", title), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        section_inner(ui, p, title, foot, rows)
    });
}

fn section_inner(ui: &mut Ui, p: &Palette, title: &str, foot: Option<&str>, rows: impl FnOnce(&mut List)) {
    let x = ui.cursor().min.x;
    let w = ui.available_width();
    let t = kit::label_at(
        ui,
        ui.cursor().min + Vec2::new(8.0, 0.0),
        rich(title, 13.0, Weight::Semibold, p.text2),
    );
    ui.allocate_rect(
        Rect::from_min_max(Pos2::new(x, t.top()), Pos2::new(x + w, t.bottom() + 9.0)),
        Sense::hover(),
    );
    list(ui, p, rows);
    if let Some(f) = foot {
        let top = ui.cursor().min + Vec2::new(8.0, 8.0);
        let r = kit::label_wrapped(ui, top, w - 16.0, rich(f, 11.5, Weight::Regular, p.text2));
        ui.allocate_rect(
            Rect::from_min_max(Pos2::new(x, top.y - 8.0), Pos2::new(x + w, r.bottom())),
            Sense::hover(),
        );
    }
}

/// The grouped list alone.
pub fn list(ui: &mut Ui, p: &Palette, rows: impl FnOnce(&mut List)) {
    let x = ui.cursor().min.x;
    let w = ui.available_width();
    let top = ui.cursor().min.y;
    let bg = kit::slot(ui);
    let mut l = List {
        p: *p,
        x,
        w,
        y: top,
        rules: Vec::new(),
        ui,
    };
    rows(&mut l);
    let List { y, rules, ui, .. } = l;
    let rect = Rect::from_min_max(Pos2::new(x, top), Pos2::new(x + w, y));
    kit::fill_slot(ui, bg, rect, 16.0, p.card, Some(kit::shadow(2, 14, p.card_shadow)));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(16),
        Stroke::new(0.5, p.separator),
        egui::StrokeKind::Inside,
    );
    // Apple HIG inset hairline between rows (not after the last)
    let inset = 16.0_f32.min(w * 0.2);
    for ry in rules.iter().take(rules.len().saturating_sub(1)) {
        ui.painter().line_segment(
            [Pos2::new(x + inset, *ry), Pos2::new(x + w - inset, *ry)],
            Stroke::new(0.5, p.separator),
        );
    }
    ui.allocate_rect(rect, Sense::hover());
}

pub struct List<'a> {
    p: Palette,
    x: f32,
    w: f32,
    y: f32,
    rules: Vec<f32>,
    pub ui: &'a mut Ui,
}

impl List<'_> {
    /// A row: min height 46, padding 6 16, title 13 and its line 11 at the left, the controls at the right.
    pub fn row(&mut self, title: &str, sub: Option<&str>, controls: impl FnMut(&mut Row)) {
        self.row_with(title, sub, Weight::Regular, controls);
    }

    /// A row whose title has weight `tw` (the snapshots' names are 600). Returns the row's own response (a secondary
    /// click on it, for a context menu); its controls answer for themselves.
    pub fn row_with(
        &mut self,
        title: &str,
        sub: Option<&str>,
        tweight: Weight,
        mut controls: impl FnMut(&mut Row),
    ) -> egui::Response {
        let p = self.p;
        // measure the controls
        // the controls' ids: the title and its line (two snapshots of a kind share a title)
        let pad_x = 16.0;
        let key = format!("{title}\u{1}{}", sub.unwrap_or(""));
        let mut dry = Row {
            ui: self.ui,
            key: key.clone(),
            p,
            right: self.x + self.w - pad_x,
            cy: 0.0,
            measure: true,
        };
        controls(&mut dry);
        let ctrl_w = self.x + self.w - pad_x - dry.right;
        let tw = (self.w - 2.0 * pad_x - if ctrl_w > 0.0 { ctrl_w + 16.0 } else { 0.0 }).max(40.0);
        let tg = kit::galley(self.ui, rich(title, 13.0, tweight, p.text), Some(tw));
        let sg = sub.map(|s| kit::galley(self.ui, rich(s, 11.5, Weight::Regular, p.text2), Some(tw)));
        let text_h = tg.size().y + sg.as_ref().map(|g| g.size().y + 2.0).unwrap_or(0.0);
        // Apple HIG breathable row: min-height 48 px, 8 px top/bottom padding
        let h = (text_h + 16.0 + 0.5).max(48.0);
        let rect = Rect::from_min_size(Pos2::new(self.x, self.y), Vec2::new(self.w, h));
        let ty = rect.center().y - text_h / 2.0;
        let t = kit::label_wrapped(
            self.ui,
            Pos2::new(self.x + pad_x, ty),
            tw,
            rich(title, 13.0, tweight, p.text),
        );
        if let Some(s) = sub {
            kit::label_wrapped(
                self.ui,
                Pos2::new(self.x + pad_x, t.bottom() + 3.0),
                tw,
                rich(s, 11.5, Weight::Regular, p.text2),
            );
        }
        // before the controls, so that they are on top of it
        let id = self.ui.make_persistent_id(("form-row", &key, self.x as i32));
        let resp = self.ui.interact(rect, id, egui::Sense::click());
        let mut row = Row {
            ui: self.ui,
            key,
            p,
            right: self.x + self.w - pad_x,
            cy: rect.center().y,
            measure: false,
        };
        controls(&mut row);
        self.y += h;
        self.rules.push(self.y);
        resp
    }

    /// A row with a 32x32 leading rounded app icon (or deterministic Apple-style monogram badge when `icon` is None).
    pub fn row_icon(
        &mut self,
        icon: Option<&egui::TextureHandle>,
        fallback_glyph: &str,
        fallback_tint: Color32,
        title: &str,
        sub: Option<&str>,
        mut controls: impl FnMut(&mut Row),
    ) -> egui::Response {
        let p = self.p;
        let pad_x = 14.0;
        let icon_sz = 32.0;
        let icon_gap = 12.0;
        let key = format!("{title}\u{1}{}", sub.unwrap_or(""));
        let mut dry = Row {
            ui: self.ui,
            key: key.clone(),
            p,
            right: self.x + self.w - pad_x,
            cy: 0.0,
            measure: true,
        };
        controls(&mut dry);
        let ctrl_w = self.x + self.w - pad_x - dry.right;
        let text_x = self.x + pad_x + icon_sz + icon_gap;
        let tw = (self.x + self.w - pad_x - text_x - if ctrl_w > 0.0 { ctrl_w + 16.0 } else { 0.0 }).max(40.0);
        let tg = kit::galley(self.ui, rich(title, 13.5, Weight::Semibold, p.text), Some(tw));
        let sg = sub.map(|s| kit::galley(self.ui, rich(s, 11.5, Weight::Regular, p.text2), Some(tw)));
        let text_h = tg.size().y + sg.as_ref().map(|g| g.size().y + 2.0).unwrap_or(0.0);
        let h = (text_h + 18.0 + 0.5).max(54.0);
        let rect = Rect::from_min_size(Pos2::new(self.x, self.y), Vec2::new(self.w, h));
        let icon_rect = Rect::from_center_size(
            Pos2::new(self.x + pad_x + icon_sz * 0.5, rect.center().y),
            Vec2::splat(icon_sz),
        );
        if let Some(tex) = icon {
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            self.ui.painter().image(tex.id(), icon_rect, uv, Color32::WHITE);
        } else {
            let r8 = CornerRadius::same(8);
            self.ui.painter().rect_filled(icon_rect, r8, fallback_tint);
            self.ui.painter().rect_stroke(
                icon_rect,
                r8,
                Stroke::new(0.5, Color32::from_black_alpha(24)),
                egui::StrokeKind::Inside,
            );
            self.ui.painter().text(
                icon_rect.center(),
                egui::Align2::CENTER_CENTER,
                fallback_glyph,
                kit::font(15.0, Weight::Bold, fallback_glyph),
                Color32::WHITE,
            );
        }
        let ty = rect.center().y - text_h / 2.0;
        let t = kit::label_wrapped(
            self.ui,
            Pos2::new(text_x, ty),
            tw,
            rich(title, 13.5, Weight::Semibold, p.text),
        );
        if let Some(s) = sub {
            kit::label_wrapped(
                self.ui,
                Pos2::new(text_x, t.bottom() + 2.0),
                tw,
                rich(s, 11.5, Weight::Regular, p.text2),
            );
        }
        let id = self.ui.make_persistent_id(("form-icon-row", &key, self.x as i32));
        let resp = self.ui.interact(rect, id, egui::Sense::click());
        let mut row = Row {
            ui: self.ui,
            key,
            p,
            right: self.x + self.w - pad_x,
            cy: rect.center().y,
            measure: false,
        };
        controls(&mut row);
        self.y += h;
        self.rules.push(self.y);
        resp
    }

    /// A row drawn entirely by `draw` in its rect (height `h`), for rows the canvas lays out differently.
    pub fn custom(&mut self, h: f32, draw: impl FnOnce(&mut Ui, &Palette, Rect)) {
        let rect = Rect::from_min_size(Pos2::new(self.x, self.y), Vec2::new(self.w, h));
        draw(self.ui, &self.p, rect);
        self.y += h;
        self.rules.push(self.y);
    }
}

/// The controls of a row, placed right to left from `right`, centred on `cy`. While measuring nothing is drawn and
/// nothing answers.
pub struct Row<'a> {
    pub ui: &'a mut Ui,
    /// the row's title: it keeps the ids of same-named controls in different rows apart
    pub key: String,
    pub p: Palette,
    pub right: f32,
    pub cy: f32,
    pub measure: bool,
}

impl Row<'_> {
    fn take(&mut self, w: f32, h: f32) -> Rect {
        let r = Rect::from_min_size(Pos2::new(self.right - w, self.cy - h / 2.0), Vec2::new(w, h));
        // the canvas's rows: gap 12 between their parts
        self.right -= w + 12.0;
        r
    }

    /// Text at the right (13/600 by default).
    pub fn value(&mut self, text: &str, size: f32, w: Weight, color: Color32) {
        let l = rich(text, size, w, color);
        let s = kit::measure(self.ui, l.clone());
        let r = self.take(s.x, s.y);
        if !self.measure {
            kit::label_at(self.ui, r.min, l);
        }
    }

    /// The neutral small button (26 high, padding 0 12, radius 7, the control ground, hairline, 12): 选择….
    pub fn plain(&mut self, label: &str, enabled: bool) -> bool {
        let l = rich(label, 12.0, Weight::Regular, self.p.text);
        let s = kit::measure(self.ui, l.clone());
        let r = self.take(s.x + 24.0, 26.0);
        if self.measure {
            return false;
        }
        let resp = kit::named(
            self.ui
                .interact(r, self.ui.scope_id().with(("plain", &self.key, label)), sense(enabled)),
            Role::Button,
            enabled,
            label,
        );
        let r7 = CornerRadius::same(7);
        self.ui
            .painter()
            .add(kit::shadow(1, 2, Color32::from_black_alpha(20)).as_shape(r, r7));
        self.ui.painter().rect_filled(r, r7, self.p.control_bg);
        self.ui
            .painter()
            .rect_stroke(r, r7, Stroke::new(0.5, self.p.control_ring), egui::StrokeKind::Outside);
        self.ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            label,
            kit::font(12.0, Weight::Regular, label),
            if enabled { self.p.text } else { self.p.text3 },
        );
        resp.clicked()
    }

    /// The switch: 40 × 24, radius 12, green when on, the knob 20 with a shadow. Returns true when flipped.
    pub fn switch(&mut self, name: &str, on: &mut bool) -> bool {
        let r = self.take(40.0, 24.0);
        if self.measure {
            return false;
        }
        let resp = self
            .ui
            .interact(r, self.ui.scope_id().with(("switch", &self.key, name)), Sense::click());
        let flipped = resp.clicked();
        if flipped {
            *on = !*on;
        }
        let v = *on;
        resp.widget_info(|| egui::WidgetInfo::selected(Role::Switch, true, v, name));
        let t = self.ui.ctx().animate_bool(resp.id, v);
        let fill = if v { self.p.green } else { self.p.track };
        self.ui.painter().rect_filled(r, CornerRadius::same(12), fill);
        let x = egui::lerp(r.left() + 12.0..=r.right() - 12.0, t);
        let knob = Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::splat(20.0));
        self.ui
            .painter()
            .add(kit::shadow(1, 3, Color32::from_black_alpha(64)).as_shape(knob, CornerRadius::same(10)));
        self.ui.painter().circle_filled(knob.center(), 10.0, Color32::WHITE);
        flipped
    }

    /// The accent-tinted capsule (26 high, padding 0 12, radius 13, 12/600): 移动…, 扩容…, 恢复.
    pub fn tinted(&mut self, label: &str, enabled: bool) -> bool {
        let l = rich(label, 12.0, Weight::Semibold, self.p.tint_text);
        let s = kit::measure(self.ui, l.clone());
        let r = self.take(s.x + 24.0, 26.0);
        if self.measure {
            return false;
        }
        let resp = kit::named(
            self.ui
                .interact(r, self.ui.scope_id().with(("tinted", &self.key, label)), sense(enabled)),
            Role::Button,
            enabled,
            label,
        );
        let a = if enabled { 1.0 } else { 0.5 };
        self.ui
            .painter()
            .rect_filled(r, CornerRadius::same(13), self.p.tint_bg.gamma_multiply(a));
        self.ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            label,
            kit::font(12.0, Weight::Semibold, label),
            self.p.tint_text.gamma_multiply(a),
        );
        resp.clicked()
    }

    /// The small segmented control (track padding 2, radius 8; 24-high segments, padding 0 10, radius 6, 12).
    pub fn segmented(&mut self, group: &str, items: &[&str], selected: usize) -> Option<usize> {
        let widths: Vec<f32> = items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let w = if i == selected {
                    Weight::Semibold
                } else {
                    Weight::Regular
                };
                kit::measure(self.ui, rich(*it, 12.0, w, self.p.text)).x + 20.0
            })
            .collect();
        let track = self.take(widths.iter().sum::<f32>() + 4.0, 28.0);
        if self.measure {
            return None;
        }
        let resp = self.ui.interact(
            track,
            self.ui.scope_id().with(("seg", &self.key, group)),
            Sense::hover(),
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(Role::RadioGroup, true, group));
        self.ui.painter().rect_filled(track, CornerRadius::same(8), self.p.fill);
        let mut x = track.left() + 2.0;
        let mut chosen = None;
        for (i, it) in items.iter().enumerate() {
            let seg = Rect::from_min_size(Pos2::new(x, track.top() + 2.0), Vec2::new(widths[i], 24.0));
            let sel = i == selected;
            let r = self.ui.interact(
                seg,
                self.ui.scope_id().with(("seg", &self.key, group, i)),
                Sense::click(),
            );
            r.widget_info(|| egui::WidgetInfo::selected(Role::RadioButton, true, sel, *it));
            if sel {
                self.ui
                    .painter()
                    .add(kit::shadow(1, 3, Color32::from_black_alpha(31)).as_shape(seg, CornerRadius::same(6)));
                self.ui
                    .painter()
                    .rect_filled(seg, CornerRadius::same(6), self.p.segment_selected);
            }
            self.ui.painter().text(
                seg.center(),
                egui::Align2::CENTER_CENTER,
                *it,
                kit::font(12.0, if sel { Weight::Semibold } else { Weight::Regular }, it),
                self.p.text,
            );
            if r.clicked() && !sel {
                chosen = Some(i);
            }
            x += widths[i];
        }
        chosen
    }

    /// The popup button (26 high, padding 0 8 0 12, radius 7, the control ground, hairline and a small shadow; 13;
    /// the up-down mark): a menu of `options`. Returns the index chosen.
    pub fn popup(&mut self, name: &str, options: &[String], selected: usize) -> Option<usize> {
        let shown = options.get(selected).cloned().unwrap_or_default();
        let l = rich(shown.clone(), 13.0, Weight::Regular, self.p.text);
        let s = kit::measure(self.ui, l.clone());
        let r = self.take(12.0 + s.x + 8.0 + 12.0 + 8.0, 26.0);
        if self.measure {
            return None;
        }
        let resp = kit::named(
            self.ui
                .interact(r, self.ui.scope_id().with(("popup", &self.key, name)), Sense::click()),
            Role::ComboBox,
            true,
            name,
        );
        let r7 = CornerRadius::same(7);
        self.ui
            .painter()
            .add(kit::shadow(1, 2, Color32::from_black_alpha(20)).as_shape(r, r7));
        self.ui.painter().rect_filled(r, r7, self.p.control_bg);
        self.ui
            .painter()
            .rect_stroke(r, r7, Stroke::new(0.5, self.p.control_ring), egui::StrokeKind::Outside);
        kit::label_at(self.ui, Pos2::new(r.left() + 12.0, r.center().y - s.y / 2.0), l);
        icons::paint_at(
            self.ui,
            Icon::Updown,
            3.0,
            Pos2::new(r.right() - 8.0 - 6.0, r.center().y),
            12.0,
            self.p.text2,
        );
        let mut chosen = None;
        egui::Popup::menu(&resp).show(|ui| {
            for (i, o) in options.iter().enumerate() {
                if ui
                    .selectable_label(i == selected, rich(o.as_str(), 13.0, Weight::Regular, self.p.text))
                    .clicked()
                {
                    chosen = Some(i);
                }
            }
        });
        chosen
    }

    /// The stepper: the value (13/600), gap 10, then ▲ ▼ in an 18 × 24 box (radius 6, the control ground, hairline).
    /// Returns +1, -1 or 0.
    pub fn stepper(&mut self, shown: &str, up: (&str, bool), down: (&str, bool)) -> i32 {
        let bx = self.take(18.0, 24.0);
        let mut step = 0;
        if !self.measure {
            let r6 = CornerRadius::same(6);
            self.ui.painter().rect_filled(bx, r6, self.p.control_bg);
            self.ui
                .painter()
                .rect_stroke(bx, r6, Stroke::new(0.5, self.p.control_ring), egui::StrokeKind::Outside);
            for (k, (name, ok), glyph, d) in [(0, up, "▲", 1), (1, down, "▼", -1)] {
                let half = Rect::from_min_size(bx.min + Vec2::new(0.0, k as f32 * 12.0), Vec2::new(18.0, 12.0));
                let resp = kit::named(
                    self.ui
                        .interact(half, self.ui.scope_id().with(("step", &self.key, name)), sense(ok)),
                    Role::Button,
                    ok,
                    name,
                );
                self.ui.painter().text(
                    half.center(),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    egui::FontId::new(8.0, egui::FontFamily::Proportional),
                    if ok { self.p.text } else { self.p.text3 },
                );
                if resp.clicked() {
                    step = d;
                }
            }
        }
        self.value(shown, 13.0, Weight::Semibold, self.p.text);
        step
    }

    /// The slider (210 wide with its value: track 4, the accent part, knob 20; the value 13/600 in 44 at the
    /// right). `v` is 0..=1; `steps` > 1 snaps to that many positions. Returns true when moved.
    pub fn slider(&mut self, name: &str, v: &mut f32, steps: u32, shown: &str) -> bool {
        let r = self.take(210.0, 20.0);
        if self.measure {
            return false;
        }
        let vr = Rect::from_min_max(Pos2::new(r.right() - 44.0, r.top()), r.max);
        let l = rich(shown, 13.0, Weight::Semibold, self.p.text);
        let s = kit::measure(self.ui, l.clone());
        kit::label_at(self.ui, Pos2::new(vr.right() - s.x, r.center().y - s.y / 2.0), l);
        let track = Rect::from_min_max(
            Pos2::new(r.left() + 10.0, r.center().y - 2.0),
            Pos2::new(vr.left() - 10.0 - 10.0, r.center().y + 2.0),
        );
        let hit = Rect::from_min_max(Pos2::new(r.left(), r.top()), Pos2::new(vr.left() - 10.0, r.bottom()));
        let resp = self.ui.interact(
            hit,
            self.ui.scope_id().with(("slider", &self.key, name)),
            Sense::click_and_drag(),
        );
        let vv = *v;
        resp.widget_info(|| egui::WidgetInfo::slider(true, vv as f64, name));
        let mut moved = false;
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.clicked() {
                let mut nv = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
                if steps > 1 {
                    let k = (steps - 1) as f32;
                    nv = (nv * k).round() / k;
                }
                if nv != *v {
                    *v = nv;
                    moved = true;
                }
            }
        }
        let r2 = CornerRadius::same(2);
        self.ui.painter().rect_filled(track, r2, self.p.track);
        let x = track.left() + track.width() * v.clamp(0.0, 1.0);
        self.ui.painter().rect_filled(
            Rect::from_min_max(track.min, Pos2::new(x, track.bottom())),
            r2,
            self.p.accent,
        );
        let knob = Rect::from_center_size(Pos2::new(x, track.center().y), Vec2::splat(20.0));
        self.ui
            .painter()
            .add(kit::shadow(1, 4, Color32::from_black_alpha(51)).as_shape(knob, CornerRadius::same(10)));
        self.ui.painter().circle_filled(knob.center(), 10.0, Color32::WHITE);
        self.ui
            .painter()
            .circle_stroke(knob.center(), 10.0, Stroke::new(0.5, self.p.control_ring));
        moved
    }
}

/// macOS System Settings style single-column container: capped to `max_w` (centered when wider) with 22 px section spacing.
pub fn single_column(ui: &mut Ui, max_w: f32, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let w = avail.min(max_w);
    let left_pad = ((avail - w) * 0.5).max(0.0);
    let top = ui.cursor().min;
    let r = Rect::from_min_size(Pos2::new(top.x + left_pad, top.y), Vec2::new(w, 10_000.0));
    let bottom = kit::place(ui, r, |ui| {
        ui.spacing_mut().item_spacing.y = 20.0;
        add(ui);
        ui.min_rect().bottom()
    });
    ui.allocate_rect(
        Rect::from_min_max(top, Pos2::new(top.x + avail, bottom)),
        Sense::hover(),
    );
}

/// Two columns of a page (gap 22), each laid out top-down with 22 between its blocks; `ratio` is the first's share
/// (the storage page's 1.15 : 1 is 0.535). Fill with `left` and `right`, then `end`.
pub struct Columns {
    top: Pos2,
    w: f32,
    lw: f32,
    bottom: f32,
}

pub fn columns(ui: &Ui, ratio: f32) -> Columns {
    let w = ui.available_width();
    Columns {
        top: ui.cursor().min,
        w,
        lw: (w - 22.0) * ratio,
        bottom: ui.cursor().min.y,
    }
}

impl Columns {
    pub fn left(&mut self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        let r = Rect::from_min_size(self.top, Vec2::new(self.lw, 10_000.0));
        self.fill(ui, r, add);
    }

    pub fn right(&mut self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        let r = Rect::from_min_size(
            self.top + Vec2::new(self.lw + 22.0, 0.0),
            Vec2::new(self.w - 22.0 - self.lw, 10_000.0),
        );
        self.fill(ui, r, add);
    }

    fn fill(&mut self, ui: &mut Ui, r: Rect, add: impl FnOnce(&mut Ui)) {
        let b = kit::place(ui, r, |ui| {
            ui.spacing_mut().item_spacing.y = 22.0;
            add(ui);
            ui.min_rect().bottom()
        });
        self.bottom = self.bottom.max(b);
    }

    pub fn end(self, ui: &mut Ui) {
        ui.allocate_rect(
            Rect::from_min_max(self.top, Pos2::new(self.top.x + self.w, self.bottom)),
            Sense::hover(),
        );
    }
}
