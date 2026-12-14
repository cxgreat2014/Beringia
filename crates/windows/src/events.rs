// SPDX-License-Identifier: GPL-2.0-only
//! The window procedures and the keyboard hook only note what happened; the main loop acts on it after each round of
//! messages, with everything in reach. (A procedure runs inside CreateWindow, ShowWindow and DispatchMessage, while the
//! loop holds its state: it must not touch that state itself.)
use std::cell::{Cell, RefCell};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, DrawTextW, EndPaint, FillRect, GetStockObject, SetBkMode, SetTextColor, BLACK_BRUSH, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, HBRUSH, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture, VK_F11, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, PostQuitMessage, RegisterWindowMessageW, HTCAPTION, HTCLIENT,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

#[derive(Debug, Clone, Copy)]
pub enum Ev {
    Pointer {
        hwnd: HWND,
        x: i32,
        y: i32,
    },
    Button {
        hwnd: HWND,
        x: i32,
        y: i32,
        bit: u32,
        down: bool,
    },
    Wheel {
        hwnd: HWND,
        dx: i32,
        dy: i32,
    },
    /// A key by its scan code (set 1) and whether it is an E0 key; `repeat` for Windows' auto-repeat.
    Key {
        hwnd: HWND,
        scan: u32,
        ext: bool,
        down: bool,
        repeat: bool,
    },
    AltF11,
    Close {
        hwnd: HWND,
    },
    Size {
        hwnd: HWND,
    },
    Focus {
        hwnd: HWND,
        on: bool,
    },
    /// poke's synthetic pointer (examples/poke.rs): 0 a move, 1 the left button down, 2 up; taken even when the
    /// window takes no input from the user (--view-only), so that a test can check the input's way to macOS.
    Poke {
        hwnd: HWND,
        kind: u32,
        x: i32,
        y: i32,
    },
}

/// The message poke posts (RegisterWindowMessage "BeringiaPoke"): wParam the kind, lParam the client point.
pub fn poke_message() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a registered message's number
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("BeringiaPoke")) })
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
    /// The desktop window has a swap chain (its first frame came): it no longer paints with GDI.
    pub static DESKTOP_DRAWN: Cell<bool> = const { Cell::new(false) };
    /// The line the desktop window shows until macOS's first frame.
    pub static WAITING: RefCell<Vec<u16>> = RefCell::new("等待 macOS…".encode_utf16().collect());
}

pub fn push(e: Ev) {
    EVENTS.with(|v| v.borrow_mut().push(e));
}

pub fn take() -> Vec<Ev> {
    EVENTS.with(|v| std::mem::take(&mut *v.borrow_mut()))
}

fn xy(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32)
}

/// What both kinds of window do with the mouse and the keyboard; Some(result) when the message was taken.
fn input(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let (x, y) = xy(lp);
    match msg {
        WM_MOUSEMOVE => push(Ev::Pointer { hwnd, x, y }),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let bit = match msg {
                WM_LBUTTONDOWN | WM_LBUTTONUP => 1,
                WM_RBUTTONDOWN | WM_RBUTTONUP => 2,
                _ => 4,
            };
            let down = matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
            // SAFETY: the mouse captured while a button is down, so its release comes here
            unsafe {
                if down {
                    SetCapture(hwnd);
                } else if wp.0 & 0x13 == 0 {
                    let _ = ReleaseCapture(); // MK_LBUTTON | MK_RBUTTON | MK_MBUTTON: none left
                }
            }
            push(Ev::Button { hwnd, x, y, bit, down });
        }
        WM_MOUSEWHEEL => push(Ev::Wheel {
            hwnd,
            dx: 0,
            dy: ((wp.0 >> 16) & 0xffff) as i16 as i32,
        }),
        WM_MOUSEHWHEEL => push(Ev::Wheel {
            hwnd,
            dx: ((wp.0 >> 16) & 0xffff) as i16 as i32,
            dy: 0,
        }),
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            let repeat = lp.0 & (1 << 30) != 0 && down;
            // Alt+F11 shows and hides the window surfaces (the thread's hotkey takes it when it can; this is for a
            // posted one); it never reaches macOS, and its release is not sent either (never told the key was down)
            if msg == WM_SYSKEYDOWN && wp.0 == VK_F11.0 as usize {
                if !repeat {
                    push(Ev::AltF11);
                }
                return Some(LRESULT(0));
            }
            let scan = ((lp.0 >> 16) & 0xff) as u32;
            let ext = lp.0 & (1 << 24) != 0;
            push(Ev::Key {
                hwnd,
                scan,
                ext,
                down,
                repeat,
            });
        }
        WM_CHAR | WM_SYSCHAR => {} // the keys went as keys; no beep, no menu
        WM_SETFOCUS | WM_KILLFOCUS => {
            push(Ev::Focus {
                hwnd,
                on: msg == WM_SETFOCUS,
            });
            return None; // and the default handling
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

/// A captured window's window: borderless, its whole client area is macOS's; Alt+drag moves it.
pub extern "system" fn surface_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // SAFETY: the Alt key's state now (a first click of an unfocused window has no stale message state)
        WM_NCHITTEST => LRESULT(if unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000 != 0 {
            HTCAPTION as isize
        } else {
            HTCLIENT as isize
        }),
        WM_CLOSE => {
            push(Ev::Close { hwnd }); // hidden, no longer shown or ACKed: macOS keeps the window
            LRESULT(0)
        }
        // SAFETY: the default handling of everything else
        _ => input(hwnd, msg, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
    }
}

/// The desktop window: an ordinary window; closing it ends the program.
pub extern "system" fn desktop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == poke_message() {
        let (x, y) = xy(lp);
        push(Ev::Poke {
            hwnd,
            kind: wp.0 as u32,
            x,
            y,
        });
        return LRESULT(0);
    }
    match msg {
        WM_SIZE => {
            push(Ev::Size { hwnd });
            LRESULT(0)
        }
        WM_ERASEBKGND if DESKTOP_DRAWN.get() => LRESULT(1),
        WM_PAINT if !DESKTOP_DRAWN.get() => {
            // SAFETY: GDI painting of this window: black, and the waiting line in the middle
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                FillRect(dc, &r, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                SetTextColor(dc, COLORREF(0x00c0c0c0));
                SetBkMode(dc, TRANSPARENT);
                WAITING.with(|t| {
                    let mut t = t.borrow().clone();
                    DrawTextW(dc, &mut t, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: this window
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: the loop's end
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // Alt+F4 still closes the window (Windows' own way to close one); every other key is macOS's
        WM_SYSKEYDOWN if wp.0 == 0x73 => {
            // SAFETY: the default handling: SC_CLOSE
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        // SAFETY: the default handling of everything else
        _ => input(hwnd, msg, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
    }
}

/// The window class names.
pub const SURFACE_CLASS: windows::core::PCWSTR = w!("BeringiaSurface");
pub const DESKTOP_CLASS: windows::core::PCWSTR = w!("BeringiaDesktop");
