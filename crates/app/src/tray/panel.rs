// SPDX-License-Identifier: GPL-2.0-only
//! The tray's panel (canvas: Tray, TrayOff): the overview, compact. Running: the picture, the window mode, Open
//! Desktop, sleep, restart, shut down, processor and memory, the log. Off: Start, the checks, the last run's log.
use egui::{CornerRadius, Frame, Margin, RichText, Ui};

use crate::app::{power_text, App};
use crate::fonts;
use crate::i18n::t;
use crate::model::machine::Power;
use crate::model::{Action, WindowMode};
use crate::theme::Palette;
use crate::ui::widgets::{self, Icon};

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let on = !matches!(app.model.machine.power, Power::Off { .. });
    Frame::new()
        .fill(if app.state.backdrop {
            p.window
        } else {
            p.window.to_opaque()
        })
        .corner_radius(CornerRadius::same(18))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(s.mac_name).size(15.0).color(p.text).family(fonts::bold()));
                    let (state, lit) = power_text(s, &app.model);
                    widgets::text(
                        ui,
                        format!("{} {state}", if lit { "●" } else { "○" }),
                        12.0,
                        if lit { p.green_text } else { p.text2 },
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.link(RichText::new(s.tray_open).size(12.0).color(p.link)).clicked() {
                        app.state.show_main = true;
                    }
                });
            });
            ui.add_space(8.0);
            widgets::card(ui, p, |ui| {
                let running = matches!(app.model.machine.power, Power::Running { .. });
                if on {
                    ui.horizontal(|ui| {
                        if let Some(i) = widgets::segmented(ui, p, s.window_mode, &[s.whole, s.borderless], 0) {
                            app.act(Action::SetWindowMode(if i == 0 {
                                WindowMode::Whole
                            } else {
                                WindowMode::Borderless
                            }));
                        }
                    });
                    ui.horizontal(|ui| {
                        if widgets::capsule(ui, p, s.open_desktop, true, running).clicked() {
                            app.act(Action::OpenDesktop);
                        }
                        if widgets::icon_button(ui, p, Icon::Sleep, s.sleep, running).clicked() {
                            app.act(Action::Sleep);
                        }
                        if widgets::icon_button(ui, p, Icon::Restart, s.restart, running).clicked() {
                            app.act(Action::Restart);
                        }
                        if widgets::icon_button(ui, p, Icon::Power, s.shutdown, running).clicked() {
                            app.act(Action::Shutdown);
                        }
                    });
                } else {
                    widgets::text(ui, s.last_screen, 11.0, p.text2);
                    let ok = app.model.start_blocked().is_none();
                    if widgets::capsule(ui, p, s.start, true, ok).clicked() {
                        app.act(Action::Start);
                    }
                }
            });
            ui.add_space(8.0);
            if on {
                let f = app.model.figures.clone();
                ui.columns(2, |cols| {
                    widgets::titled_card(&mut cols[0], p, s.processor, None, |ui| {
                        let v = f
                            .as_ref()
                            .and_then(|f| f.cpu_user.zip(f.cpu_system))
                            .map(|(u, s)| format!("{:.0}", u + s));
                        widgets::title(ui, format!("{} %", v.as_deref().unwrap_or(s.unknown)), 22.0, p.text);
                    });
                    widgets::titled_card(&mut cols[1], p, s.memory, None, |ui| {
                        let used = f
                            .as_ref()
                            .and_then(|f| f.mem_used)
                            .map(|b| format!("{:.1}", b as f64 / 1e9));
                        let total = app
                            .model
                            .config
                            .as_ref()
                            .map(|c| format!(" / {} GB", c.memory_gb))
                            .unwrap_or_default();
                        widgets::title(
                            ui,
                            format!("{}{total}", used.as_deref().unwrap_or(s.unknown)),
                            22.0,
                            p.text,
                        );
                    });
                });
            } else {
                widgets::titled_card(ui, p, s.prestart, None, |ui| {
                    let msg = if app.model.start_blocked().is_none() {
                        s.can_start
                    } else {
                        s.cannot_start
                    };
                    widgets::strong(ui, msg, 13.0, p.text);
                });
            }
            ui.add_space(8.0);
            Frame::new()
                .fill(p.log_bg)
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let title = if on { s.system_log } else { s.last_run_log };
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(title)
                                .size(13.0)
                                .color(egui::Color32::from_rgb(0xF5, 0xF5, 0xF7))
                                .family(fonts::semibold()),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(s.all_logs).size(12.0).color(p.link_on_log));
                        });
                    });
                    let lines: Vec<String> = app.model.log.iter().rev().take(4).rev().cloned().collect();
                    widgets::log_lines(ui, p, &lines);
                });
        });
}
