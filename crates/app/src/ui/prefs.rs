// SPDX-License-Identifier: GPL-2.0-only
//! 设置: this program's own settings (language, light or dark, the status pill, developer mode). Not a canvas screen:
//! the canvas names the choices (decisions of 2026-12-14) and the sidebar's link; it is laid out like Settings.
use egui::Ui;

use super::widgets;
use crate::app::App;
use crate::i18n::{t, Lang};
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    widgets::text(ui, s.prefs_sub, 13.0, p.text2);
    widgets::title(ui, s.nav_prefs, 26.0, p.text);
    ui.add_space(8.0);
    widgets::card(ui, p, |ui| {
        widgets::row(ui, p, s.language, None, |ui| {
            let sel = if app.state.lang == Lang::Zh { 0 } else { 1 };
            if let Some(i) = widgets::segmented(ui, p, s.language, &["简体中文", "English"], sel) {
                app.state.lang = if i == 0 { Lang::Zh } else { Lang::En };
            }
        });
        widgets::row(ui, p, s.appearance, None, |ui| {
            let sel = match app.state.theme_pin {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            };
            if let Some(i) = widgets::segmented(ui, p, s.appearance, &[s.follow_windows, s.light, s.dark], sel) {
                app.state.theme_pin = [None, Some(true), Some(false)][i];
            }
        });
        widgets::row(ui, p, s.status_pill, Some(s.status_pill_hint), |ui| {
            widgets::switch(ui, p, s.status_pill, &mut app.state.pill);
        });
        widgets::row(ui, p, s.dev_mode, Some(s.dev_mode_hint), |ui| {
            widgets::switch(ui, p, s.dev_mode, &mut app.state.dev_mode);
        });
    });
}
