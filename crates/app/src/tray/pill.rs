// SPDX-License-Identifier: GPL-2.0-only
//! The status pill: a small always-on-top capsule with macOS's state, shown only when Settings turns it on.
use egui::{CornerRadius, Frame, Margin, RichText, Sense, Ui, Vec2};

use crate::app::{power_text, App, AppState};
use crate::fonts;
use crate::i18n::t;

pub fn visible(state: &AppState) -> bool {
    state.pill
}

/// The pill's content: a dot and the state.
pub fn show(ui: &mut Ui, app: &mut App) {
    let p = crate::app::current_theme(ui, &app.state).palette();
    let s = t(app.state.lang);
    let (text, on) = power_text(s, &app.model);
    Frame::new()
        .fill(p.card.to_opaque())
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter()
                    .circle_filled(r.center(), 4.0, if on { p.green } else { p.text3 });
                ui.label(
                    RichText::new(format!("{} · {text}", s.mac_name))
                        .size(12.0)
                        .color(p.text)
                        .family(fonts::semibold()),
                );
            });
        });
}
