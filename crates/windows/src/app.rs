// SPDX-License-Identifier: GPL-2.0-only
//! beringia-windows.exe's loop (crates/windows/README.md): the section beringia-relay writes, opened when it is there
//! and again after the relay restarts; each round, every live surface's newest frame shown (surface 0 in the desktop
//! window, the others in their own windows) and ACKed once shown; the windows' input sent up the control connection;
//! the sound on threads of its own. Closing the desktop window ends it (0).
use crate::borderless::{pieces, pieces1, Geometry, Over, Pointer, RedockPolicy};
use crate::control::{Control, Target as ControlTarget};
use crate::desktop::Desktop;
use crate::dropzone::DropZone;
use crate::dump::Dump;
use crate::events::{self, Ev, DESKTOP_CLASS, SURFACE_CLASS};
use crate::fps::end_line;
use crate::input::{self, Held};
use crate::keyhook::KeyHook;
use crate::link::{wsl_command, Link};
use crate::pairing::{Choice, Pairing};
use crate::pieces::{DragGlide, Pieces};
use crate::render::Gpu;
use crate::section::{object_name, Section};
use crate::surfaces::Surfaces;
use crate::{hvsock, sound, vail};
use beringia_abi::beringia_input_event;
use beringia_displays::layout::{notional_desktop, Inputs, Mode as Arranged, Rect};
use beringia_displays::proto::{Msg, Win};
use beringia_wire::VAIL2_DISPLAY2;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::POINT;
use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_F11, VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClientRect, LoadCursorW, LoadIconW, MsgWaitForMultipleObjectsEx, PeekMessageW, RegisterClassW,
    TranslateMessage, IDC_ARROW, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, WM_HOTKEY, WM_QUIT, WNDCLASSW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetLayeredWindowAttributes, GetSystemMetrics, GetWindow, GetWindowLongPtrW,
    GetWindowRect, IsIconic, IsWindowVisible, ShowWindow, GWL_EXSTYLE, GW_HWNDPREV, LAYERED_WINDOW_ATTRIBUTES_FLAGS,
    LWA_ALPHA, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_RESTORE,
    SW_SHOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

const USAGE: &str = "usage: beringia-windows.exe --instance N --vm GUID [--view-only] [--fps] [--seconds N] \
[--title TEXT] [--no-sound] [--mode desktop|borderless|windows] [--menubar shown|hidden] [--redock full|explicit] \
[--refresh 60|120|144] [--agent-cli PATH] [--agent-user NAME] [--agent-instance N] [--distro NAME] [--win-key command|windows] [--scroll natural|reverse] [--scroll-speed slow|medium|fast] [--sound-output NAME] [--sound-input NAME] [--no-mic-on-demand]
  tests: [--control-tcp HOST:PORT] [--section NAME] [--window-cap N] [--agent-tcp HOST:PORT]";

struct Options {
    instance: u32,
    vm: Option<String>,
    view_only: bool,
    fps: bool,
    seconds: u64,
    title: Option<String>,
    no_sound: bool,
    control_tcp: Option<String>,
    section: Option<String>,
    window_cap: usize,
    input: input::Prefs,
    sound_output: Option<String>,
    sound_input: Option<String>,
    mic_on_demand: bool,
    mode: Mode,
    menubar: bool,
    redock: RedockPolicy,
    refresh: u32,
    clipboard: bool,
    clipboard_files: bool,
    ime_passthrough: bool,
    agent_cli: String,
    agent_user: String,
    agent_instance: u32,
    distro: String,
    agent_tcp: Option<String>,
}

/// The display mode (docs/superpowers/plans/2026-12-13-borderless-windows.md): macOS's desktop in the window (the
/// default), the desktop with every window dragged out of it on its own (display 2), or no desktop at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Desktop,
    Borderless,
    Windows,
}

fn options(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        instance: 0,
        vm: None,
        view_only: false,
        fps: false,
        seconds: 0,
        title: None,
        no_sound: false,
        control_tcp: None,
        section: None,
        window_cap: 16,
        input: input::Prefs::default(),
        sound_output: None,
        sound_input: None,
        mic_on_demand: true,
        mode: Mode::Desktop,
        menubar: true,
        redock: RedockPolicy::FullBounds,
        refresh: 60,
        clipboard: true,
        clipboard_files: true,
        ime_passthrough: false,
        agent_cli: "beringia".into(),
        agent_user: String::new(),
        agent_instance: 0,
        distro: String::new(),
        agent_tcp: None,
    };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or(format!("{a} needs a value"));
        let num = |v: String| v.parse::<u64>().map_err(|_| format!("{v}: not a number"));
        match a.as_str() {
            "--window" => {}
            "--instance" => o.instance = num(val()?)? as u32,
            "--vm" => o.vm = Some(val()?),
            "--view-only" => o.view_only = true,
            "--fps" => o.fps = true,
            "--seconds" => o.seconds = num(val()?)?,
            "--title" => o.title = Some(val()?),
            "--no-sound" => o.no_sound = true,
            "--no-clipboard" => o.clipboard = false,
            "--no-clipboard-files" => o.clipboard_files = false,
            "--no-ime" => o.ime_passthrough = false,
            "--ime-mode" => {
                o.ime_passthrough = match val()?.as_str() {
                    "windows" => true,
                    "macos" => false,
                    v => return Err(format!("--ime-mode {v}: macos or windows")),
                };
            }
            "--control-tcp" => o.control_tcp = Some(val()?),
            "--section" => o.section = Some(val()?),
            "--window-cap" => o.window_cap = num(val()?)? as usize,
            "--sound-output" => o.sound_output = Some(val()?).filter(|v| !v.is_empty()),
            "--sound-input" => o.sound_input = Some(val()?).filter(|v| !v.is_empty()),
            "--no-mic-on-demand" => o.mic_on_demand = false,
            "--mode" => {
                o.mode = match val()?.as_str() {
                    "desktop" => Mode::Desktop,
                    "borderless" => Mode::Borderless,
                    "windows" => Mode::Windows,
                    v => return Err(format!("--mode {v}: desktop, borderless or windows")),
                }
            }
            "--menubar" => {
                o.menubar = match val()?.as_str() {
                    "shown" => true,
                    "hidden" => false,
                    v => return Err(format!("--menubar {v}: shown or hidden")),
                }
            }
            "--redock" => {
                o.redock = match val()?.as_str() {
                    "full" => RedockPolicy::FullBounds,
                    "explicit" => RedockPolicy::Explicit,
                    v => return Err(format!("--redock {v}: full or explicit")),
                }
            }
            "--refresh" => {
                o.refresh = match val()?.as_str() {
                    "60" => 60,
                    "120" => 120,
                    "144" => 144,
                    v => return Err(format!("--refresh {v}: 60, 120 or 144")),
                }
            }
            "--agent-cli" => o.agent_cli = val()?,
            "--agent-user" => o.agent_user = val()?,
            "--agent-instance" => o.agent_instance = num(val()?)? as u32,
            "--distro" => o.distro = val()?,
            "--agent-tcp" => o.agent_tcp = Some(val()?),
            "--win-key" => {
                o.input.win_key_command = match val()?.as_str() {
                    "command" => true,
                    "windows" => false,
                    v => return Err(format!("--win-key {v}: command or windows")),
                }
            }
            "--scroll" => {
                o.input.reverse_wheel = match val()?.as_str() {
                    "natural" => false,
                    "reverse" => true,
                    v => return Err(format!("--scroll {v}: natural or reverse")),
                }
            }
            "--scroll-speed" => {
                o.input.wheel_scale = match val()?.as_str() {
                    "slow" => 0.5,
                    "medium" => 1.0,
                    "fast" => 2.0,
                    v => return Err(format!("--scroll-speed {v}: slow, medium or fast")),
                }
            }
            _ => return Err(format!("{a}: unknown")),
        }
    }
    if o.instance > 999 || !(1..=16).contains(&o.window_cap) {
        return Err("--instance 0..999, --window-cap 1..16".into());
    }
    if o.vm.as_deref().is_some_and(|v| hvsock::parse_guid(v).is_none()) {
        return Err("--vm: not a GUID (wslinfo --vm-id)".into());
    }
    if o.control_tcp.is_none() && o.vm.is_none() {
        return Err("--vm is needed (or --control-tcp for a test)".into());
    }
    Ok(o)
}

fn register(
    instance: HINSTANCE,
) -> (
    windows::Win32::UI::WindowsAndMessaging::HICON,
    Option<crate::pieces::OwnedIcon>,
) {
    // SAFETY: the two window classes and their procedures
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        // icon 1: the programs' icon, which build.rs embeds via rc.exe/windres; fall back to runtime PNG->HICON
        // so MSVC or test builds never show a blank white generic taskbar icon.
        let mut owned = None;
        let icon = match LoadIconW(Some(instance), PCWSTR(1 as _)) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                if let Some(o) = crate::pieces::hicon_from_png(beringia_icon::WINDOW_PNG) {
                    let h = o.0;
                    owned = Some(o);
                    h
                } else {
                    Default::default()
                }
            }
        };
        for (name, proc_) in [
            (SURFACE_CLASS, events::surface_proc as _),
            (DESKTOP_CLASS, events::desktop_proc as _),
            (events::BAR_CLASS, events::bar_proc as _),
        ] {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                lpszClassName: name,
                hCursor: cursor,
                hIcon: icon,
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
        (icon, owned)
    }
}

/// The size of macOS's part of a window: its client area, less the desktop window's title bar.
fn client(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    // SAFETY: the window's client area
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    (
        (r.right - r.left).max(1) as u32,
        (r.bottom - r.top - events::bar_of(hwnd)).max(1) as u32,
    )
}

/// Input from the windows, as records for macOS.
struct Input {
    held: Held,
    hook: KeyHook,
    off: bool, // --view-only
    prefs: input::Prefs,
}

impl Input {
    /// One event's records, with the surface they were aimed at.
    fn event(&mut self, e: &Ev, desktop: &Desktop, surfaces: &mut Surfaces) -> Vec<(u32, beringia_input_event)> {
        let display = desktop.guest.unwrap_or((1920, 1080));
        // where a client point of `hwnd` is on the HID axes, and which surface it is
        let place = |hwnd: HWND, x: i32, y: i32| -> Option<(u32, (u32, u32))> {
            if hwnd == desktop.hwnd {
                let g = desktop.guest?;
                Some((0, input::map_pointer((x, y), client(hwnd), g)))
            } else {
                let w = surfaces.by_hwnd(hwnd).filter(|w| !w.closed)?;
                Some((w.id, input::map_surface_point((x, y), w.origin, display)))
            }
        };
        let surface_of = |hwnd: HWND| -> Option<u32> {
            if hwnd == desktop.hwnd {
                Some(0)
            } else {
                surfaces.by_hwnd(hwnd).filter(|w| !w.closed).map(|w| w.id)
            }
        };
        let mut out = Vec::new();
        match *e {
            Ev::Pointer { hwnd, x, y } => {
                if let Some((s, xy)) = place(hwnd, x, y) {
                    out.push((s, input::pointer(Some(xy), Some(self.held.buttons()))));
                }
            }
            Ev::Button { hwnd, x, y, bit, down } => {
                let b = self.held.button(bit, down);
                if let Some((s, xy)) = place(hwnd, x, y) {
                    out.push((s, input::pointer(Some(xy), Some(b))));
                }
            }
            Ev::Poke { hwnd, kind, x, y } => {
                let b = match kind {
                    1 => self.held.button(1, true),
                    2 => self.held.button(1, false),
                    _ => self.held.buttons(),
                };
                if let Some((s, xy)) = place(hwnd, x, y) {
                    return vec![(s, input::pointer(Some(xy), Some(b)))]; // even with --view-only
                }
            }
            Ev::Wheel { hwnd, dx, dy } => {
                if let Some(s) = surface_of(hwnd) {
                    let (dx, dy) = self.prefs.wheel(dx, dy);
                    out.push((s, input::scroll(dx, dy)));
                }
            }
            Ev::Key {
                hwnd, scan, ext, down, ..
            } => {
                let usage = input::hid_usage(scan, ext);
                if !self.prefs.passes(usage) {
                    return out;
                }
                if let (Some(s), Some(r)) = (surface_of(hwnd), self.held.key(usage, down)) {
                    out.push((s, r));
                }
            }
            Ev::Focus { hwnd, on } => {
                if hwnd == desktop.hwnd && self.prefs.win_key_command {
                    self.hook.focus(on.then_some(hwnd));
                }
                if !on {
                    let s = surface_of(hwnd).unwrap_or(0);
                    out.extend(self.held.release_all().into_iter().map(|r| (s, r)));
                }
            }
            _ => {}
        }
        if self.off {
            out.clear();
        }
        out
    }
}

/// The borderless and windows-only modes' state: the link to beringia-displays-agent, display 2's windows, the pointer.
struct Side {
    mode: Mode,
    menubar: bool,
    agent: Vec<String>,
    agent_tcp: Option<String>,
    /// True when a real agent endpoint was configured (`--distro` or `--agent-tcp`), allowing Window mode to also
    /// stay connected for VMware-style dynamic Display 1 resolution auto-fit (v0.3.0 / 6.1).
    has_agent_target: bool,
    link: Option<Link>,
    /// When `link` was spawned; used in Desktop mode to avoid flushing `Msg::Resize` into a transient pre-login
    /// `--ctl` process that immediately fails before `beringia-agent --gui` starts.
    link_started: Option<Instant>,
    /// true only after the live displays agent has answered on `link`; until then (e.g. macOS Login Screen or Setup
    /// Assistant) desktop pointer events fall through to the kernel HID mouse instead of being dropped.
    agent_ready: bool,
    next_link: Instant,
    /// Dynamic guest resolution auto-fit state (250 ms debounce after interactive resize / maximize).
    resize_in_progress: bool,
    pending_resize: Option<(u32, u32, Instant)>,
    last_sent_resize: Option<(u32, u32)>,
    geom: Option<Geometry>,
    /// the layout last sent (geom is it with display 2 where macOS placed it)
    asked: Option<Geometry>,
    wins: Vec<Win>,
    pointer: Pointer,
    dropzone: DropZone,
    pieces: Pieces,
    /// Native 144 Hz Win32 drag gliding state for a detached Display 2 window (freezes its swap chain during active
    /// translation so dragging has zero lag, zero interior jitter, and zero edge flicker).
    drag_glide: DragGlide,
    last_pointer_left: bool,
    last_cursor_screen: (i32, i32),
    last_sent_pointer: Option<(i32, i32, u32)>,
    last_d2_frame_size: Option<(u32, u32)>,
    /// windows-only: display 1's menus (the agent's windows1) and their Windows windows
    wins1: Vec<Win>,
    pieces1: Pieces,
    /// windows-only: auto-hiding Dock bar placed centered above the Windows taskbar (`(wid, dst, (d1_x, d1_y, d1_w, d1_h))`)
    #[allow(clippy::type_complexity)]
    dock_piece: Option<(u32, Rect, (f64, f64, f64, f64))>,
    /// whether the cursor recently triggered the bottom work-area edge to reveal macOS's auto-hidden Dock
    dock_edge: bool,
    dock_poll: Instant,
    /// the figures' last line: when, and display 2's frames then
    stat: (Instant, u64, u64),
    /// BERINGIA_PAIR_LOG: every list and every frame of display 2 with its time, for measuring how they pair
    pair_log: Option<(std::io::BufWriter<std::fs::File>, Instant)>,
    /// the pair log's probe: a row of display 2's frame whose first dark pixel is logged with each frame (where a
    /// dark window on a light desktop really is in that frame)
    pair_row: Option<u32>,
    /// the frames the pair log has its `f` and its `u` line for
    pair_logged: u64,
    pair_used: u64,
    /// which list each frame of display 2 is cut with
    pairing: Pairing,
    /// Bidirectional Windows <-> macOS clipboard bridge (v0.4.0).
    clipboard: crate::clipboard::Bridge,
    last_clip_poll: Instant,
    /// Forward non-ASCII IME `WM_CHAR` commits via zero-TCC text injection (v0.4.0).
    ime_passthrough: bool,
}

/// From the first drawing into display 2's canvas (the frame's time) back to the read of the windows that frame shows
/// (docs/research/2026-12-18-drag-shake.md has the measure).
const PAIR_DELAY: Duration = Duration::from_millis(0);
/// How long a frame waits for the agent's reads to reach its time, and how long without a read means the windows rest.
const PAIR_WAIT: Duration = Duration::from_millis(100);

/// The pair log's file, its probe row and another delay for the pairing: BERINGIA_PAIR_LOG (`FILE`, `FILE,ROW` or
/// `FILE,ROW,DELAY_MS`; an empty FILE logs nothing), or the same as the first line of a file `beringia-windows.pair`
/// beside the program (the program is started from WSL, where setting its environment is not at hand). A measuring
/// aid (docs/research/2026-12-18-drag-shake.md); without it nothing is logged and the delay is [`PAIR_DELAY`].
fn pair_setting() -> (Option<String>, Option<u32>, Duration) {
    let v = std::env::var("BERINGIA_PAIR_LOG").ok().or_else(|| {
        let p = std::env::current_exe().ok()?.with_file_name("beringia-windows.pair");
        std::fs::read_to_string(p).ok()
    });
    let line = v.as_deref().and_then(|v| v.lines().next()).unwrap_or("").trim();
    let mut f = line.split(',').map(str::trim);
    let file = f.next().filter(|p| !p.is_empty()).map(String::from);
    let row = f.next().and_then(|r| r.parse().ok());
    let delay = f
        .next()
        .and_then(|d| d.parse().ok())
        .map_or(PAIR_DELAY, Duration::from_millis);
    (file, row, delay)
}

/// The windows' places as the pair log writes them: `WID:X,Y,W,H;...` (`-` for none).
fn places(wins: &[Win]) -> String {
    if wins.is_empty() {
        return "-".into();
    }
    let w: Vec<String> = wins
        .iter()
        .map(|w| format!("{}:{},{},{},{}", w.wid, w.x, w.y, w.w, w.h))
        .collect();
    w.join(";")
}

/// The first pixel of row `row` darker than 70 in each of blue, green and red (BGRX), from the left.
fn first_dark(px: &[u8], stride: u32, width: u32, row: u32) -> Option<u32> {
    let line = px.get((row * stride) as usize..)?.get(..(width * 4) as usize)?;
    line.as_chunks::<4>()
        .0
        .iter()
        .position(|p| p[0] < 70 && p[1] < 70 && p[2] < 70)
        .map(|x| x as u32)
}

/// Windows wheel units (120 a notch) as lines, three a notch, at least one.
fn lines(v: i32) -> i32 {
    match (v as f32 / 40.0).round() as i32 {
        0 => v.signum(),
        l => l,
    }
}

/// The primary monitor's work area (physical pixels) and DPI: where the windows-only mode's notional desktop stands.
fn primary() -> (Rect, u32) {
    // SAFETY: the primary monitor's information
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(m, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
            dx = 96;
        }
        let r = mi.rcWork;
        (
            Rect {
                x: r.left,
                y: r.top,
                w: (r.right - r.left).max(0) as u32,
                h: (r.bottom - r.top).max(0) as u32,
            },
            dx,
        )
    }
}

fn screen_point(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
    // a point of macOS's part: below the desktop window's title bar
    let mut p = POINT {
        x,
        y: y + events::bar_of(hwnd),
    };
    // SAFETY: a client point of the window
    let _ = unsafe { ClientToScreen(hwnd, &mut p) };
    (p.x, p.y)
}

fn cursor_screen_pos() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    // SAFETY: query current global hardware cursor coordinates in physical Windows screen pixels
    unsafe { GetCursorPos(&mut p) }.ok().map(|()| (p.x, p.y))
}

/// Pure geometric occlusion check: returns `true` only when `cursor` is NOT covered by any native Windows window
/// strictly above `BeringiaDesktop` (`occluders`) AND at least ~88% of the dragged macOS window's landing footprint
/// (`target`) is visibly uncovered. Prevents a detached macOS window dropped onto a foreground Windows app from
/// silently re-docking into a buried `BeringiaDesktop` behind it and appearing to vanish.
fn is_drop_target_visible(target: Rect, cursor: (i32, i32), occluders: &[Rect]) -> bool {
    if occluders.iter().any(|r| r.contains(cursor.0, cursor.1)) {
        return false;
    }
    if target.is_empty() || occluders.is_empty() {
        return true;
    }
    // 5x5 uniform interior sample grid (25 points at 10%, 30%, 50%, 70%, 90%) accurately handles arbitrary unions
    // of multiple overlapping native Windows windows in O(25 * N).
    let mut occluded = 0u32;
    for iy in 0..5 {
        let py = target.y + ((target.h as i64 * (2 * iy + 1)) / 10) as i32;
        for ix in 0..5 {
            let px = target.x + ((target.w as i64 * (2 * ix + 1)) / 10) as i32;
            if occluders.iter().any(|r| r.contains(px, py)) {
                occluded += 1;
                if occluded >= 4 {
                    return false;
                }
            }
        }
    }
    true
}

/// Check live Win32 Z-order above `desktop`: returns `true` only when `desktop` is visible, unminimized, and not
/// occluded at `(cursor, target)` by any real native Windows window sitting above `desktop`.
fn desktop_drop_visible(desktop: HWND, target: Rect, cursor: (i32, i32), ignore: &[HWND]) -> bool {
    // SAFETY: read-only Win32 Z-order and DWM frame queries
    unsafe {
        if !IsWindowVisible(desktop).as_bool() || IsIconic(desktop).as_bool() {
            return false;
        }
        let mut occluders = Vec::new();
        let mut cur = desktop;
        // Walk strictly ABOVE `desktop` in top-level Z-order (`GW_HWNDPREV`).
        for _ in 0..512 {
            let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else { break };
            if prev.0.is_null() || prev == cur {
                break;
            }
            cur = prev;
            if cur == desktop || ignore.contains(&cur) {
                continue;
            }
            if !IsWindowVisible(cur).as_bool() || IsIconic(cur).as_bool() {
                continue;
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                cur,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                continue;
            }
            let ex = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_TRANSPARENT.0) != 0 {
                continue;
            }
            if (ex & WS_EX_NOACTIVATE.0) != 0 && (ex & WS_EX_TOOLWINDOW.0) != 0 {
                continue;
            }
            if (ex & WS_EX_LAYERED.0) != 0 {
                let mut alpha = 255u8;
                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                if GetLayeredWindowAttributes(cur, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                    && (flags.0 & LWA_ALPHA.0) != 0
                    && alpha < 16
                {
                    continue;
                }
            }
            let mut wr = RECT::default();
            let got = DwmGetWindowAttribute(
                cur,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut wr as *mut RECT as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
                || GetWindowRect(cur, &mut wr).is_ok();
            if !got {
                continue;
            }
            let w = (wr.right - wr.left).max(0) as u32;
            let h = (wr.bottom - wr.top).max(0) as u32;
            if w <= 1 || h <= 1 {
                continue;
            }
            occluders.push(Rect {
                x: wr.left,
                y: wr.top,
                w,
                h,
            });
        }
        is_drop_target_visible(target, cursor, &occluders)
    }
}

impl Side {
    fn on(&self) -> bool {
        self.mode != Mode::Desktop
    }

    fn wants_link(&self) -> bool {
        self.on() || self.has_agent_target
    }

    /// True only when Borderless/Windows mode is active AND the guest displays agent is actually alive and answering.
    fn agent_ready(&self) -> bool {
        self.on() && self.agent_ready && self.geom.is_some() && self.link.as_ref().is_some_and(|l| l.alive())
    }

    /// Hot-switch between Desktop / Borderless / Windows without restarting macOS.
    fn set_mode(&mut self, mode: Mode, desktop: &mut Desktop) {
        if self.mode == mode {
            return;
        }
        println!("beringia-windows: live mode switch {:?} -> {:?}", self.mode, mode);
        self.mode = mode;
        self.agent_ready = false;
        self.asked = None;
        self.geom = None;
        self.dropzone.set(None);
        match mode {
            Mode::Desktop => {
                // Ask the agent to release virtual display 2 and restore Dock auto-hide while keeping the link alive
                // for dynamic Display 1 resolution auto-fit (if an agent target is configured).
                if self.has_agent_target && self.link.as_ref().is_some_and(|l| l.alive()) {
                    self.send(&Msg::Release);
                } else {
                    self.link = None;
                }
                self.gone();
                // SAFETY: show (and restore if minimized) the desktop window when returning from Windows mode
                let _ = unsafe {
                    ShowWindow(
                        desktop.hwnd,
                        if IsIconic(desktop.hwnd).as_bool() {
                            SW_RESTORE
                        } else {
                            SW_SHOW
                        },
                    )
                };
                desktop.invalidate();
            }
            Mode::Borderless => {
                self.wins1.clear();
                self.pieces1.clear();
                self.dock_piece = None;
                self.dock_edge = false;
                self.pairing.gone();
                // SAFETY: ensure the desktop window is visible (and restored if minimized)
                let _ = unsafe {
                    ShowWindow(
                        desktop.hwnd,
                        if IsIconic(desktop.hwnd).as_bool() {
                            SW_RESTORE
                        } else {
                            SW_SHOW
                        },
                    )
                };
                desktop.invalidate();
                self.next_link = Instant::now();
            }
            Mode::Windows => {
                self.wins1.clear();
                self.pieces1.clear();
                self.dock_piece = None;
                self.dock_edge = false;
                self.pairing.gone();
                // SAFETY: hide the desktop window; display 1 menus stay via pieces1
                let _ = unsafe { ShowWindow(desktop.hwnd, SW_HIDE) };
                self.next_link = Instant::now();
            }
        }
    }

    /// The agent's link, started again two seconds after it ended.
    fn connect(&mut self, desktop: &Desktop) {
        if !self.wants_link() || self.link.as_ref().is_some_and(|l| l.alive()) || Instant::now() < self.next_link {
            return;
        }
        if let Some(mut l) = self.link.take() {
            println!("beringia-windows: displays agent: the link ended ({})", l.status());
            self.gone();
        }
        let r = match &self.agent_tcp {
            Some(a) => Link::tcp(a),
            None => Link::spawn(&self.agent),
        };
        match r {
            Ok(l) => {
                println!("beringia-windows: displays agent: linked");
                self.link = Some(l);
                self.link_started = Some(Instant::now());
                self.agent_ready = false;
                self.geom = None;
                self.asked = None;
                self.last_sent_resize = None;
                // Sync mutually exclusive IME ownership immediately on agent connect (v1.2.0 Option A).
                self.send(&Msg::ImeWindows(self.ime_passthrough));
                if self.pending_resize.is_none() {
                    self.queue_resize(desktop);
                }
            }
            Err(e) => eprintln!("beringia-windows: displays agent: {e}"),
        }
        self.next_link = Instant::now() + Duration::from_secs(2);
    }

    fn gone(&mut self) {
        self.link_started = None;
        self.agent_ready = false;
        self.last_sent_resize = None;
        self.wins.clear();
        self.pieces.clear();
        self.wins1.clear();
        self.pieces1.clear();
        self.dock_piece = None;
        self.dock_edge = false;
        // or the next frame of display 2 brings the windows back from a list of before
        self.pairing.gone();
        let policy = self.pointer.policy();
        self.pointer = Pointer::default();
        self.pointer.set_policy(policy);
        self.dropzone.set(None);
        self.drag_glide.reset();
        self.last_pointer_left = false;
        self.last_sent_pointer = None;
        self.last_d2_frame_size = None;
    }

    fn send(&mut self, m: &Msg) {
        if let Some(l) = self.link.as_mut() {
            l.send(m);
        }
    }

    /// The Windows screen, the desktop window's picture of display 1 and its DPI; a new layout to the agent when they
    /// changed (not while the desktop window is minimized: display 2 keeps its place).
    fn layout(&mut self, desktop: &Desktop) {
        if !self.on() || self.link.is_none() {
            return;
        }
        let borderless = self.mode == Mode::Borderless;
        let Some((d1_w, d1_h)) = desktop.guest else { return };
        if borderless && desktop.minimized() {
            return;
        }
        // SAFETY: the screen's metrics and the window's DPI
        let (win_virtual, mut dpi) = unsafe {
            (
                Rect {
                    x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                    y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                    w: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(0) as u32,
                    h: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(0) as u32,
                },
                GetDpiForWindow(desktop.hwnd),
            )
        };
        let d = if borderless {
            // Hybrid mode (v0.3.0 / 6.1): allow manual resize & maximize instead of locking window size with
            // desktop.fit(); flush_resize() requests a matching dynamic Display 1 mode after 250 ms debounce.
            let (lx, ly, lw, lh) = input::letterbox(client(desktop.hwnd), (d1_w, d1_h));
            let (x, y) = screen_point(desktop.hwnd, lx, ly);
            Rect { x, y, w: lw, h: lh }
        } else {
            // no desktop window: display 1 stands at the primary monitor's work area, at its scale
            let (work, pdpi) = primary();
            dpi = pdpi;
            notional_desktop(work, dpi, d1_w, d1_h)
        };
        let Some(g) = Geometry::new(Inputs {
            win_virtual,
            desktop: d,
            dpi,
            d1_w,
            d1_h,
            mode: if borderless {
                Arranged::Borderless
            } else {
                Arranged::Windows
            },
        }) else {
            return;
        };
        if self.asked != Some(g) {
            self.send(&g.layout());
            self.send(&Msg::Menubar(self.menubar));
            self.asked = Some(g);
            self.geom = Some(g);
        }
    }

    /// Record the desktop window's target logical guest resolution after a WM_SIZE / WM_EXITSIZEMOVE so
    /// [`Self::flush_resize`] can ask `beringia-agent --gui` to dynamically switch Display 1's mode once the drag
    /// settles for 250 ms (VMware-style auto-fit, v0.3.0 / 6.1).
    fn queue_resize(&mut self, desktop: &Desktop) {
        if self.mode == Mode::Windows || desktop.minimized() || !self.wants_link() {
            return;
        }
        let (cw, ch) = client(desktop.hwnd);
        // SAFETY: query window monitor DPI
        let dpi = unsafe { GetDpiForWindow(desktop.hwnd) }.max(96) as f64;
        let scale = (dpi / 96.0).max(1.0);
        let gw = ((cw as f64 / scale).round() as u32).clamp(640, 3840) & !7;
        let gh = ((ch as f64 / scale).round() as u32).clamp(480, 2160) & !1;
        self.pending_resize = Some((gw, gh, Instant::now()));
    }

    /// Check whether a queued dynamic resize is eligible to be sent to `beringia-agent --gui` right now.
    /// Extracted as a pure helper so the pre-login maximize -> post-login auto-fit state machine is unit-tested.
    fn resize_ready(
        borderless_or_windows: bool,
        agent_ready: bool,
        link_alive: bool,
        link_elapsed: Option<Duration>,
    ) -> bool {
        if !link_alive {
            return false;
        }
        if borderless_or_windows {
            agent_ready
        } else {
            link_elapsed.is_some_and(|d| d >= Duration::from_millis(1200))
        }
    }

    fn flush_resize(&mut self, desktop: &Desktop, view_only: bool) {
        if desktop.guest.is_some() && desktop.guest == self.last_sent_resize {
            self.last_sent_resize = None;
        }
        if view_only || self.resize_in_progress || self.mode == Mode::Windows {
            return;
        }
        let Some((gw, gh, when)) = self.pending_resize else {
            return;
        };
        if when.elapsed() < Duration::from_millis(250) {
            return;
        }
        let link_alive = self.link.as_ref().is_some_and(|l| l.alive());
        let link_elapsed = self.link_started.map(|t| t.elapsed());
        // Do not consume `pending_resize` before `beringia-agent --gui` is actually up after macOS login:
        // in Borderless mode wait for `agent_ready`; in Desktop mode (no Layout greeting) wait 1.2 s so a
        // pre-login `--ctl` that immediately fails with ENOENT never swallows a pre-login maximize/resize.
        if !Self::resize_ready(self.on(), self.agent_ready, link_alive, link_elapsed) {
            return;
        }
        self.pending_resize = None;
        if desktop.guest != Some((gw, gh)) && self.last_sent_resize != Some((gw, gh)) {
            println!("beringia-windows: requesting dynamic guest resize -> {gw}x{gh}");
            self.send(&Msg::Resize { w: gw, h: gh });
            self.last_sent_resize = Some((gw, gh));
        }
    }

    /// A line of the pair log: `what` and the microseconds since the log began.
    fn pair(&mut self, what: std::fmt::Arguments) {
        use std::io::Write;
        if let Some((f, t0)) = self.pair_log.as_mut() {
            let _ = writeln!(f, "{what} {}", t0.elapsed().as_micros());
            let _ = f.flush();
        }
    }

    /// The agent's messages.
    fn take(&mut self, desktop: &Desktop) {
        let Some(l) = self.link.as_ref() else { return };
        let was_ready = self.agent_ready;
        for m in l.take() {
            if !matches!(m, Msg::Gone) {
                self.agent_ready = true;
            }
            match m {
                Msg::Clock { hz } => {
                    println!("beringia-windows: the time-stamp counter runs at {hz} a second");
                    self.pair(format_args!("c {hz}"));
                    self.pairing.clock(hz);
                }
                Msg::Tick { time } => {
                    self.pair(format_args!("t {time}"));
                    self.pairing.tick(time);
                    self.pairing.heard(Instant::now());
                }
                Msg::Windows { list, seq, time } => {
                    self.pairing.list(time, &list);
                    self.pairing.heard(Instant::now());
                    if self.pair_log.is_some() {
                        self.pair(format_args!("l {seq} {time} {}", places(&list)));
                    }
                    let prev_ids: Vec<u32> = self.wins.iter().map(|w| w.wid).collect();
                    let next_ids: Vec<u32> = list.iter().map(|w| w.wid).collect();
                    if prev_ids != next_ids {
                        let says: Vec<String> = list
                            .iter()
                            .map(|w| format!("{} {:?} {},{} {}x{}", w.wid, w.title, w.x, w.y, w.w, w.h))
                            .collect();
                        println!(
                            "beringia-windows: display 2 windows ({}): {}",
                            list.len(),
                            says.join("; ")
                        );
                    }
                    self.wins = list;
                    if let (Some(g), Some(frame_sz)) = (self.geom, self.last_d2_frame_size) {
                        let latest = pieces(&g, &self.wins, frame_sz, self.menubar);
                        if let Some((wid, dst)) =
                            self.drag_glide
                                .on_mac_windows(&latest, self.last_cursor_screen, Instant::now())
                        {
                            self.pieces.move_dragged(wid, dst);
                        }
                    }
                }
                Msg::Windows1 { list, .. } => {
                    let says: Vec<String> = list
                        .iter()
                        .map(|w| format!("{} {} {},{} {}x{}", w.wid, w.layer, w.x, w.y, w.w, w.h))
                        .collect();
                    println!(
                        "beringia-windows: display 1 menus ({}): {}",
                        list.len(),
                        says.join("; ")
                    );
                    self.wins1 = list;
                }
                Msg::Display { w, h, x, y, id } => {
                    let placed = self.geom.as_mut().is_some_and(|g| g.placed(w, h, x, y));
                    println!(
                        "beringia-windows: display 2 is {w}x{h} at {x},{y} (0x{id:x}){}",
                        if placed { "" } else { ", not the layout's" }
                    );
                }
                Msg::Gone => {
                    println!("beringia-windows: displays agent: gone");
                    self.gone();
                }
                Msg::AppIcon { pid, png_b64 } => {
                    self.pieces.set_app_icon_b64(pid, &png_b64);
                }
                Msg::ClipText(_) | Msg::ClipImage(_) | Msg::ClipFiles(_) => {
                    self.clipboard.apply(&m);
                }
                other => eprintln!("beringia-windows: displays agent: unexpected {other:?}"),
            }
        }
        // As soon as `beringia-agent --gui` comes online (e.g. right after user logs in on macOS), auto-fit Display 1
        // to the desktop window's current size (including if the user maximized the window before login).
        if !was_ready && self.agent_ready {
            self.last_sent_resize = None;
            self.queue_resize(desktop);
        }
    }

    /// Poll the Windows clipboard every 250 ms and push external changes to macOS (v0.4.0).
    fn poll_clipboard(&mut self, view_only: bool) {
        if view_only || !self.clipboard.enabled || !self.link.as_ref().is_some_and(|l| l.alive()) {
            return;
        }
        if self.last_clip_poll.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.last_clip_poll = Instant::now();
        if let Some(m) = self.clipboard.poll() {
            self.send(&m);
        }
    }

    /// The pointer at a client point of `hwnd` with `buttons` held: to the agent, display 1 or display 2.
    fn pointer(&mut self, hwnd: HWND, x: i32, y: i32, buttons: u32, desktop: HWND) {
        let Some(g) = self.geom else { return };
        let over = if hwnd == desktop {
            Over::Desktop
        } else if let Some(w) = self.pieces.by_hwnd(hwnd) {
            Over::Piece(w)
        } else if let Some(w) = self.pieces1.by_hwnd(hwnd) {
            // Coherence mode Dock bar is anchored centered above the Windows taskbar; map client points linearly
            // into its display 1 bounds so every icon hover/click hits accurately at any monitor resolution.
            if let Some((dwid, dst, (dx, dy, dw, dh))) = self.dock_piece {
                if dwid == w && dst.w > 0 && dst.h > 0 {
                    let mx = g.arr.d1_x as f64 + dx + (x as f64 / dst.w as f64) * dw;
                    let my = g.arr.d1_y as f64 + dy + (y as f64 / dst.h as f64) * dh;
                    self.dock_edge = true;
                    self.send(&Msg::Pointer { x: mx, y: my, buttons });
                    return;
                }
            }
            Over::Piece1(w)
        } else {
            Over::Nothing
        };
        let left_down = (buttons & crate::borderless::LEFT) != 0;
        let screen = if matches!(over, Over::Piece(_)) && (left_down || self.drag_glide.is_active()) {
            // During detached-window drag, read live hardware cursor screen coordinates directly instead of
            // ClientToScreen(hwnd, x, y), because SetWindowPos moving `hwnd` under the cursor makes queued
            // WM_MOUSEMOVE client coordinates stale relative to the moved HWND and causes feedback lag/drift.
            cursor_screen_pos().unwrap_or_else(|| screen_point(hwnd, x, y))
        } else {
            screen_point(hwnd, x, y)
        };
        let prev_left = self.last_pointer_left;
        self.last_pointer_left = left_down;
        self.last_cursor_screen = screen;
        let released_glide = if prev_left && !left_down {
            match self.drag_glide {
                DragGlide::Active { wid, dst, .. } => Some((wid, dst)),
                _ => None,
            }
        } else {
            None
        };
        let pressed_piece = match over {
            Over::Piece(wid) if !prev_left && left_down => self.pieces.dst_of(wid).map(|r| (wid, r)),
            _ => None,
        };
        if let Some((wid, dst)) =
            self.drag_glide
                .on_pointer(screen, prev_left, left_down, pressed_piece, Instant::now())
        {
            self.pieces.move_dragged(wid, dst);
        }
        // Skip duplicate identical pointer packets synthesized when SetWindowPos moves the HWND under the cursor.
        if self.last_sent_pointer == Some((screen.0, screen.1, buttons)) && prev_left == left_down {
            return;
        }
        self.last_sent_pointer = Some((screen.0, screen.1, buttons));
        // SAFETY: query Alt key state; only allow re-dock / DropZone when BeringiaDesktop is visibly unoccluded
        // in Win32 Z-order at the drop point and landing footprint (prevents detached macOS windows dropped onto a
        // foreground native Windows app from silently disappearing into a hidden BeringiaDesktop underneath).
        let alt_held = unsafe { (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 };
        let own_hwnds = |pieces: &Pieces, pieces1: &Pieces, dz: &DropZone| {
            let mut v = pieces.hwnds();
            v.extend(pieces1.hwnds());
            if let Some(h) = dz.hwnd() {
                v.push(h);
            }
            v
        };
        let mut cached_ignore: Option<Vec<HWND>> = None;
        let mut redocked = false;
        for m in self
            .pointer
            .event_with_alt(&g, screen, buttons, over, &self.wins, alt_held)
        {
            if let Msg::Move { wid, .. } = m {
                let ignore =
                    cached_ignore.get_or_insert_with(|| own_hwnds(&self.pieces, &self.pieces1, &self.dropzone));
                let landing = self.pieces.dst_of(wid).unwrap_or(g.inputs.desktop);
                if !desktop_drop_visible(desktop, landing, screen, ignore) {
                    continue;
                }
                redocked = true;
            }
            self.send(&m);
        }
        // On fast 144 Hz detached-window drags, macOS's WindowServer can lag slightly behind `LeftUp` and drop
        // the window 15-45 px behind the cursor. Sync macOS via `Msg::Move` to the exact visual drop rect `dst`
        // so release settle is 0-1 px with zero snapback.
        if !redocked {
            if let Some((wid, dst)) = released_glide {
                let to = beringia_displays::layout::win_to_d2(&g.inputs, &g.arr, dst.x, dst.y);
                self.send(&Msg::Move { wid, x: to.0, y: to.1 });
            }
        }
        let preview = if self.pointer.redock_preview(&g, screen, &self.wins, alt_held) {
            let ignore = cached_ignore.get_or_insert_with(|| own_hwnds(&self.pieces, &self.pieces1, &self.dropzone));
            let landing = self
                .pointer
                .dragged_wid()
                .and_then(|wid| self.pieces.dst_of(wid))
                .unwrap_or(g.inputs.desktop);
            desktop_drop_visible(desktop, landing, screen, ignore)
        } else {
            false
        };
        self.dropzone.set(preview.then_some(g.inputs.desktop));
    }

    /// Every 5 seconds while a mode is on: display 2's windows and the rate of its frames shown in them; display 1's
    /// (the desktop window's, `d1_frames` so far) over the same time.
    fn figures(&mut self, d1_frames: u64) {
        let dt = self.stat.0.elapsed().as_secs_f64();
        if !self.on() || dt < 5.0 {
            return;
        }
        let f = self.pieces.frames - self.stat.1;
        let f1 = d1_frames.saturating_sub(self.stat.2);
        println!(
            "beringia-windows: display 2: {} windows, {f} frames in {dt:.1} s ({:.1} fps), agent {}; display 1: {f1} \
             frames ({:.1} fps)",
            self.wins.len(),
            f as f64 / dt,
            if self.link.as_ref().is_some_and(|l| l.alive()) {
                "linked"
            } else {
                "not linked"
            },
            f1 as f64 / dt
        );
        if self.pairing.on() {
            println!(
                "beringia-windows: display 2's frames so far: {} cut with their own window list, {} held for it, {} of \
                 those shown late with the newest",
                self.pairing.paired, self.pairing.held_frames, self.pairing.late
            );
        }
        self.stat = (Instant::now(), self.pieces.frames, d1_frames);
    }

    /// Display 2's frame cut into its windows: true when presented (the caller ACKs it).
    fn show(&mut self, gpu: &Gpu, view: &vail::View, s: &vail::Snapshot) -> Result<bool, String> {
        let Some(g) = self.geom.filter(|_| self.on()) else {
            return Ok(false);
        };
        if self.pair_log.is_some() && self.pair_logged != s.frame {
            self.pair_logged = s.frame;
            let dark = self
                .pair_row
                .and_then(|row| first_dark(view.pixels(s), s.stride, s.width, row))
                .map_or(-1, |x| x as i64);
            self.pair(format_args!("f {} {} {dark}", s.frame, s.time));
        }
        // the frame's own list: the windows where they were when it was composed, so that each piece's edges and
        // its Windows window's place are the picture's; the newest list is ahead of the frame.
        self.last_d2_frame_size = Some((s.width, s.height));
        let now = Instant::now();
        let (how, paired, wins) = match self.pairing.frame(s.time, now) {
            Choice::Use(l) => ("own", true, l),
            Choice::Hold => return Ok(false),
            Choice::Latest => ("newest", false, self.wins.as_slice()),
        };
        let list = pieces(&g, wins, (s.width, s.height), self.menubar);
        if self.pair_used != s.frame {
            self.pair_used = s.frame;
            if let Some((f, t0)) = self.pair_log.as_mut() {
                use std::io::Write;
                let _ = writeln!(f, "u {} {how} {} {}", s.frame, places(wins), t0.elapsed().as_micros());
            }
        }
        let frozen = self.drag_glide.frozen_wid(now);
        self.pieces.show(gpu, view, s, &list, paired, frozen)
    }

    /// Coherence (Windows) mode: watch the bottom edge of the primary work area (just above the Windows taskbar)
    /// to summon and auto-hide macOS's Dock just like Windows' own auto-hidden taskbar.
    fn poll_dock_edge(&mut self, view_only: bool) {
        if self.mode != Mode::Windows || view_only || self.link.is_none() {
            self.dock_edge = false;
            return;
        }
        if self.dock_poll.elapsed() < Duration::from_millis(25) {
            return;
        }
        self.dock_poll = Instant::now();
        let Some(g) = self.geom else { return };
        let mut pt = POINT::default();
        // SAFETY: read global Windows cursor position
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        let (work, _) = primary();
        let bottom = work.y + work.h as i32;
        let in_edge = pt.x >= work.x && pt.x < work.x + work.w as i32 && pt.y >= bottom - 6 && pt.y <= bottom + 2;
        let in_dock = self.dock_piece.is_some_and(|(_, r, _)| {
            pt.x >= r.x - 8 && pt.x < r.x + r.w as i32 + 8 && pt.y >= r.y - 8 && pt.y <= r.y + r.h as i32 + 8
        });
        if in_edge {
            let ratio = ((pt.x - work.x) as f64 / work.w.max(1) as f64).clamp(0.0, 1.0);
            self.send(&Msg::Pointer {
                x: g.arr.d1_x as f64 + ratio * g.inputs.d1_w as f64,
                y: g.arr.d1_y as f64 + g.inputs.d1_h as f64 - 1.0,
                buttons: 0,
            });
            self.dock_edge = true;
        } else if self.dock_edge && !in_dock {
            // Move virtual pointer away from display 1's bottom edge so macOS smoothly slides the Dock back down.
            self.send(&Msg::Pointer {
                x: g.arr.d1_x as f64 + g.inputs.d1_w as f64 * 0.5,
                y: g.arr.d1_y as f64 + g.inputs.d1_h as f64 * 0.5,
                buttons: 0,
            });
            self.dock_edge = false;
        }
    }

    /// The windows-only mode's display 1 frame cut into its menus (and auto-hiding Dock bar): true when presented
    /// (the caller ACKs it; with no menus nothing is drawn and the frame is taken all the same).
    fn show1(&mut self, gpu: &Gpu, view: &vail::View, s: &vail::Snapshot) -> Result<bool, String> {
        let Some(g) = self.geom else {
            return Ok(true);
        };
        let mut list = pieces1(&g, &self.wins1, (s.width, s.height), self.menubar);
        let (work, _) = primary();
        self.dock_piece = None;
        for p in &mut list {
            if p.layer == 20 {
                // Anchor the auto-hiding Dock bar centered at the bottom of the primary work area (above Windows taskbar).
                p.dst.x = work.x + (work.w as i32 - p.dst.w as i32) / 2;
                p.dst.y = work.y + work.h as i32 - p.dst.h as i32;
                if let Some(w) = self.wins1.iter().find(|w| w.wid == p.wid) {
                    self.dock_piece = Some((p.wid, p.dst, (w.x as f64, w.y as f64, w.w as f64, w.h as f64)));
                }
            }
        }
        self.pieces1.show(gpu, view, s, &list, false, None)
    }

    /// One of the Windows windows this side shows (display 2's windows, display 1's menus).
    fn ours(&self, hwnd: HWND) -> bool {
        self.pieces.by_hwnd(hwnd).is_some() || self.pieces1.by_hwnd(hwnd).is_some()
    }
}

fn now_s(t0: Instant) -> f64 {
    t0.elapsed().as_secs_f64()
}

/// Close the running `BeringiaDesktop` window for `instance` (`WM_CLOSE`, or `TerminateProcess` on that window's PID
/// when `force` is true), without affecting the control panel `beringia-ui.exe` process.
pub fn close_window(instance: u32, force: bool) -> i32 {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetPropW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };
    // SAFETY: enumerate top-level BeringiaDesktop windows and target only the matching instance's HWND/PID.
    unsafe {
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, w!("BeringiaDesktop"), None) {
            if h.0.is_null() {
                break;
            }
            let prop = GetPropW(h, w!("BeringiaInstance")).0 as usize;
            if prop == instance as usize + 1 {
                if force {
                    let mut pid: u32 = 0;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    if pid != 0 && pid != std::process::id() {
                        if let Ok(proc_h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                            let _ = TerminateProcess(proc_h, 1);
                            let _ = CloseHandle(proc_h);
                        }
                    }
                } else {
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            prev = Some(h);
        }
    }
    0
}

pub fn main() -> i32 {
    main_with_args(std::env::args().skip(1))
}

pub fn main_with_args(args: impl IntoIterator<Item = String>) -> i32 {
    let o = match options(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("beringia-windows: {e}\n{USAGE}");
            return 2;
        }
    };
    if !hvsock::start() {
        eprintln!("beringia-windows: WSAStartup failed");
        return 1;
    }
    // SAFETY: process-wide settings: 1 ms timer resolution, Per-Monitor V2 DPI awareness (client coordinates in pixels)
    unsafe {
        timeBeginPeriod(1);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // SAFETY: this module's handle
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(|m| m.into()).unwrap_or_default();
    let (app_hicon, _owned_app_icon) = register(instance);
    let n = o.instance;
    let name = o.section.clone().unwrap_or_else(|| {
        let s = if n > 0 {
            format!("beringia-vail2-{n}")
        } else {
            "beringia-vail2".into()
        };
        object_name(o.vm.as_deref().unwrap_or(""), &s)
    });
    let title = o.title.clone().unwrap_or(if n > 0 {
        format!("Beringia {n}")
    } else {
        "Beringia".into()
    });
    let gpu = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("beringia-windows: {e}");
            return 1;
        }
    };
    let mut desktop = match Desktop::create(instance, &title, n, !o.view_only) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("beringia-windows: {e}");
            return 1;
        }
    };
    crate::pieces::set_window_app_user_model_id(desktop.hwnd, "Beringia.App");
    crate::pieces::apply_window_icon(desktop.hwnd, app_hicon);
    let target = match (&o.control_tcp, &o.vm) {
        (Some(t), _) => ControlTarget::Tcp(t.clone()),
        (None, Some(vm)) => ControlTarget::Hv {
            vm: hvsock::parse_guid(vm).unwrap(),
            port: 47839 + n,
        },
        (None, None) => unreachable!(),
    };
    let mut control = Control::start(target);
    let quit = Arc::new(AtomicBool::new(false));
    let audio_ctrl =
        crate::live_config::AudioControl::new(o.sound_output.clone(), o.sound_input.clone(), o.mic_on_demand);
    if let (false, Some(vm)) = (o.no_sound, o.vm.as_deref()) {
        let guid = hvsock::parse_guid(vm).unwrap();
        let so = sound::win::Options {
            vm: guid,
            port: 47851 + n,
            target_ms: 40,
            max_ms: 150,
            idle_exit: 10,
            device: o.sound_output.clone(),
            control: Some(audio_ctrl.clone()),
        };
        let q = quit.clone();
        std::thread::spawn(move || sound::win::run(so, q));
        let mo = sound::win::MicOptions {
            vm: guid,
            port: 47951 + n,
            idle_exit: 10,
            device: o.sound_input.clone(),
            control: Some(audio_ctrl.clone()),
        };
        let q = quit.clone();
        std::thread::spawn(move || sound::win::run_mic(mo, q));
    }
    // SAFETY: Alt+F11 for this thread (the window surfaces are hidden then; it must still reach the program)
    let hotkey = unsafe { RegisterHotKey(None, 1, MOD_ALT | MOD_NOREPEAT, VK_F11.0 as u32) }.is_ok();
    println!(
        "beringia-windows: section {name}, instance {n}, target {}Hz, {}",
        o.refresh,
        if o.view_only { "view only" } else { "input on" }
    );

    let mut surfaces = Surfaces::new(instance, o.window_cap);
    let pair = pair_setting();
    let mut side = Side {
        mode: o.mode,
        menubar: o.menubar,
        agent: wsl_command(&o.distro, &o.agent_user, &o.agent_cli, o.agent_instance),
        agent_tcp: o.agent_tcp.clone(),
        has_agent_target: !o.distro.is_empty() || o.agent_tcp.is_some(),
        link: None,
        link_started: None,
        agent_ready: false,
        next_link: Instant::now(),
        resize_in_progress: false,
        pending_resize: None,
        last_sent_resize: None,
        geom: None,
        asked: None,
        wins: Vec::new(),
        pointer: {
            let mut p = Pointer::default();
            p.set_policy(o.redock);
            p
        },
        dropzone: DropZone::new(instance),
        pieces: Pieces::new(instance, 2),
        drag_glide: DragGlide::default(),
        last_pointer_left: false,
        last_cursor_screen: (0, 0),
        last_sent_pointer: None,
        last_d2_frame_size: None,
        wins1: Vec::new(),
        pieces1: Pieces::new(instance, 1),
        dock_piece: None,
        dock_edge: false,
        dock_poll: Instant::now(),
        stat: (Instant::now(), 0, 0),
        pair_log: pair
            .0
            .as_ref()
            .and_then(|f| std::fs::File::create(f).ok())
            .map(|f| (std::io::BufWriter::new(f), Instant::now())),
        pair_row: pair.1,
        pair_logged: 0,
        pair_used: 0,
        pairing: Pairing::new(pair.2, PAIR_WAIT),
        clipboard: crate::clipboard::Bridge::new(o.clipboard, o.clipboard_files),
        last_clip_poll: Instant::now(),
        ime_passthrough: o.ime_passthrough,
    };
    events::set_ime_passthrough(o.ime_passthrough, &[desktop.hwnd]);
    if o.mode == Mode::Windows {
        // no desktop: display 1 is out of sight beside display 2, and its window with it
        // SAFETY: the desktop window
        let _ = unsafe { ShowWindow(desktop.hwnd, SW_HIDE) };
    }
    if o.mode != Mode::Desktop {
        println!(
            "beringia-windows: mode {:?}, menu bar {}",
            o.mode,
            if o.menubar { "shown" } else { "hidden" }
        );
    }
    let mut inp = Input {
        held: Held::default(),
        hook: KeyHook::default(),
        off: o.view_only,
        prefs: o.input,
    };
    let mut dump = Dump::from_env();
    let mut section: Option<Section> = None;
    let mut section_stopped_at: Option<Instant> = None;
    let mut next_open = Instant::now();
    let mut said = String::new();
    let t0 = Instant::now();
    let mut result = 0;
    let mut was_minimized = None;
    let mut last_presented = Instant::now();
    let mut target_refresh = o.refresh;
    'run: loop {
        // SAFETY: this thread's messages
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                if msg.message == WM_HOTKEY && msg.wParam.0 == 1 {
                    surfaces.toggle();
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let mut pending_text = String::new();
        let mut pending_pointer: Option<(HWND, i32, i32)> = None;
        for e in events::take() {
            if let Ev::Char { text, .. } = &e {
                if !inp.off && side.ime_passthrough && side.link.as_ref().is_some_and(|l| l.alive()) {
                    pending_text.push_str(text);
                }
                continue;
            }
            if side.agent_ready() && !inp.off {
                if let Ev::Pointer { hwnd, x, y } = e {
                    pending_pointer = Some((hwnd, x, y));
                    continue;
                }
            }
            if let Some((phwnd, px, py)) = pending_pointer.take() {
                let b = inp.held.buttons();
                side.pointer(phwnd, px, py, b, desktop.hwnd);
            }
            if !pending_text.is_empty() {
                for r in inp.held.release_all() {
                    control.input(0, r);
                }
                side.send(&Msg::TextInput(std::mem::take(&mut pending_text)));
            }
            if let (true, &Ev::Poke { hwnd, kind, x, y }) = (side.agent_ready(), &e) {
                // poke's pointer (a test's, taken even with --view-only) goes the mouse's way in these modes
                let b = match kind {
                    1 => inp.held.button(1, true),
                    2 => inp.held.button(1, false),
                    _ => inp.held.buttons(),
                };
                side.pointer(hwnd, x, y, b, desktop.hwnd);
                continue;
            }
            if side.agent_ready() && !inp.off {
                // the pointer goes to the agent (display 1 or 2, global points); the keys stay the HID keyboard's
                match e {
                    Ev::Pointer { hwnd, x, y } => {
                        let b = inp.held.buttons();
                        side.pointer(hwnd, x, y, b, desktop.hwnd);
                        continue;
                    }
                    Ev::Button { hwnd, x, y, bit, down } => {
                        let b = inp.held.button(bit, down);
                        side.pointer(hwnd, x, y, b, desktop.hwnd);
                        continue;
                    }
                    Ev::Wheel { dx, dy, .. } => {
                        let (dx, dy) = inp.prefs.wheel(dx, dy);
                        side.send(&Msg::Scroll {
                            dx: lines(dx),
                            dy: lines(dy),
                        });
                        continue;
                    }
                    _ => {}
                }
            }
            // the focus going from one of our windows to another (the desktop window, display 2's) is not lost: the
            // buttons held stay held
            if let (true, &Ev::Focus { hwnd, on: false }) = (side.on(), &e) {
                // SAFETY: the window in the foreground now
                let next = unsafe { GetForegroundWindow() };
                let ours = |h: HWND| h == desktop.hwnd || side.ours(h);
                if ours(hwnd) && ours(next) {
                    continue;
                }
            }
            // a key or the focus in one of display 2's windows is the desktop's: macOS sends keys to its front window
            let e = match e {
                Ev::Key {
                    hwnd,
                    scan,
                    ext,
                    down,
                    repeat,
                } if side.ours(hwnd) => Ev::Key {
                    hwnd: desktop.hwnd,
                    scan,
                    ext,
                    down,
                    repeat,
                },
                Ev::Focus { hwnd, on } if side.ours(hwnd) => Ev::Focus { hwnd: desktop.hwnd, on },
                other => other,
            };
            match e {
                Ev::AltF11 => surfaces.toggle(),
                Ev::Close { hwnd } if side.pieces.by_hwnd(hwnd).is_some() => {
                    // closing one of display 2's windows closes the macOS window (it goes when the agent says so)
                    if let Some(w) = side.pieces.by_hwnd(hwnd) {
                        side.send(&Msg::Close(w));
                    }
                }
                Ev::Close { hwnd } => surfaces.close(hwnd),
                Ev::Size { hwnd } if hwnd == desktop.hwnd => {
                    desktop.resized(&gpu);
                    side.queue_resize(&desktop);
                }
                Ev::SizeMove { hwnd, active } if hwnd == desktop.hwnd => {
                    side.resize_in_progress = active;
                    if !active {
                        side.queue_resize(&desktop);
                    }
                }
                Ev::SetMode(code) => {
                    let next = match code {
                        1 => Mode::Borderless,
                        2 => Mode::Windows,
                        _ => Mode::Desktop,
                    };
                    side.set_mode(next, &mut desktop);
                }
                Ev::SetRedock(code) => {
                    let policy = if code == 1 {
                        RedockPolicy::Explicit
                    } else {
                        RedockPolicy::FullBounds
                    };
                    println!("beringia-windows: live redock policy -> {policy:?}");
                    side.pointer.set_policy(policy);
                    side.dropzone.set(None);
                }
                Ev::SetConfig { key, value } => {
                    println!("beringia-windows: live config {key}={value}");
                    match key.as_str() {
                        "display.mode" => {
                            let next = match value.as_str() {
                                "borderless" => Mode::Borderless,
                                "windows" => Mode::Windows,
                                _ => Mode::Desktop,
                            };
                            side.set_mode(next, &mut desktop);
                        }
                        "display.redock" => {
                            let policy = if value == "explicit" {
                                RedockPolicy::Explicit
                            } else {
                                RedockPolicy::FullBounds
                            };
                            side.pointer.set_policy(policy);
                            side.dropzone.set(None);
                        }
                        "display.menubar" => {
                            let shown = value != "hidden";
                            if side.menubar != shown {
                                side.menubar = shown;
                                side.asked = None;
                            }
                        }
                        "display.refresh" => {
                            if let Ok(hz) = value.parse::<u32>() {
                                if matches!(hz, 60 | 120 | 144) {
                                    target_refresh = hz;
                                }
                            }
                        }
                        "input.win_as_cmd" => {
                            let on = value == "true";
                            inp.prefs.win_key_command = on;
                            // SAFETY: check whether our desktop window is currently focused
                            let focused = unsafe { GetForegroundWindow() } == desktop.hwnd;
                            inp.hook.focus((on && focused).then_some(desktop.hwnd));
                        }
                        "input.natural_scroll" => {
                            inp.prefs.reverse_wheel = value != "true";
                        }
                        "input.scroll_speed" => {
                            inp.prefs.wheel_scale = match value.as_str() {
                                "slow" => 0.5,
                                "fast" => 2.0,
                                _ => 1.0,
                            };
                        }
                        "input.ime_mode" => {
                            let win_mode = value == "windows";
                            side.ime_passthrough = win_mode;
                            let mut hwnds = vec![desktop.hwnd];
                            hwnds.extend(side.pieces.hwnds());
                            hwnds.extend(side.pieces1.hwnds());
                            events::set_ime_passthrough(win_mode, &hwnds);
                            side.send(&Msg::ImeWindows(win_mode));
                        }
                        "input.ime_passthrough" => {
                            let on = value == "true";
                            side.ime_passthrough = on;
                            let mut hwnds = vec![desktop.hwnd];
                            hwnds.extend(side.pieces.hwnds());
                            hwnds.extend(side.pieces1.hwnds());
                            events::set_ime_passthrough(on, &hwnds);
                            side.send(&Msg::ImeWindows(on));
                        }
                        "share.clipboard" => {
                            side.clipboard.set_enabled(value == "true");
                        }
                        "share.clipboard_files" => {
                            side.clipboard.files_enabled = value == "true";
                        }
                        "sound.output" => {
                            audio_ctrl.set_output(&value);
                        }
                        "sound.input" => {
                            audio_ctrl.set_input(&value);
                        }
                        "sound.mic_on_demand" => {
                            audio_ctrl.set_mic_on_demand(value == "true");
                        }
                        _ => {}
                    }
                }
                Ev::Char { .. } => {}
                Ev::DropFiles { hwnd, x, y, paths } => {
                    if !inp.off && side.link.as_ref().is_some_and(|l| l.alive()) {
                        let (mx, my) = if hwnd == desktop.hwnd {
                            let (cw, ch) = client(desktop.hwnd);
                            let (gw, gh) = desktop.guest.unwrap_or((1280, 800));
                            let cy = (y - events::bar_of(desktop.hwnd)).max(0);
                            crate::drop::desktop_client_to_mac(x, cy, cw, ch, gw, gh)
                        } else if let Some(g) = side.geom {
                            let (sx, sy) = screen_point(hwnd, x, y);
                            beringia_displays::layout::win_to_d2(&g.inputs, &g.arr, sx, sy)
                        } else {
                            (100.0, 100.0)
                        };
                        side.send(&Msg::DropFiles { x: mx, y: my, paths });
                    }
                }
                _ => {
                    if let Ev::Focus { on: true, .. } = &e {
                        if side.ime_passthrough {
                            side.send(&Msg::ImeWindows(true));
                        }
                    }
                    for (s, r) in inp.event(&e, &desktop, &mut surfaces) {
                        control.input(s, r);
                    }
                }
            }
        }
        if let Some((phwnd, px, py)) = pending_pointer.take() {
            let b = inp.held.buttons();
            side.pointer(phwnd, px, py, b, desktop.hwnd);
        }
        if !pending_text.is_empty() {
            for r in inp.held.release_all() {
                control.input(0, r);
            }
            side.send(&Msg::TextInput(pending_text));
        }
        if section.as_ref().is_some_and(|s| s.view().stopped()) {
            println!("beringia-windows: the section was stopped (the relay ended)");
            section = None;
            section_stopped_at.get_or_insert_with(Instant::now);
            surfaces.retain(&[]);
            side.pieces.clear();
            // the next relay takes the same section over (crates/relay/src/section.rs): open it again later, not on
            // every frame, so that a stopped section is not held open in a loop
            next_open = Instant::now() + Duration::from_millis(500);
        }
        if section.is_none() && Instant::now() >= next_open {
            match Section::open(&name) {
                Ok(s) => {
                    if s.view().stopped() {
                        // Still the stopped section from the ended relay; keep waiting within the grace window.
                        next_open = Instant::now() + Duration::from_millis(250);
                    } else {
                        println!(
                            "beringia-windows: section open: {} bytes, {} surfaces",
                            s.view().bytes(),
                            s.view().live().len()
                        );
                        section = Some(s);
                        section_stopped_at = None;
                        said.clear();
                    }
                }
                Err(e) => {
                    if e != said {
                        eprintln!("beringia-windows: waiting for the section: {e}");
                        said = e;
                    }
                    next_open = Instant::now() + Duration::from_millis(250);
                }
            }
        }
        // Issue #1: if an active relay stopped (macOS shut down or `beringia stop --run`) and no replacement relay
        // took over within 3 seconds, close the window automatically instead of freezing on the last frame.
        if section.is_none() && section_stopped_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(3)) {
            println!("beringia-windows: relay did not return after stop; closing desktop window");
            break 'run;
        }
        // Drain incoming displays-agent window lists and ticks BEFORE presenting Display 2 frames so `Pairing`
        // always has the freshest timestamped reads for the current frame.
        side.connect(&desktop);
        side.take(&desktop);
        if let Some(sec) = section.as_ref() {
            let view = sec.view();
            let live = view.live();
            for &(i, id) in &live {
                let Some(s) = view.latest(i) else { continue };
                let shown = if id == vail::DESKTOP && side.mode == Mode::Windows {
                    // no desktop window: display 1's frame is cut into its menus
                    desktop.note_guest(&s);
                    side.show1(&gpu, view, &s)
                } else if id == vail::DESKTOP {
                    desktop.show(&gpu, view, &s, now_s(t0)).inspect(|&ok| {
                        if let (true, Some(d)) = (ok, dump.as_mut()) {
                            d.shown(view.pixels(&s), s.width, s.height, s.stride);
                        }
                    })
                } else if id == VAIL2_DISPLAY2 && side.on() {
                    side.show(&gpu, view, &s)
                } else if id == VAIL2_DISPLAY2 {
                    Ok(false)
                } else {
                    match surfaces.ensure(&gpu, &s) {
                        Ok(Some(k)) => surfaces.show(&gpu, k, view, &s),
                        Ok(None) => Ok(false),
                        Err(e) => Err(e),
                    }
                };
                match shown {
                    Ok(true) => {
                        last_presented = Instant::now();
                        // ACK only what was presented, once
                        control.ack(id, s.frame, s.epoch);
                    }
                    Ok(false) => {}
                    Err(e) => {
                        eprintln!("beringia-windows: surface {id}: {e}");
                        result = 1;
                        break 'run;
                    }
                }
            }
            let ids: Vec<u32> = live
                .iter()
                .map(|&(_, id)| id)
                .filter(|&id| id != 0 && id != VAIL2_DISPLAY2)
                .collect();
            if !live.iter().any(|&(_, id)| id == VAIL2_DISPLAY2) {
                side.pieces.clear();
            }
            surfaces.retain(&ids);
        }
        side.layout(&desktop);
        side.flush_resize(&desktop, inp.off);
        side.poll_clipboard(inp.off);
        side.poll_dock_edge(inp.off);
        side.figures(desktop.meter.frames);
        if let Some(l) = crate::fps::minimized_line(&mut was_minimized, desktop.minimized()) {
            println!("{l}");
        }
        if let Some(d) = dump.as_mut() {
            d.tick();
        }
        if let Some(r) = desktop.tick(now_s(t0)) {
            if o.fps {
                println!("beringia-windows: {r:.1} fps");
            }
        }
        if o.seconds > 0 && t0.elapsed() >= Duration::from_secs(o.seconds) {
            break;
        }
        // Adaptive wait for 60 / 120 / 144 Hz across Window, Hybrid, and Coherence modes:
        // when targeting high refresh (>= 120 Hz) and actively presenting frames, avoid 1 ms sleep overshoot by
        // draining messages with a 0 ms probe + short CPU yield, falling back to 1 ms wait once idle.
        let high_refresh_active = target_refresh >= 120 && last_presented.elapsed() < Duration::from_millis(50);
        if high_refresh_active {
            // SAFETY: non-blocking check for pending window messages, then yield
            unsafe { MsgWaitForMultipleObjectsEx(None, 0, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            std::thread::yield_now();
        } else {
            // SAFETY: wait for a message or 1 ms (the section has no doorbell: it is looked at every millisecond)
            unsafe { MsgWaitForMultipleObjectsEx(None, 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        }
    }
    let now = now_s(t0);
    println!("{}", end_line(desktop.meter.frames, desktop.meter.seconds(now)));
    for w in surfaces.wins() {
        println!(
            "beringia-windows: surface {} shown {} closed {}",
            w.id, w.shown, w.closed as u32
        );
    }
    println!(
        "beringia-windows: summary created={} rebuilt={} evicted={} rejected={} closed={} acks={} inputs={} dropped={} \
         control_connects={} hidden={}",
        surfaces.created,
        surfaces.rebuilt,
        surfaces.evicted,
        surfaces.rejected,
        surfaces.closed,
        control.acks,
        control.inputs,
        control.dropped,
        control.connects.load(Ordering::Relaxed),
        surfaces.hidden as u32
    );
    if side.on() {
        println!(
            "beringia-windows: display 2 windows created={} drawn={} frames={} agent messages sent={}",
            side.pieces.created,
            side.pieces.drawn,
            side.pieces.frames,
            side.link.as_ref().map_or(0, |l| l.sent)
        );
        if side.mode == Mode::Windows {
            println!(
                "beringia-windows: display 1 menus created={} drawn={}",
                side.pieces1.created, side.pieces1.drawn
            );
        }
    }
    quit.store(true, Ordering::Relaxed);
    // SAFETY: undo the process-wide settings
    unsafe {
        if hotkey {
            let _ = UnregisterHotKey(None, 1);
        }
        timeEndPeriod(1);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_login_maximize_is_never_swallowed_before_agent_ready() {
        // Borderless mode at LoginWindow: transient `--ctl` process is briefly alive, but `agent_ready` is false ->
        // must NOT consume pending resize!
        assert!(!Side::resize_ready(true, false, true, Some(Duration::from_secs(5))));
        assert!(!Side::resize_ready(true, true, false, Some(Duration::from_secs(5))));
        // Once user logs in and `beringia-agent --gui` answers -> ready immediately!
        assert!(Side::resize_ready(true, true, true, Some(Duration::from_millis(10))));

        // Desktop mode at LoginWindow: transient `--ctl` dies in < 300 ms -> wait 1200 ms stability window.
        assert!(!Side::resize_ready(
            false,
            false,
            true,
            Some(Duration::from_millis(200))
        ));
        assert!(!Side::resize_ready(
            false,
            false,
            true,
            Some(Duration::from_millis(1199))
        ));
        assert!(!Side::resize_ready(false, false, false, Some(Duration::from_secs(5))));
        assert!(Side::resize_ready(
            false,
            false,
            true,
            Some(Duration::from_millis(1200))
        ));
    }

    #[test]
    fn drop_target_visible_blocks_redock_when_native_window_occludes_desktop() {
        let landing = Rect {
            x: 300,
            y: 200,
            w: 400,
            h: 300,
        };
        let cursor = (500, 220);

        // No native Windows windows above BeringiaDesktop -> visible, allow re-dock.
        assert!(is_drop_target_visible(landing, cursor, &[]));

        // Unrelated native Windows window off to the right -> still visible.
        let side_app = Rect {
            x: 1200,
            y: 100,
            w: 600,
            h: 700,
        };
        assert!(is_drop_target_visible(landing, cursor, &[side_app]));

        // Native Windows window A completely covering BeringiaDesktop -> occluded, NEVER re-dock!
        let full_cover = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        assert!(!is_drop_target_visible(landing, cursor, &[full_cover]));

        // Native Windows window A covering just the cursor -> occluded!
        let cursor_cover = Rect {
            x: 450,
            y: 190,
            w: 120,
            h: 60,
        };
        assert!(!is_drop_target_visible(landing, cursor, &[cursor_cover]));

        // Native Windows window A covering the left half of `landing` (even if cursor sits outside A) -> occluded!
        let half_cover = Rect {
            x: 200,
            y: 100,
            w: 300,
            h: 500,
        };
        assert!(!is_drop_target_visible(landing, (650, 220), &[half_cover]));
    }

    #[test]
    fn win32_zorder_occlusion_blocks_redock_when_native_window_covers_desktop() {
        use windows::core::w;
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, WINDOW_EX_STYLE, WS_POPUP, WS_VISIBLE,
        };
        unsafe extern "system" fn test_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            DefWindowProcW(h, m, w, l)
        }
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let cls = w!("BeringiaZOrderTest");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(test_proc),
                hInstance: inst,
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let desk = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                cls,
                None,
                WS_POPUP | WS_VISIBLE,
                100,
                100,
                600,
                500,
                None,
                None,
                Some(inst),
                None,
            )
            .unwrap();
            let native_a = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                cls,
                None,
                WS_POPUP | WS_VISIBLE,
                100,
                100,
                600,
                500,
                None,
                None,
                Some(inst),
                None,
            )
            .unwrap();
            let landing = Rect {
                x: 200,
                y: 200,
                w: 300,
                h: 250,
            };
            let cursor = (350, 220);

            // Put native_a strictly above desk -> desk is buried behind native_a -> MUST block re-dock!
            let _ = SetWindowPos(
                native_a,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            assert!(
                !desktop_drop_visible(desk, landing, cursor, &[]),
                "buried BeringiaDesktop behind foreground native window must NOT accept re-dock"
            );

            // Raise desk strictly above native_a -> desk is uncovered -> MUST allow re-dock!
            let _ = SetWindowPos(
                desk,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            // Ignore any unrelated real user windows that happen to sit above our newly created test window.
            let mut others = Vec::new();
            let mut cur = desk;
            while let Ok(prev) = GetWindow(cur, GW_HWNDPREV) {
                if prev.0.is_null() || prev == cur {
                    break;
                }
                cur = prev;
                if cur != native_a {
                    others.push(cur);
                }
            }
            assert!(
                desktop_drop_visible(desk, landing, cursor, &others),
                "visible BeringiaDesktop above native window must accept re-dock"
            );

            let _ = DestroyWindow(native_a);
            let _ = DestroyWindow(desk);
        }
    }
}
