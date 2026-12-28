// SPDX-License-Identifier: GPL-2.0-only
//! The window procedures and the keyboard hook only note what happened; the main loop acts on it after each round of
//! messages, with everything in reach. (A procedure runs inside CreateWindow, ShowWindow and DispatchMessage, while the
//! loop holds its state: it must not touch that state itself.)
use crate::chrome::{self, Hit};
use crate::input::ImeGuard;
use std::cell::{Cell, RefCell};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, DeleteObject, DrawTextW, EndPaint, FillRect, GetStockObject, InvalidateRect,
    ScreenToClient, SelectObject, SetBkMode, SetDIBitsToDevice, SetTextColor, BITMAPINFO, BITMAPINFOHEADER,
    BLACK_BRUSH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, HBRUSH, PAINTSTRUCT,
    TRANSPARENT,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    ImmAssociateContextEx, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_RESULTSTR, HIMC,
    IACE_DEFAULT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, VK_F11,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, GetParent, GetSystemMetrics, GetWindowTextW, IsZoomed, PostMessageW,
    PostQuitMessage, RegisterWindowMessageW, SetPropW, SetWindowPos, ShowWindow, HTCAPTION, HTCLIENT, HTCLOSE,
    HTMAXBUTTON, HTMINBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, HTTRANSPARENT, NCCALCSIZE_PARAMS, SM_CXPADDEDBORDER,
    SM_CYSIZEFRAME, SWP_NOACTIVATE, SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, WM_CHAR, WM_CLOSE, WM_COPYDATA,
    WM_DESTROY, WM_DROPFILES, WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCCALCSIZE,
    WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SETTEXT, WM_SIZE, WM_SYSCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

#[derive(Debug, Clone)]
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
    /// User started (`active = true`) or finished (`active = false`) an interactive move/resize drag.
    SizeMove {
        hwnd: HWND,
        active: bool,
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
    /// Live display-mode switch sent by the Control Panel (0 = desktop, 1 = borderless, 2 = windows).
    SetMode(u32),
    /// Live re-dock policy switch sent by the Control Panel (0 = full bounds, 1 = explicit Alt+drop).
    SetRedock(u32),
    /// Live configuration update pushed by the Control Panel via `WM_COPYDATA`.
    SetConfig {
        key: String,
        value: String,
    },
    /// Non-ASCII Unicode text committed via Windows IME (CJK / Emoji / symbols, v0.4.0).
    Char {
        hwnd: HWND,
        text: String,
    },
    /// Windows files dropped onto a Beringia window via `WM_DROPFILES` (already mapped to `/Volumes/...`, v0.4.0).
    DropFiles {
        hwnd: HWND,
        x: i32,
        y: i32,
        paths: Vec<String>,
    },
}

/// The message poke posts (RegisterWindowMessage "BeringiaPoke"): wParam the kind, lParam the client point.
pub fn poke_message() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a registered message's number
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("BeringiaPoke")) })
}

/// The message the Control Panel posts (RegisterWindowMessage "BeringiaMode"): wParam 0=desktop, 1=borderless, 2=windows.
pub fn mode_message() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a registered message's number
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("BeringiaMode")) })
}

/// The message the Control Panel posts (RegisterWindowMessage "BeringiaRedock"): wParam 0=full, 1=explicit.
pub fn redock_message() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a registered message's number
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("BeringiaRedock")) })
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
    /// The desktop window has a swap chain (its first frame came): it no longer paints with GDI.
    pub static DESKTOP_DRAWN: Cell<bool> = const { Cell::new(false) };
    /// The line the desktop window shows until macOS's first frame.
    pub static WAITING: RefCell<Vec<u16>> = RefCell::new("等待 macOS…".encode_utf16().collect());
    /// The desktop window and its title bar (a child window over the top of its client area), once they exist.
    static DESKTOP: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static BAR: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Whether the desktop window is the active one: its bar's buttons are grey when it is not.
    static ACTIVE: Cell<bool> = const { Cell::new(true) };
    /// Whether the pointer is hovering over the three traffic-light buttons (shows ×, −, zoom symbols).
    static LIGHTS_HOVERED: Cell<bool> = const { Cell::new(false) };
    /// Whether TrackMouseEvent(TME_NONCLIENT | TME_LEAVE) is armed on the desktop window.
    static TRACKING_NC: Cell<bool> = const { Cell::new(false) };
    /// Pending UTF-16 high surrogate from `WM_CHAR` (for Emoji / astral-plane IME commits).
    static HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
    /// Whether host Windows IME owns composition (`input.ime_mode == "windows"`).
    /// Defaults to `false` (`"macos"` mode: Windows IME is detached from all Beringia windows so macOS owns IME).
    static IME_PASSTHROUGH: Cell<bool> = const { Cell::new(false) };
    /// Tracks active Windows IME composition and suppressed physical scan codes.
    static IME_GUARD: RefCell<ImeGuard> = RefCell::new(ImeGuard::default());
}

/// Apply the current `input.ime_passthrough` policy to a Beringia window: when disabled, detach Windows IME from
/// `hwnd` so the host IME never intercepts keys or pops up a candidate window over macOS's own IME.
pub fn apply_ime_policy(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    let flags = if IME_PASSTHROUGH.get() { IACE_DEFAULT } else { 0 };
    // SAFETY: valid window handle on this thread; HIMC(null) with flags=0 detaches IME, IACE_DEFAULT restores it.
    unsafe {
        let _ = ImmAssociateContextEx(hwnd, HIMC::default(), flags);
    }
}

/// Update `input.ime_passthrough` and apply it immediately to all active Beringia windows.
pub fn set_ime_passthrough(enabled: bool, hwnds: &[HWND]) {
    IME_PASSTHROUGH.set(enabled);
    IME_GUARD.with(|g| g.borrow_mut().reset());
    HIGH_SURROGATE.set(0);
    for &hwnd in hwnds {
        apply_ime_policy(hwnd);
    }
}

/// Read the committed Unicode result string (`GCS_RESULTSTR`) from the window's Windows IME context.
fn read_ime_result(hwnd: HWND) -> Option<String> {
    // SAFETY: Win32 IMM32 query on valid hwnd, always paired with ImmReleaseContext.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return None;
        }
        let bytes = ImmGetCompositionStringW(himc, GCS_RESULTSTR, None, 0);
        let text = if bytes > 0 {
            let units = (bytes as usize) / 2;
            let mut buf = vec![0u16; units];
            let got = ImmGetCompositionStringW(himc, GCS_RESULTSTR, Some(buf.as_mut_ptr() as *mut _), bytes as u32);
            if got > 0 {
                let got_units = ((got as usize) / 2).min(buf.len());
                let s = String::from_utf16_lossy(&buf[..got_units]);
                (!s.is_empty()).then_some(s)
            } else {
                None
            }
        } else {
            None
        };
        let _ = ImmReleaseContext(hwnd, himc);
        text
    }
}

/// The window property that holds the title bar's height in pixels, for examples/poke.rs.
pub const BAR_PROP: windows::core::PCWSTR = w!("BeringiaBar");

/// The desktop window and its bar are made (desktop.rs).
pub fn set_desktop(desktop: HWND, bar: HWND) {
    DESKTOP.set(desktop);
    BAR.set(bar);
    place_bar(desktop);
}

/// The height of the title bar in `hwnd`'s client area: the desktop window's bar, 0 for every other window. macOS's
/// picture and the pointer's points start below it.
pub fn bar_of(hwnd: HWND) -> i32 {
    if hwnd.0.is_null() || hwnd != DESKTOP.get() {
        return 0;
    }
    // SAFETY: the window's DPI
    chrome::bar_height(unsafe { GetDpiForWindow(hwnd) }.max(96))
}

/// The bar across the top of the desktop window's client area, at the window's DPI.
fn place_bar(hwnd: HWND) {
    let bar = BAR.get();
    if bar.0.is_null() {
        return;
    }
    let h = bar_of(hwnd);
    // SAFETY: the child window's place, and the window's property (an integer in a handle)
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let _ = SetWindowPos(bar, None, 0, 0, r.right - r.left, h, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(bar), None, false);
        let _ = SetPropW(
            hwnd,
            BAR_PROP,
            Some(windows::Win32::Foundation::HANDLE(h as usize as *mut _)),
        );
    }
}

fn repaint_bar() {
    let bar = BAR.get();
    if !bar.0.is_null() {
        // SAFETY: the child window painted again
        let _ = unsafe { InvalidateRect(Some(bar), None, false) };
    }
}

fn set_lights_hover(hwnd: HWND, on: bool) {
    if on && !TRACKING_NC.get() {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | TME_NONCLIENT,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: valid TRACKMOUSEEVENT for this window
        if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
            TRACKING_NC.set(true);
        }
    }
    if LIGHTS_HOVERED.get() != on {
        LIGHTS_HOVERED.set(on);
        repaint_bar();
    }
}

/// The title bar: its picture (chrome.rs) and the window's title over it. The pointer goes through it to the desktop
/// window, which says what each part of the bar is (WM_NCHITTEST there).
pub extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // SAFETY: GDI painting of this window from a buffer that outlives the call
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                let dpi = GetDpiForWindow(hwnd).max(96);
                let (w, h) = (r.right - r.left, chrome::bar_height(dpi));
                let active = ACTIVE.get();
                let hovered = LIGHTS_HOVERED.get();
                let zoomed = GetParent(hwnd).is_ok_and(|p| IsZoomed(p).as_bool());
                let pic = chrome::picture_state(w, dpi, active, hovered, zoomed);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w.max(1),
                        biHeight: -h, // the top row first
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                SetDIBitsToDevice(
                    dc,
                    0,
                    0,
                    w.max(1) as u32,
                    h as u32,
                    0,
                    0,
                    0,
                    h as u32,
                    pic.as_ptr() as *const _,
                    &bmi,
                    DIB_RGB_COLORS,
                );
                let mut title = [0u16; 256];
                let n = GetWindowTextW(GetParent(hwnd).unwrap_or_default(), &mut title) as usize;
                let font = CreateFontW(
                    -(13 * dpi as i32 / 96),
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    0,
                    w!("Segoe UI"),
                );
                let old = SelectObject(dc, font.into());
                let c = if active { chrome::TITLE } else { chrome::TITLE_INACTIVE };
                SetTextColor(dc, COLORREF((c & 0xff) << 16 | (c & 0xff00) | (c >> 16)));
                SetBkMode(dc, TRANSPARENT);
                // clear of the three buttons at the left, and as far from the right: the title stays in the middle
                let side = h * 3;
                let mut tr = RECT {
                    left: side,
                    top: 0,
                    right: (w - side).max(side),
                    bottom: h - 1,
                };
                DrawTextW(
                    dc,
                    &mut title[..n],
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(dc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        // SAFETY: the default handling of everything else
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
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
        WM_IME_STARTCOMPOSITION => {
            if IME_PASSTHROUGH.get() {
                IME_GUARD.with(|g| g.borrow_mut().start_composition());
            }
            return None; // let DefWindowProcW show the Windows IME composition UI
        }
        WM_IME_COMPOSITION => {
            if IME_PASSTHROUGH.get() && (lp.0 & (GCS_RESULTSTR.0 as isize)) != 0 {
                if let Some(text) = read_ime_result(hwnd) {
                    push(Ev::Char { hwnd, text });
                }
                // Strip GCS_RESULTSTR so DefWindowProcW does not also emit duplicate WM_CHAR messages, while still
                // letting DefWindowProcW update any live GCS_COMPSTR composition window.
                let rest = LPARAM(lp.0 & !(GCS_RESULTSTR.0 as isize));
                if rest.0 != 0 {
                    // SAFETY: forward remaining composition flags to default IME handler
                    return Some(unsafe { DefWindowProcW(hwnd, msg, wp, rest) });
                }
                return Some(LRESULT(0));
            }
            return None;
        }
        WM_IME_ENDCOMPOSITION => {
            IME_GUARD.with(|g| g.borrow_mut().end_composition());
            return None;
        }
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
            let vk = wp.0 as u32;
            let suppressed = IME_GUARD.with(|g| {
                let mut g = g.borrow_mut();
                if down {
                    g.suppress_key_down(vk, scan, ext, IME_PASSTHROUGH.get())
                } else {
                    g.suppress_key_up(vk, scan, ext)
                }
            });
            if suppressed {
                return Some(LRESULT(0));
            }
            push(Ev::Key {
                hwnd,
                scan,
                ext,
                down,
                repeat,
            });
        }
        WM_CHAR => {
            let passthrough = IME_PASSTHROUGH.get();
            if passthrough {
                let unit = (wp.0 & 0xffff) as u16;
                if (0xD800..=0xDBFF).contains(&unit) {
                    HIGH_SURROGATE.with(|h| h.set(unit));
                } else if (0xDC00..=0xDFFF).contains(&unit) {
                    let hi = HIGH_SURROGATE.with(|h| h.replace(0));
                    if hi != 0 {
                        let s = String::from_utf16_lossy(&[hi, unit]);
                        push(Ev::Char { hwnd, text: s });
                    }
                } else {
                    HIGH_SURROGATE.with(|h| h.set(0));
                    let accept = IME_GUARD.with(|g| g.borrow().accepts_char(unit, passthrough));
                    if accept {
                        if let Some(ch) = char::from_u32(unit as u32) {
                            push(Ev::Char {
                                hwnd,
                                text: ch.to_string(),
                            });
                        }
                    }
                }
            }
        }
        WM_SYSCHAR => {} // the keys went as keys; no beep, no menu
        WM_DROPFILES => {
            let ((dx, dy), paths) = crate::drop::extract(wp.0);
            if !paths.is_empty() {
                push(Ev::DropFiles {
                    hwnd,
                    x: dx,
                    y: dy,
                    paths,
                });
            }
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            if msg == WM_SETFOCUS {
                // Re-enforce mutually exclusive Windows IME detachment/attachment whenever any Beringia window
                // gains focus so switching from a Chinese Windows app never leaks an active Windows IME into macOS.
                apply_ime_policy(hwnd);
            } else {
                IME_GUARD.with(|g| g.borrow_mut().reset());
                HIGH_SURROGATE.set(0);
            }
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
        WM_ERASEBKGND => LRESULT(1),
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
    if msg == mode_message() {
        push(Ev::SetMode(wp.0 as u32));
        return LRESULT(0);
    }
    if msg == redock_message() {
        push(Ev::SetRedock(wp.0 as u32));
        return LRESULT(0);
    }
    if msg == WM_COPYDATA {
        // SAFETY: lParam points to a caller-owned COPYDATASTRUCT for the duration of SendMessage
        let cds = unsafe { (lp.0 as *const COPYDATASTRUCT).as_ref() };
        if let Some(cds) = cds {
            if cds.dwData == crate::live_config::LIVE_CONFIG_MAGIC
                && !cds.lpData.is_null()
                && (cds.cbData as usize) <= crate::live_config::MAX_PAYLOAD_BYTES
            {
                let slice = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
                if let Some((key, value)) = crate::live_config::decode(slice) {
                    push(Ev::SetConfig { key, value });
                    return LRESULT(1);
                }
            }
        }
        return LRESULT(0);
    }
    match msg {
        // no caption of Windows': the client area goes up to the window's top edge, and the bar is drawn there. The
        // left, right and bottom frames stay Windows' (a maximized window keeps its top frame off the screen too).
        WM_NCCALCSIZE if wp.0 != 0 => {
            // SAFETY: lParam is the message's NCCALCSIZE_PARAMS
            unsafe {
                let p = lp.0 as *mut NCCALCSIZE_PARAMS;
                let top = (*p).rgrc[0].top;
                DefWindowProcW(hwnd, msg, wp, lp);
                (*p).rgrc[0].top = top
                    + if IsZoomed(hwnd).as_bool() {
                        GetSystemMetrics(SM_CYSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER)
                    } else {
                        0
                    };
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            // SAFETY: the default answer first (the frames), then the bar's parts for a point of the client area
            unsafe {
                let d = DefWindowProcW(hwnd, msg, wp, lp);
                if d.0 != HTCLIENT as isize {
                    return d;
                }
                let (x, y) = xy(lp);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                let dpi = GetDpiForWindow(hwnd).max(96);
                LRESULT(
                    match chrome::hit(p.x, p.y, r.right - r.left, dpi, IsZoomed(hwnd).as_bool()) {
                        Hit::Picture => HTCLIENT,
                        Hit::Bar => HTCAPTION,
                        Hit::Close => HTCLOSE,
                        Hit::Minimize => HTMINBUTTON,
                        Hit::Zoom => HTMAXBUTTON,
                        Hit::Top => HTTOP,
                        Hit::TopLeft => HTTOPLEFT,
                        Hit::TopRight => HTTOPRIGHT,
                    } as isize,
                )
            }
        }
        // the three buttons are this program's: Windows would draw its own over them on a press
        WM_NCMOUSEMOVE => {
            // SAFETY: convert screen coordinates in lParam to client coordinates and update hover glyphs
            unsafe {
                let (x, y) = xy(lp);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                let dpi = GetDpiForWindow(hwnd).max(96);
                set_lights_hover(hwnd, chrome::lights_hovered(p.x, p.y, dpi));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_NCMOUSELEAVE => {
            TRACKING_NC.set(false);
            set_lights_hover(hwnd, false);
            LRESULT(0)
        }
        WM_NCLBUTTONDOWN if [HTCLOSE, HTMINBUTTON, HTMAXBUTTON].contains(&(wp.0 as u32)) => LRESULT(0),
        WM_NCLBUTTONUP if [HTCLOSE, HTMINBUTTON, HTMAXBUTTON].contains(&(wp.0 as u32)) => {
            // SAFETY: this window closed, minimized, or maximized and back
            unsafe {
                match wp.0 as u32 {
                    HTCLOSE => {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    HTMINBUTTON => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    _ => {
                        let _ = ShowWindow(
                            hwnd,
                            if IsZoomed(hwnd).as_bool() {
                                SW_RESTORE
                            } else {
                                SW_MAXIMIZE
                            },
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_NCACTIVATE => {
            ACTIVE.set(wp.0 != 0);
            repaint_bar();
            // SAFETY: the default handling
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_SETTEXT => {
            // SAFETY: the default handling: the title kept
            let r = unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            repaint_bar();
            r
        }
        WM_SIZE => {
            place_bar(hwnd);
            push(Ev::Size { hwnd });
            LRESULT(0)
        }
        // the pointer's points count from the picture's top, below the bar
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP
        | WM_MBUTTONUP => {
            if msg == WM_MOUSEMOVE {
                set_lights_hover(hwnd, false);
            }
            let (x, y) = xy(lp);
            let y = y - bar_of(hwnd);
            let lp = LPARAM(((y as u16 as isize) << 16) | (x as u16 as isize));
            input(hwnd, msg, wp, lp).unwrap_or(LRESULT(0))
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
        WM_ENTERSIZEMOVE => {
            push(Ev::SizeMove { hwnd, active: true });
            // SAFETY: default modal size/move handling
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_EXITSIZEMOVE => {
            push(Ev::SizeMove { hwnd, active: false });
            // SAFETY: default modal size/move handling
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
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
pub const BAR_CLASS: windows::core::PCWSTR = w!("BeringiaBar");
