// SPDX-License-Identifier: GPL-2.0-only
//! 设置 (unified Configuration + App Preferences, Scheme C macOS System Settings master-detail):
//! left category rail with Apple-colored rounded icon badges, right pane with category header card
//! and clean grouped rows. Changes are written at once (`beringia config set`); those a running
//! macOS reads at its start are counted in the head's chip until the next start.
use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use super::form::{self, Row};
use super::icons::{self, Icon};
use super::kit::{self, rich, Weight};
use crate::app::{App, SettingsCat};
use crate::i18n::{t, window_mode_descs, window_modes, Lang, Strings};
use crate::model::machine::Power;
use crate::model::settings::Config;
use crate::model::{Action, WindowMode};
use crate::theme::Palette;

/// Resolutions offered (the current one is added when it is not among them).
const RESOLUTIONS: [(u32, u32); 5] = [(1280, 800), (1440, 900), (1920, 1080), (2560, 1440), (2880, 1800)];

fn cat_meta(cat: SettingsCat, s: &Strings) -> (&'static str, &'static str, Icon, Color32) {
    match cat {
        SettingsCat::General => (
            s.cat_general,
            s.cat_general_sub,
            Icon::Gear,
            Color32::from_rgb(0x8E, 0x8E, 0x93),
        ),
        SettingsCat::Hardware => (
            s.cat_hardware,
            s.cat_hardware_sub,
            Icon::Cpu,
            Color32::from_rgb(0x00, 0x71, 0xE3),
        ),
        SettingsCat::Display => (
            s.cat_display,
            s.cat_display_sub,
            Icon::Display,
            Color32::from_rgb(0xAF, 0x52, 0xDE),
        ),
        SettingsCat::Share => (
            s.cat_share,
            s.cat_share_sub,
            Icon::Folder,
            Color32::from_rgb(0x00, 0x7A, 0xFF),
        ),
        SettingsCat::Sound => (
            s.cat_sound,
            s.cat_sound_sub,
            Icon::Sound,
            Color32::from_rgb(0xFF, 0x2D, 0x55),
        ),
        SettingsCat::Input => (
            s.cat_input,
            s.cat_input_sub,
            Icon::Keyboard,
            Color32::from_rgb(0x34, 0xC7, 0x59),
        ),
    }
}

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let pending = app.model.pending_restart();
    form::head(ui, p, s.config_sub, s.nav_settings, |ui, head| {
        if pending > 0 {
            form::warn_chip(ui, p, head, &s.pending_chip.replace("{}", &pending.to_string()));
        }
    });

    // When only installing (before macOS config exists), keep General selected so language/theme remain accessible.
    let installing = app.installing();
    if installing {
        app.state.settings_cat = SettingsCat::General;
    }

    let before = app.model.config.clone();
    let mut copy = before.clone();
    let outputs = app.model.audio_outputs.clone();
    let inputs = app.model.audio_inputs.clone();
    let gpus = app.model.gpus.clone();
    let usb_devices = app.model.usb_devices.clone();
    let usb_status = app.model.usb_status.clone();
    let diag_status = app.model.diagnostics_status.clone();
    let mut want_export_diag = false;
    let mut usb_action: Option<Action> = None;

    let total_w = ui.available_width();
    let rail_w = 192.0_f32.min(total_w * 0.28);
    let gap = 16.0;
    let detail_w = (total_w - rail_w - gap).max(280.0);
    let top = ui.cursor().min;

    let rail_rect = Rect::from_min_size(top, Vec2::new(rail_w, 600.0));
    let detail_rect = Rect::from_min_size(Pos2::new(top.x + rail_w + gap, top.y), Vec2::new(detail_w, 2_000.0));

    // Left category rail (macOS System Settings master list)
    let rail_bottom = kit::place(ui, rail_rect, |ui| {
        let card_top = ui.cursor().min;
        let bg = kit::slot(ui);
        let pad = 8.0;
        let row_h = 36.0;
        let row_gap = 4.0;
        let cats: &[SettingsCat] = if installing {
            &[SettingsCat::General]
        } else {
            &SettingsCat::ALL
        };
        let mut y = card_top.y + pad;
        for &cat in cats {
            let (title, _, icon, color) = cat_meta(cat, s);
            let r = Rect::from_min_size(Pos2::new(card_top.x + pad, y), Vec2::new(rail_w - 2.0 * pad, row_h));
            let selected = app.state.settings_cat == cat;
            let resp = ui.interact(r, ui.scope_id().with(("settings-cat", title)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, title));
            if selected {
                ui.painter().rect_filled(r, CornerRadius::same(10), p.accent);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, CornerRadius::same(10), p.fill);
            }
            let badge_rect = Rect::from_min_size(Pos2::new(r.left() + 8.0, r.center().y - 12.0), Vec2::splat(24.0));
            let badge_bg = if selected { Color32::from_white_alpha(58) } else { color };
            icons::badge(ui, badge_rect, icon, badge_bg, 6.0);
            let text_color = if selected { Color32::WHITE } else { p.text };
            let text_w = if selected { Weight::Semibold } else { Weight::Regular };
            let label = rich(title, 12.5, text_w, text_color);
            let lh = kit::measure(ui, label.clone()).y;
            kit::label_clipped(
                ui,
                Pos2::new(badge_rect.right() + 9.0, r.center().y - lh / 2.0),
                (r.right() - 8.0 - (badge_rect.right() + 9.0)).max(20.0),
                label,
            );
            if resp.clicked() {
                app.state.settings_cat = cat;
            }
            y += row_h + row_gap;
        }
        let card_rect = Rect::from_min_max(card_top, Pos2::new(card_top.x + rail_w, y - row_gap + pad));
        kit::fill_slot(ui, bg, card_rect, 16.0, p.card, Some(kit::shadow(2, 14, p.card_shadow)));
        ui.painter().rect_stroke(
            card_rect,
            CornerRadius::same(16),
            Stroke::new(0.5, p.separator),
            egui::StrokeKind::Inside,
        );
        ui.allocate_rect(card_rect, Sense::hover());
        card_rect.bottom()
    });

    // Right detail pane (Category Header Card + focused grouped list)
    let active = app.state.settings_cat;
    let detail_bottom = kit::place(ui, detail_rect, |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 14.0);
        let (title, sub, icon, color) = cat_meta(active, s);
        category_header(ui, p, title, sub, icon, color);

        match active {
            SettingsCat::General => {
                let st = &mut app.state;
                form::list(ui, p, |l| {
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
                if let Some(c) = copy.as_mut() {
                    form::list(ui, p, |l| {
                        l.row(s.guest_trim, Some(s.guest_trim_hint), |r: &mut Row| {
                            r.switch(s.guest_trim, &mut c.guest_trim);
                        });
                        l.row(s.sync_timezone, Some(s.sync_timezone_hint), |r: &mut Row| {
                            r.switch(s.sync_timezone, &mut c.sync_timezone);
                        });
                        let diag_hint = match &diag_status {
                            Some((true, path)) => path.as_str(),
                            Some((false, err)) => err.as_str(),
                            None => s.diagnostics_export_hint,
                        };
                        l.row(s.diagnostics_export, Some(diag_hint), |r: &mut Row| {
                            if r.plain(s.export_btn, true) {
                                want_export_diag = true;
                            }
                        });
                    });
                }
            }
            other => {
                let Some(c) = copy.as_mut() else {
                    form::list(ui, p, |l| l.row(s.unknown, None, |_| {}));
                    return ui.cursor().min.y;
                };
                match other {
                    SettingsCat::Hardware => hardware_rows(ui, p, s, c),
                    SettingsCat::Display => display_rows(ui, p, s, c, &gpus),
                    SettingsCat::Share => share_rows(ui, p, s, c, &usb_devices, usb_status.as_ref(), &mut usb_action),
                    SettingsCat::Sound => sound_rows(ui, p, s, c, &outputs, &inputs),
                    SettingsCat::Input => input_rows(ui, p, s, c),
                    SettingsCat::General => {}
                }
            }
        }
        ui.cursor().min.y
    });

    let bottom = rail_bottom.max(detail_bottom);
    ui.allocate_rect(
        Rect::from_min_max(top, Pos2::new(top.x + total_w, bottom)),
        Sense::hover(),
    );

    if want_export_diag {
        app.act(Action::ExportDiagnostics);
    }
    if let Some(a) = usb_action {
        app.act(a);
    }
    if let (Some(before), Some(mut copy)) = (before, copy) {
        // other than is reserved: the sheet asks, and the slider stays until then
        if copy.carve_gb > 0 && copy.memory_gb != copy.carve_gb && copy.memory_gb != before.memory_gb {
            app.state.reserve = Some((copy.memory_gb, current_wslconfig()));
            copy.memory_gb = before.memory_gb;
        }
        if copy != before {
            app.configure(copy);
        }
    }
    if app.state.reserve.is_some() {
        reserve_sheet(ui, app, p);
    }
}

/// Apple-style category header card at the top of the right detail pane.
fn category_header(ui: &mut Ui, p: &Palette, title: &str, sub: &str, icon: Icon, bg_color: Color32) {
    let w = ui.available_width();
    let top = ui.cursor().min;
    let pad = 16.0;
    let icon_sz = 42.0;
    let tx = top.x + pad + icon_sz + 14.0;
    let tw = (w - (tx - top.x) - pad).max(80.0);
    let tg = kit::galley(ui, rich(title, 15.0, Weight::Semibold, p.text), Some(tw));
    let sg = kit::galley(ui, rich(sub, 12.0, Weight::Regular, p.text2), Some(tw));
    let th = tg.size().y + 3.0 + sg.size().y;
    let h = (th.max(icon_sz) + 2.0 * pad).max(74.0);
    let card = Rect::from_min_size(top, Vec2::new(w, h));
    kit::surface(
        ui,
        card,
        16.0,
        p.card,
        Some(kit::shadow(2, 14, p.card_shadow)),
        Some(p.separator),
    );
    let badge_rect = Rect::from_min_size(
        Pos2::new(top.x + pad, card.center().y - icon_sz / 2.0),
        Vec2::splat(icon_sz),
    );
    icons::badge(ui, badge_rect, icon, bg_color, 11.0);
    let ty = card.center().y - th / 2.0;
    let t = kit::label_wrapped(ui, Pos2::new(tx, ty), tw, rich(title, 15.0, Weight::Semibold, p.text));
    kit::label_wrapped(
        ui,
        Pos2::new(tx, t.bottom() + 3.0),
        tw,
        rich(sub, 12.0, Weight::Regular, p.text2),
    );
    ui.allocate_rect(card, Sense::hover());
}

fn hardware_rows(ui: &mut Ui, p: &Palette, s: &Strings, c: &mut Config) {
    form::list(ui, p, |l| {
        let host_cpus = s.host_cpus.replace("{}", &c.host_cpus.to_string());
        l.row(s.processor, Some(&host_cpus), |r: &mut Row| {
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
    let top = ui.cursor().min + Vec2::new(8.0, 0.0);
    let r = kit::label_wrapped(
        ui,
        top,
        ui.available_width() - 16.0,
        rich(s.next_boot, 11.5, Weight::Regular, p.text2),
    );
    ui.allocate_rect(
        Rect::from_min_max(
            ui.cursor().min,
            Pos2::new(ui.cursor().min.x + ui.available_width(), r.bottom()),
        ),
        Sense::hover(),
    );
}

fn display_rows(ui: &mut Ui, p: &Palette, s: &Strings, c: &mut Config, gpus: &[crate::backend::GpuOption]) {
    form::list(ui, p, |l| {
        l.row(s.gpu_select, Some(s.gpu_hint), |r: &mut Row| {
            let mut ids: Vec<String> = vec!["auto".into()];
            let mut labels: Vec<String> = vec![s.gpu_auto.into()];
            for g in gpus {
                if g.id != "auto" && !ids.contains(&g.id) {
                    ids.push(g.id.clone());
                    labels.push(format!("{} ({})", g.name, g.id));
                }
            }
            ids.push("software".into());
            labels.push(s.gpu_software.into());
            if !ids.contains(&c.gpu) {
                ids.push(c.gpu.clone());
                labels.push(c.gpu.clone());
            }
            let sel = ids.iter().position(|x| x == &c.gpu).unwrap_or(0);
            if let Some(i) = r.popup(s.gpu_select, &labels, sel) {
                c.gpu = ids[i].clone();
            }
        });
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
        let keys = WindowMode::ALL.map(|m| m.key());
        let sel = keys.iter().position(|k| *k == c.mode).unwrap_or(0);
        let mode_desc = window_mode_descs(s)[sel];
        l.row(s.window_mode, Some(mode_desc), |r: &mut Row| {
            if let Some(i) = r.segmented(s.window_mode, &window_modes(s), sel) {
                c.mode = keys[i].into();
            }
        });
        let redock_sel = usize::from(c.redock == "explicit");
        let redock_hint = if redock_sel == 1 {
            s.redock_explicit_hint
        } else {
            s.redock_full_hint
        };
        l.row(s.redock_policy, Some(redock_hint), |r: &mut Row| {
            if let Some(i) = r.segmented(s.redock_policy, &[s.redock_full, s.redock_explicit], redock_sel) {
                c.redock = if i == 1 { "explicit" } else { "full" }.into();
            }
        });
    });
}

fn share_rows(
    ui: &mut Ui,
    p: &Palette,
    s: &Strings,
    c: &mut Config,
    usb_devices: &[crate::backend::UsbDevice],
    usb_status: Option<&(bool, String)>,
    usb_action: &mut Option<Action>,
) {
    form::list(ui, p, |l| {
        l.row(s.share_enable, Some(s.share_hint), |r: &mut Row| {
            r.switch(s.share_enable, &mut c.share_drives);
        });
        l.row(s.clipboard_sync, Some(s.clipboard_sync_hint), |r: &mut Row| {
            r.switch(s.clipboard_sync, &mut c.clipboard);
        });
        l.row(s.clipboard_files, Some(s.clipboard_files_hint), |r: &mut Row| {
            r.switch(s.clipboard_files, &mut c.clipboard_files);
        });
        l.row(s.host_dns, Some(s.host_dns_hint), |r: &mut Row| {
            r.switch(s.host_dns, &mut c.host_dns);
        });
    });
    let usb_foot = usb_status.map(|(_, msg)| msg.as_str());
    form::section(ui, p, s.usb_section, usb_foot, |l| {
        if usb_devices.is_empty() {
            l.row(s.usb_empty, Some(s.usb_empty_hint), |r: &mut Row| {
                if r.plain(s.apps_refresh, true) {
                    *usb_action = Some(Action::RefreshUsb);
                }
            });
        } else {
            for d in usb_devices {
                let tag = if d.apple_mobile { " · iPhone/iPad" } else { "" };
                let sub = format!("{} · {} ({}){tag}", d.busid, d.vid_pid, d.state);
                let attached = d.state.eq_ignore_ascii_case("Attached");
                let busid = d.busid.clone();
                l.row(&d.description, Some(&sub), |r: &mut Row| {
                    if attached {
                        if r.plain(s.usb_detach, true) {
                            *usb_action = Some(Action::DetachUsb(busid.clone()));
                        }
                    } else if r.tinted(s.usb_attach, true) {
                        *usb_action = Some(Action::AttachUsb(busid.clone()));
                    }
                });
            }
            l.row(s.usb_section, None, |r: &mut Row| {
                if r.plain(s.apps_refresh, true) {
                    *usb_action = Some(Action::RefreshUsb);
                }
            });
        }
    });
}

fn sound_rows(ui: &mut Ui, p: &Palette, s: &Strings, c: &mut Config, outputs: &[String], inputs: &[String]) {
    form::list(ui, p, |l| {
        l.row(s.output, None, |r: &mut Row| {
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
}

fn input_rows(ui: &mut Ui, p: &Palette, s: &Strings, c: &mut Config) {
    form::list(ui, p, |l| {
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
        l.row(s.ime_mode, Some(s.ime_mode_hint), |r: &mut Row| {
            let opts = vec![s.ime_mode_macos.to_string(), s.ime_mode_windows.to_string()];
            let cur = if c.ime_mode == "windows" { 1 } else { 0 };
            if let Some(i) = r.popup(s.ime_mode, &opts, cur) {
                c.ime_mode = if i == 1 { "windows" } else { "macos" }.into();
            }
        });
        l.row(s.autostart, None, |r: &mut Row| {
            r.switch(s.autostart, &mut c.autostart);
        });
        l.row(s.on_close, None, |r: &mut Row| {
            let opts = vec![s.on_close_sleep.to_string(), s.on_close_keep.to_string()];
            if let Some(i) = r.popup(s.on_close, &opts, if c.on_close_sleep { 0 } else { 1 }) {
                c.on_close_sleep = i == 0;
            }
        });
        l.row(s.idle_suspend, Some(s.idle_suspend_hint), |r: &mut Row| {
            let vals = [0u32, 15, 30, 60];
            let labels = vec![
                s.idle_suspend_off.to_string(),
                format!("15 {}", s.minutes),
                format!("30 {}", s.minutes),
                format!("60 {}", s.minutes),
            ];
            let sel = vals.iter().position(|&v| v == c.idle_suspend_mins).unwrap_or(0);
            if let Some(i) = r.popup(s.idle_suspend, &labels, sel) {
                c.idle_suspend_mins = vals[i];
            }
        });
    });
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
