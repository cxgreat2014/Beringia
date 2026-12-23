// SPDX-License-Identifier: GPL-2.0-only
//! The first-run page: Beringia is not on this PC yet (or its install did not finish). One folder, one key, one
//! button; then the stages as they go, the reason when one fails, and Start at the end. Laid out like 设置: grouped
//! lists in one column (not a canvas screen; plan 2026-12-18-first-run-install).
use egui::{Color32, CornerRadius, Pos2, Rect, Ui, Vec2};

use super::form::{self, Row};
use super::kit::{self, rich, Weight};
use crate::app::App;
use crate::backend::install::{drive, NO_KEY, RESERVE_GIB};
use crate::i18n::{t, Strings};
use crate::install::{enough, gb, Key, KeyProblem, NEED_FREE};
use crate::model::install::{Line, STAGES};
use crate::model::Action;
use crate::theme::Palette;

/// A public page that shows the key (it is the same on every Intel Mac): the line `osk="…"` of OSX-KVM's start
/// script, at a fixed commit. Beringia holds the link, never the key (docs/setup/macos-assets.md).
pub const KEY_PAGE: &str =
    "https://github.com/kholia/OSX-KVM/blob/4c378a4b5e0b219783683012bec680325eb40719/OpenCore-Boot.sh#L50";

/// What the user chose on the page. The key is here only while it is typed: Install takes it out.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallForm {
    /// Program installation directory (default `C:\Program Files\Beringia`, ADR 0020)
    pub program_dir: String,
    /// Add `program_dir` to Windows PATH and create Start Menu shortcut
    pub add_to_path: bool,
    /// VM & data directory (`wsl\ext4.vhdx`, `macos.vhdx`, `downloads\`); empty: not chosen yet
    pub dir: String,
    pub key: String,
    pub show_key: bool,
    /// a runtime package on this PC, instead of the release's
    pub package: Option<String>,
    /// the user agreed to the change of .wslconfig and WSL's restart
    pub agreed: bool,
    /// the folder that was measured and the bytes free on its drive (None: not measured, as off Windows)
    pub free: Option<(String, u64)>,
    /// .wslconfig as it is now (None: not read yet; an absent file is ""), for the lines Install would change
    pub wslconfig: Option<String>,
}

impl Default for InstallForm {
    fn default() -> Self {
        Self {
            program_dir: crate::program::default_install_dir().to_string_lossy().into_owned(),
            add_to_path: true,
            dir: String::new(),
            key: String::new(),
            show_key: false,
            package: None,
            agreed: false,
            free: None,
            wslconfig: None,
        }
    }
}

/// What the page asks the app to do once its borrow of the state is over.
enum Ask {
    Install,
    Pause,
    Start,
    PickProgramFolder,
    PickFolder,
    PickPackage,
    /// 移除并重新开始 (asked twice)
    StartOver,
    Remove,
    Copy(String),
    OpenKeyDoc,
}

fn stage_name(s: &Strings, stage: &str) -> &'static str {
    match stage {
        "runtime.fetch" => s.stage_fetch,
        "runtime.import" => s.stage_import,
        "memory" => s.stage_memory,
        "key" => s.stage_key,
        "downloads" => s.stage_downloads,
        _ => s.stage_setup,
    }
}

fn fill(text: &str, pairs: &[(&str, String)]) -> String {
    let mut out = text.to_string();
    for (k, v) in pairs {
        out = out.replace(k, v);
    }
    out
}

/// The folder's line: how much room its drive has against what Beringia needs; whether it fits.
fn room(s: &Strings, f: &InstallForm) -> (Option<String>, bool) {
    let Some((_, free)) = f.free.as_ref().filter(|(d, _)| *d == f.dir) else {
        return (None, true);
    };
    let d = drive(std::path::Path::new(&f.dir));
    let pairs = |m: u64| {
        [
            ("{d}", d.clone()),
            ("{f}", gb(*free).to_string()),
            ("{n}", gb(NEED_FREE).to_string()),
            ("{m}", m.to_string()),
        ]
    };
    match enough(*free) {
        Ok(()) => (Some(fill(s.install_room, &pairs(0))), true),
        Err(_) => (Some(fill(s.install_no_room, &pairs(gb(NEED_FREE) - gb(*free)))), false),
    }
}

/// What the key field says under itself, and the key when it is one.
fn key_line(s: &Strings, text: &str) -> (String, Option<Key>) {
    let n = text.chars().filter(|c| !c.is_whitespace()).count();
    let count = s.install_key_count.replace("{n}", &n.to_string());
    match Key::parse(text) {
        Ok(k) => (count, Some(k)),
        Err(KeyProblem::Characters) => (format!("{count} · {}", s.install_key_chars), None),
        Err(_) => (count, None),
    }
}

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let begun = !app.model.install.lines.is_empty();
    let sub = if begun {
        if app.model.install.finished() {
            s.install_ready_hint
        } else {
            s.install_running_sub
        }
    } else {
        s.install_sub
    };
    form::head(ui, p, sub, s.install_title, |_, _| {});
    let Some(host) = app.model.host.clone() else {
        kit::label_at(
            ui,
            ui.cursor().min + Vec2::new(6.0, 0.0),
            rich(s.install_checking, 13.0, Weight::Regular, p.text2),
        );
        return;
    };
    #[cfg(windows)]
    measure(&mut app.state.install_form);
    let install = app.model.install.clone();
    let confirm = app.state.uninstall_confirm;
    let mut ask: Option<Ask> = None;

    if !host.wsl && !host.distro {
        form::list(ui, p, |l| {
            l.row(s.install_no_wsl, None, |_: &mut Row| {});
        });
    } else if install.finished() {
        finished_view(ui, p, s, &app.state.install_form.dir, &mut ask);
    } else if install.busy() {
        hero_progress(ui, p, s, &install, &mut ask, true);
        stages(ui, p, s, &install);
    } else {
        let f = &mut app.state.install_form;
        let failed = install.failed().cloned();
        let again = host.distro || !install.lines.is_empty();
        let key_missing = failed.as_ref().is_some_and(|l| l.stage == "key" && l.message == NO_KEY);
        let key_stored = install
            .line("key")
            .is_some_and(|l| matches!(l.state.as_str(), "done" | "skipped"))
            || (host.distro && !key_missing);
        let ask_key = !key_stored;
        let ask_memory = host.reserved_gib < RESERVE_GIB;
        if !install.lines.is_empty() {
            hero_progress(ui, p, s, &install, &mut ask, false);
            stages(ui, p, s, &install);
        } else {
            welcome_hero(ui, p, s, host.wsl);
        }
        let (room_line, fits) = room(s, f);
        let fits = fits || host.distro;
        if !host.distro || f.dir.is_empty() {
            form::section(ui, p, s.install_where, None, |l| {
                let pdir = f.program_dir.as_str();
                l.row(s.install_program_where, Some(pdir), |r: &mut Row| {
                    if r.plain(s.choose, true) {
                        ask = Some(Ask::PickProgramFolder);
                    }
                });
                l.row(s.install_add_path, None, |r: &mut Row| {
                    r.switch(s.install_add_path, &mut f.add_to_path);
                });
                let data_sub = match (&room_line, f.dir.is_empty()) {
                    (_, true) => Some(s.install_folder.to_string()),
                    (Some(rm), false) => Some(format!("{} · {rm}", f.dir)),
                    (None, false) => Some(f.dir.clone()),
                };
                l.row(s.install_folder, data_sub.as_deref(), |r: &mut Row| {
                    if r.plain(s.choose, true) {
                        ask = Some(Ask::PickFolder);
                    }
                });
            });
        }
        let mut key_ok = true;
        if ask_key {
            let (line, key) = key_line(s, &f.key);
            key_ok = key.is_some();
            let hint = if key_missing {
                s.install_key_again
            } else {
                s.install_key_hint
            };
            form::section(ui, p, s.install_key, Some(hint), |l| {
                let (text, show_key) = (&mut f.key, &mut f.show_key);
                l.custom(48.0, |ui, p, rect| {
                    let toggle = if *show_key { s.hide } else { s.show };
                    let (resp, b) = form::head_button(ui, p, rect.right() - 16.0, rect.center().y, toggle, false, true);
                    if resp.clicked() {
                        *show_key = !*show_key;
                    }
                    let field = Rect::from_min_max(
                        Pos2::new(rect.left() + 16.0, rect.center().y - 11.0),
                        Pos2::new(b.left() - 12.0, rect.center().y + 11.0),
                    );
                    ui.put(
                        field,
                        egui::TextEdit::singleline(text)
                            .password(!*show_key)
                            .hint_text(s.install_key_field)
                            .frame(egui::Frame::NONE)
                            .font(kit::font(13.0, Weight::Regular, "a"))
                            .text_color(p.text),
                    );
                });
                l.row(&line, None, |r: &mut Row| {
                    if r.plain(s.install_key_how, true) {
                        ask = Some(Ask::OpenKeyDoc);
                    }
                });
            });
        }
        if ask_memory {
            let changes = f
                .wslconfig
                .as_deref()
                .map(|old| crate::wslconfig::changed_lines(old, &crate::wslconfig::reserve(old, RESERVE_GIB)));
            form::section(ui, p, s.install_memory, None, |l| {
                l.row(s.install_memory_why, None, |r: &mut Row| {
                    r.switch(s.install_memory_agree, &mut f.agreed);
                    r.value(s.install_memory_agree, 12.0, Weight::Regular, r.p.text2);
                });
                for (before, after) in changes.iter().flatten() {
                    let h = if before.is_empty() || after.is_empty() {
                        28.0
                    } else {
                        44.0
                    };
                    l.custom(h, |ui, p, rect| {
                        let mut y = rect.top() + 6.0;
                        for (text, color) in [(before, p.text2), (after, p.text)] {
                            if !text.is_empty() {
                                let r = kit::label_clipped(
                                    ui,
                                    Pos2::new(rect.left() + 16.0, y),
                                    rect.width() - 32.0,
                                    kit::mono(text.as_str(), 11.0, color),
                                );
                                y = r.bottom() + 2.0;
                            }
                        }
                    });
                }
            });
        }
        let ready = !f.dir.is_empty() && fits && key_ok && (!ask_memory || f.agreed);
        let label = if failed.is_some() {
            s.install_try_again
        } else if again {
            s.continue_
        } else {
            s.nav_install
        };
        form::list(ui, p, |l| {
            let package = f.package.as_deref().map(|p| {
                std::path::Path::new(p)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string())
            });
            let (title, sub) = match (&package, host.distro) {
                (Some(name), _) => (name.as_str(), Some(s.install_package)),
                (None, false) => (s.install_package_release, Some(s.install_package)),
                (None, true) => ("", None),
            };
            l.custom(58.0, |ui, p, rect| {
                let cy = rect.center().y;
                let (go, b) = form::sheet_button(ui, p, rect.right() - 16.0, cy, label, ready);
                if go.clicked() {
                    ask = Some(Ask::Install);
                }
                let mut right = b.left() - 10.0;
                if !host.distro {
                    let (r, b) = form::head_button(ui, p, right, cy, s.install_from_file, false, true);
                    if r.clicked() {
                        ask = Some(Ask::PickPackage);
                    }
                    right = b.left() - 10.0;
                }
                if let Some(l) = &failed {
                    let (r, b) = form::head_button(ui, p, right, cy, s.install_copy, false, true);
                    if r.clicked() {
                        ask = Some(Ask::Copy(format!("{}: {}", l.stage, l.message)));
                    }
                    right = b.left() - 10.0;
                    if host.distro {
                        let sure = s.uninstall_confirm.replace("{n}", &host.name);
                        let label = if confirm { sure.as_str() } else { s.install_start_over };
                        let (r, b) = form::head_button(ui, p, right, cy, label, false, true);
                        if r.clicked() {
                            ask = Some(if confirm { Ask::Remove } else { Ask::StartOver });
                        }
                        right = b.left() - 10.0;
                    }
                }
                let w = right - rect.left() - 16.0;
                let tg = kit::measure(ui, rich(title, 13.0, Weight::Regular, p.text));
                let sh = sub.map_or(0.0, |x| {
                    kit::measure(ui, rich(x, 11.0, Weight::Regular, p.text2)).y + 2.0
                });
                let top = cy - (tg.y + sh) / 2.0;
                if !title.is_empty() {
                    let t = kit::label_clipped(
                        ui,
                        Pos2::new(rect.left() + 16.0, top),
                        w,
                        rich(title, 13.0, Weight::Regular, p.text),
                    );
                    if let Some(x) = sub {
                        kit::label_clipped(
                            ui,
                            Pos2::new(rect.left() + 16.0, t.bottom() + 2.0),
                            w,
                            rich(x, 11.0, Weight::Regular, p.text2),
                        );
                    }
                }
            });
        });
    }

    match ask {
        Some(Ask::Install) => begin(app),
        Some(Ask::Pause) => app.act(Action::PauseDownloads),
        Some(Ask::Start) => {
            app.state.install_closed = true;
            app.state.page = crate::app::Page::Overview;
            app.act(Action::Start);
        }
        Some(Ask::PickProgramFolder) => {
            if let Some(d) = super::storage::pick_folder() {
                app.state.install_form.program_dir = d;
            }
        }
        Some(Ask::PickFolder) => {
            if let Some(d) = super::storage::pick_folder() {
                app.state.install_form.dir = d;
            }
        }
        Some(Ask::PickPackage) => {
            if let Some(f) = super::storage::pick_file() {
                app.state.install_form.package = Some(f);
            }
        }
        Some(Ask::StartOver) => app.state.uninstall_confirm = true,
        Some(Ask::Remove) => {
            app.state.uninstall_confirm = false;
            app.state.install_pending = false;
            let dir = app.state.install_form.dir.clone();
            app.act(Action::Uninstall { dir });
        }
        Some(Ask::Copy(text)) => ui.ctx().copy_text(text),
        Some(Ask::OpenKeyDoc) => ui.ctx().open_url(egui::OpenUrl::new_tab(KEY_PAGE)),
        None => {}
    }
}

/// Install (or Continue, or Try again): the key leaves the form with the action.
fn begin(app: &mut App) {
    let f = &mut app.state.install_form;
    let key = Key::parse(&f.key).ok();
    f.key.clear();
    f.show_key = false;
    let a = Action::Install {
        dir: f.dir.clone(),
        program_dir: (!f.program_dir.trim().is_empty()).then(|| f.program_dir.clone()),
        add_to_path: f.add_to_path,
        key,
        package: f.package.clone(),
        reserve: f.agreed,
    };
    app.state.install_pending = true;
    app.state.install_closed = false;
    app.act(a);
}

/// Top welcome summary card before install starts.
fn welcome_hero(ui: &mut Ui, p: &Palette, s: &Strings, wsl_ready: bool) {
    let w = ui.available_width();
    let top = ui.cursor().min;
    let pad = 16.0;
    let icon_sz = 46.0;
    let chip_txt = rich(s.install_wsl_ready, 11.5, Weight::Semibold, p.green_text);
    let chip_sz = kit::measure(ui, chip_txt.clone());
    let chip_w = if wsl_ready { chip_sz.x + 22.0 } else { 0.0 };
    let tx = top.x + pad + icon_sz + 14.0;
    let tw = (w - (tx - top.x) - pad - if wsl_ready { chip_w + 12.0 } else { 0.0 }).max(100.0);
    let tg = kit::galley(ui, rich(s.install_hero_title, 15.0, Weight::Bold, p.text), Some(tw));
    let sg = kit::galley(ui, rich(s.install_hero_sub, 12.0, Weight::Regular, p.text2), Some(tw));
    let th = tg.size().y + 3.0 + sg.size().y;
    let h = (th.max(icon_sz) + 2.0 * pad).max(78.0);
    let card = Rect::from_min_size(top, Vec2::new(w, h));
    kit::surface(
        ui,
        card,
        16.0,
        p.card,
        Some(kit::shadow(2, 14, p.card_shadow)),
        Some(p.separator),
    );
    let tile = Rect::from_min_size(
        Pos2::new(top.x + pad, card.center().y - icon_sz / 2.0),
        Vec2::splat(icon_sz),
    );
    super::overview::paint_gradient(ui, tile, 12.0);
    let ty = card.center().y - th / 2.0;
    let t = kit::label_wrapped(
        ui,
        Pos2::new(tx, ty),
        tw,
        rich(s.install_hero_title, 15.0, Weight::Bold, p.text),
    );
    kit::label_wrapped(
        ui,
        Pos2::new(tx, t.bottom() + 3.0),
        tw,
        rich(s.install_hero_sub, 12.0, Weight::Regular, p.text2),
    );
    if wsl_ready {
        let cr = Rect::from_min_size(
            Pos2::new(card.right() - pad - chip_w, card.center().y - 12.0),
            Vec2::new(chip_w, 24.0),
        );
        ui.painter()
            .rect_filled(cr, CornerRadius::same(12), p.green.gamma_multiply(0.14));
        kit::label_at(
            ui,
            Pos2::new(cr.left() + 11.0, cr.center().y - chip_sz.y / 2.0),
            chip_txt,
        );
    }
    ui.allocate_rect(card, egui::Sense::hover());
}

/// Installation complete hero card + summary rows.
fn finished_view(ui: &mut Ui, p: &Palette, s: &Strings, dir: &str, ask: &mut Option<Ask>) {
    let w = ui.available_width();
    let top = ui.cursor().min;
    let pad = 20.0;
    let icon_sz = 48.0;
    let card = Rect::from_min_size(top, Vec2::new(w, 88.0));
    kit::surface(
        ui,
        card,
        16.0,
        p.card,
        Some(kit::shadow(2, 14, p.card_shadow)),
        Some(p.separator),
    );
    let badge = Rect::from_min_size(
        Pos2::new(top.x + pad, card.center().y - icon_sz / 2.0),
        Vec2::splat(icon_sz),
    );
    super::icons::badge(ui, badge, super::icons::Icon::Check, p.green, 13.0);
    let (go, btn) = form::sheet_button(ui, p, card.right() - pad, card.center().y, s.start, true);
    if go.clicked() {
        *ask = Some(Ask::Start);
    }
    let tx = badge.right() + 14.0;
    let tw = (btn.left() - 16.0 - tx).max(100.0);
    let t = kit::label_clipped(
        ui,
        Pos2::new(tx, card.center().y - 19.0),
        tw,
        rich(s.install_ready, 16.0, Weight::Bold, p.text),
    );
    kit::label_clipped(
        ui,
        Pos2::new(tx, t.bottom() + 4.0),
        tw,
        rich(s.install_ready_hint, 12.0, Weight::Regular, p.text2),
    );
    ui.allocate_rect(card, egui::Sense::hover());

    let vhdx = if dir.is_empty() {
        "macos.vhdx".to_string()
    } else {
        format!("{}\\macos.vhdx", dir.trim_end_matches('\\'))
    };
    form::section(ui, p, s.install_summary, None, |l| {
        l.row(s.install_disk_summary, Some(&vhdx), |r: &mut Row| {
            r.value(s.install_disk_sparse_cap, 12.0, Weight::Semibold, p.accent);
        });
        l.row(s.install_runtime_env, None, |r: &mut Row| {
            r.value(
                &format!("Beringia v{}", env!("CARGO_PKG_VERSION")),
                12.5,
                Weight::Regular,
                p.text2,
            );
        });
    });
}

/// Parse structured transfer telemetry ("11.4 / 19.5 GB · 28.6 MB/s · ~4 min" or legacy "7.4 of 19.5 GB").
fn parse_transfer(msg: &str) -> (Option<String>, Option<String>, Option<String>) {
    let parts: Vec<&str> = msg.split(" · ").map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return (None, None, None);
    }
    let transferred = parts
        .iter()
        .find(|p| p.contains("GB") || p.contains("MB"))
        .filter(|p| !p.contains("/s"))
        .map(|s| (*s).to_string());
    let speed = parts.iter().find(|p| p.contains("/s")).map(|s| (*s).to_string());
    let eta = parts
        .iter()
        .find(|p| p.contains("min") || p.contains("分钟"))
        .map(|s| (*s).to_string());
    (transferred, speed, eta)
}

/// Active step hero progress card: colored badge, thick progress bar, and 4 live telemetry tiles.
fn hero_progress(
    ui: &mut Ui,
    p: &Palette,
    s: &Strings,
    install: &crate::model::install::Install,
    ask: &mut Option<Ask>,
    busy: bool,
) {
    let cur = install.current();
    let stage_id = cur.map(|l| l.stage.as_str()).unwrap_or("setup");
    let stage_idx = STAGES.iter().position(|x| *x == stage_id).unwrap_or(0) + 1;
    let step_pct = cur.map(|l| l.progress.clamp(0.0, 1.0)).unwrap_or(0.0);
    let overall_pct = install.overall().clamp(0.0, 1.0);
    let msg = cur.map(|l| l.message.as_str()).unwrap_or("");
    let failed = cur.is_some_and(|l| l.state == "failed");
    let paused = cur.is_some_and(|l| l.state == "paused");
    let is_dl = matches!(stage_id, "runtime.fetch" | "downloads");

    let (icon, badge_bg) = if failed {
        (super::icons::Icon::Close, p.red)
    } else if is_dl {
        (super::icons::Icon::Download, p.accent)
    } else {
        (super::icons::Icon::Cpu, p.indigo)
    };

    let (transferred, speed, eta_raw) = parse_transfer(msg);
    let eta_str = eta_raw.map(|e| {
        if let Some(m) = e.strip_prefix('~').and_then(|x| x.strip_suffix(" min")) {
            s.install_eta_about.replace("{}", m.trim())
        } else if e == "< 1 min" {
            s.install_eta_less_min.to_string()
        } else {
            e
        }
    });

    let metrics: [(&str, String, Color32); 4] = if is_dl {
        [
            (
                s.install_speed,
                speed.unwrap_or_else(|| s.unknown.into()),
                if paused || failed { p.text2 } else { p.accent },
            ),
            (
                s.install_transferred,
                transferred.unwrap_or_else(|| s.unknown.into()),
                p.text,
            ),
            (s.install_cur_progress, format!("{:.0}%", step_pct * 100.0), p.text),
            (s.install_eta, eta_str.unwrap_or_else(|| s.unknown.into()), p.text),
        ]
    } else {
        [
            (s.install_cur_stage, format!("{stage_idx} / {}", STAGES.len()), badge_bg),
            (s.install_cur_progress, format!("{:.0}%", step_pct * 100.0), p.text),
            (s.install_overall, format!("{:.0}%", overall_pct * 100.0), p.text),
            (
                s.status,
                if failed {
                    s.stage_failed
                } else if paused {
                    s.stage_paused
                } else {
                    s.stage_working
                }
                .to_string(),
                if failed { p.red_text } else { p.text },
            ),
        ]
    };

    let w = ui.available_width();
    let top = ui.cursor().min;
    let pad = 16.0;
    let card_h = 152.0;
    let card = Rect::from_min_size(top, Vec2::new(w, card_h));
    kit::surface(
        ui,
        card,
        16.0,
        p.card,
        Some(kit::shadow(2, 14, p.card_shadow)),
        Some(p.separator),
    );

    let badge = Rect::from_min_size(Pos2::new(top.x + pad, top.y + pad), Vec2::splat(40.0));
    super::icons::badge(ui, badge, icon, badge_bg, 11.0);

    // Right controls: overall % + Pause button during downloads
    let mut right_edge = card.right() - pad;
    if busy && install.line("downloads").is_some_and(|l| l.state == "running") {
        let (resp, b) = form::head_button(ui, p, right_edge, badge.center().y, s.pause, false, true);
        if resp.clicked() {
            *ask = Some(Ask::Pause);
        }
        right_edge = b.left() - 12.0;
    }
    let ov_text = rich(
        format!("{} {:.0}%", s.install_overall, overall_pct * 100.0),
        12.0,
        Weight::Semibold,
        p.text2,
    );
    let ov_sz = kit::measure(ui, ov_text.clone());
    kit::label_at(
        ui,
        Pos2::new(right_edge - ov_sz.x, badge.center().y - ov_sz.y / 2.0),
        ov_text,
    );

    let tx = badge.right() + 12.0;
    let tw = (right_edge - ov_sz.x - 14.0 - tx).max(100.0);
    let title = stage_name(s, stage_id);
    let title_color = if failed { p.red_text } else { p.text };
    let t = kit::label_clipped(
        ui,
        Pos2::new(tx, badge.top() + 1.0),
        tw,
        rich(title, 14.5, Weight::Bold, title_color),
    );
    let sub_text = if !msg.is_empty() {
        msg
    } else if paused {
        s.stage_paused
    } else {
        s.stage_working
    };
    kit::label_clipped(
        ui,
        Pos2::new(tx, t.bottom() + 2.0),
        tw,
        rich(
            sub_text,
            12.0,
            Weight::Regular,
            if failed { p.red_text } else { p.text2 },
        ),
    );

    // Active step 8px rounded progress bar
    let bar_y = badge.bottom() + 14.0;
    let track = Rect::from_min_size(Pos2::new(top.x + pad, bar_y), Vec2::new(w - 2.0 * pad, 8.0));
    ui.painter().rect_filled(track, CornerRadius::same(4), p.track);
    let mut fill = track;
    fill.set_width((track.width() * step_pct).max(if step_pct > 0.0 { 8.0 } else { 0.0 }));
    ui.painter()
        .rect_filled(fill, CornerRadius::same(4), if failed { p.red } else { p.accent });

    // 4 telemetry sub-tiles
    let tiles_top = track.bottom() + 12.0;
    let tiles_area = Rect::from_min_size(Pos2::new(top.x + pad, tiles_top), Vec2::new(w - 2.0 * pad, 48.0));
    let cols = kit::columns(tiles_area, 4, 10.0);
    for (col, (k, v, vc)) in cols.into_iter().zip(metrics) {
        ui.painter().rect_filled(col, CornerRadius::same(10), p.inset);
        let kl = kit::label_clipped(
            ui,
            Pos2::new(col.left() + 11.0, col.top() + 7.0),
            col.width() - 22.0,
            rich(k, 10.5, Weight::Regular, p.text2),
        );
        kit::label_clipped(
            ui,
            Pos2::new(col.left() + 11.0, kl.bottom() + 2.0),
            col.width() - 22.0,
            kit::num(v, 13.0, Weight::Semibold, vc),
        );
    }
    ui.allocate_rect(card, egui::Sense::hover());
}

/// 6-stage vertical timeline card with status discs, live details, and an inline progress bar on the active step.
fn stages(ui: &mut Ui, p: &Palette, s: &Strings, install: &crate::model::install::Install) {
    form::section(ui, p, s.install_steps_title, None, |l| {
        for (idx, stage) in STAGES.iter().enumerate() {
            let line: Option<&Line> = install.line(stage);
            let st_str = line.map(|x| x.state.as_str());
            let active = st_str == Some("running");
            let done = matches!(st_str, Some("done") | Some("skipped"));
            let failed = st_str == Some("failed");
            let paused = st_str == Some("paused");
            let right_label: String = match st_str {
                Some("done") => s.stage_done.into(),
                Some("skipped") => s.stage_there.into(),
                Some("failed") => s.stage_failed.into(),
                Some("paused") => s.stage_paused.into(),
                Some(_) => {
                    let pct = line.map(|x| x.progress).unwrap_or(0.0);
                    if pct > 0.0 {
                        format!("{:.0}%", (pct.clamp(0.0, 1.0)) * 100.0)
                    } else {
                        s.stage_working.into()
                    }
                }
                None => s.stage_waiting.into(),
            };
            let right_color = if done {
                l_green(p)
            } else if failed {
                p.red_text
            } else if active {
                p.accent
            } else {
                p.text2
            };
            let sub = line
                .filter(|x| !x.message.is_empty() && (!x.over() || active))
                .map(|x| x.message.as_str());
            let pct = line.map(|x| x.progress.clamp(0.0, 1.0)).unwrap_or(0.0);
            let row_h = if active {
                60.0
            } else if sub.is_some() {
                50.0
            } else {
                44.0
            };
            l.custom(row_h, |ui, p, rect| {
                if active {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::ZERO, p.accent.gamma_multiply(0.06));
                }
                let disc = Pos2::new(rect.left() + 26.0, rect.center().y);
                let disc_bg = if done {
                    p.green
                } else if failed {
                    p.red
                } else if active {
                    p.accent
                } else {
                    p.disabled_icon
                };
                ui.painter().circle_filled(disc, 10.0, disc_bg);
                if done {
                    super::icons::paint_at(ui, super::icons::Icon::Check, 2.8, disc, 11.0, Color32::WHITE);
                } else {
                    let glyph = if failed { "!".to_string() } else { (idx + 1).to_string() };
                    ui.painter().text(
                        disc,
                        egui::Align2::CENTER_CENTER,
                        &glyph,
                        kit::font(11.0, Weight::Bold, &glyph),
                        Color32::WHITE,
                    );
                }
                let rl = kit::num(&right_label, 12.0, Weight::Semibold, right_color);
                let rw = kit::measure(ui, rl.clone());
                kit::label_at(
                    ui,
                    Pos2::new(rect.right() - 16.0 - rw.x, rect.center().y - rw.y / 2.0),
                    rl,
                );
                let tx = rect.left() + 48.0;
                let tw = (rect.right() - 16.0 - rw.x - 16.0 - tx).max(80.0);
                let name_w = if active { Weight::Semibold } else { Weight::Regular };
                let name_c = if !done && !active && !failed && !paused {
                    p.text2
                } else {
                    p.text
                };
                let title_rt = rich(stage_name(s, stage), 13.0, name_w, name_c);
                let th = kit::measure(ui, title_rt.clone()).y;
                let sh = sub.map_or(0.0, |m| {
                    kit::measure(ui, rich(m, 11.0, Weight::Regular, p.text2)).y + 2.0
                });
                let bar_extra = if active { 9.0 } else { 0.0 };
                let block_h = th + sh + bar_extra;
                let y0 = rect.center().y - block_h / 2.0;
                let t = kit::label_clipped(ui, Pos2::new(tx, y0), tw, title_rt);
                let mut cur_y = t.bottom();
                if let Some(m) = sub {
                    let sr = kit::label_clipped(
                        ui,
                        Pos2::new(tx, cur_y + 2.0),
                        tw,
                        rich(m, 11.0, Weight::Regular, if failed { p.red_text } else { p.text2 }),
                    );
                    cur_y = sr.bottom();
                }
                if active {
                    let bar_w = tw.min(340.0);
                    let track = Rect::from_min_size(Pos2::new(tx, cur_y + 4.0), Vec2::new(bar_w, 5.0));
                    ui.painter().rect_filled(track, CornerRadius::same(2), p.track);
                    let mut fill = track;
                    fill.set_width((bar_w * pct).max(if pct > 0.0 { 6.0 } else { 0.0 }));
                    ui.painter().rect_filled(fill, CornerRadius::same(2), p.accent);
                }
            });
        }
    });
}

fn l_green(p: &Palette) -> Color32 {
    p.green_text
}

/// The chosen folder's drive measured when the folder changed; a default folder when none was chosen yet.
#[cfg(windows)]
fn measure(f: &mut InstallForm) {
    use std::path::Path;
    let free_of = |dir: &str| {
        let p = Path::new(dir);
        p.ancestors()
            .find(|a| a.is_dir())
            .and_then(|a| crate::disk::location(a).ok())
    };
    if f.dir.is_empty() {
        // the user's own application folder, unless its drive has no room and another NTFS drive has
        let local = std::env::var("LOCALAPPDATA").ok().map(|d| format!("{d}\\Beringia"));
        let fits = |d: &str| free_of(d).is_some_and(|l| enough(l.free).is_ok());
        f.dir = match local {
            Some(d) if fits(&d) => d,
            local => ('C'..='Z')
                .filter_map(|c| {
                    let root = format!("{c}:\\");
                    let l = crate::disk::location(Path::new(&root)).ok()?;
                    (l.fs == "NTFS" && enough(l.free).is_ok()).then_some((l.free, format!("{root}Beringia")))
                })
                .max()
                .map(|(_, d)| d)
                .or(local)
                .unwrap_or_default(),
        };
    }
    if f.wslconfig.is_none() {
        f.wslconfig = Some(
            crate::wslconfig::path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default(),
        );
    }
    if f.free.as_ref().map(|(d, _)| d) != Some(&f.dir) && !f.dir.is_empty() {
        if let Some(l) = free_of(&f.dir) {
            f.free = Some((f.dir.clone(), l.free));
        }
    }
}
