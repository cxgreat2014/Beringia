// SPDX-License-Identifier: GPL-2.0-only
//! Where display 2 sits in macOS's global space, and how a Windows pixel maps to a macOS point.
//!
//! The anchor is the Windows point that is macOS's (0, 0): the desktop window's client area's top left (borderless, where
//! display 1 is shown in that window), or the Windows virtual screen's top left (windows-only, no desktop window).
//! A Windows pixel W is the macOS point (W - anchor) / scale, scale = dpi / 96 (the desktop window's monitor). Display 2
//! covers the whole Windows virtual screen (every monitor, origins that may be negative), so a macOS window moved
//! anywhere over Windows lands on it.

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
}

/// What the arrangement depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inputs {
    /// The Windows virtual screen, physical pixels.
    pub win_virtual: Rect,
    /// The desktop window's client area, physical pixels; empty in the windows-only mode.
    pub desktop: Rect,
    /// The DPI of the desktop window's monitor (96 = 100%).
    pub dpi: u32,
    /// Display 1's mode, macOS points.
    pub d1_w: u32,
    pub d1_h: u32,
}

/// Display 2's size and origin in macOS's global space (points), and the Windows pixels per point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrangement {
    pub d2_w: u32,
    pub d2_h: u32,
    pub d2_x: i32,
    pub d2_y: i32,
    pub scale: f64,
}

fn anchor(i: &Inputs) -> (i32, i32) {
    if i.desktop.is_empty() {
        (i.win_virtual.x, i.win_virtual.y)
    } else {
        (i.desktop.x, i.desktop.y)
    }
}

/// None when the inputs cannot hold: no DPI, an empty Windows screen, or no display 1 mode.
pub fn arrange(i: &Inputs) -> Option<Arrangement> {
    if i.dpi == 0 || i.win_virtual.is_empty() || i.d1_w == 0 || i.d1_h == 0 {
        return None;
    }
    let scale = i.dpi as f64 / 96.0;
    let (ax, ay) = anchor(i);
    Some(Arrangement {
        d2_w: (i.win_virtual.w as f64 / scale).ceil() as u32,
        d2_h: (i.win_virtual.h as f64 / scale).ceil() as u32,
        d2_x: ((i.win_virtual.x - ax) as f64 / scale).round() as i32,
        d2_y: ((i.win_virtual.y - ay) as f64 / scale).round() as i32,
        scale,
    })
}

/// A macOS global point to the Windows pixel it is shown at.
pub fn mac_to_win(i: &Inputs, a: &Arrangement, mx: f64, my: f64) -> (i32, i32) {
    let (ax, ay) = anchor(i);
    (
        (ax as f64 + mx * a.scale).round() as i32,
        (ay as f64 + my * a.scale).round() as i32,
    )
}

/// A Windows pixel to the macOS global point under it.
pub fn win_to_mac(i: &Inputs, a: &Arrangement, wx: i32, wy: i32) -> (f64, f64) {
    let (ax, ay) = anchor(i);
    ((wx - ax) as f64 / a.scale, (wy - ay) as f64 / a.scale)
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
            d1_w: 1280,
            d1_h: 800,
        }
    }

    #[test]
    fn layout_puts_d2_over_the_whole_windows_screen() {
        let a = arrange(&inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 96)).unwrap();
        assert_eq!((a.d2_w, a.d2_h, a.d2_x, a.d2_y), (2560, 1440, -100, -100));
        assert_eq!(a.scale, 1.0);
    }

    #[test]
    fn layout_scales_with_windows_dpi() {
        let i = inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 144);
        let a = arrange(&i).unwrap();
        assert_eq!(a.scale, 1.5);
        assert_eq!((a.d2_w, a.d2_h), (1707, 960));
        assert_eq!(win_to_mac(&i, &a, 250, 400), (100.0, 200.0));
    }

    #[test]
    fn layout_covers_negative_virtual_screen() {
        let a = arrange(&inputs(r(-1920, 0, 4480, 1440), r(0, 0, 1280, 800), 96)).unwrap();
        assert_eq!(a.d2_x, -1920);
        assert_eq!(a.d2_w, 4480);
    }

    #[test]
    fn mac_win_round_trip() {
        for i in [
            inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 96),
            inputs(r(0, 0, 2560, 1440), r(100, 100, 1280, 800), 144),
            inputs(r(-1920, 0, 4480, 1440), r(0, 0, 1280, 800), 96),
        ] {
            let a = arrange(&i).unwrap();
            for k in 0..50 {
                let (mx, my) = (a.d2_x as f64 + k as f64 * 37.3, a.d2_y as f64 + k as f64 * 19.7);
                let (wx, wy) = mac_to_win(&i, &a, mx, my);
                let (bx, by) = win_to_mac(&i, &a, wx, wy);
                assert!(
                    (bx - mx).abs() < 1.0 && (by - my).abs() < 1.0,
                    "{i:?} ({mx},{my}) -> ({bx},{by})"
                );
            }
        }
    }

    #[test]
    fn windows_mode_makes_d2_main() {
        let a = arrange(&inputs(r(-1920, -200, 4480, 1640), Rect::default(), 96)).unwrap();
        assert_eq!((a.d2_x, a.d2_y), (0, 0));
    }

    #[test]
    fn rejects_zero_dpi_and_empty_screen() {
        assert!(arrange(&inputs(r(0, 0, 2560, 1440), r(0, 0, 1280, 800), 0)).is_none());
        assert!(arrange(&inputs(r(0, 0, 0, 1440), r(0, 0, 1280, 800), 96)).is_none());
    }
}
