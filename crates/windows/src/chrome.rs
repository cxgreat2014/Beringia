// SPDX-License-Identifier: GPL-2.0-only
//! The desktop window's title bar, drawn by this program in the place of Windows' caption: a Mac window's bar, the
//! three round buttons at its left (close, minimize, zoom) and the title in its middle. Here is what does not depend on
//! Windows: the bar's measures at a DPI, which part of it a point is on, and its picture. events.rs puts it on the
//! screen (a child window over the top of the client area) and acts on the buttons.

/// A Mac title bar's measures in points (1/96 inch on Windows).
const BAR: f64 = 28.0;
const LIGHT_D: f64 = 12.0;
const LIGHT_X0: f64 = 14.0;
const LIGHT_STEP: f64 = 20.0;
const GRIP: f64 = 6.0;

const BG: [u8; 3] = [0xeb, 0xeb, 0xeb];
const BG_INACTIVE: [u8; 3] = [0xf4, 0xf4, 0xf4];
const LINE: [u8; 3] = [0xd0, 0xd0, 0xd0];
const LIGHTS: [[u8; 3]; 3] = [[0xff, 0x5f, 0x57], [0xfe, 0xbc, 0x2e], [0x28, 0xc8, 0x40]];
const RIMS: [[u8; 3]; 3] = [[0xe1, 0x46, 0x3e], [0xdf, 0xa0, 0x23], [0x1d, 0xad, 0x2c]];
const LIGHT_INACTIVE: [u8; 3] = [0xd3, 0xd3, 0xd3];
const RIM_INACTIVE: [u8; 3] = [0xc2, 0xc2, 0xc2];
/// The title's colour (0xRRGGBB), with the window active and not.
pub const TITLE: u32 = 0x3c3c3c;
pub const TITLE_INACTIVE: u32 = 0xa5a5a5;

fn px(points: f64, dpi: u32) -> f64 {
    points * dpi as f64 / 96.0
}

/// The bar's height in pixels at `dpi`.
pub fn bar_height(dpi: u32) -> i32 {
    px(BAR, dpi).round() as i32
}

/// What a point of the window's client area is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// macOS's picture, below the bar
    Picture,
    /// the bar: the window is moved by it
    Bar,
    Close,
    Minimize,
    Zoom,
    /// the window's top edge and its two corners, by which it is sized (none when maximized)
    Top,
    TopLeft,
    TopRight,
}

/// The part under the client point (`x`, `y`) of a window `width` pixels wide.
pub fn hit(x: i32, y: i32, width: i32, dpi: u32, maximized: bool) -> Hit {
    let bar = bar_height(dpi);
    if y >= bar {
        return Hit::Picture;
    }
    let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
    // a button takes a little more than its disc, as a Mac's does
    let reach = px(LIGHT_D / 2.0 + 2.0, dpi);
    for (i, h) in [Hit::Close, Hit::Minimize, Hit::Zoom].into_iter().enumerate() {
        let cx = px(LIGHT_X0 + LIGHT_STEP * i as f64, dpi);
        if (fx - cx).abs() <= reach && (fy - px(BAR / 2.0, dpi)).abs() <= reach {
            return h;
        }
    }
    let grip = px(GRIP, dpi).round() as i32;
    if !maximized && y < grip {
        return if x < grip * 2 {
            Hit::TopLeft
        } else if x >= width - grip * 2 {
            Hit::TopRight
        } else {
            Hit::Top
        };
    }
    Hit::Bar
}

/// A client point of a window `width` pixels wide that is on `part`: where a test aims to reach it
/// (examples/poke.rs).
pub fn point_of(part: Hit, width: i32, dpi: u32) -> (i32, i32) {
    let bar = bar_height(dpi);
    let light = |i: f64| (px(LIGHT_X0 + LIGHT_STEP * i, dpi) as i32, px(BAR / 2.0, dpi) as i32);
    match part {
        Hit::Picture => (width / 2, bar),
        // below the grip, clear of the buttons
        Hit::Bar => (width / 2, bar - 2),
        Hit::Close => light(0.0),
        Hit::Minimize => light(1.0),
        Hit::Zoom => light(2.0),
        Hit::Top => (width / 2, 0),
        Hit::TopLeft => (0, 0),
        Hit::TopRight => (width - 1, 0),
    }
}

/// The bar's picture, `width` x [`bar_height`] pixels of B, G, R, X from the top row down: the ground, the line under
/// it and the three buttons (grey in a window that is not the active one). The title is text; events.rs draws it.
pub fn picture(width: i32, dpi: u32, active: bool) -> Vec<u8> {
    let (w, h) = (width.max(1) as usize, bar_height(dpi) as usize);
    let bg = if active { BG } else { BG_INACTIVE };
    let mut p = vec![0u8; w * h * 4];
    for y in 0..h {
        let c = if y + 1 == h { LINE } else { bg };
        for x in 0..w {
            p[(y * w + x) * 4..][..4].copy_from_slice(&[c[2], c[1], c[0], 0xff]);
        }
    }
    let r = px(LIGHT_D / 2.0, dpi);
    let cy = px(BAR / 2.0, dpi);
    for i in 0..3 {
        let cx = px(LIGHT_X0 + LIGHT_STEP * i as f64, dpi);
        let (fill, rim) = if active {
            (LIGHTS[i], RIMS[i])
        } else {
            (LIGHT_INACTIVE, RIM_INACTIVE)
        };
        let (x0, x1) = (
            (cx - r - 1.0).floor().max(0.0) as usize,
            ((cx + r + 1.0).ceil() as usize).min(w),
        );
        let (y0, y1) = (
            (cy - r - 1.0).floor().max(0.0) as usize,
            ((cy + r + 1.0).ceil() as usize).min(h),
        );
        for y in y0..y1 {
            for x in x0..x1 {
                // the disc's share of this pixel, from 4 x 4 points in it: smooth edges at any DPI
                let (mut inside, mut inner) = (0u32, 0u32);
                for sy in 0..4 {
                    for sx in 0..4 {
                        let dx = x as f64 + (sx as f64 + 0.5) / 4.0 - cx;
                        let dy = y as f64 + (sy as f64 + 0.5) / 4.0 - cy;
                        let d = (dx * dx + dy * dy).sqrt();
                        inside += (d <= r) as u32;
                        inner += (d <= r - px(0.5, dpi)) as u32;
                    }
                }
                if inside == 0 {
                    continue;
                }
                let o = &mut p[(y * w + x) * 4..][..4];
                for k in 0..3 {
                    let disc = (fill[k] as u32 * inner + rim[k] as u32 * (inside - inner)) / inside;
                    let v = (disc * inside + bg[k] as u32 * (16 - inside)) / 16;
                    o[2 - k] = v as u8;
                }
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_is_a_macs_28_points_at_every_dpi() {
        assert_eq!(
            (bar_height(96), bar_height(120), bar_height(144), bar_height(192)),
            (28, 35, 42, 56)
        );
    }

    #[test]
    fn a_point_is_on_a_button_the_bar_an_edge_or_the_picture() {
        // 100 %: the buttons' centres are at x 14, 34, 54 and y 14
        assert_eq!(hit(14, 14, 1280, 96, false), Hit::Close);
        assert_eq!(hit(34, 14, 1280, 96, false), Hit::Minimize);
        assert_eq!(hit(54, 14, 1280, 96, false), Hit::Zoom);
        assert_eq!(hit(24, 14, 1280, 96, false), Hit::Bar); // between two buttons
        assert_eq!(hit(640, 14, 1280, 96, false), Hit::Bar);
        assert_eq!(hit(640, 28, 1280, 96, false), Hit::Picture);
        assert_eq!(hit(640, 2, 1280, 96, false), Hit::Top);
        assert_eq!(hit(3, 2, 1280, 96, false), Hit::TopLeft);
        assert_eq!(hit(1277, 2, 1280, 96, false), Hit::TopRight);
        // 125 %: everything a quarter larger
        assert_eq!(hit(18, 17, 1600, 120, false), Hit::Close);
        assert_eq!(hit(68, 17, 1600, 120, false), Hit::Zoom);
        assert_eq!(hit(800, 34, 1600, 120, false), Hit::Bar);
        assert_eq!(hit(800, 35, 1600, 120, false), Hit::Picture);
    }

    #[test]
    fn the_parts_poke_aims_at_hit_what_they_are_named() {
        let parts = [
            Hit::Close,
            Hit::Minimize,
            Hit::Zoom,
            Hit::Bar,
            Hit::Top,
            Hit::TopLeft,
            Hit::TopRight,
            Hit::Picture,
        ];
        for dpi in [96, 120, 144, 192] {
            for width in [400, 1280, 3840] {
                for part in parts {
                    let (x, y) = point_of(part, width, dpi);
                    assert_eq!(
                        hit(x, y, width, dpi, false),
                        part,
                        "{part:?} at {dpi} dpi, {width} wide"
                    );
                }
                // a maximized window has no edge: its buttons and bar are where they were
                for part in [Hit::Close, Hit::Minimize, Hit::Zoom, Hit::Bar] {
                    let (x, y) = point_of(part, width, dpi);
                    assert_eq!(hit(x, y, width, dpi, true), part);
                }
            }
        }
    }

    #[test]
    fn a_maximized_window_has_no_edge_to_size_it_by() {
        assert_eq!(hit(640, 2, 1280, 96, true), Hit::Bar);
        assert_eq!(hit(14, 9, 1280, 96, true), Hit::Close);
    }

    fn at(p: &[u8], w: i32, x: i32, y: i32) -> [u8; 3] {
        let o = &p[((y * w + x) * 4) as usize..][..4];
        [o[2], o[1], o[0]]
    }

    #[test]
    fn the_picture_has_the_three_buttons_in_colour_and_grey_when_inactive() {
        let p = picture(200, 96, true);
        assert_eq!(p.len(), 200 * 28 * 4);
        assert_eq!(at(&p, 200, 14, 14), LIGHTS[0]);
        assert_eq!(at(&p, 200, 34, 14), LIGHTS[1]);
        assert_eq!(at(&p, 200, 54, 14), LIGHTS[2]);
        assert_eq!(at(&p, 200, 100, 14), BG);
        assert_eq!(at(&p, 200, 100, 27), LINE);
        let q = picture(200, 96, false);
        assert_eq!(at(&q, 200, 14, 14), LIGHT_INACTIVE);
        assert_eq!(at(&q, 200, 100, 14), BG_INACTIVE);
        // an edge pixel is between the button's rim and the ground: drawn smooth
        let e = at(&p, 200, 14, 8);
        assert!(e != LIGHTS[0] && e != BG, "{e:?}");
    }

    #[test]
    fn a_window_narrower_than_the_buttons_is_still_drawn() {
        assert_eq!(picture(20, 144, true).len(), 20 * 42 * 4);
        assert_eq!(picture(0, 96, true).len(), 28 * 4);
    }
}
