// SPDX-License-Identifier: GPL-2.0-only
//! The canvas's icons, as its SVG markup (24 × 24, round strokes), drawn white through egui_extras's SVG loader and
//! tinted with the palette's color at the size the canvas gives them.
use egui::{Color32, Image, ImageSource, Rect, Ui, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home,
    Sliders,
    Disk,
    Download,
    List,
    Gear,
    Up,
    Close,
    Moon,
    Restart,
    Power,
    Check,
    Play,
    Updown,
    Drive,
    Wave,
    Cpu,
    Display,
    Folder,
    Sound,
    Keyboard,
    Key,
    Globe,
    Sun,
    Apps,
}

impl Icon {
    /// The SVG's drawing (inside <svg viewBox="0 0 24 24">) and whether it is filled rather than stroked.
    fn body(self) -> (&'static str, bool) {
        match self {
            Icon::Home => (r#"<path d="M3 11.5 12 4l9 7.5"/><path d="M5 10v10h14V10"/>"#, false),
            Icon::Sliders => (
                r#"<path d="M4 7h10M18 7h2M4 17h4M12 17h8"/><circle cx="16" cy="7" r="2"/><circle cx="10" cy="17" r="2"/>"#,
                false,
            ),
            Icon::Disk => (
                r#"<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>"#,
                false,
            ),
            Icon::Download => (
                r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v9M8 12l4 4 4-4"/>"#,
                false,
            ),
            Icon::List => (r#"<path d="M4 6h16M4 12h16M4 18h10"/>"#, false),
            Icon::Gear => (
                r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1 7 17M17 7l2.1-2.1"/>"#,
                false,
            ),
            Icon::Up => (r#"<path d="m6 14 6-6 6 6"/>"#, false),
            Icon::Close => (r#"<path d="M6 6l12 12M18 6 6 18"/>"#, false),
            Icon::Moon => (r#"<path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z"/>"#, false),
            Icon::Restart => (r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5"/>"#, false),
            Icon::Power => (r#"<path d="M12 3v8M6.3 6.3a8 8 0 1 0 11.4 0"/>"#, false),
            Icon::Check => (r#"<path d="m5 12 5 5 9-10"/>"#, false),
            Icon::Play => (r#"<path d="M8 5v14l11-7z"/>"#, true),
            Icon::Updown => (r#"<path d="m7 9 5-5 5 5M7 15l5 5 5-5"/>"#, false),
            Icon::Drive => (
                r##"<rect x="3" y="6" width="18" height="12" rx="3"/><circle cx="17" cy="12" r="1.2" fill="#fff" stroke="none"/>"##,
                false,
            ),
            Icon::Wave => (r#"<path d="M3 17c3-6 6-9 9-9s6 3 9 9"/>"#, false),
            Icon::Cpu => (
                r#"<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>"#,
                false,
            ),
            Icon::Display => (
                r#"<rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/>"#,
                false,
            ),
            Icon::Folder => (
                r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#,
                false,
            ),
            Icon::Sound => (
                r#"<path d="M11 5 6 9H2v6h4l5 4z"/><path d="M15.5 8.5a5 5 0 0 1 0 7M19 5a9 9 0 0 1 0 14"/>"#,
                false,
            ),
            Icon::Keyboard => (
                r#"<rect x="2" y="5" width="20" height="14" rx="2"/><path d="M6 9h2M10 9h2M14 9h2M18 9h0M6 13h12"/>"#,
                false,
            ),
            Icon::Key => (
                r#"<circle cx="7.5" cy="15.5" r="4.5"/><path d="m21 2-9.6 9.6M15.5 7.5l3 3"/>"#,
                false,
            ),
            Icon::Globe => (
                r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>"#,
                false,
            ),
            Icon::Sun => (
                r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2"/>"#,
                false,
            ),
            Icon::Apps => (
                r#"<rect x="3" y="3" width="7" height="7" rx="1.8"/><rect x="14" y="3" width="7" height="7" rx="1.8"/><rect x="3" y="14" width="7" height="7" rx="1.8"/><rect x="14" y="14" width="7" height="7" rx="1.8"/>"#,
                false,
            ),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Icon::Home => "home",
            Icon::Sliders => "sliders",
            Icon::Disk => "disk",
            Icon::Download => "download",
            Icon::List => "list",
            Icon::Gear => "gear",
            Icon::Up => "up",
            Icon::Close => "close",
            Icon::Moon => "moon",
            Icon::Restart => "restart",
            Icon::Power => "power",
            Icon::Check => "check",
            Icon::Play => "play",
            Icon::Updown => "updown",
            Icon::Drive => "drive",
            Icon::Wave => "wave",
            Icon::Cpu => "cpu",
            Icon::Display => "display",
            Icon::Folder => "folder",
            Icon::Sound => "sound",
            Icon::Keyboard => "keyboard",
            Icon::Key => "key",
            Icon::Globe => "globe",
            Icon::Sun => "sun",
            Icon::Apps => "apps",
        }
    }

    /// The image of this icon with a stroke of `stroke` (in the 24-unit box), white, to be tinted.
    pub fn source(self, stroke: f32) -> ImageSource<'static> {
        let (body, filled) = self.body();
        let paint = if filled {
            r##"fill="#fff""##.to_string()
        } else {
            format!(
                r##"fill="none" stroke="#fff" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round""##
            )
        };
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" {paint}>{body}</svg>"#);
        ImageSource::Bytes {
            uri: format!("bytes://icon-{}-{stroke}.svg", self.name()).into(),
            bytes: svg.into_bytes().into(),
        }
    }
}

/// Paint `icon` in `rect` (its size is the icon's), tinted `color`.
pub fn paint(ui: &Ui, icon: Icon, stroke: f32, rect: Rect, color: Color32) {
    Image::new(icon.source(stroke))
        .tint(color)
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
}

/// Paint `icon` of `size` centred at `center`.
pub fn paint_at(ui: &Ui, icon: Icon, stroke: f32, center: egui::Pos2, size: f32, color: Color32) {
    paint(
        ui,
        icon,
        stroke,
        Rect::from_center_size(center, Vec2::splat(size)),
        color,
    );
}

/// Paint an Apple-style colored rounded icon badge (white vector glyph inside a colored squircle).
pub fn badge(ui: &Ui, rect: Rect, icon: Icon, bg: Color32, radius: f32) {
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(radius.round() as u8), bg);
    let glyph = (rect.width().min(rect.height()) * 0.56).round();
    paint_at(ui, icon, 2.1, rect.center(), glyph, Color32::WHITE);
}
