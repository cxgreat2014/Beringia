// SPDX-License-Identifier: GPL-2.0-only
//! The window's content: the rounded window, the sidebar and the page the sidebar selects.
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Ui, Vec2};

use crate::chrome::{title_area, WindowCmd};
use crate::fonts;
use crate::i18n::{t, Lang};
use crate::theme::{metrics, Palette, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Overview,
    Settings,
    Storage,
    Updates,
    Queue,
}

#[derive(Debug, Default)]
pub struct AppState {
    pub lang: Lang,
    /// Some: pinned in Settings; None: follow Windows
    pub theme_pin: Option<bool>,
    pub page: Page,
    /// Mica is behind the window: the window's own background stays translucent
    pub backdrop: bool,
    pub dev_mode: bool,
}

pub fn current_theme(ui: &Ui, state: &AppState) -> Theme {
    Theme {
        light: state.theme_pin.unwrap_or(ui.ctx().theme() == egui::Theme::Light),
    }
}

/// The whole window; the title area's command, if one was given.
pub fn root(ui: &mut Ui, state: &mut AppState) -> Option<WindowCmd> {
    let p = current_theme(ui, state).palette();
    let m = metrics();
    let window_fill = if state.backdrop { p.window } else { p.window.to_opaque() };
    let mut cmd = None;
    Frame::new()
        .fill(window_fill)
        .corner_radius(CornerRadius::same(m.window_radius as u8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                cmd = sidebar(ui, state, &p);
                ui.vertical(|ui| {
                    ui.set_min_size(ui.available_size());
                    page(ui, state, &p);
                });
            });
        });
    cmd
}

fn sidebar(ui: &mut Ui, state: &mut AppState, p: &Palette) -> Option<WindowCmd> {
    let m = metrics();
    let s = t(state.lang);
    let mut cmd = None;
    Frame::new()
        .fill(p.sidebar)
        .corner_radius(CornerRadius::same(m.sidebar_radius as u8))
        .inner_margin(Margin {
            left: 10,
            right: 10,
            top: 14,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(m.sidebar_width - 20.0);
            ui.set_min_height(ui.available_height());
            ui.vertical(|ui| {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    cmd = title_area(ui, state.lang);
                });
                ui.add_space(16.0);
                for (page, label) in [
                    (Page::Overview, s.nav_overview),
                    (Page::Settings, s.nav_settings),
                    (Page::Storage, s.nav_storage),
                    (Page::Updates, s.nav_updates),
                ] {
                    nav_item(ui, state, p, page, label);
                }
                if state.dev_mode {
                    nav_item(ui, state, p, Page::Queue, s.nav_queue);
                }
            });
        });
    cmd
}

fn nav_item(ui: &mut Ui, state: &mut AppState, p: &Palette, page: Page, label: &str) {
    let selected = state.page == page;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, label));
    if selected {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), p.accent.gamma_multiply(0.14));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(10), p.fill);
    }
    let (color, family) = if selected {
        (p.link, fonts::semibold())
    } else {
        (p.text, egui::FontFamily::Proportional)
    };
    ui.painter().text(
        rect.left_center() + Vec2::new(36.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::new(13.0, family),
        color,
    );
    if resp.clicked() {
        state.page = page;
    }
}

/// The selected page; the nine screens come with task G1.3.
fn page(ui: &mut Ui, state: &mut AppState, p: &Palette) {
    let title = match state.page {
        Page::Overview => t(state.lang).nav_overview,
        Page::Settings => t(state.lang).nav_settings,
        Page::Storage => t(state.lang).nav_storage,
        Page::Updates => t(state.lang).nav_updates,
        Page::Queue => t(state.lang).nav_queue,
    };
    ui.add_space(14.0);
    ui.label(RichText::new(title).size(26.0).family(fonts::bold()).color(p.text));
    let _ = Color32::TRANSPARENT;
}
