// SPDX-License-Identifier: GPL-2.0-only
//! beringia.exe: the window. Everything it shows is the library's (lib.rs); here only the window's creation, the
//! system backdrop (Mica) and the window commands of the title area.
#![cfg_attr(windows, windows_subsystem = "windows")]

use beringia_app::app::App;
use beringia_app::backend::fake::FakeBackend;
use beringia_app::chrome::WindowCmd;
use beringia_app::theme;
use egui::ViewportCommand;

struct Window {
    app: App,
    maximised: bool,
}

impl Window {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // the backend of WSL and Windows comes with task G2; until then an empty scripted one
        let mut app = App::new(Box::<FakeBackend>::default());
        app.state.backdrop = backdrop(cc);
        Window { app, maximised: false }
    }
}

/// Mica behind the window (Windows 11 22H2 and later); false: the window paints a solid background instead.
#[cfg(windows)]
fn backdrop(cc: &eframe::CreationContext<'_>) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    };
    use windows::Win32::UI::Controls::MARGINS;
    let Ok(handle) = cc.window_handle() else { return false };
    let RawWindowHandle::Win32(w) = handle.as_raw() else {
        return false;
    };
    let hwnd = HWND(w.hwnd.get() as *mut _);
    let kind = DWMSBT_MAINWINDOW;
    // SAFETY: hwnd is this process's live window; the attribute's value is a DWM_SYSTEMBACKDROP_TYPE.
    unsafe {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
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
        match self.app.frame(ui) {
            Some(WindowCmd::Close) => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
            Some(WindowCmd::Minimise) => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
            Some(WindowCmd::Zoom) => {
                self.maximised = !self.maximised;
                ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(self.maximised));
            }
            Some(WindowCmd::Drag) => ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag),
            None => {}
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

fn main() -> eframe::Result {
    let m = theme::metrics();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Beringia")
            .with_inner_size(m.default_size)
            .with_min_inner_size(m.min_size)
            .with_decorations(false)
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native("Beringia", options, Box::new(|cc| Ok(Box::new(Window::new(cc)))))
}
