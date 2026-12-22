// SPDX-License-Identifier: GPL-2.0-only
//! 配置 (canvas: Settings): what this Mac uses of the PC and how it looks on Windows, as two columns of grouped
//! lists. A change is written at once (`beringia config set`); those a running macOS reads at its start are counted in
//! the head's chip until the next start.
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::form::{self, Row};
use super::kit::{self, Weight};
use crate::app::App;
use crate::i18n::{t, window_modes};
use crate::model::machine::Power;
use crate::model::Action;
use crate::model::WindowMode;
use crate::theme::Palette;

/// Resolutions offered (the current one is added when it is not among them).
const RESOLUTIONS: [(u32, u32); 5] = [(1280, 800), (1440, 900), (1920, 1080), (2560, 1440), (2880, 1800)];

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let pending = app.model.pending_restart();
    form::head(ui, p, s.config_sub, s.nav_settings, |ui, head| {
        if pending > 0 {
            form::warn_chip(ui, p, head, &s.pending_chip.replace("{}", &pending.to_string()));
        }
    });
    // edits are made on a copy; what changed goes to beringia when the frame's rows are done
    let Some(before) = app.model.config.clone() else {
        form::list(ui, p, |l| l.row(s.unknown, None, |_| {}));
        return;
    };
    let mut copy = before.clone();
    let c = &mut copy;
    let outputs = app.model.audio_outputs.clone();
    let inputs = app.model.audio_inputs.clone();
    let mut cols = form::columns(ui, 0.5);
    cols.left(ui, |ui| {
        form::section(ui, p, s.cpu_mem, Some(s.next_boot), |l| {
            let host_cpus = s.host_cpus.replace("{}", &c.host_cpus.to_string());
            l.row(s.processor, Some(&host_cpus), |r: &mut Row| {
                // the hosted CPUs are Linux CPUs 1..: Linux keeps CPU 0 (docs/adr/0009)
                let max = c.host_cpus.saturating_sub(1).max(1);
                let shown = format!("{} {}", c.cpus, s.cores);
                match r.stepper(&shown, (s.increase, c.cpus < max), (s.decrease, c.cpus > 1)) {
                    1 => c.cpus += 1,
                    -1 => c.cpus -= 1,
                    _ => {}
                }
            });
            let host_mem = s.host_mem.replace("{}", &c.host_memory_gb.to_string());
            l.row(s.memory, Some(&host_mem), |r: &mut Row| {
                // 4 GB up to the host's less 16 (WSL's VM is 8 GB larger, for Linux; Windows keeps 8), a GB a step;
                // beyond what is reserved now (`beringia config limits`) the reservation sheet asks first
                let max = c
                    .host_memory_gb
                    .saturating_sub(16)
                    .max(c.carve_gb)
                    .max(c.memory_gb)
                    .max(5);
                let span = (max - 4) as f32;
                let mut v = (c.memory_gb.clamp(4, max) - 4) as f32 / span;
                if r.slider(s.memory, &mut v, max - 4 + 1, &format!("{} GB", c.memory_gb)) {
                    c.memory_gb = 4 + (v * span).round() as u32;
                }
            });
        });
        form::section(ui, p, s.display, None, |l| {
            l.row(s.resolution, None, |r: &mut Row| {
                let mut res: Vec<(u32, u32)> = RESOLUTIONS.to_vec();
                if !res.contains(&(c.width, c.height)) {
                    res.push((c.width, c.height));
                }
                let names: Vec<String> = res.iter().map(|(w, h)| format!("{w} × {h}")).collect();
                let sel = res.iter().position(|x| *x == (c.width, c.height)).unwrap_or(0);
                if let Some(i) = r.popup(s.resolution, &names, sel) {
                    (c.width, c.height) = res[i];
                }
            });
            l.row(s.scale, None, |r: &mut Row| {
                let items = [s.scale_default, s.scale_larger, s.scale_space];
                let keys = ["default", "larger", "space"];
                let sel = keys.iter().position(|k| *k == c.scale).unwrap_or(0);
                if let Some(i) = r.segmented(s.scale, &items, sel) {
                    c.scale = keys[i].into();
                }
            });
            l.row(s.refresh, None, |r: &mut Row| {
                let opts: Vec<String> = c.refresh_options.iter().map(|r| format!("{r} Hz")).collect();
                let refs: Vec<&str> = opts.iter().map(String::as_str).collect();
                let sel = c.refresh_options.iter().position(|r| *r == c.refresh).unwrap_or(0);
                if let Some(i) = r.segmented(s.refresh, &refs, sel) {
                    c.refresh = c.refresh_options[i];
                }
            });
            l.row(s.window_mode, None, |r: &mut Row| {
                let keys = WindowMode::ALL.map(|m| m.key());
                let sel = keys.iter().position(|k| *k == c.mode).unwrap_or(0);
                if let Some(i) = r.segmented(s.window_mode, &window_modes(s), sel) {
                    c.mode = keys[i].into();
                }
            });
        });
    });
    cols.right(ui, |ui| {
        form::section(ui, p, s.sound, None, |l| {
            l.row(s.output, None, |r: &mut Row| {
                // Windows' default, then its active devices (and the chosen one when it is not plugged in)
                let mut out = vec![s.windows_default.to_string()];
                out.extend(outputs.iter().cloned());
                if let Some(d) = c.audio_out.as_ref().filter(|d| !out.contains(d)) {
                    out.push(d.clone());
                }
                let sel = c
                    .audio_out
                    .as_ref()
                    .and_then(|d| out.iter().position(|x| x == d))
                    .unwrap_or(0);
                if let Some(i) = r.popup(s.output, &out, sel) {
                    c.audio_out = (i > 0).then(|| out[i].clone());
                }
            });
            l.row(s.input, None, |r: &mut Row| {
                // Windows' default, then its active capture devices (and the chosen one when unplugged)
                let mut inp = vec![s.windows_default.to_string()];
                inp.extend(inputs.iter().cloned());
                if let Some(d) = c.audio_in.as_ref().filter(|d| !inp.contains(d)) {
                    inp.push(d.clone());
                }
                let sel = c
                    .audio_in
                    .as_ref()
                    .and_then(|d| inp.iter().position(|x| x == d))
                    .unwrap_or(0);
                if let Some(i) = r.popup(s.input, &inp, sel) {
                    c.audio_in = (i > 0).then(|| inp[i].clone());
                }
            });
            l.row(s.microphone, Some(s.mic_on_demand), |r: &mut Row| {
                r.switch(s.microphone, &mut c.mic_on_demand);
            });
        });
        form::section(ui, p, s.kbd_mouse, None, |l| {
            l.row(s.win_as_cmd, None, |r: &mut Row| {
                r.switch(s.win_as_cmd, &mut c.win_as_cmd);
            });
            l.row(s.natural_scroll, None, |r: &mut Row| {
                r.switch(s.natural_scroll, &mut c.natural_scroll);
            });
            l.row(s.scroll_speed, None, |r: &mut Row| {
                let keys = ["slow", "medium", "fast"];
                let names = [s.speed_slow, s.speed_medium, s.speed_fast];
                let sel = keys.iter().position(|k| *k == c.scroll_speed).unwrap_or(1);
                let mut v = sel as f32 / 2.0;
                if r.slider(s.scroll_speed, &mut v, 3, names[sel]) {
                    c.scroll_speed = keys[(v * 2.0).round() as usize].into();
                }
            });
        });
        form::section(ui, p, s.startup, None, |l| {
            l.row(s.autostart, None, |r: &mut Row| {
                r.switch(s.autostart, &mut c.autostart);
            });
            l.row(s.on_close, None, |r: &mut Row| {
                let opts = vec![s.on_close_sleep.to_string(), s.on_close_keep.to_string()];
                if let Some(i) = r.popup(s.on_close, &opts, if c.on_close_sleep { 0 } else { 1 }) {
                    c.on_close_sleep = i == 0;
                }
            });
        });
    });
    cols.end(ui);
    // other than is reserved: the sheet asks, and the slider stays until then (less too: reserved memory is lost to
    // Linux and Windows whether macOS uses it or not, so only a smaller reservation gives it back)
    if copy.carve_gb > 0 && copy.memory_gb != copy.carve_gb && copy.memory_gb != before.memory_gb {
        app.state.reserve = Some((copy.memory_gb, current_wslconfig()));
        copy.memory_gb = before.memory_gb;
    }
    if copy != before {
        app.configure(copy);
    }
    if app.state.reserve.is_some() {
        reserve_sheet(ui, app, p);
    }
}

/// The user's .wslconfig now ("" where there is none, or off Windows).
fn current_wslconfig() -> String {
    #[cfg(windows)]
    {
        crate::wslconfig::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    String::new()
}

/// The reservation sheet: what changes in .wslconfig, and the user's yes (only while macOS is off).
fn reserve_sheet(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let Some((gib, text)) = app.state.reserve.clone() else {
        return;
    };
    let carve = app.model.config.as_ref().map(|c| c.carve_gb).unwrap_or(0);
    let lines = crate::wslconfig::changed_lines(&text, &crate::wslconfig::reserve(&text, gib));
    let off = matches!(app.model.machine.power, Power::Off { .. });
    let screen = ui.ctx().content_rect();
    let width = 600.0;
    egui::Area::new(egui::Id::unique("reserve-sheet"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_CENTER)
        .fixed_pos(screen.center())
        .show(ui.ctx(), |ui| {
            ui.painter().with_clip_rect(screen).rect_filled(
                screen,
                CornerRadius::same(26),
                Color32::from_rgba_unmultiplied(30, 30, 40, 71),
            );
            let top = ui.cursor().min;
            let bg = kit::slot(ui);
            let inner = Rect::from_min_size(top + Vec2::new(24.0, 22.0), Vec2::new(width - 48.0, 2_000.0));
            let title = s.reserve_title.replace("{}", &gib.to_string());
            let bottom = kit::place(ui, inner, |ui| {
                ui.response()
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, &title));
                let a = kit::label_at(ui, ui.cursor().min, kit::rich(&title, 20.0, Weight::Bold, p.text));
                let b = kit::label_wrapped(
                    ui,
                    Pos2::new(a.left(), a.bottom() + 4.0),
                    inner.width(),
                    kit::rich(
                        s.reserve_intro.replace("{}", &carve.to_string()),
                        12.0,
                        Weight::Regular,
                        p.text2,
                    ),
                );
                ui.allocate_rect(
                    Rect::from_min_max(a.min, Pos2::new(inner.right(), b.bottom() + 14.0)),
                    Sense::hover(),
                );
                let h = kit::label_at(
                    ui,
                    ui.cursor().min,
                    kit::rich(s.reserve_changes, 13.0, Weight::Semibold, p.text),
                );
                ui.allocate_rect(
                    Rect::from_min_max(h.min, Pos2::new(inner.right(), h.bottom() + 6.0)),
                    Sense::hover(),
                );
                // the changed lines: before (−) and after (+), monospace on the inset
                let lh = 18.0;
                let n: usize = lines
                    .iter()
                    .map(|(a, b)| (!a.is_empty()) as usize + (!b.is_empty()) as usize)
                    .sum();
                let box_ = Rect::from_min_size(ui.cursor().min, Vec2::new(inner.width(), n as f32 * lh + 16.0));
                ui.painter().rect_filled(box_, CornerRadius::same(12), p.inset);
                let mut y = box_.top() + 8.0;
                for (old, new) in &lines {
                    for (sign, l, color) in [("− ", old, p.red_text), ("+ ", new, p.green_ok)] {
                        if l.is_empty() {
                            continue;
                        }
                        let r =
                            Rect::from_min_size(Pos2::new(box_.left() + 12.0, y), Vec2::new(box_.width() - 24.0, lh));
                        kit::put_left(
                            ui,
                            r,
                            egui::Label::new(kit::mono(format!("{sign}{l}"), 11.0, color)).truncate(),
                        );
                        y += lh;
                    }
                }
                ui.allocate_rect(box_.expand2(Vec2::new(0.0, 8.0)), Sense::hover());
                ui.add_space(10.0);
                let row = Rect::from_min_size(ui.cursor().min, Vec2::new(inner.width(), 32.0));
                if !off {
                    let w = kit::rich(s.reserve_off_first, 12.0, Weight::Regular, p.red_text);
                    let wh = kit::measure(ui, w.clone()).y;
                    kit::label_at(ui, Pos2::new(row.left(), row.center().y - wh / 2.0), w);
                }
                let (yes, yr) = form::sheet_button(ui, p, row.right(), row.center().y, s.reserve_apply, off);
                if yes.clicked() && off {
                    app.act(Action::ReserveMemory(gib));
                    app.state.reserve = None;
                }
                let (no, _) = form::head_button(ui, p, yr.left() - 10.0, row.center().y, s.cancel, false, true);
                if no.clicked() {
                    app.state.reserve = None;
                }
                ui.allocate_rect(row, Sense::hover());
                row.bottom()
            });
            let card = Rect::from_min_max(top, Pos2::new(top.x + width, bottom + 22.0));
            kit::fill_slot(
                ui,
                bg,
                card,
                22.0,
                p.sheet,
                Some(kit::shadow(30, 70, Color32::from_black_alpha(77))),
            );
            ui.painter().rect_stroke(
                card,
                CornerRadius::same(22),
                Stroke::new(0.5, p.control_ring),
                egui::StrokeKind::Outside,
            );
        });
}
