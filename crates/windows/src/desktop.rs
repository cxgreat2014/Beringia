// SPDX-License-Identifier: GPL-2.0-only
//! The desktop window: surface 0, macOS's display, in a window with a Mac's title bar (chrome.rs, events.rs: the three
//! round buttons and the title, in the place of Windows' caption) that can be moved, sized, minimized, maximized (it
//! starts maximized). The bar lies over the top of the client area; the picture and the pointer's points start below it. The picture is scaled to fit with its aspect kept, centred on black
//! ([`crate::input::letterbox`]); until the first frame the window says it is waiting for macOS. Its title carries the
//! frame rate. A minimized window shows nothing and ACKs nothing: the relay releases the frames after its stall time,
//! gpud drops what it cannot place, and the window shows the newest frame when it comes back.
use crate::events::{self, BAR_CLASS, DESKTOP_CLASS, DESKTOP_DRAWN};
use crate::fps::Meter;
use crate::input::letterbox;
use crate::render::{Gpu, Target};
use crate::vail::{Snapshot, View};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, GetWindowRect, IsIconic, IsZoomed, SetPropW, SetWindowPos, SetWindowTextW,
    ShowWindow, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE, SW_SHOW,
    SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WINDOW_STYLE, WS_CHILD, WS_CLIPCHILDREN, WS_MAXIMIZE, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};

/// The window property that holds the guest's size (width << 16 | height), for examples/poke.rs.
pub const GUEST_SIZE_PROP: PCWSTR = windows::core::w!("BeringiaGuestSize");
/// The window property that holds the instance + 1, so that poke finds the window of its instance.
pub const INSTANCE_PROP: PCWSTR = windows::core::w!("BeringiaInstance");

pub struct Desktop {
    pub hwnd: HWND,
    target: Option<Target>,
    pub guest: Option<(u32, u32)>,
    last: Option<(u64, u64)>,
    title: String,
    pub meter: Meter,
    pub rate: Option<f64>,
    fitted_guest: bool,
}

/// Compute a crisp initial window size (client area below the bar) and centered position on the primary work area:
/// prefers exact 1:1 or DPI-scaled aspect-matched dimensions capped at 88% of the work area so Desktop mode opens
/// sharp and without black letterbox bars.
fn initial_rect(guest: (u32, u32), dpi: u32, bar: i32) -> (i32, i32, i32, i32) {
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: primary monitor work area
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(m, &mut mi);
    }
    let work = mi.rcWork;
    let ww = (work.right - work.left).max(640);
    let wh = (work.bottom - work.top).max(480);
    let max_w = ((ww as f64) * 0.88).round() as i32;
    let max_h = ((wh as f64) * 0.88).round() as i32 - bar;
    let scale = (dpi.max(96) as f64 / 96.0).max(1.0);
    // Start from natural guest pixels (or DPI-scaled if monitor is high-DPI), preserving exact aspect ratio.
    let mut cw = (guest.0 as f64 * scale).round() as i32;
    let mut ch = (guest.1 as f64 * scale).round() as i32;
    if cw > max_w || ch > max_h {
        let s = (max_w as f64 / cw.max(1) as f64).min(max_h as f64 / ch.max(1) as f64);
        cw = ((cw as f64 * s).round() as i32).max(320);
        ch = ((ch as f64 * s).round() as i32).max(200);
    }
    let ow = cw;
    let oh = ch + bar;
    let x = work.left + ((ww - ow) / 2).max(0);
    let y = work.top + ((wh - oh) / 2).max(0);
    (x, y, ow, oh)
}

impl Desktop {
    /// `activate`: take the focus when it opens (a desktop to use); a view-only window opens behind the one that has
    /// the focus, so that nothing typed elsewhere goes to it.
    pub fn create(instance: HINSTANCE, title: &str, n: u32, activate: bool) -> Result<Desktop, String> {
        let (x, y, w, h) = initial_rect((1280, 800), 96, 28);
        // SAFETY: a window of the registered class
        let hwnd = unsafe {
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                DESKTOP_CLASS,
                &HSTRING::from(title),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | if activate { WINDOW_STYLE(0) } else { WS_MAXIMIZE },
                x,
                y,
                w,
                h,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW: {e}"))?;
            let _ = SetPropW(h, INSTANCE_PROP, Some(HANDLE((n as usize + 1) as *mut _)));
            // Apply Windows 11 native hardware-rounded corners to the macOS desktop window.
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corners as *const _ as *const _,
                std::mem::size_of_val(&corners) as u32,
            );
            crate::drop::enable(h);
            events::apply_ime_policy(h);
            // the title bar, and the frame worked out again now that the window has it (WM_NCCALCSIZE)
            let bar = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                BAR_CLASS,
                None,
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                w,
                28,
                Some(h),
                None,
                Some(instance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW (the title bar): {e}"))?;
            events::set_desktop(h, bar);
            let _ = SetWindowPos(
                h,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(h, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
            h
        };
        Ok(Desktop {
            hwnd,
            target: None,
            guest: None,
            last: None,
            title: title.to_string(),
            meter: Meter::default(),
            rate: None,
            fitted_guest: !activate,
        })
    }

    /// Clear last presented frame marker (e.g. after switching back from hidden Windows mode) so next frame repaints.
    pub fn invalidate(&mut self) {
        self.last = None;
    }

    /// The whole client area: the bar and the picture's place below it.
    fn full(&self) -> (u32, u32) {
        let mut r = RECT::default();
        // SAFETY: the window's client area
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
    }

    /// The picture's place: the client area below the bar.
    fn client(&self) -> (u32, u32) {
        let (w, h) = self.full();
        (w, (h as i32 - events::bar_of(self.hwnd)).max(1) as u32)
    }

    /// Where the picture goes in the swap chain, which covers the whole client area.
    fn place(&self, guest: (u32, u32)) -> (i32, i32, u32, u32) {
        let (x, y, w, h) = letterbox(self.client(), guest);
        (x, y + events::bar_of(self.hwnd), w, h)
    }

    pub fn minimized(&self) -> bool {
        // SAFETY: the window's state
        unsafe { IsIconic(self.hwnd).as_bool() }
    }

    /// Shows surface 0's latest frame unless it is shown already or the window is minimized: true when presented
    /// (the caller ACKs it).
    /// The guest's size from a frame of display 1 (the windows-only mode, which does not draw this hidden window,
    /// still needs it).
    pub fn note_guest(&mut self, s: &Snapshot) {
        if self.guest != Some((s.width, s.height)) {
            self.guest = Some((s.width, s.height));
            // SAFETY: a property of this window (an integer in a handle)
            let _ = unsafe {
                SetPropW(
                    self.hwnd,
                    GUEST_SIZE_PROP,
                    Some(HANDLE(((s.width as usize) << 16 | s.height as usize) as *mut _)),
                )
            };
        }
    }

    pub fn show(&mut self, gpu: &Gpu, view: &View, s: &Snapshot, now: f64) -> Result<bool, String> {
        if self.minimized() || self.last == Some((s.frame, s.epoch)) {
            return Ok(false);
        }
        self.note_guest(s);
        if !self.fitted_guest {
            self.fitted_guest = true;
            // SAFETY: query window DPI and fit initial un-maximized desktop window cleanly to guest aspect ratio
            unsafe {
                if !IsZoomed(self.hwnd).as_bool() {
                    let dpi = GetDpiForWindow(self.hwnd).max(96);
                    let bar = events::bar_of(self.hwnd);
                    let c = self.client();
                    let mut r = RECT::default();
                    let _ = GetWindowRect(self.hwnd, &mut r);
                    let frame_w = (r.right - r.left) - c.0 as i32;
                    let frame_h = (r.bottom - r.top) - c.1 as i32 - bar;
                    let (x, y, cw, ch_with_bar) = initial_rect((s.width, s.height), dpi, bar);
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        x,
                        y,
                        cw + frame_w,
                        ch_with_bar + frame_h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
        let client = self.full();
        let dst = self.place((s.width, s.height));
        if self.target.is_none() {
            self.target = Some(Target::new(gpu, self.hwnd, client.0, client.1)?);
            DESKTOP_DRAWN.set(true);
        }
        let t = self.target.as_mut().unwrap();
        t.resize(gpu, client.0, client.1)?;
        t.upload(gpu, view.pixels(s), s.width, s.height, s.stride)?;
        if !t.draw(gpu, dst) {
            return Err("the desktop window's Present failed".into());
        }
        self.last = Some((s.frame, s.epoch));
        self.meter.frame(now);
        Ok(true)
    }

    /// The client area made `w` x `h`, the window's place kept (the borderless mode: display 1 at the desktop's DPI,
    /// one to one with display 2, docs/superpowers/plans/2026-12-13-borderless-windows.md); nothing when it is so already
    /// or the window is minimized.
    pub fn fit(&self, w: u32, h: u32) {
        if self.minimized() {
            return;
        }
        let c = self.client();
        if c == (w, h) {
            return;
        }
        // SAFETY: this window's size
        unsafe {
            if IsZoomed(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            let ow = (r.right - r.left) - c.0 as i32 + w as i32;
            let oh = (r.bottom - r.top) - c.1 as i32 + h as i32;
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                ow,
                oh,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// The window was sized: the picture drawn again at the new size.
    pub fn resized(&mut self, gpu: &Gpu) {
        if self.minimized() {
            return;
        }
        let client = self.full();
        let dst = self.guest.map(|g| self.place(g));
        if let (Some(t), Some(dst)) = (self.target.as_mut(), dst) {
            if t.resize(gpu, client.0, client.1).is_ok() {
                t.draw(gpu, dst);
            }
        }
    }

    /// Once a second: the title gets the rate; Some(rate) for the log.
    pub fn tick(&mut self, now: f64) -> Option<f64> {
        let r = self.meter.tick(now)?;
        self.rate = Some(r);
        // SAFETY: the window's title
        let _ = unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(format!("{} - {r:.1} fps", self.title))) };
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWM_WINDOW_CORNER_PREFERENCE};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP};

    /// Real Win32 HWND + DWM hardware rounded-corner round-trip (hidden popup window, zero flicker).
    #[test]
    fn win32_dwm_rounded_corner_attribute_applies_to_real_hwnd() {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("STATIC"),
                windows::core::w!("BeringiaDwmTest"),
                WS_POPUP,
                0,
                0,
                160,
                120,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW");
            let pref = DWMWCP_ROUND;
            let set_res = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const _ as *const _,
                std::mem::size_of_val(&pref) as u32,
            );
            assert!(
                set_res.is_ok(),
                "DwmSetWindowAttribute(DWMWCP_ROUND) failed: {set_res:?}"
            );
            let mut got = DWM_WINDOW_CORNER_PREFERENCE(0);
            let get_res = DwmGetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &mut got as *mut _ as *mut _,
                std::mem::size_of_val(&got) as u32,
            );
            let _ = DestroyWindow(hwnd);
            assert!(get_res.is_ok(), "DwmGetWindowAttribute failed: {get_res:?}");
            assert_eq!(got, DWMWCP_ROUND);
        }
    }
}
