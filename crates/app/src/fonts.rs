// SPDX-License-Identifier: GPL-2.0-only
//! Inter for Latin, Noto Sans SC for Chinese, JetBrains Mono for logs: bundled (assets/fonts, SIL OFL 1.1, the
//! licenses beside them), static weights because egui draws a variable font at its default instance only.
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

const INTER: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const INTER_BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");
const NOTO_SC: &[u8] = include_bytes!("../assets/fonts/NotoSansSC-Regular.otf");
const NOTO_SC_BOLD: &[u8] = include_bytes!("../assets/fonts/NotoSansSC-Bold.otf");
const MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// 600: card titles, labels of values.
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// 700: page titles and the big figures.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn definitions() -> FontDefinitions {
    let mut d = FontDefinitions::empty();
    for (name, bytes) in [
        ("inter", INTER),
        ("inter-semibold", INTER_SEMIBOLD),
        ("inter-bold", INTER_BOLD),
        ("noto-sc", NOTO_SC),
        ("noto-sc-bold", NOTO_SC_BOLD),
        ("mono", MONO),
    ] {
        d.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let family = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    d.families
        .insert(FontFamily::Proportional, family(&["inter", "noto-sc"]));
    d.families
        .insert(semibold(), family(&["inter-semibold", "noto-sc-bold"]));
    d.families.insert(bold(), family(&["inter-bold", "noto-sc-bold"]));
    d.families.insert(FontFamily::Monospace, family(&["mono", "noto-sc"]));
    d
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
}
