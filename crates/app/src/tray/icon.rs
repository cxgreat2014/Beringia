// SPDX-License-Identifier: GPL-2.0-only
//! The tray icon (Windows): the programs' icon (crates/icon) at the small-icon size, with a green dot while macOS
//! runs and a grey ring while it is stopped; a click opens or closes the panel; its menu opens the window or quits.
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

pub struct Tray {
    icon: TrayIcon,
    open_id: tray_icon::menu::MenuId,
    quit_id: tray_icon::menu::MenuId,
    lit: Option<bool>,
}

pub enum TrayCmd {
    /// toggle the panel; the icon's screen rectangle (physical pixels) to anchor it at
    Panel {
        x: f64,
        y: f64,
    },
    OpenWindow,
    Quit,
}

fn image(lit: bool) -> Icon {
    // the tray draws a small icon: SM_CXSMICON is its width at the system's scaling (16 px at 100 %)
    // SAFETY: a plain metric query
    let metric = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    let (rgba, w, h) = crate::icon::tray(metric, lit);
    Icon::from_rgba(rgba, w, h).expect("an RGBA image of its size")
}

impl Tray {
    pub fn new(tooltip: &str, open: &str, quit: &str) -> Option<Self> {
        let open_item = MenuItem::new(open, true, None);
        let quit_item = MenuItem::new(quit, true, None);
        let menu = Menu::new();
        menu.append(&open_item).ok()?;
        menu.append(&quit_item).ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(tooltip)
            .with_icon(image(false))
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        Some(Tray {
            icon,
            open_id: open_item.id().clone(),
            quit_id: quit_item.id().clone(),
            lit: None,
        })
    }

    /// The dot follows macOS's state; the tooltip says it.
    pub fn update(&mut self, lit: bool, tooltip: &str) {
        if self.lit != Some(lit) {
            let _ = self.icon.set_icon(Some(image(lit)));
            self.lit = Some(lit);
        }
        let _ = self.icon.set_tooltip(Some(tooltip));
    }

    pub fn poll(&self) -> Vec<TrayCmd> {
        let mut out = Vec::new();
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = e
            {
                out.push(TrayCmd::Panel {
                    x: rect.position.x,
                    y: rect.position.y,
                });
            }
        }
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == self.open_id {
                out.push(TrayCmd::OpenWindow);
            } else if e.id == self.quit_id {
                out.push(TrayCmd::Quit);
            }
        }
        out
    }
}
