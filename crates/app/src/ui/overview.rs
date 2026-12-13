// SPDX-License-Identifier: GPL-2.0-only
//! 概览 (canvas: Main, OverviewOff): the Mac with its picture, state and controls; processor, memory and the system
//! log while it runs; the checks before a start and the last run's log while it is off.
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Ui, Vec2};

use super::widgets::{self, bytes, Icon};
use crate::app::{power_text, App};
use crate::fonts;
use crate::i18n::{t, Strings};
use crate::model::machine::{LastRun, Phase, Power};
use crate::model::{Action, Model, WindowMode};
use crate::theme::Palette;

fn phase_name(s: &Strings, ph: Phase) -> &'static str {
    match ph {
        Phase::Modules => s.phase_modules,
        Phase::Kernel => s.phase_kernel,
        Phase::WindowServer => s.phase_windowserver,
        Phase::Login => s.phase_login,
        Phase::Desktop => s.phase_desktop,
    }
}

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let on = matches!(
        app.model.machine.power,
        Power::Running { .. } | Power::Starting { .. } | Power::Stopping
    );
    widgets::card(ui, p, |ui| {
        ui.horizontal_top(|ui| {
            preview(ui, app, s, on);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                widgets::title(ui, s.mac_name, 30.0, p.text);
                let version = app
                    .model
                    .machine
                    .version
                    .as_ref()
                    .map(|(v, b)| format!("macOS {v} ({b}) · {}", s.reported_by_macos))
                    .unwrap_or_else(|| s.unknown.to_string());
                widgets::text(ui, version, 13.0, p.text2);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let (state, lit) = power_text(s, &app.model);
                    let dot = if lit { p.green } else { p.text3 };
                    widgets::chip(ui, if lit { p.green_text } else { p.text2 }, dot, state);
                    match &app.model.machine.power {
                        Power::Running { responding, .. } => {
                            widgets::text(
                                ui,
                                if *responding { s.responding } else { s.not_responding },
                                12.0,
                                p.text2,
                            );
                        }
                        Power::Starting { phase, t } => {
                            widgets::text(
                                ui,
                                format!("{} {}/5 · {:.0} s", phase_name(s, *phase), phase.index() + 1, t),
                                12.0,
                                p.text2,
                            );
                        }
                        Power::Off {
                            last: Some(LastRun::Stopped { .. }),
                        }
                        | Power::Off { last: None } => {
                            if let Some((_, _, clean, when)) = &app.model.last_run {
                                let how = if *clean { s.normal_shutdown } else { s.last_failed };
                                widgets::text(ui, format!("{how} · {when}"), 12.0, p.text2);
                            }
                        }
                        _ => {}
                    }
                });
                ui.add_space(8.0);
                controls(ui, app, p);
                ui.add_space(8.0);
                ui.separator();
                info_grid(ui, &app.model, p, s);
            });
        });
    });
    if let Some(n) = app.state.notice.clone() {
        ui.add_space(8.0);
        widgets::card(ui, p, |ui| {
            widgets::text(ui, n, 12.0, p.red);
        });
    }
    if !app.model.wsl_up {
        ui.add_space(8.0);
        widgets::card(ui, p, |ui| {
            widgets::strong(ui, s.wsl_down, 13.0, p.red);
            widgets::text(ui, s.wsl_down_why, 12.0, p.text2);
        });
    }
    ui.add_space(10.0);
    if on {
        running_cards(ui, &app.model, p, s);
    } else {
        off_cards(ui, &app.model, p, s);
    }
}

/// The picture: the live desktop while it runs, its last frame while it is off; a gradient until there is one.
fn preview(ui: &mut Ui, app: &mut App, s: &Strings, on: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(360.0, 225.0), Sense::hover());
    let painter = ui.painter_at(rect);
    if let Some(t) = &app.model.preview {
        let gen = app.model.preview_gen;
        if app.preview_tex.as_ref().map(|(g, _)| *g) != Some(gen) {
            let img = egui::ColorImage::from_rgba_unmultiplied([t.width as usize, t.height as usize], &t.rgba);
            let tex = ui
                .ctx()
                .load_texture("beringia-preview", img, egui::TextureOptions::LINEAR);
            app.preview_tex = Some((gen, tex));
        }
    } else {
        app.preview_tex = None;
    }
    if let Some((_, tex)) = &app.preview_tex {
        // cover the frame, centered, keeping the picture's aspect
        let [w, h] = tex.resolution().map(|v| v as f32);
        let scale = (rect.width() / w).max(rect.height() / h);
        let shown = Vec2::new(rect.width() / (w * scale), rect.height() / (h * scale));
        let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), shown);
        painter.image(tex.id(), rect, uv, Color32::WHITE);
    } else {
        let mesh = {
            let mut m = egui::Mesh::default();
            let (a, b) = (Color32::from_rgb(0x1B, 0x2A, 0x4A), Color32::from_rgb(0x7A, 0x4A, 0x6A));
            m.colored_vertex(rect.left_top(), a);
            m.colored_vertex(rect.right_top(), Color32::from_rgb(0x3A, 0x2F, 0x5C));
            m.colored_vertex(rect.right_bottom(), b);
            m.colored_vertex(rect.left_bottom(), Color32::from_rgb(0x3A, 0x2F, 0x5C));
            m.add_triangle(0, 1, 2);
            m.add_triangle(0, 2, 3);
            m
        };
        painter.add(egui::Shape::mesh(mesh));
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), 12.0)),
            0.0,
            Color32::from_white_alpha(50),
        );
    }
    let tag = if on { s.live } else { s.last_screen };
    let pos = rect.right_top() + Vec2::new(-10.0, 26.0);
    let galley = painter.layout_no_wrap(
        tag.into(),
        egui::FontId::new(11.0, egui::FontFamily::Proportional),
        Color32::WHITE,
    );
    let bg = egui::Rect::from_min_size(
        pos - Vec2::new(galley.size().x + 18.0, 0.0),
        Vec2::new(galley.size().x + 18.0, 22.0),
    );
    painter.rect_filled(bg, CornerRadius::same(11), Color32::from_black_alpha(100));
    painter.galley(bg.min + Vec2::new(9.0, 4.0), galley, Color32::WHITE);
}

fn controls(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let running = matches!(app.model.machine.power, Power::Running { .. });
    let off = matches!(app.model.machine.power, Power::Off { .. });
    ui.horizontal(|ui| {
        if off {
            let ok = app.model.start_blocked().is_none();
            if widgets::capsule(ui, p, s.start, true, ok).clicked() {
                app.act(Action::Start);
            }
        } else if widgets::capsule(ui, p, s.open_desktop, true, running).clicked() {
            app.act(Action::OpenDesktop);
        }
        let mode = 0;
        if let Some(i) = widgets::segmented(ui, p, s.window_mode, &[s.whole, s.borderless], mode) {
            app.act(Action::SetWindowMode(if i == 0 {
                WindowMode::Whole
            } else {
                WindowMode::Borderless
            }));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, p, Icon::Power, s.shutdown, running).clicked() {
                app.act(Action::Shutdown);
            }
            if widgets::icon_button(ui, p, Icon::Restart, s.restart, running).clicked() {
                app.act(Action::Restart);
            }
            if widgets::icon_button(ui, p, Icon::Sleep, s.sleep, running).clicked() {
                app.act(Action::Sleep);
            }
        });
    });
}

fn info_grid(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings) {
    let dash = s.unknown.to_string();
    let c = m.config.as_ref();
    let cpu = c.map(|c| format!("{} {}", c.cpus, s.cores)).unwrap_or(dash.clone());
    let mem = c.map(|c| format!("{} GB", c.memory_gb)).unwrap_or(dash.clone());
    let disp = c.map(|c| format!("{} × {}", c.width, c.height)).unwrap_or(dash.clone());
    let disp_sub = c.map(|c| format!("{} Hz · {} {}", c.refresh, s.scale, scale_name(s, &c.scale)));
    let disk = m.storage.disk.as_ref();
    let disk_v = disk.map(|d| bytes(d.size_bytes)).unwrap_or(dash.clone());
    let disk_sub = disk.map(|d| {
        format!(
            "{} VHDX · {}",
            if d.sparse { s.sparse } else { s.fixed },
            bytes(d.used_bytes)
        )
    });
    let net = m
        .network
        .as_ref()
        .map(|(on, _)| if *on { s.connected } else { s.disconnected }.to_string())
        .unwrap_or(dash.clone());
    let net_sub = m.network.as_ref().map(|(_, via)| via.clone());
    let snd = c.and_then(|c| c.audio_out.clone()).unwrap_or(dash);
    let snd_sub = c.map(|c| {
        if c.mic_on_demand {
            s.mic_on_demand.to_string()
        } else {
            String::new()
        }
    });
    let cells: [(&str, String, Option<String>); 6] = [
        (s.processor, cpu, c.and_then(|c| c.cpu_model.clone())),
        (s.memory, mem, None),
        (s.display, disp, disp_sub),
        (s.system_disk, disk_v, disk_sub),
        (s.network, net, net_sub),
        (s.sound, snd, snd_sub),
    ];
    egui::Grid::new("info")
        .num_columns(3)
        .spacing(Vec2::new(18.0, 12.0))
        .min_col_width(140.0)
        .show(ui, |ui| {
            for (i, (label, value, sub)) in cells.iter().enumerate() {
                widgets::value_cell(ui, p, label, value, sub.as_deref());
                if i % 3 == 2 {
                    ui.end_row();
                }
            }
        });
}

fn scale_name(s: &Strings, scale: &str) -> &'static str {
    match scale {
        "larger" => s.scale_larger,
        "space" => s.scale_space,
        _ => s.scale_default,
    }
}

fn running_cards(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings) {
    ui.columns(4, |cols| {
        let f = m.figures.as_ref();
        // processor
        let cores = m.config.as_ref().map(|c| c.cpus).unwrap_or(0);
        widgets::titled_card(
            &mut cols[0],
            p,
            s.processor,
            Some(&format!("{cores} {} · 60 s", s.cores)),
            |ui| {
                let (u, sy) = (f.and_then(|f| f.cpu_user), f.and_then(|f| f.cpu_system));
                let total = u
                    .zip(sy)
                    .map(|(u, s)| format!("{:.1}", u + s))
                    .unwrap_or_else(|| s.unknown.into());
                big(ui, p, &total, s.load);
                let user: Vec<f32> = m.history.iter().map(|f| f.cpu_user.unwrap_or(0.0)).collect();
                let total_h: Vec<f32> = m
                    .history
                    .iter()
                    .map(|f| f.cpu_user.unwrap_or(0.0) + f.cpu_system.unwrap_or(0.0))
                    .collect();
                widgets::area_chart(
                    ui,
                    p,
                    86.0,
                    &[
                        (total_h, p.red.gamma_multiply(0.75)),
                        (user, p.accent.gamma_multiply(0.8)),
                    ],
                    None,
                );
                ui.columns(3, |c| {
                    let pct = |v: Option<f32>| v.map(|v| format!("{v:.1}%")).unwrap_or_else(|| s.unknown.into());
                    widgets::legend(&mut c[0], p, p.accent, s.user, &pct(u));
                    widgets::legend(&mut c[1], p, p.red, s.system, &pct(sy));
                    widgets::legend(
                        &mut c[2],
                        p,
                        p.idle,
                        s.idle,
                        &pct(u.zip(sy).map(|(u, s)| 100.0 - u - s)),
                    );
                });
                widgets::text(ui, s.per_core, 10.0, p.text2);
                widgets::core_bars(ui, p, &f.map(|f| f.cores.clone()).unwrap_or_default());
            },
        );
        // memory
        let alloc = m.config.as_ref().map(|c| format!("{} {} GB", s.allocated, c.memory_gb));
        widgets::titled_card(&mut cols[1], p, s.memory, alloc.as_deref(), |ui| {
            let used = f
                .and_then(|f| f.mem_used)
                .map(|b| format!("{:.2}", b as f64 / 1e9))
                .unwrap_or_else(|| s.unknown.into());
            big(ui, p, &used, &format!("GB {}", s.used));
            let total = m.config.as_ref().map(|c| c.memory_gb as f32 * 1e9).unwrap_or(0.0);
            let line: Vec<f32> = m
                .history
                .iter()
                .map(|f| {
                    if total > 0.0 {
                        f.mem_used.unwrap_or(0) as f32 / total * 100.0
                    } else {
                        0.0
                    }
                })
                .collect();
            widgets::area_chart(
                ui,
                p,
                86.0,
                &[(line.clone(), p.green.gamma_multiply(0.55))],
                Some((&line, p.green)),
            );
            let pressure = match f.and_then(|f| f.pressure.as_deref()) {
                Some("normal") => s.pressure_low,
                Some("warn") => s.pressure_mid,
                Some("critical") => s.pressure_high,
                _ => s.unknown,
            };
            widgets::text(ui, format!("{} · {pressure}", s.pressure), 10.0, p.green_text);
            for (color, name, v) in [
                (p.accent, s.app_memory, f.and_then(|f| f.mem_app)),
                (p.orange, s.wired, f.and_then(|f| f.mem_wired)),
                (p.purple, s.compressed, f.and_then(|f| f.mem_compressed)),
                (p.idle, s.cached, f.and_then(|f| f.mem_cached)),
                (p.text3, s.swap, f.and_then(|f| f.swap_used)),
            ] {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(2), color);
                    widgets::text(ui, name, 11.5, p.text2);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::strong(ui, v.map(bytes).unwrap_or_else(|| s.unknown.into()), 11.5, p.text);
                    });
                });
            }
        });
        // the log: two columns wide
        let (a, b) = cols.split_at_mut(3);
        let _ = a;
        log_card(&mut b[0], m, p, s, s.system_log);
    });
}

fn big(ui: &mut Ui, p: &Palette, value: &str, unit: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(value).size(28.0).color(p.text).family(fonts::bold()));
        ui.label(RichText::new(unit).size(13.0).color(p.text2));
    });
}

fn log_card(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings, title: &str) {
    Frame::new()
        .fill(p.log_bg)
        .corner_radius(CornerRadius::same(22))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(260.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(13.0)
                        .color(Color32::from_rgb(0xF5, 0xF5, 0xF7))
                        .family(fonts::semibold()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(s.all_logs).size(12.0).color(p.link_on_log));
                });
            });
            widgets::log_lines(ui, p, &m.log);
        });
}

fn off_cards(ui: &mut Ui, m: &Model, p: &Palette, s: &Strings) {
    ui.columns(2, |cols| {
        widgets::titled_card(&mut cols[0], p, s.prestart, None, |ui| {
            match m.start_blocked() {
                None => widgets::strong(ui, s.can_start, 13.0, p.green_text),
                Some(_) => widgets::strong(ui, s.cannot_start, 13.0, p.red),
            };
            let c = m.config.as_ref();
            widgets::row(
                ui,
                p,
                s.memory,
                c.map(|c| format!("{} GB / {} GB", c.memory_gb, c.host_memory_gb))
                    .as_deref(),
                |_| {},
            );
            let disk = m
                .storage
                .disk
                .as_ref()
                .map(|d| format!("{} {}", d.path, if d.present { s.accessible } else { s.disk_missing }));
            widgets::row(ui, p, s.system_disk, disk.as_deref(), |_| {});
            widgets::row(ui, p, s.wsl, Some(if m.wsl_up { s.ready } else { s.wsl_down }), |_| {});
            // what `beringia doctor` found wrong, as it says it
            for c in m.doctor.iter().filter(|c| !c.ok()) {
                widgets::row(ui, p, &c.id, Some(&c.detail), |_| {});
            }
            if let Power::Off {
                last: Some(LastRun::Failed {
                    phase, reason, help, ..
                }),
            } = &m.machine.power
            {
                widgets::strong(
                    ui,
                    format!("{} · {} {}", s.last_failed, s.failed_at, phase_name(s, *phase)),
                    12.0,
                    p.red,
                );
                widgets::text(ui, reason, 12.0, p.text2);
                if let Some(h) = help {
                    widgets::text(ui, h, 11.0, p.text2);
                }
            }
        });
        if let Some((ran_s, desktop_s, clean, _)) = &m.last_run {
            widgets::text(&mut cols[1], "", 1.0, p.text2);
            log_card(&mut cols[1], m, p, s, s.last_run_log);
            let mut line = format!("{} {}:{:02}", s.running, ran_s / 3600, ran_s / 60 % 60);
            if let Some(d) = desktop_s {
                line += &format!(" · {} {d:.1} s", s.phase_desktop);
            }
            line += &format!(" · {}", if *clean { s.normal_shutdown } else { s.last_failed });
            widgets::text(&mut cols[1], line, 11.0, p.text2);
        } else {
            log_card(&mut cols[1], m, p, s, s.last_run_log);
        }
    });
}
