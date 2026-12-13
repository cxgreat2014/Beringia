// SPDX-License-Identifier: GPL-2.0-only
//! The window's content: the rounded window, the sidebar and the page it selects, over the model and its backend.
use egui::{CornerRadius, Frame, Margin, RichText, Sense, Ui, Vec2};

use crate::backend::Backend;
use crate::chrome::{title_area, WindowCmd};
use crate::fonts;
use crate::i18n::{t, Lang, Strings};
use crate::model::machine::Power;
use crate::model::{Action, Model};
use crate::theme::{metrics, Palette, Theme};
use crate::ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Overview,
    Settings,
    Storage,
    Updates,
    Queue,
    Prefs,
}

/// The new-disk sheet's choices, and the last check of its folder.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDiskForm {
    /// the folder; empty: not chosen yet (the current disk's folder is offered)
    pub dir: String,
    pub size_gib: u64,
    pub sparse: bool,
    /// (folder, size, sparse) checked, and the answer: None fits, Some(why not)
    pub checked: Option<((String, u64, bool), Option<String>)>,
}

impl Default for NewDiskForm {
    fn default() -> Self {
        NewDiskForm {
            dir: String::new(),
            size_gib: 256,
            sparse: true,
            checked: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct AppState {
    pub lang: Lang,
    /// Some: pinned in Settings (true: light); None: follow Windows
    pub theme_pin: Option<bool>,
    pub page: Page,
    /// Mica is behind the window: the window's own background stays translucent
    pub backdrop: bool,
    pub dev_mode: bool,
    /// the status pill (off by default, user 2026-12-14)
    pub pill: bool,
    /// the new-disk sheet is open, and what it holds
    pub new_disk: bool,
    pub new_disk_form: NewDiskForm,
    /// the configuration as edited on the Configuration page (task G4 applies it)
    pub config_draft: Option<crate::model::settings::Config>,
    /// why the last action was refused
    pub notice: Option<String>,
    /// the bundled fonts are installed in this window's context (the first frame does it)
    pub fonts_ready: bool,
    /// the frame whose events were taken: a frame of several passes polls once
    pub polled_frame: Option<u64>,
    /// the tray panel asked for the main window
    pub show_main: bool,
}

pub struct App {
    pub state: AppState,
    pub model: Model,
    pub backend: Box<dyn Backend>,
    /// the overview's picture as a texture, and the model's preview_gen it shows
    pub preview_tex: Option<(u64, egui::TextureHandle)>,
}

pub fn current_theme(ui: &Ui, state: &AppState) -> Theme {
    Theme {
        light: state.theme_pin.unwrap_or(ui.ctx().theme() == egui::Theme::Light),
    }
}

/// The text of the machine's state, for the sidebar and the overview.
pub fn power_text(s: &Strings, model: &Model) -> (&'static str, bool) {
    if !model.wsl_up {
        return (s.wsl_down, false);
    }
    match &model.machine.power {
        Power::Running { .. } => (s.running, true),
        Power::Starting { .. } => (s.starting, true),
        Power::Stopping => (s.stopping, true),
        Power::Off { .. } => (s.off, false),
    }
}

impl App {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        App {
            state: AppState::default(),
            model: Model::default(),
            backend,
            preview_tex: None,
        }
    }

    pub fn backend_actions(&self) -> Vec<Action> {
        self.backend.acted()
    }

    /// Send an action through the model; a refusal is shown, not lost.
    pub fn act(&mut self, a: Action) {
        let s = t(self.state.lang);
        if let Err(b) = self.model.act(a, self.backend.as_mut()) {
            self.state.notice = Some(match b {
                crate::model::Blocked::WslDown => s.wsl_down.to_string(),
                crate::model::Blocked::AlreadyRunning => s.already_running.to_string(),
                crate::model::Blocked::NotRunning => s.not_running.to_string(),
                crate::model::Blocked::DiskMissing(path) => format!("{}: {path}", s.disk_missing),
                crate::model::Blocked::NotAvailable("borderless") => s.na_borderless.to_string(),
                crate::model::Blocked::NotAvailable(_) => s.na_sleep.to_string(),
            });
        }
    }

    /// The tray's panel: the same model, the compact overview.
    pub fn panel_frame(&mut self, ui: &mut Ui) {
        if !self.prologue(ui) {
            return;
        }
        let p = current_theme(ui, &self.state).palette();
        crate::tray::panel::show(ui, self, &p);
    }

    /// The backend's news and the fonts; false: this frame installs the fonts and draws nothing.
    fn prologue(&mut self, ui: &mut Ui) -> bool {
        let frame_nr = ui.ctx().cumulative_frame_nr();
        let events = if self.state.polled_frame == Some(frame_nr) {
            Vec::new()
        } else {
            self.state.polled_frame = Some(frame_nr);
            self.backend.poll()
        };
        if !events.is_empty() {
            let was_running = matches!(self.model.machine.power, Power::Running { .. });
            self.model.apply_all(events);
            ui.ctx().request_repaint();
            // macOS stopped: its last picture is kept for the off state, also across restarts of beringia.exe
            if was_running && !matches!(self.model.machine.power, Power::Running { .. }) {
                if let (Some(t), Some(path)) = (&self.model.preview, crate::preview::last_screen_path()) {
                    let _ = crate::preview::save_png(t, &path);
                }
            }
        }
        if !self.state.fonts_ready {
            // fonts take effect from the next frame: nothing is drawn in this one (Chinese needs Noto Sans SC)
            crate::fonts::install(ui.ctx());
            self.state.fonts_ready = true;
            ui.ctx().request_repaint();
            return false;
        }
        true
    }

    /// One frame: the backend's news, then the whole window; the title area's command, if one was given.
    pub fn frame(&mut self, ui: &mut Ui) -> Option<WindowCmd> {
        if !self.prologue(ui) {
            return None;
        }
        self.state.dev_mode = self.state.dev_mode || self.model.dev_mode;
        let p = current_theme(ui, &self.state).palette();
        let m = metrics();
        let window_fill = if self.state.backdrop {
            p.window
        } else {
            p.window.to_opaque()
        };
        let mut cmd = None;
        Frame::new()
            .fill(window_fill)
            .corner_radius(CornerRadius::same(m.window_radius as u8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    cmd = self.sidebar(ui, &p);
                    ui.vertical(|ui| {
                        ui.set_min_size(ui.available_size());
                        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                            ui.add_space(4.0);
                            match self.state.page {
                                Page::Overview => ui::overview::show(ui, self, &p),
                                Page::Settings => ui::settings::show(ui, self, &p),
                                Page::Storage => ui::storage::show(ui, self, &p),
                                Page::Updates => ui::updates::show(ui, self, &p),
                                Page::Queue => ui::queue::show(ui, self, &p),
                                Page::Prefs => ui::prefs::show(ui, self, &p),
                            }
                        });
                    });
                });
            });
        cmd
    }

    fn sidebar(&mut self, ui: &mut Ui, p: &Palette) -> Option<WindowCmd> {
        let m = metrics();
        let s = t(self.state.lang);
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
                        cmd = title_area(ui, self.state.lang);
                    });
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                        ui.painter()
                            .rect_filled(r, CornerRadius::same(10), egui::Color32::from_rgb(0x3A, 0x2F, 0x5C));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(
                                RichText::new(s.mac_name)
                                    .size(13.0)
                                    .color(p.text)
                                    .family(fonts::semibold()),
                            );
                            let (state, on) = power_text(s, &self.model);
                            let color = if on { p.green_text } else { p.text2 };
                            ui.label(
                                RichText::new(format!("{} {state}", if on { "●" } else { "○" }))
                                    .size(11.0)
                                    .color(color),
                            );
                        });
                    });
                    ui.add_space(14.0);
                    let badge = self
                        .model
                        .updates
                        .as_ref()
                        .map(|u| u.macos_available.is_some() as u32 + (!u.beringia_up_to_date) as u32)
                        .unwrap_or(0);
                    for (page, label, count) in [
                        (Page::Overview, s.nav_overview, 0),
                        (Page::Settings, s.nav_settings, 0),
                        (Page::Storage, s.nav_storage, 0),
                        (Page::Updates, s.nav_updates, badge),
                    ] {
                        self.nav_item(ui, p, page, label, count);
                    }
                    if self.state.dev_mode {
                        self.nav_item(ui, p, Page::Queue, s.nav_queue, 0);
                    }
                    let rest = (ui.available_height() - 120.0).max(8.0);
                    ui.add_space(rest);
                    Frame::new()
                        .fill(p.card.gamma_multiply(0.8))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let version = self
                                .model
                                .machine
                                .version
                                .as_ref()
                                .map(|(v, b)| format!("{v} ({b})"))
                                .unwrap_or_else(|| s.unknown.into());
                            for (k, v) in [
                                ("macOS", version.as_str()),
                                (s.dev_mode, if self.state.dev_mode { s.on } else { s.off_short }),
                            ] {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(k).size(12.0).color(p.text2));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(v).size(12.0).color(p.text));
                                    });
                                });
                            }
                        });
                    ui.add_space(4.0);
                    self.nav_item(ui, p, Page::Prefs, s.nav_prefs, 0);
                });
            });
        cmd
    }

    fn nav_item(&mut self, ui: &mut Ui, p: &Palette, page: Page, label: &str, count: u32) {
        let selected = self.state.page == page;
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
            rect.left_center() + Vec2::new(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::new(13.0, family),
            color,
        );
        if count > 0 {
            let c = rect.right_center() - Vec2::new(18.0, 0.0);
            ui.painter().circle_filled(c, 10.0, p.fill.gamma_multiply(1.4));
            ui.painter().text(
                c,
                egui::Align2::CENTER_CENTER,
                count.to_string(),
                egui::FontId::new(11.0, fonts::semibold()),
                p.text2,
            );
        }
        if resp.clicked() {
            self.state.page = page;
            self.state.new_disk = false;
        }
    }
}

/// Kept for task G1.1's window: the window without a model (an empty scripted backend).
pub fn root(ui: &mut Ui, state: &mut AppState) -> Option<WindowCmd> {
    let mut app = App::new(Box::<crate::backend::fake::FakeBackend>::default());
    std::mem::swap(&mut app.state, state);
    let cmd = app.frame(ui);
    std::mem::swap(&mut app.state, state);
    cmd
}
