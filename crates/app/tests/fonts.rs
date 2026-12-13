// SPDX-License-Identifier: GPL-2.0-only
use beringia_app::fonts;
use egui::{FontFamily, FontId};

#[test]
fn fonts_cover_cjk_and_latin() {
    let ctx = egui::Context::default();
    fonts::install(&ctx);
    let mut out = ctx.run_pass(Default::default(), |_| {});
    out.textures_delta.clear();
    for family in [
        FontFamily::Proportional,
        fonts::semibold(),
        fonts::bold(),
        FontFamily::Monospace,
    ] {
        let id = FontId::new(13.0, family.clone());
        ctx.fonts_mut(|f| {
            for c in "概览 Overview 0123 系统日志 · %".chars() {
                assert!(f.has_glyph(&id, c), "{family:?} lacks {c:?}");
            }
        });
    }
}
