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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallForm {
    /// the folder everything goes under; empty: not chosen (and no default could be found)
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

/// What the page asks the app to do once its borrow of the state is over.
enum Ask {
    Install,
    Pause,
    Start,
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
    // how long it takes is said before it begins
    let begun = !app.model.install.lines.is_empty();
    form::head(
        ui,
        p,
        if begun { "" } else { s.install_sub },
        s.install_title,
        |_, _| {},
    );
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
    let mut cols = form::columns(ui, 0.62);
    cols.left(ui, |ui| {
        if !host.wsl && !host.distro {
            form::list(ui, p, |l| {
                l.row(s.install_no_wsl, None, |_: &mut Row| {});
            });
        } else if install.finished() {
            form::list(ui, p, |l| {
                l.custom(60.0, |ui, p, rect| {
                    let cy = rect.center().y;
                    let (go, b) = form::sheet_button(ui, p, rect.right() - 16.0, cy, s.start, true);
                    if go.clicked() {
                        ask = Some(Ask::Start);
                    }
                    let w = b.left() - 12.0 - rect.left() - 16.0;
                    let t = kit::label_clipped(
                        ui,
                        Pos2::new(rect.left() + 16.0, cy - 17.0),
                        w,
                        rich(s.install_ready, 13.0, Weight::Semibold, p.text),
                    );
                    kit::label_clipped(
                        ui,
                        Pos2::new(rect.left() + 16.0, t.bottom() + 1.0),
                        w,
                        rich(s.install_ready_hint, 11.0, Weight::Regular, p.text2),
                    );
                });
            });
        } else if install.busy() {
            stages(ui, p, s, &install, &mut ask, true);
        } else {
            let f = &mut app.state.install_form;
            let failed = install.failed().cloned();
            // an install that began on this PC: its distribution is there and its key was stored (unless the key
            // stage says it was not)
            let again = host.distro || !install.lines.is_empty();
            let key_missing = failed.as_ref().is_some_and(|l| l.stage == "key" && l.message == NO_KEY);
            // the key is asked for until a try stored it (this run saw the stage done, or the distribution is from a
            // run before and the key stage has not said it is missing)
            let key_stored = install
                .line("key")
                .is_some_and(|l| matches!(l.state.as_str(), "done" | "skipped"))
                || (host.distro && !key_missing);
            let ask_key = !key_stored;
            let ask_memory = host.reserved_gib < RESERVE_GIB;
            if !install.lines.is_empty() {
                stages(ui, p, s, &install, &mut ask, false);
            }
            let (room_line, fits) = room(s, f);
            // what a new install needs: one that has its distribution has used part of it already (the stages
            // check what each still needs)
            let fits = fits || host.distro;
            if !host.distro || f.dir.is_empty() {
                form::section(ui, p, s.install_where, Some(s.install_folder_hint), |l| {
                    let title = if f.dir.is_empty() {
                        s.install_folder
                    } else {
                        f.dir.as_str()
                    };
                    l.row(title, room_line.as_deref(), |r: &mut Row| {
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
                    l.custom(46.0, |ui, p, rect| {
                        let toggle = if *show_key { s.hide } else { s.show };
                        let (resp, b) =
                            form::head_button(ui, p, rect.right() - 16.0, rect.center().y, toggle, false, true);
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
                    // what changes: the line as it is (if there is one) and as it will be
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
                // the page's one action, in the accent; what else can be done beside it
                l.custom(56.0, |ui, p, rect| {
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
                        // the way out of a distribution that cannot be finished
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
                        kit::measure(ui, rich(x, 11.0, Weight::Regular, p.text2)).y + 1.0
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
                                Pos2::new(rect.left() + 16.0, t.bottom() + 1.0),
                                w,
                                rich(x, 11.0, Weight::Regular, p.text2),
                            );
                        }
                    }
                });
            });
        }
    });
    cols.end(ui);
    match ask {
        Some(Ask::Install) => begin(app),
        Some(Ask::Pause) => app.act(Action::PauseDownloads),
        Some(Ask::Start) => {
            app.state.install_closed = true;
            app.state.page = crate::app::Page::Overview;
            app.act(Action::Start);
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
        key,
        package: f.package.clone(),
        reserve: f.agreed,
    };
    app.state.install_pending = true;
    app.state.install_closed = false;
    app.act(a);
}

/// The stages, each with how it stands; under them the whole install's bar and, while the downloads run, Pause.
fn stages(
    ui: &mut Ui,
    p: &Palette,
    s: &Strings,
    install: &crate::model::install::Install,
    ask: &mut Option<Ask>,
    busy: bool,
) {
    form::section(ui, p, s.install_progress, None, |l| {
        for stage in STAGES {
            let line: Option<&Line> = install.line(stage);
            let (state, color): (&str, Color32) = match line.map(|l| l.state.as_str()) {
                Some("done") => (s.stage_done, l_green(p)),
                Some("skipped") => (s.stage_there, l_green(p)),
                Some("failed") => (s.stage_failed, p.red_text),
                Some("paused") => (s.stage_paused, p.text2),
                Some(_) => (s.stage_working, p.accent),
                None => (s.stage_waiting, p.text2),
            };
            let sub = line
                .filter(|l| !l.over() && !l.message.is_empty())
                .map(|l| l.message.as_str());
            l.row(stage_name(s, stage), sub, |r: &mut Row| {
                r.value(state, 12.0, Weight::Semibold, color);
            });
        }
        let done = install.overall();
        l.custom(34.0, |ui, p, rect| {
            let pct = rich(format!("{:.0}%", done * 100.0), 12.0, Weight::Semibold, p.text2);
            let w = kit::measure(ui, pct.clone());
            kit::label_at(
                ui,
                Pos2::new(rect.right() - 16.0 - w.x, rect.center().y - w.y / 2.0),
                pct,
            );
            let track = Rect::from_min_max(
                Pos2::new(rect.left() + 16.0, rect.center().y - 3.0),
                Pos2::new(rect.right() - 16.0 - w.x - 12.0, rect.center().y + 3.0),
            );
            ui.painter().rect_filled(track, CornerRadius::same(3), p.track);
            let mut bar = track;
            bar.set_width(track.width() * done.clamp(0.0, 1.0));
            ui.painter().rect_filled(bar, CornerRadius::same(3), p.accent);
        });
        if busy && install.line("downloads").is_some_and(|l| l.state == "running") {
            l.row("", None, |r: &mut Row| {
                if r.plain(s.pause, true) {
                    *ask = Some(Ask::Pause);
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
