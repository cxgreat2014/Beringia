// SPDX-License-Identifier: GPL-2.0-only
//! The macOS windows on display 2 as Windows windows (the borderless and windows-only modes; crate::borderless cuts
//! them): one popup window and swap chain per macOS window, at its place on the Windows screen, in macOS's order,
//! with its title (the taskbar and Alt+Tab show it). Each new frame of display 2 is cut into them; a window that left
//! display 2 (or the agent gone) takes its Windows window with it. In the windows-only mode a second set shows
//! display 1's menus the same way: always on top, never activated, not in the taskbar.
use crate::borderless::Piece;
use crate::events::SURFACE_CLASS;
use crate::render::{Gpu, Target};
use crate::vail::{Snapshot, View};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SetWindowPos, SetWindowTextW, ShowWindow, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Native macOS Tahoe corner radius in physical pixels for a detached piece window based on its WindowServer layer.
fn corner_radius_px(hwnd: HWND, layer: i32) -> f32 {
    let pt = match layer {
        24 | 25 => 0.0, // top menu bar & status items: flush
        20 => 18.0,     // Dock pill
        0 => 14.0,      // standard macOS Tahoe app window
        _ => 10.0,      // open menus & popups
    };
    if pt == 0.0 {
        return 0.0;
    }
    // SAFETY: query window's monitor DPI
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    (pt * dpi / 96.0).round()
}

struct PieceWin {
    wid: u32,
    hwnd: HWND,
    target: Target,
    shown: Option<Piece>,
}

impl Drop for PieceWin {
    fn drop(&mut self) {
        // SAFETY: this window
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

pub struct Pieces {
    instance: HINSTANCE,
    /// 2: display 2's windows; 1: display 1's menus
    display: u8,
    wins: Vec<PieceWin>,
    last: Option<(u64, u64)>,
    order: Vec<u32>,
    pub created: u64,
    pub drawn: u64,
    /// display 2's frames shown (each in every window)
    pub frames: u64,
}

impl Pieces {
    pub fn new(instance: HINSTANCE, display: u8) -> Pieces {
        Pieces {
            instance,
            display,
            wins: Vec::new(),
            last: None,
            order: Vec::new(),
            created: 0,
            drawn: 0,
            frames: 0,
        }
    }

    /// All live Windows window handles belonging to this display set.
    pub fn hwnds(&self) -> Vec<HWND> {
        self.wins.iter().map(|w| w.hwnd).collect()
    }

    /// The macOS window a Windows window shows.
    pub fn by_hwnd(&self, hwnd: HWND) -> Option<u32> {
        self.wins.iter().find(|w| w.hwnd == hwnd).map(|w| w.wid)
    }

    /// Every Windows window closed (the agent is gone, or display 2's surface left the section).
    pub fn clear(&mut self) {
        if !self.wins.is_empty() {
            println!(
                "beringia-windows: display {}'s {} windows closed",
                self.display,
                self.wins.len()
            );
        }
        self.wins.clear();
        self.last = None;
        self.order.clear();
    }

    /// A window for `p`, shown without the focus: a window that appears under a drag must not take the focus from the
    /// desktop window, whose focus loss lets go of the held buttons (run 20261215-005822: the drag ended there).
    fn window(&self, p: &Piece) -> Result<HWND, String> {
        let ex: WINDOW_EX_STYLE = if self.display == 1 {
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP
        } else {
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP
        };
        // SAFETY: a window of the registered class, then shown
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                SURFACE_CLASS,
                &HSTRING::from(p.title.as_str()),
                WS_POPUP,
                p.dst.x,
                p.dst.y,
                p.dst.w as i32,
                p.dst.h as i32,
                None,
                None,
                Some(self.instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        crate::events::apply_ime_policy(hwnd);
        if self.display == 2 {
            crate::drop::enable(hwnd);
        }
        // SAFETY: the window just made
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        Ok(hwnd)
    }

    /// The windows made, moved, retitled and stacked as `list` says, and display 2's frame `s` cut into them when it is
    /// new or the list changed: true when a new frame was presented (the caller ACKs it).
    pub fn show(&mut self, gpu: &Gpu, view: &View, s: &Snapshot, list: &[Piece]) -> Result<bool, String> {
        self.wins.retain(|w| list.iter().any(|p| p.wid == w.wid));
        let mut changed = false;
        for p in list {
            let i = match self.wins.iter().position(|w| w.wid == p.wid) {
                Some(i) => i,
                None => {
                    let hwnd = self.window(p)?;
                    let r = corner_radius_px(hwnd, p.layer);
                    let target = Target::new_rounded(gpu, hwnd, p.dst.w, p.dst.h, r).inspect_err(|_| {
                        // SAFETY: the window just made
                        let _ = unsafe { DestroyWindow(hwnd) };
                    })?;
                    self.wins.push(PieceWin {
                        wid: p.wid,
                        hwnd,
                        target,
                        shown: None,
                    });
                    self.created += 1;
                    self.wins.len() - 1
                }
            };
            let w = &mut self.wins[i];
            if w.shown.as_ref() == Some(p) {
                continue;
            }
            changed = true;
            let old = w.shown.clone();
            // SAFETY: the window's place, size and title
            unsafe {
                if old.as_ref().is_none_or(|o| o.dst != p.dst) {
                    let _ = SetWindowPos(
                        w.hwnd,
                        None,
                        p.dst.x,
                        p.dst.y,
                        p.dst.w as i32,
                        p.dst.h as i32,
                        SWP_NOACTIVATE,
                    );
                }
                if old.as_ref().is_none_or(|o| o.title != p.title) {
                    let _ = SetWindowTextW(w.hwnd, &HSTRING::from(p.title.as_str()));
                }
            }
            w.target.resize(gpu, p.dst.w, p.dst.h)?;
            w.target.set_corner_radius(gpu, corner_radius_px(w.hwnd, p.layer));
            w.shown = Some(p.clone());
        }
        // macOS's order: the back one first to the top, the front one last
        let order: Vec<u32> = list.iter().map(|p| p.wid).collect();
        if order != self.order {
            for wid in order.iter().rev() {
                if let Some(w) = self.wins.iter().find(|w| w.wid == *wid) {
                    // SAFETY: the window's place in the Z order
                    let _ = unsafe {
                        SetWindowPos(
                            w.hwnd,
                            Some(HWND_TOP),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        )
                    };
                }
            }
            self.order = order;
        }
        let new = self.last != Some((s.frame, s.epoch));
        if !new && !changed {
            return Ok(false);
        }
        let px = view.pixels(s);
        for w in self.wins.iter_mut() {
            let Some(p) = w.shown.as_ref() else { continue };
            let (x, y, pw, ph) = p.src;
            w.target.upload_region(gpu, px, s.stride, (x, y, pw, ph))?;
            if !w.target.draw(gpu, (0, 0, p.dst.w, p.dst.h)) {
                return Err(format!("display {} window {}: Present failed", self.display, w.wid));
            }
            self.drawn += 1;
        }
        self.last = Some((s.frame, s.epoch));
        if new {
            self.frames += 1;
        }
        Ok(new)
    }
}
