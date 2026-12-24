// SPDX-License-Identifier: GPL-2.0-only
//! The window's content: the rounded window, the sidebar and the page it selects, over the model and its backend.
use egui::{Color32, CornerRadius, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::backend::Backend;
use crate::chrome::{title_area, WindowCmd};
use crate::i18n::{t, Lang, Strings};
use crate::model::machine::Power;
use crate::model::{Action, Model};
use crate::theme::{metrics, Palette, Theme};
use crate::ui;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Overview,
    Apps,
    Settings,
    Storage,
    Updates,
    Queue,
    Prefs,
    /// the first-run install (ui/install.rs): shown instead of the pages while Beringia is not installed
    Install,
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

/// Where 重新安装 is after its downloads: the sheet was opened from it (`asked`), the disk it made (`disk`), macOS
/// ran from that disk (`booted`), the snapshot after it was asked for (`snapshot`). Not kept across restarts of
/// beringia-ui.exe: the disk and its snapshots are, and they are what the steps show again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Install {
    pub asked: bool,
    pub disk: Option<String>,
    pub booted: bool,
    pub snapshot: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsCat {
    #[default]
    General,
    Hardware,
    Display,
    Share,
    Sound,
    Input,
}

impl SettingsCat {
    pub const ALL: [SettingsCat; 6] = [
        SettingsCat::General,
        SettingsCat::Hardware,
        SettingsCat::Display,
        SettingsCat::Share,
        SettingsCat::Sound,
        SettingsCat::Input,
    ];
}

#[derive(Debug, Default)]
pub struct AppState {
    pub lang: Lang,
    /// Some: pinned in Settings (true: light); None: follow Windows
    pub theme_pin: Option<bool>,
    pub page: Page,
    /// Active category in the unified macOS-style Settings page (Scheme C).
    pub settings_cat: SettingsCat,
    /// the glass (Acrylic) is behind the window: its own fill stays translucent (theme::over_acrylic)
    pub backdrop: bool,
    pub dev_mode: bool,
    /// the status pill (off by default, user 2026-12-14)
    pub pill: bool,
    /// the new-disk sheet is open, and what it holds
    pub new_disk: bool,
    /// 重新安装's steps after the downloads (G5): the disk made for it, its first start, its snapshot
    pub install: Install,
    pub new_disk_form: NewDiskForm,
    /// why the last action was refused
    pub notice: Option<String>,
    /// the bundled fonts are installed in this window's context (the first frame does it)
    pub fonts_ready: bool,
    /// the frame whose events were taken: a frame of several passes polls once
    pub polled_frame: Option<u64>,
    /// the tray panel asked for the main window
    pub show_main: bool,
    /// the grow sheet: open, and the size chosen (GiB)
    pub grow: Option<u64>,
    /// the restore sheet: the snapshot asked for
    pub confirm_restore: Option<String>,
    /// the reservation sheet: macOS's memory asked for (GiB) and .wslconfig as it is now
    pub reserve: Option<(u32, String)>,
    /// started at Windows sign-in (`--autostart`): start macOS once WSL answers, if the configuration still says so
    pub start_at_sign_in: bool,
    /// the update switches (kept with this program's settings)
    pub update_switches: crate::model::updates::Switches,
    /// 自动下载更新 started the macOS update's download in this run of the program (once)
    pub auto_downloaded: bool,
    /// the Run key was made to match the configuration (once a launch, when the configuration first comes)
    pub autostart_synced: bool,
    /// the first-run page's choices
    pub install_form: ui::install::InstallForm,
    /// an install was begun and has not finished (kept with this program's settings: the model's lines are not)
    pub install_pending: bool,
    /// the finished install's page was left (Start)
    pub install_closed: bool,
    /// 移除 was pressed once: the next press removes
    pub uninstall_confirm: bool,
    /// beringia has answered on this PC (Model::answered, kept between runs)
    pub installed: bool,
    /// live search filter on the Apps page
    pub apps_query: String,
    /// whether the Apps page already triggered an automatic initial refresh for the current running session
    pub apps_auto_fetched: bool,
}

pub struct App {
    pub state: AppState,
    pub model: Model,
    pub backend: Box<dyn Backend>,
    /// the overview's picture as a texture, and the model's preview_gen it shows
    pub preview_tex: Option<(u64, egui::TextureHandle)>,
    /// cached macOS app icons keyed by bundle_id (None = attempted and not yet present on disk)
    pub app_icons: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    /// last observed `model.app_icons_gen` so fresh icon exports clear stale `None` entries
    pub app_icons_gen: u64,
    /// the window's ground (kit::ground_image) for (width, height, light, backdrop)
    pub ground: Option<((usize, usize, bool, bool), egui::TextureHandle)>,
    /// where this program's settings are kept, and what was last written there (None: not kept, as in tests)
    pub prefs: Option<(std::path::PathBuf, crate::prefs_file::Prefs)>,
}

pub fn current_theme(ui: &Ui, state: &AppState) -> Theme {
    Theme {
        light: state.theme_pin.unwrap_or(ui.ctx().theme() == egui::Theme::Light),
    }
}

/// The text of the machine's state, for the sidebar and the overview.
pub fn power_text(s: &Strings, model: &Model) -> (&'static str, bool) {
    if !model.wsl_up {
        return (if model.cli_missing { s.cli_missing } else { s.wsl_down }, false);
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
            app_icons: std::collections::HashMap::new(),
            app_icons_gen: 0,
            ground: None,
            prefs: None,
        }
    }

    /// The first-run page has the window: Beringia is not on this PC, or its install is under way, stopped before
    /// its end, or just finished and not yet left.
    pub fn installing(&self) -> bool {
        let i = &self.model.install;
        self.model.needs_install()
            || self.state.install_pending
            || i.busy()
            || i.failed().is_some()
            || (i.finished() && !self.state.install_closed)
    }

    pub fn backend_actions(&self) -> Vec<Action> {
        self.backend.acted()
    }

    /// Send an action through the model; a refusal is shown, not lost.
    /// Keep this program's settings in `path`: those kept there now apply, and changes are written back.
    pub fn keep_prefs(&mut self, path: std::path::PathBuf) {
        if let Some(p) = crate::prefs_file::load(&path) {
            p.apply(&mut self.state);
            self.model.answered = self.state.installed;
        }
        self.prefs = Some((path, crate::prefs_file::Prefs::of(&self.state)));
        // a real start (its settings kept): Beringia's releases are asked once, when the user lets it check
        if self.state.update_switches.auto_check {
            self.act(Action::CheckUpdates);
        }
    }

    /// Write this program's settings when they changed since the last write.
    fn save_prefs(&mut self) {
        let now = crate::prefs_file::Prefs::of(&self.state);
        if let Some((path, kept)) = self.prefs.as_mut() {
            if *kept != now && crate::prefs_file::save(path, &now).is_ok() {
                *kept = now;
            }
        }
    }

    /// Change the Mac's configuration (the Configuration page): shown at once, written by beringia.
    pub fn configure(&mut self, new: crate::model::settings::Config) {
        #[cfg(windows)]
        if self.model.config.as_ref().map(|c| c.autostart) != Some(new.autostart) {
            if let Err(e) = crate::autostart::sync(new.autostart) {
                self.model.log.push(format!("beringia: {e}"));
            }
        }
        if self.model.configure(new, self.backend.as_mut()).is_err() {
            self.state.notice = Some(t(self.state.lang).wsl_down.to_string());
        }
    }

    pub fn act(&mut self, a: Action) {
        let s = t(self.state.lang);
        if let Err(b) = self.model.act(a, self.backend.as_mut()) {
            self.state.notice = Some(match b {
                crate::model::Blocked::WslDown if self.model.cli_missing => s.cli_missing.to_string(),
                crate::model::Blocked::WslDown => s.wsl_down.to_string(),
                crate::model::Blocked::AlreadyRunning => s.already_running.to_string(),
                crate::model::Blocked::NotRunning => s.not_running.to_string(),
                crate::model::Blocked::DiskMissing(path) => format!("{}: {path}", s.disk_missing),
                crate::model::Blocked::NotAvailable(_) => s.na_sleep.to_string(),
            });
        }
    }

    /// The tray's panel: the same model, the compact overview.
    pub fn panel_frame(&mut self, ui: &mut Ui) {
        if !self.prologue(ui) {
            return;
        }
        let theme = current_theme(ui, &self.state);
        let p = if self.state.backdrop {
            crate::theme::with_acrylic(theme.palette(), theme.light)
        } else {
            theme.palette()
        };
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
            // macOS stopped: its last picture is kept for the off state, also across restarts of beringia-ui.exe
            if was_running && !matches!(self.model.machine.power, Power::Running { .. }) {
                if let (Some(t), Some(path)) = (&self.model.preview, crate::preview::last_screen_path()) {
                    let _ = crate::preview::save_png(t, &path);
                }
            }
        }
        if !self.state.fonts_ready {
            // fonts take effect from the next frame: nothing is drawn in this one (Chinese needs Noto Sans SC)
            crate::fonts::install(ui.ctx());
            egui_extras::install_image_loaders(ui.ctx());
            // text is never selected here: a selectable label senses clicks, and the canvas's controls draw their
            // labels over their own clickable area (a menu's value, a button's name), which would take the click
            ui.ctx().all_styles_mut(|s| s.interaction.selectable_labels = false);
            self.state.fonts_ready = true;
            ui.ctx().request_repaint();
            return false;
        }
        if self.model.install.finished() {
            self.state.install_pending = false;
        }
        self.state.installed = self.model.answered;
        // the first-run page instead of the pages (设置 stays: language and theme can be chosen there)
        let installing = self.installing();
        if installing && !matches!(self.state.page, Page::Install | Page::Settings | Page::Prefs) {
            self.state.page = Page::Install;
        } else if !installing && self.state.page == Page::Install {
            self.state.page = Page::Overview;
        }
        self.save_prefs();
        self.sign_in_start();
        self.auto_download();
        true
    }

    /// 自动下载更新: the macOS update's package starts downloading by itself, once a run of this program, when an
    /// update is offered and its download is neither under way nor done.
    fn auto_download(&mut self) {
        if !self.state.update_switches.auto_download
            || self.state.auto_downloaded
            || self.model.macos_update().is_none()
        {
            return;
        }
        let name = crate::manifest::macos_update().name;
        let state = self.model.downloads.iter().find(|d| d.0 == name).map(|d| d.1.as_str());
        if matches!(state, Some("running") | Some("done")) {
            return;
        }
        self.state.auto_downloaded = true;
        self.act(Action::StartDownloads);
    }

    /// The sign-in launch's start, and the Run key kept to the configuration.
    fn sign_in_start(&mut self) {
        let Some(on) = self.model.config.as_ref().map(|c| c.autostart) else {
            return;
        };
        if !self.state.autostart_synced {
            self.state.autostart_synced = true;
            #[cfg(windows)]
            let _ = crate::autostart::sync(on);
        }
        if self.state.start_at_sign_in && self.model.wsl_up {
            self.state.start_at_sign_in = false;
            if on && self.model.start_blocked().is_none() {
                self.act(Action::Start);
            }
        }
    }

    /// One frame: the backend's news, then the whole window; the title area's command, if one was given.
    /// The canvas's frame: the window (radius 26, padding 10, gap 10), the sidebar (224) and the main column (padding
    /// 14 18 12), the overview laid out to fit, the other pages scrolling.
    pub fn frame(&mut self, ui: &mut Ui) -> Option<WindowCmd> {
        if !self.prologue(ui) {
            return None;
        }
        self.state.dev_mode = self.state.dev_mode || self.model.dev_mode;
        let theme = current_theme(ui, &self.state);
        let p = if self.state.backdrop {
            crate::theme::with_acrylic(theme.palette(), theme.light)
        } else {
            theme.palette()
        };
        let m = metrics();
        let window = ui.max_rect();
        // the window's translucent fill over the glass (the desktop, blurred); without a system backdrop over the
        // canvas's ground (its base and color fields: the artboard's desktop), drawn once per size into a texture
        let r = if self.state.backdrop {
            CornerRadius::same(8)
        } else {
            CornerRadius::same(m.window_radius as u8)
        };
        let ppp = ui.ctx().pixels_per_point();
        let (pw, ph) = ((window.width() * ppp) as usize, (window.height() * ppp) as usize);
        let key = (
            pw,
            ph,
            p.ground == Theme { light: true }.palette().ground,
            self.state.backdrop,
        );
        if self.state.backdrop {
            self.ground = None;
        } else if self.ground.as_ref().map(|(k, _)| *k) != Some(key) && pw > 0 && ph > 0 {
            let img = kit::ground_image(pw, ph, &p, r.nw as f32, ppp);
            let tex = ui
                .ctx()
                .load_texture("beringia-ground", img, egui::TextureOptions::LINEAR);
            self.ground = Some((key, tex));
        }
        if let Some((_, tex)) = &self.ground {
            ui.painter().image(
                tex.id(),
                window,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        // over Acrylic the window's fill lets as much of the desktop through as the canvas's does over a blurred one
        let fill = if self.state.backdrop {
            crate::theme::over_acrylic(p.window)
        } else {
            p.window
        };
        ui.painter().rect_filled(window, r, fill);
        ui.painter()
            .rect_stroke(window, r, Stroke::new(0.5, p.window_ring), egui::StrokeKind::Inside);
        // Full-bleed edge-to-edge layout (native macOS System Settings style: no dead outer moat around the window).
        let side = Rect::from_min_size(window.min, Vec2::new(m.sidebar_width, window.height()));
        let cmd = self.sidebar(ui, &p, side, r);
        let main = Rect::from_min_max(Pos2::new(side.right(), window.top()), window.max);
        let content = Rect::from_min_max(main.min + Vec2::new(14.0, 12.0), main.max - Vec2::new(14.0, 12.0));
        if self.state.page == Page::Overview {
            ui::overview::show(ui, self, &p, content);
        } else {
            // the page scrolls inside the main column; its own padding stays outside the scroll
            let area = Rect::from_min_max(
                Pos2::new(main.left(), content.top()),
                Pos2::new(main.right(), content.bottom()),
            );
            kit::place(ui, area, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(Margin {
                            left: 14,
                            right: 14,
                            top: 0,
                            bottom: 0,
                        })
                        .show(ui, |ui| {
                            ui.set_width(content.width());
                            ui.spacing_mut().item_spacing = Vec2::new(8.0, 14.0);
                            match self.state.page {
                                Page::Apps => ui::apps::show(ui, self, &p),
                                Page::Settings | Page::Prefs => ui::settings::show(ui, self, &p),
                                Page::Storage => ui::storage::show(ui, self, &p),
                                Page::Updates => ui::updates::show(ui, self, &p),
                                Page::Queue => ui::queue::show(ui, self, &p),
                                Page::Install => ui::install::show(ui, self, &p),
                                Page::Overview => {}
                            }
                        });
                });
            });
        }
        cmd
    }

    /// The sidebar (canvas `nav`: radius 18, padding 14 10, rows 4 apart): the lights, the Mac and its state, the
    /// pages, then at the bottom the macOS version with developer mode, and 设置.
    fn sidebar(&mut self, ui: &mut Ui, p: &Palette, rect: Rect, win_r: CornerRadius) -> Option<WindowCmd> {
        let s = t(self.state.lang);
        let r = CornerRadius {
            nw: win_r.nw,
            sw: win_r.sw,
            ne: 0,
            se: 0,
        };
        ui.painter().rect_filled(rect, r, p.sidebar);
        ui.painter().line_segment(
            [
                Pos2::new(rect.right() - 0.5, rect.top()),
                Pos2::new(rect.right() - 0.5, rect.bottom()),
            ],
            Stroke::new(0.5, p.separator),
        );
        let x = rect.left() + 10.0;
        let w = rect.width() - 20.0;
        let mut y = rect.top() + 14.0;
        // the lights: padding 2 6 16
        let cmd = kit::place(
            ui,
            Rect::from_min_size(Pos2::new(x + 6.0, y + 2.0), Vec2::new(w - 12.0, 12.0)),
            |ui| title_area(ui, self.state.lang),
        );
        y += 30.0 + 4.0;
        // the Mac: padding 0 8 14; avatar 36, radius 10, the canvas's gradient
        let avatar = Rect::from_min_size(Pos2::new(x + 8.0, y), Vec2::splat(36.0));
        ui::overview::paint_gradient(ui, avatar, 10.0);
        let name = kit::rich(s.mac_name, 13.0, kit::Weight::Semibold, p.text);
        let installing = self.installing();
        let (state, on) = if installing && !self.model.install.finished() {
            (s.not_installed, false)
        } else {
            power_text(s, &self.model)
        };
        let st = kit::rich(
            format!("{} {state}", if on { "●" } else { "○" }),
            11.0,
            kit::Weight::Regular,
            if on { p.green_ok } else { p.text2 },
        );
        let (nh, sh) = (kit::measure(ui, name.clone()).y, kit::measure(ui, st.clone()).y);
        let top = avatar.center().y - (nh + sh) / 2.0;
        kit::label_at(ui, Pos2::new(avatar.right() + 10.0, top), name);
        kit::label_at(ui, Pos2::new(avatar.right() + 10.0, top + nh), st);
        y += 50.0 + 4.0;
        let badge = self
            .model
            .updates
            .as_ref()
            .map(|u| u.beringia_new.is_some() as u32)
            .unwrap_or(0)
            + self.model.macos_update().is_some() as u32;
        let pages = [
            (Page::Overview, Icon::Home, s.nav_overview, 0),
            (Page::Apps, Icon::Apps, s.nav_apps, self.model.apps.len() as u32),
            (Page::Settings, Icon::Gear, s.nav_settings, 0),
            (Page::Storage, Icon::Disk, s.nav_storage, 0),
            (Page::Updates, Icon::Download, s.nav_updates, badge),
        ];
        // not installed: first-run install + unified Settings (for language/theme)
        let install = [
            (Page::Install, Icon::Download, s.install_title, 0),
            (Page::Settings, Icon::Gear, s.nav_settings, 0),
        ];
        for (page, icon, label, count) in if installing { &install[..] } else { &pages[..] } {
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 34.0));
            self.nav_item(ui, p, r, *page, *icon, label, *count);
            y += 34.0 + 4.0;
        }
        if self.state.dev_mode && !installing {
            // 开发者: 11/600, padding 14 10 4, then the queue with its waiting count
            let g = kit::label_at(
                ui,
                Pos2::new(x + 10.0, y + 14.0),
                kit::rich(s.dev_group, 11.0, kit::Weight::Semibold, p.text2),
            );
            y = g.bottom() + 4.0 + 4.0;
            let waiting = self.model.queue.as_ref().map(|q| q.waiting.len() as u32).unwrap_or(0);
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, 34.0));
            self.nav_item(ui, p, r, Page::Queue, Icon::List, s.nav_queue, waiting);
        }
        // Bottom status summary box (no redundant Settings tab underneath)
        let version = self
            .model
            .machine
            .version
            .as_ref()
            .map(|(v, b)| format!("{v} ({b})"))
            .unwrap_or_else(|| s.unknown.into());
        let app_ver = self
            .model
            .updates
            .as_ref()
            .map(|u| u.beringia_version.clone())
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
        let rows = [
            ("macOS", version),
            ("Beringia", app_ver),
            (
                s.dev_mode,
                if self.state.dev_mode { s.on } else { s.off_short }.to_string(),
            ),
        ];
        let lh = kit::measure(ui, kit::rich("macOS", 12.0, kit::Weight::Regular, p.text2)).y;
        let bh = 12.0 * 2.0 + lh * rows.len() as f32 + 6.0 * (rows.len() - 1) as f32;
        let b = Rect::from_min_size(Pos2::new(x, rect.bottom() - 14.0 - bh), Vec2::new(w, bh));
        ui.painter().rect_filled(b, CornerRadius::same(12), p.sidebar_box);
        for (i, (k, v)) in rows.into_iter().enumerate() {
            let ry = b.top() + 12.0 + i as f32 * (lh + 6.0);
            kit::label_at(
                ui,
                Pos2::new(b.left() + 12.0, ry),
                kit::rich(k, 12.0, kit::Weight::Regular, p.text2),
            );
            let vt = kit::rich(v, 12.0, kit::Weight::Regular, p.text);
            let vw = kit::measure(ui, vt.clone()).x;
            kit::label_at(ui, Pos2::new(b.right() - 12.0 - vw, ry), vt);
        }
        cmd
    }

    /// A sidebar row: 34 high, radius 10, padding 0 10, icon 16 then the name (13; 600 and the link color when
    /// chosen), a count badge at the right.
    #[allow(clippy::too_many_arguments)]
    fn nav_item(&mut self, ui: &mut Ui, p: &Palette, rect: Rect, page: Page, icon: Icon, label: &str, count: u32) {
        let selected = self.state.page == page || (page == Page::Settings && self.state.page == Page::Prefs);
        let resp = ui.interact(rect, ui.scope_id().with(("nav", label)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, label));
        if selected {
            ui.painter().rect_filled(rect, CornerRadius::same(10), p.nav_selected);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(10), p.fill);
        }
        let (color, w) = if selected {
            (p.link, kit::Weight::Semibold)
        } else {
            (p.text, kit::Weight::Regular)
        };
        icons::paint_at(
            ui,
            icon,
            2.0,
            Pos2::new(rect.left() + 18.0, rect.center().y),
            16.0,
            color,
        );
        ui.painter().text(
            Pos2::new(rect.left() + 36.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            kit::font(13.0, w, label),
            color,
        );
        if count > 0 {
            let text = count.to_string();
            let tw = kit::measure(ui, kit::rich(text.clone(), 11.0, kit::Weight::Semibold, p.text2)).x;
            let bw = (tw + 12.0).max(20.0);
            let b = Rect::from_min_size(
                Pos2::new(rect.right() - 10.0 - bw, rect.center().y - 10.0),
                Vec2::new(bw, 20.0),
            );
            // the chosen row's badge is the accent with white figures
            let (bg, ink) = if selected {
                (p.accent, Color32::WHITE)
            } else {
                (p.badge, p.text2)
            };
            ui.painter().rect_filled(b, CornerRadius::same(10), bg);
            ui.painter().text(
                b.center(),
                egui::Align2::CENTER_CENTER,
                &text,
                kit::font(11.0, kit::Weight::Semibold, &text),
                ink,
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
