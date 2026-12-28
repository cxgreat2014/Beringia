// SPDX-License-Identifier: GPL-2.0-only
//! Translucent drop-zone highlight shown over the macOS desktop window in Hybrid (`Borderless`) mode while dragging a
//! detached window that satisfies the active re-dock condition (`RedockPolicy`). Click-through (`WS_EX_TRANSPARENT`)
//! and non-activating (`WS_EX_NOACTIVATE`) so it never interferes with dragging or focus.
use beringia_displays::layout::Rect;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, ShowWindow, UpdateLayeredWindow, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const DROPZONE_CLASS: PCWSTR = w!("BeringiaDropZone");

unsafe extern "system" fn dropzone_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub struct DropZone {
    instance: HINSTANCE,
    hwnd: Option<HWND>,
    shown: Option<Rect>,
}

impl DropZone {
    pub fn new(instance: HINSTANCE) -> DropZone {
        DropZone {
            instance,
            hwnd: None,
            shown: None,
        }
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.hwnd
    }

    fn ensure(&mut self) -> Option<HWND> {
        if let Some(h) = self.hwnd {
            return Some(h);
        }
        // SAFETY: register a lightweight popup window class and create a click-through layered overlay
        unsafe {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(dropzone_proc),
                hInstance: self.instance,
                lpszClassName: DROPZONE_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let h = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                DROPZONE_CLASS,
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(self.instance),
                None,
            )
            .ok()?;
            self.hwnd = Some(h);
            Some(h)
        }
    }

    /// Show the translucent drop-zone highlight over `rect` (`Some`), or hide it (`None`).
    pub fn set(&mut self, rect: Option<Rect>) {
        if self.shown == rect {
            return;
        }
        self.shown = rect;
        match rect {
            None => {
                if let Some(h) = self.hwnd {
                    // SAFETY: hide existing overlay
                    let _ = unsafe { ShowWindow(h, SW_HIDE) };
                }
            }
            Some(r) if r.w == 0 || r.h == 0 => {
                if let Some(h) = self.hwnd {
                    // SAFETY: hide empty rect overlay
                    let _ = unsafe { ShowWindow(h, SW_HIDE) };
                }
            }
            Some(r) => {
                let Some(h) = self.ensure() else { return };
                paint_layered(h, r);
                // SAFETY: show overlay without stealing focus
                let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
            }
        }
    }
}

impl Drop for DropZone {
    fn drop(&mut self) {
        if let Some(h) = self.hwnd.take() {
            // SAFETY: destroy our own overlay window
            let _ = unsafe { DestroyWindow(h) };
        }
    }
}

/// Premultiplied BGRA pixel for `#007AFF` (Apple system blue) at alpha `a` (0..=255).
fn premul_blue(a: u8) -> u32 {
    let af = a as u32;
    let g = (0x7A * af) / 255;
    let b = af;
    (af << 24) | (g << 8) | b
}

fn paint_layered(hwnd: HWND, r: Rect) {
    let (w, h) = (r.w as i32, r.h as i32);
    if w <= 0 || h <= 0 {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: create a top-down 32-bit DIB, draw translucent fill + crisp 4 px accent border, commit via UpdateLayeredWindow
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        if let Ok(bmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                let old = SelectObject(mem_dc, bmp.into());
                let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w as usize) * (h as usize));
                let fill = premul_blue(38); // ~15% translucent Apple blue
                let border = premul_blue(210); // crisp ~82% accent border
                let bw = 4i32;
                for y in 0..h {
                    let row = (y as usize) * (w as usize);
                    let edge_y = y < bw || y >= h - bw;
                    for x in 0..w {
                        let edge = edge_y || x < bw || x >= w - bw;
                        px[row + x as usize] = if edge { border } else { fill };
                    }
                }
                let dst_pt = POINT { x: r.x, y: r.y };
                let src_pt = POINT { x: 0, y: 0 };
                let sz = SIZE { cx: w, cy: h };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    hwnd,
                    Some(screen_dc),
                    Some(&dst_pt),
                    Some(&sz),
                    Some(mem_dc),
                    Some(&src_pt),
                    windows::Win32::Foundation::COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                SelectObject(mem_dc, old);
            }
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}
