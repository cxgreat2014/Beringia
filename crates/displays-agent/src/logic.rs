// SPDX-License-Identifier: GPL-2.0-only
//! Pure rules of the agent.
use beringia_displays::proto::Win;

/// A window as CGWindowListCopyWindowInfo gives it (global points, front to back).
#[derive(Clone, Debug, PartialEq)]
pub struct RawWin {
    pub wid: u32,
    pub pid: i32,
    pub layer: i32,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub alpha: f64,
    pub owner: String,
    pub title: String,
}

/// The Dock's and Notification Center's layers: their windows cover a whole display and are not windows of their own.
const OVERLAY_LAYERS: [i32; 2] = [20, 21];
/// Above this are the cursor and other WindowServer furniture (the cursor is at 2147483630).
const MAX_LAYER: i32 = 1000;

/// The windows on display 2 (its rectangle in global points), front to back, in display 2's points: layer 0 and the
/// menus, popups and the menu bar above it; not the desktop's own layers, the Dock's and Notification Center's
/// overlays, the cursor, invisible or empty windows. The title is the window's, else its owner's.
pub fn on_display2(raws: &[RawWin], d2: (i32, i32, u32, u32)) -> Vec<Win> {
    let (dx, dy, dw, dh) = (d2.0 as f64, d2.1 as f64, d2.2 as f64, d2.3 as f64);
    raws.iter()
        .filter(|r| r.layer >= 0 && r.layer <= MAX_LAYER && !OVERLAY_LAYERS.contains(&r.layer))
        .filter(|r| r.alpha > 0.0 && r.w >= 1.0 && r.h >= 1.0)
        .filter(|r| r.x < dx + dw && r.x + r.w > dx && r.y < dy + dh && r.y + r.h > dy)
        .enumerate()
        .map(|(order, r)| Win {
            wid: r.wid,
            pid: r.pid,
            layer: r.layer,
            x: (r.x - dx).round() as i32,
            y: (r.y - dy).round() as i32,
            w: r.w.round() as u32,
            h: r.h.round() as u32,
            order: order as u32,
            title: if r.title.is_empty() {
                r.owner.clone()
            } else {
                r.title.clone()
            },
        })
        .collect()
}

/// A mouse event to post (CGEventType's names).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseEv {
    LeftDown,
    LeftUp,
    RightDown,
    RightUp,
    Moved,
    LeftDragged,
    RightDragged,
}

pub const LEFT: u32 = 1;
pub const RIGHT: u32 = 2;

/// The events that take the buttons from `prev` to `now` at the new place: each button that changed goes down or up;
/// with no change it is a move, or a drag while a button is held.
pub fn pointer_events(prev: u32, now: u32) -> Vec<MouseEv> {
    let mut v = Vec::new();
    let changed = prev ^ now;
    if changed == 0 {
        v.push(if now & LEFT != 0 {
            MouseEv::LeftDragged
        } else if now & RIGHT != 0 {
            MouseEv::RightDragged
        } else {
            MouseEv::Moved
        });
        return v;
    }
    if changed & LEFT != 0 {
        v.push(if now & LEFT != 0 {
            MouseEv::LeftDown
        } else {
            MouseEv::LeftUp
        });
    }
    if changed & RIGHT != 0 {
        v.push(if now & RIGHT != 0 {
            MouseEv::RightDown
        } else {
            MouseEv::RightUp
        });
    }
    v
}

/// Which of the application's AX windows (position and size, points) is the CG window with these bounds: the exact
/// one, else the nearest within two points on every edge (AX and CG round differently); None when nothing is that
/// close. Matching by frame keeps to public API (no private CGWindowID lookup).
/// The application's AX window that is CG window `wid`: by its window number where the AX element gives one
/// (`ids`), else by its frame. A window's frame in the application lags WindowServer's during a drag (run
/// 20261215-023247: Finder dragged out of the desktop window, "no AX window with its frame").
pub fn pick_ax_window(
    wid: u32,
    target: (f64, f64, f64, f64),
    ids: &[Option<u32>],
    frames: &[(f64, f64, f64, f64)],
) -> Option<usize> {
    ids.iter()
        .position(|i| *i == Some(wid))
        .or_else(|| match_frame(target, frames))
}

pub fn match_frame(target: (f64, f64, f64, f64), candidates: &[(f64, f64, f64, f64)]) -> Option<usize> {
    let d = |c: &(f64, f64, f64, f64)| {
        [
            (c.0 - target.0).abs(),
            (c.1 - target.1).abs(),
            (c.2 - target.2).abs(),
            (c.3 - target.3).abs(),
        ]
        .into_iter()
        .fold(0.0, f64::max)
    };
    candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (i, d(c)))
        .filter(|(_, e)| *e <= 2.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn raw(wid: u32, layer: i32, x: f64, y: f64, w: f64, h: f64, owner: &str, title: &str) -> RawWin {
        RawWin {
            wid,
            pid: 100 + wid as i32,
            layer,
            x,
            y,
            w,
            h,
            alpha: 1.0,
            owner: owner.into(),
            title: title.into(),
        }
    }

    #[test]
    fn the_ax_window_is_found_by_its_number_before_its_frame() {
        let frames = [(10.0, 10.0, 300.0, 200.0), (-916.0, 217.0, 920.0, 436.0)];
        // the second one is window 50, its frame in Finder still the one before the drag
        let stale = (-400.0, 217.0, 920.0, 436.0);
        assert_eq!(pick_ax_window(50, stale, &[Some(49), Some(50)], &frames), Some(1));
        assert_eq!(
            pick_ax_window(50, stale, &[None, None], &frames),
            None,
            "no number, a frame that differs"
        );
        assert_eq!(
            pick_ax_window(50, (-916.5, 217.0, 920.0, 436.0), &[None, None], &frames),
            Some(1),
            "no number: the frame"
        );
        assert_eq!(
            pick_ax_window(51, frames[0], &[Some(49), Some(50)], &frames),
            Some(0),
            "no such number: the frame"
        );
    }

    #[test]
    fn only_display_2s_windows_in_its_points_front_to_back() {
        // display 1 at (0,0) 1280x800, display 2 beside it at (1280,0) 2560x1440 (session 2's list)
        let d2 = (1280, 0, 2560, 1440);
        let raws = vec![
            raw(4, 2147483630, 1500.0, 300.0, 28.0, 40.0, "Window Server", ""), // the cursor
            raw(19, 24, 0.0, 0.0, 1280.0, 30.0, "Window Server", "Menubar"),    // display 1's menu bar
            raw(13, 21, 1280.0, 0.0, 2560.0, 1440.0, "Notification Center", ""),
            raw(7, 20, 1280.0, 0.0, 2560.0, 1440.0, "Dock", ""),
            raw(90, 101, 1600.0, 320.0, 200.0, 300.0, "TextEdit", ""), // a menu
            raw(37, 0, 1500.0, 300.0, 603.0, 505.0, "TextEdit", "Untitled"),
            raw(69, 0, 140.0, 392.0, 230.0, 408.0, "Calculator", ""), // on display 1
            raw(50, 0, 1200.0, 100.0, 300.0, 200.0, "Notes", "Straddling"), // touches both
            raw(51, 0, 2000.0, 100.0, 0.0, 200.0, "Ghost", ""),
            RawWin {
                alpha: 0.0,
                ..raw(52, 0, 2000.0, 100.0, 10.0, 10.0, "Hidden", "")
            },
            raw(53, -2147483603, 1280.0, 0.0, 2560.0, 1440.0, "Finder", ""), // the desktop
        ];
        let w = on_display2(&raws, d2);
        let ids: Vec<u32> = w.iter().map(|w| w.wid).collect();
        assert_eq!(ids, vec![90, 37, 50]);
        assert_eq!((w[1].x, w[1].y, w[1].w, w[1].h, w[1].order), (220, 300, 603, 505, 1));
        assert_eq!(w[1].title, "Untitled");
        assert_eq!(w[0].title, "TextEdit", "a window with no title is named by its owner");
        assert_eq!(
            w[2].x, -80,
            "a window that reaches into display 2 is reported with its whole frame"
        );
    }

    #[test]
    fn pointer_buttons_become_down_up_drag_and_move() {
        assert_eq!(pointer_events(0, 0), vec![MouseEv::Moved]);
        assert_eq!(pointer_events(0, LEFT), vec![MouseEv::LeftDown]);
        assert_eq!(pointer_events(LEFT, LEFT), vec![MouseEv::LeftDragged]);
        assert_eq!(pointer_events(LEFT, 0), vec![MouseEv::LeftUp]);
        assert_eq!(pointer_events(0, RIGHT), vec![MouseEv::RightDown]);
        assert_eq!(pointer_events(RIGHT, RIGHT), vec![MouseEv::RightDragged]);
        assert_eq!(pointer_events(LEFT, RIGHT), vec![MouseEv::LeftUp, MouseEv::RightDown]);
    }

    #[test]
    fn an_ax_window_is_matched_by_its_frame() {
        let c = [
            (10.0, 10.0, 100.0, 100.0),
            (1500.0, 300.0, 603.0, 505.0),
            (1501.0, 301.0, 603.0, 505.0),
        ];
        assert_eq!(match_frame((1500.0, 300.0, 603.0, 505.0), &c), Some(1));
        assert_eq!(match_frame((1501.5, 301.0, 603.0, 505.0), &c), Some(2));
        assert_eq!(match_frame((900.0, 300.0, 603.0, 505.0), &c), None);
    }
}
