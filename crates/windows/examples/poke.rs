// SPDX-License-Identifier: GPL-2.0-only
//! poke: synthetic input for the desktop window, for the boot's input check (tests/acceptance/display-acceptance.sh).
//! The pointer goes as the window's "BeringiaPoke" message, which the window takes even with --view-only (the
//! acceptance test's window takes nothing from the user): from there the path is the real one, the letterbox mapping,
//! the control connection, the relay, gpud and the input device. A key goes as WM_KEYDOWN/WM_KEYUP (input on only).
//!
//!   poke [--instance N] move X Y | click X Y | down X Y | up X Y | key NAME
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
    use beringia_windows::desktop::{GUEST_SIZE_PROP, INSTANCE_PROP};
    use beringia_windows::events::poke_message;
    use beringia_windows::input::letterbox;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetClientRect, GetPropW, PostMessageW, WM_KEYDOWN, WM_KEYUP,
    };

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
            _ => {
                eprintln!("usage: poke [--instance N] move X Y | click X Y | down X Y | up X Y | key NAME");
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
