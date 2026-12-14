// SPDX-License-Identifier: GPL-2.0-only
//! The window has no system frame (macOS's red, yellow and green lights, user 2026-12-14): the lights and the drag
//! area at the top of the sidebar.
use egui::{Color32, Sense, Ui, Vec2};

use crate::i18n::{t, Lang};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCmd {
    Close,
    Minimise,
    Zoom,
    Drag,
}

const COLORS: [Color32; 3] = [
    Color32::from_rgb(0xFF, 0x5F, 0x57),
    Color32::from_rgb(0xFE, 0xBC, 0x2E),
    Color32::from_rgb(0x28, 0xC8, 0x40),
];

/// The three lights (12 px, 8 px apart) and, to their right, the drag area: a drag moves the window, a double
/// click zooms it.
pub fn title_area(ui: &mut Ui, lang: Lang) -> Option<WindowCmd> {
    let s = t(lang);
    let mut cmd = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let hovered_group = ui.rect_contains_pointer(ui.max_rect());
        for ((label, which), color) in [
            (s.close, WindowCmd::Close),
            (s.minimise, WindowCmd::Minimise),
            (s.zoom, WindowCmd::Zoom),
        ]
        .into_iter()
        .zip(COLORS)
        {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::click());
            let resp = resp.on_hover_text(label);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            ui.painter().circle_filled(rect.center(), 6.0, color);
            if hovered_group {
                let c = rect.center();
                let ink = Color32::from_black_alpha(140);
                let stroke = egui::Stroke::new(1.2, ink);
                match which {
                    WindowCmd::Close => {
                        ui.painter()
                            .line_segment([c + Vec2::new(-2.5, -2.5), c + Vec2::new(2.5, 2.5)], stroke);
                        ui.painter()
                            .line_segment([c + Vec2::new(-2.5, 2.5), c + Vec2::new(2.5, -2.5)], stroke);
                    }
                    WindowCmd::Minimise => {
                        ui.painter()
                            .line_segment([c + Vec2::new(-3.0, 0.0), c + Vec2::new(3.0, 0.0)], stroke);
                    }
                    _ => {
                        ui.painter()
                            .line_segment([c + Vec2::new(-2.5, 2.5), c + Vec2::new(2.5, -2.5)], stroke);
                    }
                }
            }
            if resp.clicked() {
                cmd = Some(which);
            }
        }
        let rest = ui.available_size_before_wrap();
        let (_, drag) = ui.allocate_exact_size(Vec2::new(rest.x.max(0.0), 12.0), Sense::click_and_drag());
        if drag.double_clicked() {
            cmd = Some(WindowCmd::Zoom);
        } else if drag.drag_started() {
            cmd = Some(WindowCmd::Drag);
        }
    });
    cmd
}
