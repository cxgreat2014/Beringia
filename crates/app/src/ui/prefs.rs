// SPDX-License-Identifier: GPL-2.0-only
//! 设置: this program's own settings (language, light or dark, the status pill, developer mode). Not a canvas screen:
//! the canvas names the choices (decisions of 2026-12-14) and the sidebar's link; it is laid out like 配置, one
//! grouped list in the left column.
use egui::Ui;

use super::form::{self, Row};
use crate::app::App;
use crate::i18n::{t, Lang};
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    form::head(ui, p, s.prefs_sub, s.nav_prefs, |_, _| {});
    let st = &mut app.state;
    let mut cols = form::columns(ui, 0.5);
    cols.left(ui, |ui| {
        form::section(ui, p, s.nav_prefs, None, |l| {
            l.row(s.language, None, |r: &mut Row| {
                let sel = if st.lang == Lang::Zh { 0 } else { 1 };
                if let Some(i) = r.segmented(s.language, &["简体中文", "English"], sel) {
                    st.lang = if i == 0 { Lang::Zh } else { Lang::En };
                }
            });
            l.row(s.appearance, None, |r: &mut Row| {
                let sel = match st.theme_pin {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                if let Some(i) = r.segmented(s.appearance, &[s.follow_windows, s.light, s.dark], sel) {
                    st.theme_pin = [None, Some(true), Some(false)][i];
                }
            });
            l.row(s.status_pill, Some(s.status_pill_hint), |r: &mut Row| {
                r.switch(s.status_pill, &mut st.pill);
            });
            l.row(s.dev_mode, Some(s.dev_mode_hint), |r: &mut Row| {
                r.switch(s.dev_mode, &mut st.dev_mode);
            });
        });
    });
    cols.end(ui);
}
