// SPDX-License-Identifier: GPL-2.0-only
//! Placement as the canvas lays out: boxes at computed rects (its flex rows and grids), painted surfaces with the
//! canvas's shadows, and text measured before it is placed. Widgets still go through `Ui` so that the
//! accessibility tree names them.
use std::sync::Arc;

use egui::{
    epaint::Shadow, Align, Color32, CornerRadius, FontFamily, FontId, Galley, Label, Layout, Pos2, Rect, Response,
    RichText, Shape, Stroke, Ui, UiBuilder, Vec2,
};

use crate::fonts;

/// A box shadow as the canvas writes it: `0 y blur rgba(0,0,0,a)`.
pub fn shadow(y: i8, blur: u8, color: Color32) -> Shadow {
    Shadow {
        offset: [0, y],
        blur,
        spread: 0,
        color,
    }
}

/// A rounded surface with an optional shadow and hairline (the canvas's `inset 0 0 0 0.5px`).
pub fn surface(ui: &Ui, rect: Rect, radius: f32, fill: Color32, sh: Option<Shadow>, hairline: Option<Color32>) {
    let r = CornerRadius::same(radius.round() as u8);
    if let Some(s) = sh {
        ui.painter().add(s.as_shape(rect, r));
    }
    ui.painter().rect_filled(rect, r, fill);
    if let Some(c) = hairline {
        ui.painter()
            .rect_stroke(rect, r, Stroke::new(0.5, c), egui::StrokeKind::Inside);
    }
}

/// Run `add` in a child `Ui` confined to `rect`, laid out top-down from its top-left.
pub fn place<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(
        UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            add(ui)
        },
    )
    .inner
}

/// Split `rect` into `n` equal columns with `gap` between them (the canvas's `repeat(n, minmax(0, 1fr))`).
pub fn columns(rect: Rect, n: usize, gap: f32) -> Vec<Rect> {
    let w = (rect.width() - gap * (n as f32 - 1.0)) / n as f32;
    (0..n)
        .map(|i| {
            let x = rect.left() + i as f32 * (w + gap);
            Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w, rect.height()))
        })
        .collect()
}

/// Span columns `from..=to` of a grid made by `columns`.
pub fn span(cols: &[Rect], from: usize, to: usize) -> Rect {
    cols[from].union(cols[to])
}

pub use crate::fonts::Weight;

/// The family that draws `text` in weight `w` (with Chinese in it: Noto Sans SC's line, fonts.rs).
pub fn family(w: Weight, text: &str) -> FontFamily {
    fonts::family(w, fonts::needs_cjk(text), false)
}

/// The font of `text` at `size` in weight `w`.
pub fn font(size: f32, w: Weight, text: &str) -> FontId {
    FontId::new(size, family(w, text))
}

/// The canvas's tracking: -0.02em on its large bold titles and figures, -0.01em on the 20-point ones.
fn tracking(size: f32, w: Weight) -> f32 {
    match (w, size) {
        (Weight::Bold | Weight::ExtraBold, s) if s >= 24.0 => -0.02 * s,
        (Weight::Bold | Weight::ExtraBold, s) if s >= 20.0 => -0.01 * s,
        _ => 0.0,
    }
}

fn styled(s: String, size: f32, w: Weight, color: Color32, tnum: bool) -> RichText {
    let cjk = fonts::needs_cjk(&s);
    let r = RichText::new(s)
        .size(size)
        .color(color)
        .family(fonts::family(w, cjk, tnum))
        .line_height(Some(fonts::line_height(size, cjk)));
    match tracking(size, w) {
        t if t != 0.0 => r.extra_letter_spacing(t),
        _ => r,
    }
}

/// Text as the canvas styles it: size, weight, color, its line height and its tracking.
pub fn rich(s: impl Into<String>, size: f32, w: Weight, color: Color32) -> RichText {
    styled(s.into(), size, w, color, false)
}

/// Figures as the canvas sets them (`font-variant-numeric: tabular-nums`).
pub fn num(s: impl Into<String>, size: f32, w: Weight, color: Color32) -> RichText {
    styled(s.into(), size, w, color, true)
}

pub fn mono(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s)
        .size(size)
        .color(color)
        .family(FontFamily::Monospace)
        .line_height(Some(fonts::line_height(size, false)))
}

/// The text laid out (wrapped at `wrap` when given), for measuring and painting.
pub fn galley(ui: &Ui, text: RichText, wrap: Option<f32>) -> Arc<Galley> {
    let job = egui::WidgetText::from(text).into_layout_job(ui.style(), FontSelection::Default, Align::Min);
    let mut job = Arc::unwrap_or_clone(job);
    match wrap {
        Some(w) => job.wrap.max_width = w,
        None => job.wrap.max_width = f32::INFINITY,
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

use egui::FontSelection;

/// A label put at `pos` (its top-left), not wrapped; returns its rect. The label is a widget: it is named.
pub fn label_at(ui: &mut Ui, pos: Pos2, text: RichText) -> Rect {
    let g = galley(ui, text.clone(), None);
    let rect = Rect::from_min_size(pos, g.size());
    put_left(ui, rect, Label::new(text).extend());
    rect
}

/// A label wrapped at `width`, put at `pos`; returns its rect.
pub fn label_wrapped(ui: &mut Ui, pos: Pos2, width: f32, text: RichText) -> Rect {
    let g = galley(ui, text.clone(), Some(width));
    let rect = Rect::from_min_size(pos, Vec2::new(width, g.size().y));
    put_left(ui, rect, Label::new(text).wrap());
    rect
}

/// A label truncated with an ellipsis at `width` (the canvas's `text-overflow: ellipsis`).
pub fn label_clipped(ui: &mut Ui, pos: Pos2, width: f32, text: RichText) -> Rect {
    let g = galley(ui, text.clone(), None);
    let rect = Rect::from_min_size(pos, Vec2::new(width, g.size().y));
    put_left(ui, rect, Label::new(text).truncate());
    rect
}

/// A widget in `rect`, from its top-left (`Ui::put` would centre it).
pub fn put_left(ui: &mut Ui, rect: Rect, w: impl egui::Widget) -> Response {
    ui.scope_builder(
        UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)),
        |ui| ui.add(w),
    )
    .inner
}

/// The size of text, not wrapped.
pub fn measure(ui: &Ui, text: RichText) -> Vec2 {
    galley(ui, text, None).size()
}

/// A shape slot painted later, once the size of what it backs is known.
pub fn slot(ui: &Ui) -> egui::layers::ShapeIdx {
    ui.painter().add(Shape::Noop)
}

pub fn fill_slot(ui: &Ui, idx: egui::layers::ShapeIdx, rect: Rect, radius: f32, fill: Color32, sh: Option<Shadow>) {
    let r = CornerRadius::same(radius.round() as u8);
    let mut shapes = Vec::new();
    if let Some(s) = sh {
        shapes.push(s.as_shape(rect, r).into());
    }
    shapes.push(Shape::rect_filled(rect, r, fill));
    ui.painter().set(idx, Shape::Vec(shapes));
}

/// A plain round dot.
pub fn dot(ui: &Ui, center: Pos2, d: f32, color: Color32) {
    ui.painter().circle_filled(center, d / 2.0, color);
}

/// A small square swatch (legends): `size`, radius 2.
pub fn swatch(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    ui.painter().rect_filled(
        Rect::from_center_size(center, Vec2::splat(size)),
        CornerRadius::same(2),
        color,
    );
}

/// The height of one line of `text` at `size` (what a label of it takes).
pub fn line_height(size: f32, text: &str) -> f32 {
    fonts::line_height(size, fonts::needs_cjk(text))
}

/// Clicked, with a role and name for the accessibility tree.
pub fn named(resp: Response, role: egui::Role, enabled: bool, name: &str) -> Response {
    resp.widget_info(|| egui::WidgetInfo::labeled(role, enabled, name));
    resp
}

/// The canvas's ground as an image of `w` × `h` pixels (a window with no system backdrop): its base, then its three
/// color fields (CSS order: the first listed on top), outside the rounded rect of `radius` clear.
pub fn ground_image(w: usize, h: usize, p: &crate::theme::Palette, radius: f32, ppp: f32) -> egui::ColorImage {
    let lin = |c: Color32| [c.r() as f32, c.g() as f32, c.b() as f32];
    let reach = ((w * w + h * h) as f32).sqrt();
    let fields: Vec<(f32, f32, f32, [f32; 3])> = p
        .fields
        .iter()
        .rev()
        .map(|(fx, fy, fr, c)| (fx * w as f32, fy * h as f32, fr * reach, lin(*c)))
        .collect();
    let base = lin(p.ground);
    let r = radius * ppp;
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (mut col, mut a) = (base, 1.0f32);
            for (cx, cy, rr, c) in &fields {
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                let t = (1.0 - d / rr).clamp(0.0, 1.0);
                if t > 0.0 {
                    // source over, unpremultiplied
                    let na = t + a * (1.0 - t);
                    for k in 0..3 {
                        col[k] = (c[k] * t + col[k] * a * (1.0 - t)) / na.max(1e-6);
                    }
                    a = na;
                }
            }
            // the rounded corners: distance outside the corner circle, a pixel of antialiasing
            let qx = (fx.min(w as f32 - fx) - r).min(0.0);
            let qy = (fy.min(h as f32 - fy) - r).min(0.0);
            let out = (qx * qx + qy * qy).sqrt() - r;
            let cover = (0.5 - out).clamp(0.0, 1.0);
            let a = a * if qx < 0.0 && qy < 0.0 { cover } else { 1.0 };
            px.push(Color32::from_rgba_unmultiplied(
                col[0] as u8,
                col[1] as u8,
                col[2] as u8,
                (a * 255.0) as u8,
            ));
        }
    }
    egui::ColorImage::new([w, h], px)
}
