// SPDX-License-Identifier: GPL-2.0-only
//! 配置 (canvas: Settings): what this Mac uses of the PC and how it looks on Windows. Edits go to a draft; task G4
//! makes them take effect (`beringia config set`, at the next start where the change needs one).
use egui::Ui;

use super::widgets;
use crate::app::App;
use crate::i18n::t;
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    widgets::text(ui, s.config_sub, 13.0, p.text2);
    widgets::title(ui, s.nav_settings, 26.0, p.text);
    if app.state.config_draft.is_none() {
        app.state.config_draft = app.model.config.clone();
    }
    let Some(c) = app.state.config_draft.as_mut() else {
        widgets::card(ui, p, |ui| {
            widgets::text(ui, s.unknown, 13.0, p.text2);
        });
        return;
    };
    let pending = c.pending_restart + (Some(&*c) != app.model.config.as_ref()) as u32;
    if pending > 0 {
        widgets::text(ui, format!("{pending} {}", s.pending_restart), 12.0, p.orange);
    }
    ui.add_space(8.0);
    ui.columns(2, |cols| {
        widgets::titled_card(&mut cols[0], p, s.cpu_mem, None, |ui| {
            let host_cpus = s.host_cpus.replace("{}", &c.host_cpus.to_string());
            widgets::row(ui, p, s.processor, Some(&host_cpus), |ui| {
                let (max, shown) = (c.host_cpus.max(1), format!("{} {}", c.cpus, s.cores));
                stepper(ui, p, s, &mut c.cpus, 1, max, &shown);
            });
            let host_mem = s.host_mem.replace("{}", &c.host_memory_gb.to_string());
            widgets::row(ui, p, s.memory, Some(&host_mem), |ui| {
                let max = c.host_memory_gb.saturating_sub(4).max(4);
                let shown = format!("{} GB", c.memory_gb);
                stepper(ui, p, s, &mut c.memory_gb, 4, max, &shown);
            });
            widgets::text(ui, s.next_boot, 11.0, p.text2);
        });
        widgets::titled_card(&mut cols[1], p, s.display, None, |ui| {
            widgets::row(ui, p, s.resolution, None, |ui| {
                widgets::small_button(ui, p, &format!("{} × {}", c.width, c.height), true);
            });
            widgets::row(ui, p, s.scale, None, |ui| {
                let items = [s.scale_default, s.scale_larger, s.scale_space];
                let keys = ["default", "larger", "space"];
                let sel = keys.iter().position(|k| *k == c.scale).unwrap_or(0);
                if let Some(i) = widgets::segmented(ui, p, s.scale, &items, sel) {
                    c.scale = keys[i].into();
                }
            });
            widgets::row(ui, p, s.refresh, None, |ui| {
                let opts: Vec<String> = c.refresh_options.iter().map(|r| format!("{r} Hz")).collect();
                let refs: Vec<&str> = opts.iter().map(String::as_str).collect();
                let sel = c.refresh_options.iter().position(|r| *r == c.refresh).unwrap_or(0);
                if let Some(i) = widgets::segmented(ui, p, s.refresh, &refs, sel) {
                    c.refresh = c.refresh_options[i];
                }
            });
        });
    });
    ui.add_space(10.0);
    ui.columns(3, |cols| {
        widgets::titled_card(&mut cols[0], p, s.sound, None, |ui| {
            widgets::row(ui, p, s.output, None, |ui| {
                widgets::small_button(ui, p, c.audio_out.as_deref().unwrap_or(s.unknown), true);
            });
            widgets::row(ui, p, s.input, None, |ui| {
                widgets::small_button(ui, p, c.audio_in.as_deref().unwrap_or(s.unknown), true);
            });
            widgets::row(ui, p, s.microphone, Some(s.mic_on_demand), |ui| {
                widgets::switch(ui, p, s.microphone, &mut c.mic_on_demand);
            });
        });
        widgets::titled_card(&mut cols[1], p, s.kbd_mouse, None, |ui| {
            widgets::row(ui, p, s.win_as_cmd, None, |ui| {
                widgets::switch(ui, p, s.win_as_cmd, &mut c.win_as_cmd);
            });
            widgets::row(ui, p, s.natural_scroll, None, |ui| {
                widgets::switch(ui, p, s.natural_scroll, &mut c.natural_scroll);
            });
            widgets::row(ui, p, s.mouse_speed, None, |ui| {
                let keys = ["slow", "medium", "fast"];
                let names = [s.pressure_low, s.pressure_mid, s.pressure_high];
                let sel = keys.iter().position(|k| *k == c.mouse_speed).unwrap_or(1);
                if let Some(i) = widgets::segmented(ui, p, s.mouse_speed, &names, sel) {
                    c.mouse_speed = keys[i].into();
                }
            });
        });
        widgets::titled_card(&mut cols[2], p, s.startup, None, |ui| {
            widgets::row(ui, p, s.autostart, None, |ui| {
                widgets::switch(ui, p, s.autostart, &mut c.autostart);
            });
            widgets::row(ui, p, s.on_close, None, |ui| {
                let sel = if c.on_close_sleep { 0 } else { 1 };
                if let Some(i) = widgets::segmented(ui, p, s.on_close, &[s.on_close_sleep, s.on_close_keep], sel) {
                    c.on_close_sleep = i == 0;
                }
            });
        });
    });
}

fn stepper(ui: &mut Ui, p: &Palette, s: &crate::i18n::Strings, v: &mut u32, min: u32, max: u32, shown: &str) {
    if widgets::icon_button(ui, p, widgets::Icon::Down, s.decrease, *v > min).clicked() {
        *v -= 1;
    }
    if widgets::icon_button(ui, p, widgets::Icon::Up, s.increase, *v < max).clicked() {
        *v += 1;
    }
    widgets::strong(ui, shown, 13.0, p.text);
}
