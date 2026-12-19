// SPDX-License-Identifier: GPL-2.0-only
//! poke: synthetic input for the desktop window, for the boot's input check (tests/acceptance/display-acceptance.sh).
//! The pointer goes as the window's "BeringiaPoke" message, which the window takes even with --view-only (the
//! acceptance test's window takes nothing from the user): from there the path is the real one, the letterbox mapping,
//! the control connection, the relay, gpud and the input device. A key goes as WM_KEYDOWN/WM_KEYUP (input on only).
//!
//!   poke [--instance N] move X Y | click X Y | down X Y | up X Y | key NAME
//!   poke [--instance N] bar close | minimize | zoom | drag DX DY | top DY | restore | where
//!
//! bar: the window's own title bar (chrome.rs). The window is asked what the part's point is (WM_NCHITTEST, the
//! question Windows asks under the pointer) and must name the part. A button then gets the press and release Windows
//! sends for that answer. drag and top stop at the answer (the caption; the top edge) and then move the window by
//! DX DY, or its top edge by DY, themselves: Windows' own move and size loops follow the real pointer, which is the
//! user's. restore brings a minimized window back without making it the active one; where only prints the window's place.
//!
//! down and up press and let go of the left button at the point (a drag: down, moves, up). X Y are a point of macOS's
//! display (its pixels), beyond it for a point outside the picture; the window's guest size comes from its BeringiaGuestSize property.
//! NAME: a, b, ..., z, return, space, escape, tab.
#[cfg(windows)]
fn main() {
    std::process::exit(poke::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("poke: a Windows program");
    std::process::exit(2);
}

#[cfg(windows)]
mod poke {
    use beringia_windows::chrome::{self, Hit};
    use beringia_windows::desktop::{GUEST_SIZE_PROP, INSTANCE_PROP};
    use beringia_windows::events::poke_message;
    use beringia_windows::input::letterbox;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetClientRect, GetPropW, GetWindowRect, IsIconic, IsZoomed, PostMessageW, SendMessageW,
        SetWindowPos, ShowWindowAsync, HTCAPTION, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP, SWP_NOACTIVATE,
        SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_KEYDOWN, WM_KEYUP, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
    };

    /// `poke bar ...`: see the head of this file.
    fn bar(hwnd: HWND, part: &str, by: (i32, i32)) -> bool {
        let (hit, want) = match part {
            "close" => (Hit::Close, HTCLOSE),
            "minimize" => (Hit::Minimize, HTMINBUTTON),
            "zoom" => (Hit::Zoom, HTMAXBUTTON),
            "drag" => (Hit::Bar, HTCAPTION),
            _ => (Hit::Top, HTTOP),
        };
        let (mut c, mut w) = (RECT::default(), RECT::default());
        // SAFETY: the window's rectangles, its DPI and state, and a point of it in screen coordinates
        let (dpi, zoomed, at) = unsafe {
            let _ = GetClientRect(hwnd, &mut c);
            let _ = GetWindowRect(hwnd, &mut w);
            let dpi = GetDpiForWindow(hwnd).max(96);
            let (x, y) = chrome::point_of(hit, c.right - c.left, dpi);
            let mut p = POINT { x, y };
            let _ = ClientToScreen(hwnd, &mut p);
            (dpi, IsZoomed(hwnd).as_bool(), p)
        };
        if zoomed && hit == Hit::Top {
            eprintln!("poke: bar top: a maximized window has no edge");
            return false;
        }
        let lp = ((at.y as isize & 0xffff) << 16) | (at.x as isize & 0xffff);
        // SAFETY: the question Windows asks the window under the pointer
        let got = unsafe { SendMessageW(hwnd, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(lp))) }.0 as u32;
        println!(
            "poke: bar {part}: screen ({}, {}) at {dpi} dpi is part {got} (wanted {want}); window {},{} {}x{}{}",
            at.x,
            at.y,
            w.left,
            w.top,
            w.right - w.left,
            w.bottom - w.top,
            if zoomed { " maximized" } else { "" }
        );
        if got != want {
            return false;
        }
        let (width, height) = (w.right - w.left, w.bottom - w.top);
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        match hit {
            Hit::Bar => {
                // SAFETY: the window's place
                unsafe { SetWindowPos(hwnd, None, w.left + by.0, w.top + by.1, width, height, flags) }.is_ok()
            }
            Hit::Top => {
                // SAFETY: the window's top edge
                unsafe { SetWindowPos(hwnd, None, w.left, w.top + by.1, width, height - by.1, flags) }.is_ok()
            }
            _ => post(hwnd, WM_NCLBUTTONDOWN, want as usize, lp) && post(hwnd, WM_NCLBUTTONUP, want as usize, lp),
        }
    }

    fn scan(name: &str) -> Option<u32> {
        let letters = "qwertyuiop\0\0\0\0asdfghjkl\0\0\0\0\0zxcvbnm";
        if name.len() == 1 {
            let i = letters.find(name)? as u32;
            return Some(match i {
                0..=9 => 0x10 + i,
                14..=22 => 0x1e + (i - 14),
                28..=34 => 0x2c + (i - 28),
                _ => return None,
            });
        }
        Some(match name {
            "return" => 0x1c,
            "space" => 0x39,
            "escape" => 0x01,
            "tab" => 0x0f,
            _ => return None,
        })
    }

    fn post(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> bool {
        // SAFETY: a message for another process's window
        unsafe { PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(lp)) }.is_ok()
    }

    pub fn main() -> i32 {
        // pixels as the window has them (it is Per-Monitor V2 aware); else Windows scales the client size read here
        // SAFETY: this process's DPI awareness
        let _ = unsafe {
            windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            )
        };
        let args: Vec<String> = std::env::args().skip(1).collect();
        let (inst, rest) = match args.first().map(String::as_str) {
            Some("--instance") if args.len() > 1 => (args[1].parse::<u32>().unwrap_or(0), &args[2..]),
            _ => (0, &args[..]),
        };
        // the desktop window of this instance: its BeringiaInstance property is the instance + 1
        let mut hwnd = None;
        let mut prev = None;
        // SAFETY: walking the windows of the desktop window's class and reading their property
        while let Ok(h) = unsafe { FindWindowExW(None, prev, windows::core::w!("BeringiaDesktop"), None) } {
            if unsafe { GetPropW(h, INSTANCE_PROP) }.0 as usize == inst as usize + 1 {
                hwnd = Some(h);
                break;
            }
            prev = Some(h);
        }
        let Some(hwnd) = hwnd else {
            eprintln!("poke: no desktop window of instance {inst}");
            return 1;
        };
        let mut r = RECT::default();
        // SAFETY: the window's client area and its property
        let (client, guest) = unsafe {
            let _ = GetClientRect(hwnd, &mut r);
            let g = GetPropW(hwnd, GUEST_SIZE_PROP).0 as usize;
            (
                // macOS's part of the client area: below the title bar, whose height the window says (events.rs)
                (
                    (r.right - r.left) as u32,
                    (r.bottom - r.top - GetPropW(hwnd, windows::core::w!("BeringiaBar")).0 as i32).max(1) as u32,
                ),
                ((g >> 16) as u32, (g & 0xffff) as u32),
            )
        };
        let ok = match rest.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            [cmd @ ("move" | "click" | "down" | "up"), x, y] => {
                let (Ok(x), Ok(y)) = (x.parse::<u32>(), y.parse::<u32>()) else {
                    eprintln!("poke: X Y are numbers");
                    return 2;
                };
                if guest.0 == 0 || guest.1 == 0 {
                    eprintln!("poke: the window has shown no frame yet");
                    return 1;
                }
                let (lx, ly, lw, lh) = letterbox(client, guest);
                // the client pixel whose centre maps to guest pixel (x, y)
                let cx = lx + ((x as u64 * lw as u64 + lw as u64 / 2) / guest.0 as u64) as i32;
                let cy = ly + ((y as u64 * lh as u64 + lh as u64 / 2) / guest.1 as u64) as i32;
                let lp = ((cy as isize & 0xffff) << 16) | (cx as isize & 0xffff);
                let m = poke_message();
                let mut ok = post(hwnd, m, 0, lp);
                match *cmd {
                    "click" => ok &= post(hwnd, m, 1, lp) && post(hwnd, m, 2, lp),
                    "down" => ok &= post(hwnd, m, 1, lp),
                    "up" => ok &= post(hwnd, m, 2, lp),
                    _ => {}
                }
                println!(
                    "poke: {cmd} {x} {y}: client ({cx}, {cy}) of {}x{}, guest {}x{}",
                    client.0, client.1, guest.0, guest.1
                );
                ok
            }
            ["key", name] => {
                let Some(sc) = scan(name) else {
                    eprintln!("poke: no key {name}");
                    return 2;
                };
                let lp = (sc as isize) << 16 | 1;
                post(hwnd, WM_KEYDOWN, 0, lp) && post(hwnd, WM_KEYUP, 0, lp | (3 << 30))
            }
            ["bar", part @ ("close" | "minimize" | "zoom")] => bar(hwnd, part, (0, 0)),
            // without making it the active window: the user's own window keeps the keyboard
            // SAFETY: another process's window is shown
            ["bar", "restore"] => unsafe { ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE) }.as_bool(),
            ["bar", "where"] => {
                let mut w = RECT::default();
                // SAFETY: the window's rectangle and state
                let (zoomed, iconic) = unsafe {
                    let _ = GetWindowRect(hwnd, &mut w);
                    (IsZoomed(hwnd).as_bool(), IsIconic(hwnd).as_bool())
                };
                println!(
                    "poke: window {},{} {}x{}, picture {}x{}{}{}",
                    w.left,
                    w.top,
                    w.right - w.left,
                    w.bottom - w.top,
                    client.0,
                    client.1,
                    if zoomed { " maximized" } else { "" },
                    if iconic { " minimized" } else { "" }
                );
                true
            }
            ["bar", "drag", dx, dy] => match (dx.parse(), dy.parse()) {
                (Ok(dx), Ok(dy)) => bar(hwnd, "drag", (dx, dy)),
                _ => {
                    eprintln!("poke: DX DY are numbers");
                    return 2;
                }
            },
            ["bar", "top", dy] => match dy.parse() {
                Ok(dy) => bar(hwnd, "top", (0, dy)),
                _ => {
                    eprintln!("poke: DY is a number");
                    return 2;
                }
            },
            _ => {
                eprintln!(
                    "usage: poke [--instance N] move X Y | click X Y | down X Y | up X Y | key NAME | bar close | bar \
                     minimize | bar zoom | bar drag DX DY | bar top DY | bar restore | bar where"
                );
                return 2;
            }
        };
        if ok {
            0
        } else {
            1
        }
    }
}
