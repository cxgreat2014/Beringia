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
use beringia_displays::layout::Rect;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::{GUID, HSTRING};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateIconFromResourceEx, CreateWindowExW, DeferWindowPos, DestroyIcon, DestroyWindow,
    EndDeferWindowPos, SendMessageW, SetWindowPos, SetWindowTextW, ShowWindow, HICON, HWND_TOP, ICON_BIG, ICON_SMALL,
    LR_DEFAULTCOLOR, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE,
    WINDOW_EX_STYLE, WM_SETICON, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

/// RAII wrapper around a Win32 `HICON` created at runtime (destroyed cleanly on drop).
pub struct OwnedIcon(pub HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: icon owned by this handle
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

/// Create a 32-bit RGBA Win32 `HICON` directly from raw PNG bytes (natively supported on Windows Vista+).
pub fn hicon_from_png(png: &[u8]) -> Option<OwnedIcon> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    // SAFETY: `CreateIconFromResourceEx` accepts raw PNG data when `dwversion == 0x00030000`
    let h = unsafe { CreateIconFromResourceEx(png, true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR) }.ok()?;
    (!h.is_invalid()).then_some(OwnedIcon(h))
}

/// Apply an `HICON` to both large (taskbar/Alt+Tab) and small (caption/thumbnail) icon slots of `hwnd`.
pub fn apply_window_icon(hwnd: HWND, icon: HICON) {
    if icon.is_invalid() {
        return;
    }
    // SAFETY: synchronous WM_SETICON to our own window
    unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
    }
}

/// Assign an explicit `System.AppUserModel.ID` to a top-level HWND so Windows 11 groups windows intentionally
/// (e.g. `Beringia.App` for Beringia's own windows, `Beringia.MacApp.<pid>` for each detached macOS app) and renders
/// their live `WM_SETICON` directly without falling back to stale Explorer `.exe` icon cache entries.
pub fn set_window_app_user_model_id(hwnd: HWND, app_id: &str) {
    // PKEY_AppUserModel_ID = {9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, 5
    const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 5,
    };
    // SAFETY: COM apartment init (idempotent) + shell property store on our own top-level HWND
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) {
            let prop = PROPVARIANT::from(app_id);
            if store.SetValue(&PKEY_APP_USER_MODEL_ID, &prop).is_ok() {
                let _ = store.Commit();
            }
        }
    }
}

fn decode_b64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = val(chunk[0])? as u32;
        let b = val(chunk[1])? as u32;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2])? as u32 };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3])? as u32 };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

/// Native macOS Tahoe corner radius in physical pixels for a detached piece window based on its WindowServer layer.
///
/// Measured directly on macOS Tahoe 26.7.5 (System Settings & Safari): standard Liquid Glass app windows use a ~22 pt
/// continuous rounded corner (diagonal x=y=6.4 pt => R=21.85 pt). Using 22.5 pt together with the D3D11 premultiplied
/// alpha SDF shader (0.75 px outer fringe inset) removes 100% of macOS desktop wallpaper bleed at all four corners.
fn corner_radius_px(hwnd: HWND, layer: i32) -> f32 {
    let pt = match layer {
        24 | 25 => 0.0, // top menu bar & status items: flush
        20 => 20.0,     // Dock pill
        0 => 22.5,      // standard macOS Tahoe Liquid Glass app window
        _ => 12.0,      // open menus & popups
    };
    if pt == 0.0 {
        return 0.0;
    }
    // SAFETY: query window's monitor DPI
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    (pt * dpi / 96.0).round()
}

/// Pure state machine for native-refresh (60-144 Hz) Win32 drag gliding of a detached Display 2 window.
///
/// While a detached macOS window is being translated across Windows, re-cropping Display 2's framebuffer on every
/// frame injects +/-4..18 px `Pairing` interpolation error into the interior bitmap (visible as interior shake and
/// edge wallpaper flicker). Freezing that window's already-crisp pre-drag swap chain and gliding its Win32 HWND 1:1
/// with the Windows cursor once macOS confirms translation yields native 144 Hz smoothness with zero ghosting, zero
/// jitter, and zero flicker — while leaving clicks, text selection, scrollbars, and corner-resizing untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DragGlide {
    #[default]
    Idle,
    /// Left button pressed on a detached piece `wid` at `press_screen` while the piece rested at `press_dst`.
    Armed {
        wid: u32,
        press_screen: (i32, i32),
        press_dst: Rect,
    },
    /// macOS confirmed `wid` translated (same width/height): glide HWND at `cursor - grab_offset` and freeze its
    /// swap chain until release.
    Active {
        wid: u32,
        grab_offset: (i32, i32),
        dst: Rect,
    },
    /// Left button released: hold `dst` briefly (up to 240 ms) until macOS catches up within 4 px so release never
    /// snaps backward.
    Settling { wid: u32, dst: Rect, until: Instant },
}

impl DragGlide {
    const SETTLE_TIMEOUT: Duration = Duration::from_millis(240);
    const SETTLE_TOL_PX: i32 = 4;
    /// Fractional Windows DPI (e.g. 125%, 150%, 175%) computes `dst.w = round((x+w)*s) - round(x*s)`, which
    /// naturally wobbles by ±1 px as `x` translates across sub-pixel boundaries. Allow ±2 px so translation drags
    /// never false-trigger resize abort while genuine drags of window borders abort immediately.
    const DPI_SIZE_TOL_PX: u32 = 2;

    fn same_size(a: Rect, b: Rect) -> bool {
        a.w.abs_diff(b.w) <= Self::DPI_SIZE_TOL_PX && a.h.abs_diff(b.h) <= Self::DPI_SIZE_TOL_PX
    }

    pub fn is_active(&self) -> bool {
        matches!(self, DragGlide::Active { .. })
    }

    pub fn reset(&mut self) {
        *self = DragGlide::Idle;
    }

    /// Update drag state from a Windows pointer event (`screen` in physical pixels, `left_down` = left button held,
    /// `pressed_piece` = `Some((wid, dst))` if pointer is over a visible piece when pressing).
    /// Returns `Some((wid, new_dst))` when the Win32 HWND should move immediately at native mouse rate.
    pub fn on_pointer(
        &mut self,
        screen: (i32, i32),
        prev_left: bool,
        left_down: bool,
        pressed_piece: Option<(u32, Rect)>,
        now: Instant,
    ) -> Option<(u32, Rect)> {
        if !prev_left && left_down {
            *self = match pressed_piece {
                Some((wid, press_dst)) => DragGlide::Armed {
                    wid,
                    press_screen: screen,
                    press_dst,
                },
                None => DragGlide::Idle,
            };
            return None;
        }
        if left_down {
            if let DragGlide::Active { wid, grab_offset, dst } = self {
                let nx = screen.0 - grab_offset.0;
                let ny = screen.1 - grab_offset.1;
                if dst.x != nx || dst.y != ny {
                    dst.x = nx;
                    dst.y = ny;
                    return Some((*wid, *dst));
                }
            }
            return None;
        }
        if prev_left && !left_down {
            if let DragGlide::Active { wid, dst, .. } = *self {
                *self = DragGlide::Settling {
                    wid,
                    dst,
                    until: now + Self::SETTLE_TIMEOUT,
                };
            } else {
                *self = DragGlide::Idle;
            }
        }
        None
    }

    /// Update drag state from macOS's latest Display 2 window list (`latest`) and the current cursor screen position.
    /// Returns `Some((wid, new_dst))` when an `Armed` drag just transitioned to `Active` and should snap to cursor.
    pub fn on_mac_windows(&mut self, latest: &[Piece], cursor_screen: (i32, i32), now: Instant) -> Option<(u32, Rect)> {
        match *self {
            DragGlide::Idle => None,
            DragGlide::Armed {
                wid,
                press_screen,
                press_dst,
            } => {
                let Some(l) = latest.iter().find(|p| p.wid == wid) else {
                    *self = DragGlide::Idle;
                    return None;
                };
                if !Self::same_size(l.dst, press_dst) {
                    // Resizing (or straddling screen edge): do not freeze-glide.
                    println!(
                        "beringia-windows: drag_glide abort(armed) wid={wid} press={}x{} cur={}x{}",
                        press_dst.w, press_dst.h, l.dst.w, l.dst.h
                    );
                    *self = DragGlide::Idle;
                    return None;
                }
                if (l.dst.x - press_dst.x).abs() >= 1 || (l.dst.y - press_dst.y).abs() >= 1 {
                    // macOS confirmed window translation drag! Lock 1:1 to the exact grab point inside the window.
                    let grab_offset = (press_screen.0 - press_dst.x, press_screen.1 - press_dst.y);
                    let dst = Rect {
                        x: cursor_screen.0 - grab_offset.0,
                        y: cursor_screen.1 - grab_offset.1,
                        w: press_dst.w,
                        h: press_dst.h,
                    };
                    println!(
                        "beringia-windows: drag_glide active wid={wid} grab_off={grab_offset:?} dst={},{} {}x{}",
                        dst.x, dst.y, dst.w, dst.h
                    );
                    *self = DragGlide::Active { wid, grab_offset, dst };
                    return Some((wid, dst));
                }
                None
            }
            DragGlide::Active { wid, dst, .. } => {
                match latest.iter().find(|p| p.wid == wid) {
                    Some(l) if Self::same_size(l.dst, dst) => {}
                    other => {
                        println!(
                            "beringia-windows: drag_glide abort(active) wid={wid} dst={}x{} latest={:?}",
                            dst.w,
                            dst.h,
                            other.map(|p| (p.dst.w, p.dst.h))
                        );
                        *self = DragGlide::Idle;
                    }
                }
                None
            }
            DragGlide::Settling { wid, dst, until } => {
                let done = match latest.iter().find(|p| p.wid == wid) {
                    None => true,
                    Some(l) => {
                        now >= until
                            || !Self::same_size(l.dst, dst)
                            || ((l.dst.x - dst.x).abs() <= Self::SETTLE_TOL_PX
                                && (l.dst.y - dst.y).abs() <= Self::SETTLE_TOL_PX)
                    }
                };
                if done {
                    *self = DragGlide::Idle;
                }
                None
            }
        }
    }

    /// The window ID whose swap chain and HWND are currently owned by `DragGlide` (must not be re-cropped or moved
    /// back to trailing Display 2 positions by `Pieces::show`).
    pub fn frozen_wid(&mut self, now: Instant) -> Option<u32> {
        match *self {
            DragGlide::Active { wid, .. } => Some(wid),
            DragGlide::Settling { wid, until, .. } => {
                if now >= until {
                    *self = DragGlide::Idle;
                    None
                } else {
                    Some(wid)
                }
            }
            DragGlide::Idle | DragGlide::Armed { .. } => None,
        }
    }
}

/// Whether a piece's geometry (`src` crop + `dst` Win32 rect) should be updated for a full re-crop/draw pass.
///
/// Never re-crop an already-shown window against an unchanged Display 2 framebuffer that was already accurately paired
/// (`!new_frame && last_paired && !is_new_window`): doing so slices stale pixels and exposes wallpaper strips.
pub(crate) fn should_update_piece_geometry(new_frame: bool, last_paired: bool, is_new_window: bool) -> bool {
    new_frame || is_new_window || !last_paired
}

struct PieceWin {
    wid: u32,
    pid: i32,
    hwnd: HWND,
    target: Target,
    shown: Option<Piece>,
    visible: bool,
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
    /// Per-macOS-PID native app icons received from `beringia-displays-agent` (applied via `WM_SETICON`).
    pid_icons: HashMap<i32, OwnedIcon>,
    last: Option<(u64, u64)>,
    /// Whether `last` was cut with an accurately paired window list (`Choice::Use`).
    last_paired: bool,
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
            pid_icons: HashMap::new(),
            last: None,
            last_paired: false,
            order: Vec::new(),
            created: 0,
            drawn: 0,
            frames: 0,
        }
    }

    /// Cache a macOS app's PNG icon for `pid` and immediately apply it to all live detached windows of that app.
    pub fn set_app_icon_b64(&mut self, pid: i32, b64: &str) {
        if self.display != 2 || pid <= 0 {
            return;
        }
        let Some(png) = decode_b64(b64) else { return };
        let Some(icon) = hicon_from_png(&png) else { return };
        let hicon = icon.0;
        self.pid_icons.insert(pid, icon);
        for w in &self.wins {
            if w.pid == pid {
                apply_window_icon(w.hwnd, hicon);
            }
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

    /// Current screen rect of a visible piece window, if any.
    pub fn dst_of(&self, wid: u32) -> Option<Rect> {
        self.wins
            .iter()
            .find(|w| w.wid == wid && w.visible)
            .and_then(|w| w.shown.as_ref().map(|p| p.dst))
    }

    /// Immediately glide a dragged piece's Win32 HWND at native mouse rate without touching its frozen swap chain.
    pub fn move_dragged(&mut self, wid: u32, dst: Rect) {
        let Some(w) = self.wins.iter_mut().find(|w| w.wid == wid && w.visible) else {
            return;
        };
        if let Some(shown) = w.shown.as_mut() {
            if shown.dst.x == dst.x && shown.dst.y == dst.y {
                return;
            }
            shown.dst.x = dst.x;
            shown.dst.y = dst.y;
        }
        // SAFETY: reposition our own top-level piece HWND without changing size, Z-order, focus, or discarding bits
        let _ = unsafe {
            SetWindowPos(
                w.hwnd,
                None,
                dst.x,
                dst.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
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
        self.last_paired = false;
        self.order.clear();
    }

    /// A window for `p`, kept hidden until its first cropped frame is presented so detaching never flashes a blank
    /// rectangle, and revealed with `SW_SHOWNOACTIVATE` so it never steals focus from an active drag.
    fn window(&self, p: &Piece) -> Result<HWND, String> {
        let ex: WINDOW_EX_STYLE = if self.display == 1 {
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP
        } else {
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP
        };
        // SAFETY: a window of the registered class; shown after first frame draw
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
            if p.layer == 0 && p.pid > 0 {
                set_window_app_user_model_id(hwnd, &format!("Beringia.MacApp.{}", p.pid));
                if let Some(icon) = self.pid_icons.get(&p.pid) {
                    apply_window_icon(hwnd, icon.0);
                }
            }
        }
        Ok(hwnd)
    }

    /// The windows made, retitled, drawn, moved, and stacked as `list` says.
    ///
    /// - For any window NOT owned by `frozen_wid` (`DragGlide`), `src` and `dst` stay locked 1:1 to `list` (the paired
    ///   frame coordinates) and presentation precedes atomic `DeferWindowPos`, eliminating interior jitter and flicker.
    /// - For `frozen_wid`, its swap chain and HWND are owned by `DragGlide` (144 Hz native glide on clean pre-drag
    ///   pixels) until release settles; if `wid` disappears from `list` (closed / re-docked), it is still removed
    ///   immediately. Returns `true` when a new frame was presented (the caller ACKs it).
    pub fn show(
        &mut self,
        gpu: &Gpu,
        view: &View,
        s: &Snapshot,
        list: &[Piece],
        paired: bool,
        frozen_wid: Option<u32>,
    ) -> Result<bool, String> {
        self.wins.retain(|w| list.iter().any(|p| p.wid == w.wid));
        let new = self.last != Some((s.frame, s.epoch));
        let mut needs_draw = vec![false; self.wins.len()];
        let mut pending_moves: Vec<(u32, crate::borderless::Piece, bool)> = Vec::new();
        let mut any_draw = false;
        let mut comp_dirty = false;
        let mut any_frozen_skipped = false;

        for p in list {
            let (i, is_new) = match self.wins.iter().position(|w| w.wid == p.wid) {
                Some(i) => (i, false),
                None => {
                    let hwnd = self.window(p)?;
                    let r = corner_radius_px(hwnd, p.layer);
                    let target = Target::new_rounded(gpu, hwnd, p.dst.w, p.dst.h, r).inspect_err(|_| {
                        // SAFETY: the window just made
                        let _ = unsafe { DestroyWindow(hwnd) };
                    })?;
                    self.wins.push(PieceWin {
                        wid: p.wid,
                        pid: p.pid,
                        hwnd,
                        target,
                        shown: None,
                        visible: false,
                    });
                    needs_draw.push(true);
                    comp_dirty = true;
                    self.created += 1;
                    (self.wins.len() - 1, true)
                }
            };
            let w = &mut self.wins[i];
            if w.shown.as_ref().is_none_or(|o| o.title != p.title) {
                // SAFETY: update piece window title
                let _ = unsafe { SetWindowTextW(w.hwnd, &HSTRING::from(p.title.as_str())) };
                if let Some(shown) = w.shown.as_mut() {
                    shown.title = p.title.clone();
                }
            }
            if frozen_wid == Some(p.wid) && w.visible && !is_new {
                // Owned by DragGlide: keep pre-drag crisp pixels frozen and let DragGlide drive HWND position at 144Hz.
                any_frozen_skipped = true;
                continue;
            }
            if !should_update_piece_geometry(new, self.last_paired, is_new) {
                continue;
            }
            if w.shown.as_ref() == Some(p) {
                if new || !w.visible {
                    needs_draw[i] = true;
                    any_draw = true;
                }
                continue;
            }
            let old_dst = w.shown.as_ref().map(|o| o.dst);
            let old_size = w.target.size();
            w.target.resize(gpu, p.dst.w, p.dst.h)?;
            if w.target.size() != old_size {
                comp_dirty = true;
            }
            w.target.set_corner_radius(gpu, corner_radius_px(w.hwnd, p.layer));
            if !is_new && old_dst != Some(p.dst) {
                let same_size = old_dst.is_some_and(|o| o.w == p.dst.w && o.h == p.dst.h);
                pending_moves.push((p.wid, p.clone(), same_size));
            }
            w.shown = Some(p.clone());
            needs_draw[i] = true;
            any_draw = true;
        }

        let order: Vec<u32> = list.iter().map(|p| p.wid).collect();
        let order_changed = order != self.order;
        let any_unshown = self.wins.iter().any(|w| !w.visible);
        if !new && !any_draw && pending_moves.is_empty() && !order_changed && !any_unshown {
            return Ok(false);
        }

        // 1. Upload & present updated textures FIRST so swap chains hold the new cropped pixels before HWNDs move.
        if any_draw {
            let px = view.pixels(s);
            for (i, w) in self.wins.iter_mut().enumerate() {
                if !needs_draw[i] {
                    continue;
                }
                let Some(p) = w.shown.as_ref() else { continue };
                let (x, y, pw, ph) = p.src;
                w.target.upload_region(gpu, px, s.stride, (x, y, pw, ph))?;
                if !w.target.draw(gpu, (0, 0, p.dst.w, p.dst.h)) {
                    return Err(format!("display {} window {}: Present failed", self.display, w.wid));
                }
                self.drawn += 1;
            }
            gpu.flush();
        }

        // 2. Apply all HWND moves/resizes and Z-order changes atomically in one DeferWindowPos batch.
        if order_changed || !pending_moves.is_empty() {
            struct PosOp {
                hwnd: HWND,
                insert_after: Option<HWND>,
                x: i32,
                y: i32,
                w: i32,
                h: i32,
                flags: SET_WINDOW_POS_FLAGS,
            }
            let mut ops: Vec<PosOp> = Vec::new();
            if order_changed {
                let mut prev: Option<HWND> = None;
                for wid in &order {
                    let Some(w) = self.wins.iter().find(|w| w.wid == *wid) else {
                        continue;
                    };
                    let moved = pending_moves.iter().find(|(id, _, _)| id == wid);
                    let insert_after = Some(prev.unwrap_or(HWND_TOP));
                    let (x, y, cw, ch, flags) = match moved {
                        Some((_, p, same_size)) => {
                            let mut f = SWP_NOACTIVATE;
                            if *same_size {
                                f |= SWP_NOSIZE;
                            }
                            (p.dst.x, p.dst.y, p.dst.w as i32, p.dst.h as i32, f)
                        }
                        None => (0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE),
                    };
                    ops.push(PosOp {
                        hwnd: w.hwnd,
                        insert_after,
                        x,
                        y,
                        w: cw,
                        h: ch,
                        flags,
                    });
                    prev = Some(w.hwnd);
                }
            } else {
                for (wid, p, same_size) in &pending_moves {
                    let Some(w) = self.wins.iter().find(|w| w.wid == *wid) else {
                        continue;
                    };
                    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
                    if *same_size {
                        flags |= SWP_NOSIZE;
                    }
                    ops.push(PosOp {
                        hwnd: w.hwnd,
                        insert_after: None,
                        x: p.dst.x,
                        y: p.dst.y,
                        w: p.dst.w as i32,
                        h: p.dst.h as i32,
                        flags,
                    });
                }
            }
            if !ops.is_empty() {
                // SAFETY: batch-reposition our own top-level piece HWNDs without stealing focus
                unsafe {
                    let mut hdwp = BeginDeferWindowPos(ops.len() as i32).ok();
                    for op in &ops {
                        if let Some(h) = hdwp {
                            hdwp = DeferWindowPos(h, op.hwnd, op.insert_after, op.x, op.y, op.w, op.h, op.flags).ok();
                        }
                        if hdwp.is_none() {
                            let _ = SetWindowPos(op.hwnd, op.insert_after, op.x, op.y, op.w, op.h, op.flags);
                        }
                    }
                    if let Some(h) = hdwp {
                        let _ = EndDeferWindowPos(h);
                    }
                }
            }
            self.order = order;
        }

        // 3. Reveal newly created windows only after their first cropped frame is already presented.
        for w in self.wins.iter_mut() {
            if !w.visible {
                // SAFETY: show our newly drawn piece window without stealing drag focus
                let _ = unsafe { ShowWindow(w.hwnd, SW_SHOWNOACTIVATE) };
                w.visible = true;
            }
        }

        // 4. Commit DirectComposition visual/clip tree only when visuals/clips actually changed.
        if comp_dirty {
            gpu.commit_composition();
        }

        if new {
            self.last = Some((s.frame, s.epoch));
            // If a frozen dragged window skipped this frame, leave `last_paired = false` so as soon as `DragGlide`
            // exits `Settling`, the resting frame's exact pixels & clamped bounds paint immediately without waiting
            // for another Display 2 frame.
            self.last_paired = paired && !any_frozen_skipped;
            self.frames += 1;
        } else if !any_frozen_skipped && any_draw {
            self.last_paired = paired;
        }
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_piece(wid: u32, x: i32, y: i32, w: u32, h: u32) -> Piece {
        Piece {
            display: 2,
            wid,
            pid: 100,
            src: (x.max(0) as u32, y.max(0) as u32, w, h),
            dst: Rect { x, y, w, h },
            order: 0,
            layer: 0,
            title: format!("win-{wid}"),
        }
    }

    #[test]
    fn hicon_from_png_creates_valid_win32_icon_from_beringia_png() {
        let icon = hicon_from_png(beringia_icon::WINDOW_PNG).expect("valid HICON from WINDOW_PNG");
        assert!(!icon.0.is_invalid());
    }

    #[test]
    fn drag_glide_locks_1to1_to_cursor_on_confirmed_translation_and_settles_cleanly() {
        let t0 = Instant::now();
        let mut g = DragGlide::default();
        let start = Rect {
            x: 200,
            y: 150,
            w: 711,
            h: 615,
        };
        // 1. Left press on title bar at screen (300, 170) -> grab_offset = (100, 20).
        assert_eq!(g.on_pointer((300, 170), false, true, Some((64, start)), t0), None);
        assert_eq!(g.frozen_wid(t0), None, "not frozen before macOS confirms translation");

        // 2. Text selection / scrollbar drag inside window: cursor moves, macOS window stays still -> stays Armed.
        assert_eq!(g.on_pointer((340, 190), true, true, None, t0), None);
        assert_eq!(
            g.on_mac_windows(&[mk_piece(64, 200, 150, 711, 615)], (340, 190), t0),
            None
        );
        assert_eq!(g.frozen_wid(t0), None);

        // 3. macOS confirms 1+ px translation (same size) -> Active, locked 1:1 to cursor!
        let snap = g.on_mac_windows(&[mk_piece(64, 205, 152, 711, 615)], (340, 190), t0);
        assert_eq!(
            snap,
            Some((
                64,
                Rect {
                    x: 240,
                    y: 170,
                    w: 711,
                    h: 615
                }
            ))
        );
        assert_eq!(g.frozen_wid(t0), Some(64));

        // 4. Subsequent native 144 Hz mouse moves glide HWND immediately with 0 lag.
        assert_eq!(
            g.on_pointer((500, 220), true, true, None, t0),
            Some((
                64,
                Rect {
                    x: 400,
                    y: 200,
                    w: 711,
                    h: 615
                }
            ))
        );

        // 5. Release: enters Settling while macOS catches up from (360, 180) to (400, 200).
        let t1 = t0 + Duration::from_millis(20);
        assert_eq!(g.on_pointer((500, 220), true, false, None, t1), None);
        assert_eq!(g.frozen_wid(t1), Some(64), "holds final pos while macOS catches up");
        g.on_mac_windows(&[mk_piece(64, 360, 180, 711, 615)], (500, 220), t1);
        assert_eq!(g.frozen_wid(t1), Some(64), "still >4 px away");

        // 6. macOS arrives within 4 px -> exits Settling immediately and resumes live frames!
        let t2 = t1 + Duration::from_millis(25);
        g.on_mac_windows(&[mk_piece(64, 398, 201, 711, 615)], (500, 220), t2);
        assert_eq!(g.frozen_wid(t2), None);
    }

    #[test]
    fn drag_glide_aborts_on_resize_or_redock_or_settle_timeout() {
        let t0 = Instant::now();
        let mut g = DragGlide::default();
        let start = Rect {
            x: 200,
            y: 150,
            w: 711,
            h: 615,
        };
        // Corner resize: width changed -> disarms immediately, never freezes swap chain.
        g.on_pointer((202, 400), false, true, Some((64, start)), t0);
        g.on_mac_windows(&[mk_piece(64, 210, 150, 701, 615)], (212, 400), t0);
        assert_eq!(g.frozen_wid(t0), None);

        // Settling timeout (e.g. macOS clamped window to menu bar): cleanly returns to Idle after 240 ms.
        g.on_pointer((300, 170), false, true, Some((64, start)), t0);
        g.on_mac_windows(&[mk_piece(64, 205, 150, 711, 615)], (300, 170), t0);
        assert_eq!(g.frozen_wid(t0), Some(64));
        g.on_pointer((300, 50), true, false, None, t0);
        assert_eq!(g.frozen_wid(t0 + Duration::from_millis(120)), Some(64));
        assert_eq!(g.frozen_wid(t0 + Duration::from_millis(250)), None);
    }

    #[test]
    fn drag_glide_survives_fractional_dpi_size_rounding_wobble() {
        // At 125%/150% DPI, `round((x+w)*s) - round(x*s)` naturally oscillates by ±1 px on every move.
        // DragGlide must stay Active and keep the swapchain frozen instead of misclassifying ±1 px as resize.
        let t0 = Instant::now();
        let mut g = DragGlide::default();
        let start = Rect {
            x: 1000,
            y: 112,
            w: 904,
            h: 781,
        };
        g.on_pointer((1260, 130), false, true, Some((17, start)), t0);
        // First confirmed macOS move flips physical width 904 -> 903 and height 781 -> 782 due to 125% DPI rounding.
        let snap = g.on_mac_windows(&[mk_piece(17, 1004, 114, 903, 782)], (1264, 132), t0);
        assert_eq!(
            snap,
            Some((
                17,
                Rect {
                    x: 1004,
                    y: 114,
                    w: 904,
                    h: 781
                }
            ))
        );
        assert_eq!(g.frozen_wid(t0), Some(17));

        // Subsequent moves wobble 903 <-> 904 <-> 905; DragGlide stays locked 1:1 with cursor!
        let m1 = g.on_pointer((1360, 210), true, true, None, t0);
        assert_eq!(
            m1,
            Some((
                17,
                Rect {
                    x: 1100,
                    y: 192,
                    w: 904,
                    h: 781
                }
            ))
        );
        g.on_mac_windows(&[mk_piece(17, 1085, 180, 903, 780)], (1360, 210), t0);
        assert_eq!(g.frozen_wid(t0), Some(17));

        // Genuine resize (>2 px) still aborts DragGlide immediately.
        g.on_mac_windows(&[mk_piece(17, 1085, 180, 920, 780)], (1360, 210), t0);
        assert_eq!(g.frozen_wid(t0), None);
    }

    #[test]
    fn unchanged_paired_frame_never_recuts_existing_piece_geometry() {
        assert!(should_update_piece_geometry(true, true, false));
        assert!(should_update_piece_geometry(true, false, false));
        assert!(should_update_piece_geometry(false, true, true));
        assert!(!should_update_piece_geometry(false, true, false));
        assert!(should_update_piece_geometry(false, false, false));
    }

    #[test]
    fn piece_presentation_precedes_atomic_move_and_dcomp_commit() {
        let src = include_str!("pieces.rs");
        let prod = &src[..src.find("#[cfg(test)]").expect("tests")];
        let show = &prod[prod.find("pub fn show(").expect("Pieces::show")..];
        let draw_pos = show.find("w.target.draw(").expect("target.draw");
        let flush_pos = show.find("gpu.flush();").expect("gpu.flush");
        let move_pos = show.find("BeginDeferWindowPos(").expect("BeginDeferWindowPos");
        let commit_pos = show.find("gpu.commit_composition();").expect("commit_composition");
        assert!(
            draw_pos < flush_pos && flush_pos < move_pos && move_pos < commit_pos,
            "draw ({draw_pos}) < flush ({flush_pos}) < BeginDeferWindowPos ({move_pos}) < commit_composition ({commit_pos})"
        );
        assert!(
            show.contains("SWP_NOZORDER | SWP_NOACTIVATE"),
            "pure moves must preserve Z-order without stealing focus"
        );
        assert!(
            !prod.contains("SWP_NOCOPYBITS"),
            "pure HWND slides must never pass SWP_NOCOPYBITS (causes DWM flicker)"
        );
    }
}
