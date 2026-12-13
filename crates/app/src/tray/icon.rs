// SPDX-License-Identifier: GPL-2.0-only
//! The tray icon (Windows): a rounded square with a dot for macOS's state; a click opens or closes the panel; its
//! menu opens the window or quits.
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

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
    const N: u32 = 32;
    let mut rgba = vec![0u8; (N * N * 4) as usize];
    let dot = if lit { [0x30, 0xD1, 0x58] } else { [0x8E, 0x8E, 0x93] };
    for y in 0..N {
        for x in 0..N {
            let i = ((y * N + x) * 4) as usize;
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let inside = {
                let r = 7.0;
                let cx = fx.clamp(r + 1.0, N as f32 - r - 1.0);
                let cy = fy.clamp(r + 1.0, N as f32 - r - 1.0);
                (fx - cx).powi(2) + (fy - cy).powi(2) <= r * r
            };
            let in_dot = (fx - 23.0).powi(2) + (fy - 23.0).powi(2) <= 36.0;
            let c = if in_dot {
                dot
            } else if inside {
                [0x3A, 0x2F, 0x5C]
            } else {
                continue;
            };
            rgba[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    Icon::from_rgba(rgba, N, N).expect("a 32x32 RGBA image")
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
