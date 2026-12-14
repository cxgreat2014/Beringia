// SPDX-License-Identifier: GPL-2.0-only
//! beringia-ui.exe: the window. Everything it shows is the library's (lib.rs); here only the window's creation, the
//! system backdrop (Mica), one instance at a time, the tray icon with its panel, the status pill and the window
//! commands of the title area.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use beringia_app::app::App;
use beringia_app::backend::wsl::{WslBackend, WslCommand};
use beringia_app::chrome::WindowCmd;
use beringia_app::instance::{claim, Claim};
use beringia_app::model::machine::Power;
use beringia_app::theme;
use beringia_app::tray::pill;
use egui::{ViewportBuilder, ViewportCommand, ViewportId};

struct Window {
    app: App,
    maximised: bool,
    /// a second launch asked for the window
    raise: Arc<AtomicBool>,
    #[cfg(windows)]
    tray: Option<beringia_app::tray::icon::Tray>,
    /// the tray panel is open, anchored at this point (logical pixels)
    panel_at: Option<egui::Pos2>,
}

impl Window {
    fn new(cc: &eframe::CreationContext<'_>, raise: Arc<AtomicBool>) -> Self {
        // beringia in WSL: BERINGIA_WSL_DISTRO, else the runtime's distribution (Beringia) when there is one, else WSL's
        // default distribution (a development machine); BERINGIA_CLI (default: beringia)
        #[cfg(windows)]
        let runtime = || {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("wsl.exe")
                .args(["-l", "-q"])
                .creation_flags(0x0800_0000)
                .output()
                .ok()
                .filter(|o| beringia_app::backend::wsl::lists_runtime_distro(&o.stdout))
                .map(|_| beringia_app::backend::wsl::RUNTIME_DISTRO.to_string())
        };
        #[cfg(not(windows))]
        let runtime = || None::<String>;
        let cmd = WslCommand {
            distro: std::env::var("BERINGIA_WSL_DISTRO")
                .ok()
                .filter(|d| !d.is_empty())
                .or_else(runtime),
            cli: std::env::var("BERINGIA_CLI").unwrap_or_else(|_| "beringia".into()),
        };
        let backend = WslBackend::new(cmd);
        // the backend's threads wake the window when they have news
        let ctx = cc.egui_ctx.clone();
        backend.set_waker(move || ctx.request_repaint());
        let mut app = App::new(Box::new(backend));
        app.state.start_at_sign_in = beringia_app::autostart::launched_at_sign_in(std::env::args().skip(1));
        // language, light or dark, the pill, developer mode: as the user left them
        if let Some(p) = beringia_app::prefs_file::path() {
            app.keep_prefs(p);
        }
        // the last picture of macOS, for the off state
        app.model.preview = beringia_app::preview::last_screen_path().and_then(|p| beringia_app::preview::load_png(&p));
        app.state.backdrop = backdrop(cc);
        #[cfg(windows)]
        let tray = {
            let s = beringia_app::i18n::t(app.state.lang);
            beringia_app::tray::icon::Tray::new("Beringia", s.tray_open, s.quit)
        };
        Window {
            app,
            maximised: false,
            raise,
            #[cfg(windows)]
            tray,
            panel_at: None,
        }
    }

    fn show_main(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Tray clicks and menu choices; the icon's dot follows macOS's state.
    #[cfg(windows)]
    fn tray(&mut self, ctx: &egui::Context) {
        use beringia_app::tray::icon::TrayCmd;
        let s = beringia_app::i18n::t(self.app.state.lang);
        let (state, lit) = beringia_app::app::power_text(s, &self.app.model);
        let Some(tray) = self.tray.as_mut() else { return };
        tray.update(lit, &format!("Beringia · {state}"));
        for cmd in tray.poll() {
            match cmd {
                TrayCmd::Panel { x, y } => {
                    let ppp = ctx.pixels_per_point();
                    self.panel_at = match self.panel_at {
                        Some(_) => None,
                        None => {
                            let [w, h] = beringia_app::tray::panel::SIZE;
                            Some(egui::pos2(x as f32 / ppp - w, y as f32 / ppp - h - 10.0))
                        }
                    }
                }
                TrayCmd::OpenWindow => self.show_main(ctx),
                TrayCmd::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }
}

/// Mica behind the window (Windows 11 22H2 and later); false: the window paints a solid background instead.
#[cfg(windows)]
fn backdrop(cc: &eframe::CreationContext<'_>) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    use windows::Win32::UI::Controls::MARGINS;
    let Ok(handle) = cc.window_handle() else { return false };
    let RawWindowHandle::Win32(w) = handle.as_raw() else {
        return false;
    };
    let hwnd = HWND(w.hwnd.get() as *mut _);
    // Acrylic: what is behind the window shows through, blurred (the canvas's glass); Mica only takes the
    // wallpaper's tint. The system rounds the window (and so its backdrop) itself.
    let kind = DWMSBT_TRANSIENTWINDOW;
    let corners = DWMWCP_ROUND;
    // SAFETY: hwnd is this process's live window; the attribute's value is a DWM_SYSTEMBACKDROP_TYPE.
    unsafe {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corners as *const _ as *const _,
            std::mem::size_of_val(&corners) as u32,
        );
        DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok()
            && DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &kind as *const _ as *const _,
                std::mem::size_of_val(&kind) as u32,
            )
            .is_ok()
    }
}

#[cfg(not(windows))]
fn backdrop(_: &eframe::CreationContext<'_>) -> bool {
    false
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.raise.swap(false, Ordering::SeqCst) || std::mem::take(&mut self.app.state.show_main) {
            self.panel_at = None;
            self.show_main(&ctx);
        }
        #[cfg(windows)]
        self.tray(&ctx);
        // closing the window while macOS runs puts it in the tray (user 2026-12-14)
        if ctx.input(|i| i.viewport().close_requested()) && !matches!(self.app.model.machine.power, Power::Off { .. }) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        match self.app.frame(ui) {
            Some(WindowCmd::Close) => ctx.send_viewport_cmd(ViewportCommand::Close),
            Some(WindowCmd::Minimise) => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
            Some(WindowCmd::Zoom) => {
                self.maximised = !self.maximised;
                ctx.send_viewport_cmd(ViewportCommand::Maximized(self.maximised));
            }
            Some(WindowCmd::Drag) => ctx.send_viewport_cmd(ViewportCommand::StartDrag),
            None => {}
        }
        if let Some(at) = self.panel_at {
            let app = &mut self.app;
            let mut close = false;
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("beringia-tray-panel"),
                ViewportBuilder::default()
                    .with_title("Beringia")
                    .with_decorations(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_transparent(true)
                    .with_inner_size(beringia_app::tray::panel::SIZE)
                    .with_position(at),
                |ctx, _| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| app.panel_frame(ui));
                    close = ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape));
                },
            );
            if close {
                self.panel_at = None;
            }
        }
        if pill::visible(&self.app.state) {
            let app = &mut self.app;
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of("beringia-status-pill"),
                ViewportBuilder::default()
                    .with_title("Beringia")
                    .with_decorations(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_transparent(true)
                    .with_inner_size([220.0, 36.0]),
                |ctx, _| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| pill::show(ui, app));
                },
            );
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

fn main() -> eframe::Result {
    // one instance: a second launch brings the first to the front and ends (plan, Review Focus 5)
    let raise = Arc::new(AtomicBool::new(false));
    match claim("Beringia") {
        Ok(Claim::Second) => return Ok(()),
        Ok(Claim::First(waiter)) => {
            let raise = raise.clone();
            std::thread::spawn(move || loop {
                if waiter.wait(std::time::Duration::from_secs(3600)) {
                    raise.store(true, Ordering::SeqCst);
                }
            });
        }
        Err(_) => {} // without the claim the window still works
    }
    // the program an update replaced ran until this start (selfupdate.rs); only the first instance gets here
    if let Ok(exe) = std::env::current_exe() {
        beringia_app::selfupdate::clean_old(&exe);
    }
    let m = theme::metrics();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Beringia")
            .with_inner_size(m.default_size)
            .with_min_inner_size(m.min_size)
            .with_decorations(false)
            .with_transparent(true)
            // the sign-in launch stays in the tray
            .with_visible(!beringia_app::autostart::launched_at_sign_in(std::env::args().skip(1))),
        ..Default::default()
    };
    eframe::run_native(
        "Beringia",
        options,
        Box::new(move |cc| Ok(Box::new(Window::new(cc, raise)))),
    )
}
