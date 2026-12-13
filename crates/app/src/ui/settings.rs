// SPDX-License-Identifier: GPL-2.0-only
//! 配置 (canvas: Settings): what this Mac uses of the PC and how it looks on Windows, as two columns of grouped
//! lists. A change is written at once (`beringia config set`); those a running macOS reads at its start are counted in
//! the head's chip until the next start.
use egui::Ui;

use super::form::{self, Row};
use crate::app::App;
use crate::i18n::t;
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
                // 4 GB up to what is reserved for macOS now (`beringia config limits`), a GB a step; more needs
                // .wslconfig (G4: the reservation sheet); unknown: the host's less 8 GB (Windows and Linux)
                let max = if c.carve_gb > 0 {
                    c.carve_gb.max(c.memory_gb)
                } else {
                    c.host_memory_gb.saturating_sub(8)
                }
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
        });
    });
    cols.right(ui, |ui| {
        form::section(ui, p, s.sound, None, |l| {
            l.row(s.output, None, |r: &mut Row| {
                let out = vec![c.audio_out.clone().unwrap_or_else(|| s.unknown.into())];
                r.popup(s.output, &out, 0);
            });
            l.row(s.input, None, |r: &mut Row| {
                let inp = vec![c.audio_in.clone().unwrap_or_else(|| s.unknown.into())];
                r.popup(s.input, &inp, 0);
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
    if copy != before {
        app.configure(copy);
    }
}
