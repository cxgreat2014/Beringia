// SPDX-License-Identifier: GPL-2.0-only
//! Where macOS's two displays sit in its global space, and how their points map to Windows pixels (the user's option
//! B, 2026-12-14: docs/superpowers/plans/2026-12-13-borderless-windows.md, "方案 B").
//!
//! macOS keeps displays edge to edge and refuses overlap (two research boots, runs 20261214-232734 and -233716), so
//! display 2 cannot lie under the desktop window. Instead:
//!   - display 1 is shown in the desktop window: a display 1 point m is the Windows pixel desktop.origin + (m - d1) *
//!     scale;
//!   - display 2 is as large as the Windows virtual screen and stands for all of it: a display 2 point m is the
//!     Windows pixel win_virtual.origin + (m - d2) * scale;
//!   - both modes: display 1 is main at (0, 0) and display 2 adjacent to its right, at (d1_w, 0). Display 2 is not
//!     made main in the windows-only mode: WindowServer then draws the main display another way and the device gets
//!     no picture of it (runq 20261215-011807; the user's option A, 2026-12-15).
//!   - windows-only: the desktop window is hidden and a notional desktop ([`notional_desktop`]: display 1's size at
//!     the work area's top left) stands in for it, so that display 1's points still have a Windows place: the agent
//!     moves display 1's windows to display 2 at it, and the menus left on display 1 are shown from there.
//!
//! scale = dpi / 96 (the desktop window's monitor) for both. A window that crosses the desktop window's edge is moved
//! between the displays to the point that keeps its place on the Windows screen ([`d1_to_d2`], [`d2_to_d1`]).

/// A rectangle; for Windows, physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && ((x - self.x) as i64) < self.w as i64 && ((y - self.y) as i64) < self.h as i64
    }
}

/// The mode the two displays serve: borderless (a desktop window and windows of their own) or windows-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Borderless,
    Windows,
}

/// What the arrangement depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inputs {
    /// The Windows virtual screen, physical pixels.
    pub win_virtual: Rect,
    /// The desktop window's client area, physical pixels; in the windows-only mode the notional desktop.
    pub desktop: Rect,
    /// The DPI of the desktop window's monitor (96 = 100%).
    pub dpi: u32,
    /// Display 1's mode, macOS points.
    pub d1_w: u32,
    pub d1_h: u32,
    pub mode: Mode,
}

/// The two displays' origins in macOS's global space (points), display 2's size, and Windows pixels per point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrangement {
    pub d2_w: u32,
    pub d2_h: u32,
    pub d2_x: i32,
    pub d2_y: i32,
    pub d1_x: i32,
    pub d1_y: i32,
    pub scale: f64,
}

/// The windows-only mode's stand-in for the desktop window: display 1 (`d1_w` x `d1_h` points) at `dpi`, at the
/// top left of `work` (the primary monitor's work area, physical pixels).
pub fn notional_desktop(work: Rect, dpi: u32, d1_w: u32, d1_h: u32) -> Rect {
    let px = |v: u32| (v as u64 * dpi as u64).div_ceil(96) as u32;
    Rect {
        x: work.x,
        y: work.y,
        w: px(d1_w),
        h: px(d1_h),
    }
}

/// None when the inputs cannot hold: no DPI, an empty Windows screen, or no display 1 mode.
pub fn arrange(i: &Inputs) -> Option<Arrangement> {
    if i.dpi == 0 || i.win_virtual.is_empty() || i.d1_w == 0 || i.d1_h == 0 {
        return None;
    }
    let scale = i.dpi as f64 / 96.0;
    let d2_w = (i.win_virtual.w as f64 / scale).ceil() as u32;
    let d2_h = (i.win_virtual.h as f64 / scale).ceil() as u32;
    Some(Arrangement {
        d2_w,
        d2_h,
        d2_x: i.d1_w as i32,
        d2_y: 0,
        d1_x: 0,
        d1_y: 0,
        scale,
    })
}

fn to_win(origin: (i32, i32), at: (i32, i32), s: f64, mx: f64, my: f64) -> (i32, i32) {
    (
        (origin.0 as f64 + (mx - at.0 as f64) * s).round() as i32,
        (origin.1 as f64 + (my - at.1 as f64) * s).round() as i32,
    )
}

fn to_mac(origin: (i32, i32), at: (i32, i32), s: f64, wx: i32, wy: i32) -> (f64, f64) {
    (
        at.0 as f64 + (wx - origin.0) as f64 / s,
        at.1 as f64 + (wy - origin.1) as f64 / s,
    )
}

/// Actual Windows pixels per macOS point for display 1's rendered rectangle `i.desktop`.
/// Matches `(a.scale, a.scale)` when the desktop window is sized 1:1 with `d1_w x d1_h` at `dpi`, and stays exact
/// whenever display 1 is letterboxed/scaled inside the desktop window (e.g. during manual resize or before dynamic
/// guest resize completes).
fn d1_scale(i: &Inputs, a: &Arrangement) -> (f64, f64) {
    if i.desktop.is_empty() || i.d1_w == 0 || i.d1_h == 0 {
        (a.scale, a.scale)
    } else {
        (i.desktop.w as f64 / i.d1_w as f64, i.desktop.h as f64 / i.d1_h as f64)
    }
}

/// A display 1 point (macOS global) to the Windows pixel the desktop window shows it at.
pub fn d1_to_win(i: &Inputs, a: &Arrangement, mx: f64, my: f64) -> (i32, i32) {
    let (sx, sy) = d1_scale(i, a);
    (
        (i.desktop.x as f64 + (mx - a.d1_x as f64) * sx).round() as i32,
        (i.desktop.y as f64 + (my - a.d1_y as f64) * sy).round() as i32,
    )
}

/// A Windows pixel in the desktop window to the display 1 point under it.
pub fn win_to_d1(i: &Inputs, a: &Arrangement, wx: i32, wy: i32) -> (f64, f64) {
    let (sx, sy) = d1_scale(i, a);
    (
        a.d1_x as f64 + (wx - i.desktop.x) as f64 / sx,
        a.d1_y as f64 + (wy - i.desktop.y) as f64 / sy,
    )
}

/// A display 2 point (macOS global) to the Windows pixel it stands for.
pub fn d2_to_win(i: &Inputs, a: &Arrangement, mx: f64, my: f64) -> (i32, i32) {
    to_win((i.win_virtual.x, i.win_virtual.y), (a.d2_x, a.d2_y), a.scale, mx, my)
}

/// A Windows pixel to the display 2 point that stands for it.
pub fn win_to_d2(i: &Inputs, a: &Arrangement, wx: i32, wy: i32) -> (f64, f64) {
    to_mac((i.win_virtual.x, i.win_virtual.y), (a.d2_x, a.d2_y), a.scale, wx, wy)
}

/// Where a window at display 1 point (mx, my) goes on display 2 so that it stays at the same Windows pixel.
pub fn d1_to_d2(i: &Inputs, a: &Arrangement, mx: f64, my: f64) -> (f64, f64) {
    let (wx, wy) = d1_to_win(i, a, mx, my);
    win_to_d2(i, a, wx, wy)
}

/// Where a window at display 2 point (mx, my) goes on display 1 so that it stays at the same Windows pixel.
pub fn d2_to_d1(i: &Inputs, a: &Arrangement, mx: f64, my: f64) -> (f64, f64) {
    let (wx, wy) = d2_to_win(i, a, mx, my);
    win_to_d1(i, a, wx, wy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    fn inputs(v: Rect, d: Rect, dpi: u32) -> Inputs {
        Inputs {
            win_virtual: v,
            desktop: d,
            dpi,
            mode: Mode::Borderless,
            d1_w: 1280,
            d1_h: 800,
        }
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn layout_puts_d2_beside_display_1() {
        let a = arrange(&inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 96)).unwrap();
        assert_eq!((a.d2_w, a.d2_h, a.d2_x, a.d2_y), (2560, 1440, 1280, 0));
        assert_eq!((a.d1_x, a.d1_y), (0, 0));
        assert_eq!(a.scale, 1.0);
    }

    #[test]
    fn layout_scales_with_windows_dpi() {
        let i = inputs(r(0, 0, 2560, 1440), r(100, 100, 1920, 1200), 144);
        let a = arrange(&i).unwrap();
        assert_eq!(a.scale, 1.5);
        assert_eq!((a.d2_w, a.d2_h), (1707, 960));
        assert!(close(win_to_d1(&i, &a, 250, 400), (100.0, 200.0)));
        assert!(close(win_to_d2(&i, &a, 300, 450), (1280.0 + 200.0, 300.0)));
    }

    #[test]
    fn layout_covers_negative_virtual_screen() {
        let i = inputs(r(-1920, 0, 4480, 1440), r(0, 0, 1280, 800), 96);
        let a = arrange(&i).unwrap();
        assert_eq!(a.d2_w, 4480);
        assert_eq!(d2_to_win(&i, &a, 1280.0, 0.0), (-1920, 0));
        assert_eq!(d2_to_win(&i, &a, 1280.0 + 1920.0, 10.0), (0, 10));
    }

    #[test]
    fn crossing_keeps_the_screen_place() {
        for i in [
            inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 96),
            inputs(r(0, 0, 2560, 1440), r(100, 100, 1920, 1200), 144),
            inputs(r(-1920, 0, 4480, 1440), r(0, 0, 1280, 800), 96),
        ] {
            let a = arrange(&i).unwrap();
            // a window at display 1 (1000, 200), crossing the desktop window's right edge
            let to = d1_to_d2(&i, &a, 1000.0, 200.0);
            assert_eq!(d2_to_win(&i, &a, to.0, to.1), d1_to_win(&i, &a, 1000.0, 200.0), "{i:?}");
            let back = d2_to_d1(&i, &a, to.0, to.1);
            assert!(
                (back.0 - 1000.0).abs() < 1.0 && (back.1 - 200.0).abs() < 1.0,
                "{i:?} {back:?}"
            );
        }
        // concrete: the desktop at (100, 100), 100%: display 1 (1000, 200) is Windows (1100, 300) = display 2 (2380, 300)
        let i = inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 96);
        let a = arrange(&i).unwrap();
        assert!(close(d1_to_d2(&i, &a, 1000.0, 200.0), (2380.0, 300.0)));
    }

    #[test]
    fn mac_win_round_trip() {
        for i in [
            inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 96),
            inputs(r(0, 0, 2560, 1440), r(100, 100, 1920, 1200), 144),
            inputs(r(-1920, 0, 4480, 1440), r(0, 0, 1280, 800), 96),
        ] {
            let a = arrange(&i).unwrap();
            for k in 0..50 {
                let (mx, my) = (a.d2_x as f64 + k as f64 * 37.3, k as f64 * 19.7);
                let (wx, wy) = d2_to_win(&i, &a, mx, my);
                let (bx, by) = win_to_d2(&i, &a, wx, wy);
                assert!(
                    (bx - mx).abs() < 1.0 && (by - my).abs() < 1.0,
                    "d2 {i:?} ({mx},{my}) -> ({bx},{by})"
                );
                let (mx, my) = (k as f64 * 23.1, k as f64 * 15.9);
                let (wx, wy) = d1_to_win(&i, &a, mx, my);
                let (bx, by) = win_to_d1(&i, &a, wx, wy);
                assert!(
                    (bx - mx).abs() < 1.0 && (by - my).abs() < 1.0,
                    "d1 {i:?} ({mx},{my}) -> ({bx},{by})"
                );
            }
        }
    }

    #[test]
    fn windows_only_is_the_borderless_arrangement() {
        let b = inputs(r(0, 0, 2560, 1440), r(0, 0, 1280, 800), 96);
        let w = Inputs {
            mode: Mode::Windows,
            ..b
        };
        let (ab, aw) = (arrange(&b).unwrap(), arrange(&w).unwrap());
        assert_eq!(ab, aw);
        assert_eq!((aw.d1_x, aw.d1_y, aw.d2_x, aw.d2_y), (0, 0, 1280, 0));
    }

    #[test]
    fn scaled_desktop_window_maps_cursor_and_cross_display_accurately() {
        // Maximized 2560x1345 client area at 125% DPI showing a 1280x800 guest letterboxed to 2152x1345 at x=204, y=35.
        let i = Inputs {
            win_virtual: r(0, 0, 2560, 1440),
            desktop: r(204, 35, 2152, 1345),
            dpi: 120,
            d1_w: 1280,
            d1_h: 800,
            mode: Mode::Borderless,
        };
        let a = arrange(&i).unwrap();
        assert!(close(win_to_d1(&i, &a, 204, 35), (0.0, 0.0)));
        // Visual (100, 100) on 1280x800 occupies 100 * (2152/1280) ≈ 168.125 physical px from desktop origin.
        let (mx, my) = win_to_d1(&i, &a, 204 + 168, 35 + 168);
        assert!((mx - 100.0).abs() < 0.5 && (my - 100.0).abs() < 0.5, "got ({mx}, {my})");
        assert!(close(win_to_d1(&i, &a, 204 + 2152, 35 + 1345), (1280.0, 800.0)));
        // Round-trip d1 <-> win and cross-display d1 -> d2 -> win consistency.
        let (wx, wy) = d1_to_win(&i, &a, 640.0, 400.0);
        assert_eq!((wx, wy), (204 + 1076, 35 + 673));
        let d2 = d1_to_d2(&i, &a, 640.0, 400.0);
        assert_eq!(d2_to_win(&i, &a, d2.0, d2.1), (wx, wy));
    }

    #[test]
    fn the_notional_desktop_is_display_1_at_the_work_area() {
        assert_eq!(
            notional_desktop(r(0, 0, 2560, 1400), 144, 1280, 800),
            r(0, 0, 1920, 1200)
        );
    }

    #[test]
    fn a_left_secondary_monitor_keeps_the_notional_desktop_on_the_primary() {
        let d = notional_desktop(r(0, 0, 1920, 1040), 96, 1280, 800);
        let i = Inputs {
            mode: Mode::Windows,
            ..inputs(r(-1920, 0, 3840, 1080), d, 96)
        };
        let a = arrange(&i).unwrap();
        assert!(close(d1_to_d2(&i, &a, 100.0, 100.0), (1280.0 + 1920.0 + 100.0, 100.0)));
    }

    #[test]
    fn rejects_zero_dpi_and_empty_screen() {
        assert!(arrange(&inputs(r(0, 0, 2560, 1440), r(0, 0, 1280, 800), 0)).is_none());
        assert!(arrange(&inputs(r(0, 0, 0, 1440), r(0, 0, 1280, 800), 96)).is_none());
    }

    #[test]
    fn rect_contains_its_edges_right() {
        let d = r(100, 100, 1280, 800);
        assert!(d.contains(100, 100) && d.contains(1379, 899));
        assert!(!d.contains(1380, 500) && !d.contains(99, 500) && !d.contains(500, 900));
    }
}
