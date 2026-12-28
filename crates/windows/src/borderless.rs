// SPDX-License-Identifier: GPL-2.0-only
//! The borderless and windows-only modes' rules in beringia-windows (docs/superpowers/plans/
//! 2026-12-13-borderless-windows.md, option B), for every platform and tested on Linux: which piece of display 2's
//! frame each macOS window is and where it goes on the Windows screen ([`pieces`]), and where the pointer goes
//! ([`Pointer`]): to display 1 through the desktop window, to display 2 elsewhere, a drag carried across the desktop
//! window's edge. The pointer reaches macOS through beringia-displays-agent (global points, CGEventPost), not the
//! HID device: its absolute axes belong to one display, the agent's points to all of them.
use beringia_displays::layout::{
    arrange, d1_to_win, d2_to_d1, d2_to_win, win_to_d1, win_to_d2, Arrangement, Inputs, Mode, Rect,
};
use beringia_displays::proto::{Msg, Win};

/// The menu bar's layer and its status items' (WindowServer's, run 20261214-232734).
pub const MENUBAR_LAYERS: [i32; 2] = [24, 25];
pub const LEFT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub inputs: Inputs,
    pub arr: Arrangement,
}

impl Geometry {
    pub fn new(inputs: Inputs) -> Option<Geometry> {
        arrange(&inputs).map(|arr| Geometry { inputs, arr })
    }

    /// Display 2 as macOS placed it (the agent's `display` message): its origin taken when the size is this
    /// arrangement's; false for another size (a layout not yet arranged).
    pub fn placed(&mut self, w: u32, h: u32, x: i32, y: i32) -> bool {
        if (w, h) != (self.arr.d2_w, self.arr.d2_h) {
            return false;
        }
        self.arr.d2_x = x;
        self.arr.d2_y = y;
        true
    }

    /// The layout message for the agent.
    pub fn layout(&self) -> Msg {
        Msg::Layout {
            win_virtual: self.inputs.win_virtual,
            desktop: self.inputs.desktop,
            dpi: self.inputs.dpi,
            mode: self.inputs.mode,
        }
    }
}

/// One macOS window as a Windows window: the rectangle of its display's frame (pixels) it shows and where; display 2's
/// windows, or (windows-only mode) display 1's menus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub display: u8,
    pub wid: u32,
    pub pid: i32,
    pub src: (u32, u32, u32, u32),
    pub dst: Rect,
    pub order: u32,
    pub layer: i32,
    pub title: String,
}

/// The pieces of display 2's frame (`frame` pixels, display 2's own size at hiDPI 0) for the agent's window list,
/// front to back; a window's part off the frame is cut; the menu bar's windows only when it is shown.
pub fn pieces(g: &Geometry, wins: &[Win], frame: (u32, u32), menubar: bool) -> Vec<Piece> {
    let (ox, oy) = (g.arr.d2_x as f64, g.arr.d2_y as f64);
    cut(wins, frame, frame, menubar, 2, |x, y| {
        d2_to_win(&g.inputs, &g.arr, ox + x, oy + y)
    })
}

/// The windows-only mode's pieces of display 1's frame (`frame` pixels for display 1's `d1_w` x `d1_h` points) for
/// the agent's `windows1` list (its menus), at the Windows place the notional desktop gives them; the menu bar's
/// windows only when it is shown, the menus opened from it always.
pub fn pieces1(g: &Geometry, wins: &[Win], frame: (u32, u32), menubar: bool) -> Vec<Piece> {
    let (ox, oy) = (g.arr.d1_x as f64, g.arr.d1_y as f64);
    let size = (g.inputs.d1_w, g.inputs.d1_h);
    cut(wins, size, frame, menubar, 1, |x, y| {
        d1_to_win(&g.inputs, &g.arr, ox + x, oy + y)
    })
}

/// The pieces of one display (`size` points, `frame` pixels) for its windows (points within the display): each cut
/// to the display, its rectangle of the frame, and where `to_win` puts its corners on the Windows screen.
fn cut(
    wins: &[Win],
    size: (u32, u32),
    frame: (u32, u32),
    menubar: bool,
    display: u8,
    to_win: impl Fn(f64, f64) -> (i32, i32),
) -> Vec<Piece> {
    let (dw, dh) = (size.0 as i64, size.1 as i64);
    let (sx, sy) = (
        frame.0 as f64 / size.0.max(1) as f64,
        frame.1 as f64 / size.1.max(1) as f64,
    );
    let px = |v: i64, s: f64| (v as f64 * s).round() as u32;
    wins.iter()
        .filter(|w| menubar || !MENUBAR_LAYERS.contains(&w.layer))
        .filter_map(|w| {
            let (x0, y0) = (w.x.max(0) as i64, w.y.max(0) as i64);
            let (x1, y1) = ((w.x as i64 + w.w as i64).min(dw), (w.y as i64 + w.h as i64).min(dh));
            if x1 <= x0 || y1 <= y0 {
                return None;
            }
            let a = to_win(x0 as f64, y0 as f64);
            let b = to_win(x1 as f64, y1 as f64);
            Some(Piece {
                display,
                wid: w.wid,
                pid: w.pid,
                src: (px(x0, sx), px(y0, sy), px(x1, sx) - px(x0, sx), px(y1, sy) - px(y0, sy)),
                dst: Rect {
                    x: a.0,
                    y: a.1,
                    w: (b.0 - a.0).max(1) as u32,
                    h: (b.1 - a.1).max(1) as u32,
                },
                order: w.order,
                layer: w.layer,
                title: w.title.clone(),
            })
        })
        .collect()
}

/// What the pointer is over on the Windows screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Desktop,
    /// one of display 2's windows
    Piece(u32),
    /// one of display 1's menus (windows-only mode)
    Piece1(u32),
    Nothing,
}

/// When a detached macOS window dragged over the macOS desktop window in Hybrid (`Borderless`) mode re-docks back
/// onto Display 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RedockPolicy {
    /// Default: only when the detached window's full bounds lie within the macOS desktop window.
    #[default]
    FullBounds,
    /// Explicit: only when the user holds Alt while dropping inside the macOS desktop window.
    Explicit,
}

/// True when the entire detached window `w` (display 2 local points) lies inside the Windows desktop content rect
/// `g.inputs.desktop`, allowing a 2 px DPI-rounding tolerance.
fn wholly_inside_desktop(g: &Geometry, w: &Win) -> bool {
    let desktop = g.inputs.desktop;
    if desktop.is_empty() {
        return false;
    }
    let tl = d2_to_win(
        &g.inputs,
        &g.arr,
        g.arr.d2_x as f64 + w.x as f64,
        g.arr.d2_y as f64 + w.y as f64,
    );
    let br = d2_to_win(
        &g.inputs,
        &g.arr,
        g.arr.d2_x as f64 + (w.x + w.w as i32) as f64,
        g.arr.d2_y as f64 + (w.y + w.h as i32) as f64,
    );
    const TOL: i32 = 2;
    tl.0 >= desktop.x - TOL
        && tl.1 >= desktop.y - TOL
        && br.0 <= desktop.x + desktop.w as i32 + TOL
        && br.1 <= desktop.y + desktop.h as i32 + TOL
}

/// The pointer's state across events: a press decides where its drag goes.
#[derive(Debug)]
pub struct Pointer {
    held: u32,
    origin: Over,
    carried: bool,
    last_d1: Option<(f64, f64)>,
    /// `(wid, x, y, w, h)` of the display 2 window at left-button press, so release inside the
    /// desktop window only docks it back when the window itself actually moved (not on a click,
    /// in-window text/scrollbar drag, or edge resize).
    press_win: Option<(u32, i32, i32, u32, u32)>,
    policy: RedockPolicy,
}

impl Default for Pointer {
    fn default() -> Pointer {
        Pointer {
            held: 0,
            origin: Over::Nothing,
            carried: false,
            last_d1: None,
            press_win: None,
            policy: RedockPolicy::FullBounds,
        }
    }
}

impl Pointer {
    pub fn set_policy(&mut self, policy: RedockPolicy) {
        self.policy = policy;
    }

    pub fn policy(&self) -> RedockPolicy {
        self.policy
    }

    /// Window ID of the detached display 2 piece currently being dragged, if any.
    pub fn dragged_wid(&self) -> Option<u32> {
        match self.origin {
            Over::Piece(wid) if self.held & LEFT != 0 => Some(wid),
            _ => None,
        }
    }

    /// Find the display 2 window currently being dragged (and confirm it actually moved, not a click or resize).
    fn dragged_d2_win<'a>(&self, g: &Geometry, screen: (i32, i32), wins: &'a [Win]) -> Option<&'a Win> {
        let on_d2 = matches!(self.origin, Over::Piece(_)) || (self.origin == Over::Desktop && self.carried);
        if !on_d2 || g.inputs.mode != Mode::Borderless {
            return None;
        }
        let p = win_to_d2(&g.inputs, &g.arr, screen.0, screen.1);
        let (px, py) = (p.0 - g.arr.d2_x as f64, p.1 - g.arr.d2_y as f64);
        let under = |w: &&Win| {
            px >= w.x as f64 && px < w.x as f64 + w.w as f64 && py >= w.y as f64 && py < w.y as f64 + w.h as f64
        };
        let w = match self.origin {
            Over::Piece(wid) => wins.iter().find(|w| w.wid == wid),
            _ => wins.iter().filter(|w| w.layer == 0).find(under),
        }?;
        let moved = match self.origin {
            Over::Desktop if self.carried => true,
            Over::Piece(_) => self
                .press_win
                .is_some_and(|(wid, ox, oy, ow, oh)| wid == w.wid && (w.x, w.y) != (ox, oy) && (w.w, w.h) == (ow, oh)),
            _ => false,
        };
        moved.then_some(w)
    }

    fn satisfies_redock(&self, g: &Geometry, screen: (i32, i32), w: &Win, alt_held: bool) -> bool {
        let desktop = g.inputs.desktop;
        let inside = !desktop.is_empty() && desktop.contains(screen.0, screen.1);
        match self.policy {
            RedockPolicy::FullBounds => wholly_inside_desktop(g, w),
            RedockPolicy::Explicit => alt_held && inside,
        }
    }

    /// True while dragging a detached display 2 window in Hybrid mode that would re-dock into the macOS desktop
    /// window if released right now (drives the translucent drop-zone preview highlight).
    pub fn redock_preview(&self, g: &Geometry, screen: (i32, i32), wins: &[Win], alt_held: bool) -> bool {
        if self.held & LEFT == 0 {
            return false;
        }
        let Some(w) = self.dragged_d2_win(g, screen, wins) else {
            return false;
        };
        self.satisfies_redock(g, screen, w, alt_held)
    }

    /// The messages for the agent for the pointer at `screen` (Windows pixels) with `buttons` held, over `over`:
    ///   - a press on a piece raises its window first;
    ///   - display 1's point while the pointer is in the desktop window (or its drag began there), display 2's else;
    ///   - a left drag that began in the desktop window and leaves it is carried: `carry` at the last display 1 point,
    ///     then display 2's points;
    ///   - a left drag on display 2 released while satisfying [`RedockPolicy`] moves the window back to display 1
    ///     (borderless mode only: the windows-only mode's desktop is notional);
    ///   - display 1's point on one of display 1's menus (windows-only mode), not raised: they are not AX windows.
    pub fn event(&mut self, g: &Geometry, screen: (i32, i32), buttons: u32, over: Over, wins: &[Win]) -> Vec<Msg> {
        self.event_with_alt(g, screen, buttons, over, wins, false)
    }

    pub fn event_with_alt(
        &mut self,
        g: &Geometry,
        screen: (i32, i32),
        buttons: u32,
        over: Over,
        wins: &[Win],
        alt_held: bool,
    ) -> Vec<Msg> {
        let mut out = Vec::new();
        if self.held == 0 && buttons != 0 {
            self.origin = over;
            self.carried = false;
            self.press_win = if buttons & LEFT != 0 {
                match over {
                    Over::Piece(w) => wins.iter().find(|x| x.wid == w).map(|x| (x.wid, x.x, x.y, x.w, x.h)),
                    _ => None,
                }
            } else {
                None
            };
            if let Over::Piece(w) = over {
                out.push(Msg::Raise(w));
            }
        }
        let route = if self.held != 0 { self.origin } else { over };
        let desktop = g.inputs.desktop;
        let inside = !desktop.is_empty() && desktop.contains(screen.0, screen.1);
        let d1 = |s: (i32, i32)| win_to_d1(&g.inputs, &g.arr, s.0, s.1);
        let d2 = |s: (i32, i32)| win_to_d2(&g.inputs, &g.arr, s.0, s.1);
        let point = match route {
            Over::Desktop if !self.carried => {
                if inside || desktop.is_empty() {
                    let p = d1(screen);
                    self.last_d1 = Some(p);
                    Some(p)
                } else if self.held & LEFT != 0 && buttons & LEFT != 0 {
                    let at = self.last_d1.unwrap_or_else(|| d1(screen));
                    out.push(Msg::Carry { x: at.0, y: at.1 });
                    self.carried = true;
                    Some(d2(screen))
                } else {
                    Some(d1(screen))
                }
            }
            Over::Desktop | Over::Piece(_) => Some(d2(screen)),
            Over::Piece1(_) => Some(d1(screen)),
            Over::Nothing => None,
        };
        if let Some(p) = point {
            out.push(Msg::Pointer {
                x: p.0,
                y: p.1,
                buttons,
            });
        }
        let released = self.held & !buttons;
        if released & LEFT != 0 {
            if let Some(w) = self.dragged_d2_win(g, screen, wins) {
                if self.satisfies_redock(g, screen, w, alt_held) {
                    let to = d2_to_d1(
                        &g.inputs,
                        &g.arr,
                        g.arr.d2_x as f64 + w.x as f64,
                        g.arr.d2_y as f64 + w.y as f64,
                    );
                    // Clamp to display 1 so the re-docked window sits cleanly inside display 1.
                    let (left, top) = (g.arr.d1_x as f64, g.arr.d1_y as f64);
                    let right = (left + g.inputs.d1_w as f64 - w.w as f64).max(left);
                    let bottom = (top + g.inputs.d1_h as f64 - w.h as f64).max(top);
                    out.push(Msg::Move {
                        wid: w.wid,
                        x: to.0.min(right).max(left),
                        y: to.1.min(bottom).max(top),
                    });
                }
            }
        }
        self.held = buttons;
        if buttons == 0 {
            self.origin = Over::Nothing;
            self.carried = false;
            self.press_win = None;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(desktop: Rect) -> Geometry {
        Geometry::new(Inputs {
            win_virtual: Rect {
                x: 0,
                y: 0,
                w: 2560,
                h: 1440,
            },
            desktop,
            dpi: 96,
            d1_w: 1280,
            d1_h: 800,
            mode: Mode::Borderless,
        })
        .unwrap()
    }

    fn desktop() -> Rect {
        Rect {
            x: 100,
            y: 100,
            w: 1280,
            h: 800,
        }
    }

    fn win(wid: u32, layer: i32, x: i32, y: i32, w: u32, h: u32, order: u32) -> Win {
        Win {
            wid,
            pid: 1,
            layer,
            x,
            y,
            w,
            h,
            order,
            title: format!("w{wid}"),
        }
    }

    #[test]
    fn each_d2_window_is_a_piece_where_it_stands_on_the_windows_screen() {
        let g = geometry(desktop());
        let wins = vec![win(37, 0, 1500, 300, 603, 505, 0), win(19, 24, 0, 0, 2560, 30, 1)];
        let p = pieces(&g, &wins, (2560, 1440), true);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].src, (1500, 300, 603, 505));
        assert_eq!(
            p[0].dst,
            Rect {
                x: 1500,
                y: 300,
                w: 603,
                h: 505
            },
            "display 2 stands for the screen 1:1 at 100 %"
        );
        assert!(
            pieces(&g, &wins, (2560, 1440), false).iter().all(|p| p.wid != 19),
            "the menu bar hidden"
        );
    }

    #[test]
    fn pieces_scale_with_dpi_and_are_cut_at_the_frame() {
        let g = Geometry::new(Inputs {
            win_virtual: Rect {
                x: -1920,
                y: 0,
                w: 4480,
                h: 1440,
            },
            desktop: Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1200,
            },
            dpi: 144,
            d1_w: 1280,
            d1_h: 800,
            mode: Mode::Borderless,
        })
        .unwrap();
        let p = pieces(
            &g,
            &[win(5, 0, -10, 100, 200, 100, 0), win(6, 0, 3000, 0, 100, 100, 1)],
            (2987, 960),
            true,
        );
        assert_eq!(p.len(), 1, "a window wholly off the frame has no piece");
        assert_eq!(p[0].src, (0, 100, 190, 100));
        assert_eq!(
            p[0].dst,
            Rect {
                x: -1920,
                y: 150,
                w: 285,
                h: 150
            }
        );
    }

    #[test]
    fn the_pointer_goes_to_display_1_in_the_desktop_window_and_display_2_elsewhere() {
        let g = geometry(desktop());
        let mut p = Pointer::default();
        assert_eq!(
            p.event(&g, (200, 150), 0, Over::Desktop, &[]),
            vec![Msg::Pointer {
                x: 100.0,
                y: 50.0,
                buttons: 0
            }]
        );
        assert_eq!(
            p.event(&g, (1500, 300), 0, Over::Piece(37), &[]),
            vec![Msg::Pointer {
                x: 2780.0,
                y: 300.0,
                buttons: 0
            }]
        );
        assert!(p.event(&g, (2000, 1300), 0, Over::Nothing, &[]).is_empty());
    }

    #[test]
    fn test_click_on_a_window_raises_it_first() {
        let g = geometry(desktop());
        let mut p = Pointer::default();
        let m = p.event(&g, (1500, 300), LEFT, Over::Piece(37), &[]);
        assert_eq!(m[0], Msg::Raise(37));
        assert!(matches!(m[1], Msg::Pointer { buttons: 1, .. }));
        assert_eq!(
            p.event(&g, (1510, 300), LEFT, Over::Piece(37), &[]).len(),
            1,
            "raised once, at the press"
        );
    }

    #[test]
    fn a_drag_out_of_the_desktop_window_is_carried_to_display_2() {
        let g = geometry(desktop());
        let mut p = Pointer::default();
        p.event(&g, (1100, 310), LEFT, Over::Desktop, &[]); // press on a title bar in the desktop window
        p.event(&g, (1379, 315), LEFT, Over::Desktop, &[]); // the last pixel inside
        let m = p.event(&g, (1385, 316), LEFT, Over::Nothing, &[]); // out
        assert_eq!(m[0], Msg::Carry { x: 1279.0, y: 215.0 });
        assert_eq!(
            m[1],
            Msg::Pointer {
                x: 1280.0 + 1385.0,
                y: 316.0,
                buttons: 1
            }
        );
        let m = p.event(&g, (1600, 400), LEFT, Over::Piece(37), &[]);
        assert_eq!(
            m,
            vec![Msg::Pointer {
                x: 2880.0,
                y: 400.0,
                buttons: 1
            }],
            "carried once; display 2 from then on"
        );
        let m = p.event(&g, (1600, 400), 0, Over::Piece(37), &[]);
        assert_eq!(
            m,
            vec![Msg::Pointer {
                x: 2880.0,
                y: 400.0,
                buttons: 0
            }],
            "released outside: it stays a window"
        );
    }

    #[test]
    fn a_display_2_window_dropped_into_the_desktop_window_goes_back_to_display_1() {
        let g = geometry(desktop());
        // Desktop rect is (100..1380, 100..900).
        // 1. Partially overlapping right edge (1150..1753 > 1380): default FullBounds MUST NOT accidentally re-dock.
        let start = vec![win(37, 0, 1450, 200, 603, 505, 0)];
        let partial = vec![win(37, 0, 1150, 200, 603, 505, 0)];
        let mut p = Pointer::default();
        p.event(&g, (1500, 210), LEFT, Over::Piece(37), &start);
        p.event(&g, (1200, 210), LEFT, Over::Piece(37), &partial);
        assert!(
            !p.redock_preview(&g, (1200, 210), &partial, false),
            "partial overhang must not trigger drop-zone preview"
        );
        let m = p.event(&g, (1200, 210), 0, Over::Piece(37), &partial);
        assert!(
            !m.iter().any(|x| matches!(x, Msg::Move { .. })),
            "partial overhang must NOT re-dock back into macOS desktop: {m:?}"
        );

        // 2. Wholly inside the desktop window (300..500 inside 100..1380, 200..300 inside 100..900): shows preview
        //    during drag and re-docks on release at the exact same screen place.
        let small_start = vec![win(38, 0, 500, 200, 200, 100, 0)];
        let small_moved = vec![win(38, 0, 300, 200, 200, 100, 0)];
        let mut p = Pointer::default();
        p.event(&g, (550, 210), LEFT, Over::Piece(38), &small_start);
        p.event(&g, (350, 210), LEFT, Over::Piece(38), &small_moved);
        assert!(
            p.redock_preview(&g, (350, 210), &small_moved, false),
            "wholly inside desktop window activates drop-zone preview"
        );
        let m = p.event(&g, (350, 210), 0, Over::Piece(38), &small_moved);
        assert_eq!(
            m.last(),
            Some(&Msg::Move {
                wid: 38,
                x: 200.0,
                y: 100.0
            }),
            "moved wholly inside the desktop window: lands at the same screen place"
        );
    }

    #[test]
    fn explicit_redock_policy_requires_alt_key() {
        let g = geometry(desktop());
        let start = vec![win(38, 0, 500, 200, 200, 100, 0)];
        let moved = vec![win(38, 0, 300, 200, 200, 100, 0)];
        let mut p = Pointer::default();
        p.set_policy(RedockPolicy::Explicit);

        // Without Alt: even wholly inside desktop window does NOT preview or re-dock.
        p.event_with_alt(&g, (550, 210), LEFT, Over::Piece(38), &start, false);
        p.event_with_alt(&g, (350, 210), LEFT, Over::Piece(38), &moved, false);
        assert!(!p.redock_preview(&g, (350, 210), &moved, false));
        let m = p.event_with_alt(&g, (350, 210), 0, Over::Piece(38), &moved, false);
        assert!(!m.iter().any(|x| matches!(x, Msg::Move { .. })));

        // With Alt held while dropping inside desktop window: previews AND re-docks (even if partially overhanging).
        let big_start = vec![win(37, 0, 1450, 200, 603, 505, 0)];
        let big_moved = vec![win(37, 0, 1150, 200, 603, 505, 0)];
        p.event_with_alt(&g, (1500, 210), LEFT, Over::Piece(37), &big_start, false);
        p.event_with_alt(&g, (1200, 210), LEFT, Over::Piece(37), &big_moved, true);
        assert!(p.redock_preview(&g, (1200, 210), &big_moved, true));
        let m = p.event_with_alt(&g, (1200, 210), 0, Over::Piece(37), &big_moved, true);
        assert_eq!(
            m.last(),
            Some(&Msg::Move {
                wid: 37,
                x: 677.0,
                y: 100.0
            })
        );
    }

    #[test]
    fn clicking_dragging_content_or_resizing_an_overlapping_display_2_window_does_not_dock_it_back() {
        let g = geometry(desktop());
        // Display 2 window overlapping the desktop window (100..1380, 100..900)
        let wins = vec![win(42, 0, 800, 200, 900, 600, 0)];
        let mut p = Pointer::default();
        // 1. Plain click inside the overlap region
        p.event(&g, (900, 300), LEFT, Over::Piece(42), &wins);
        let m = p.event(&g, (900, 300), 0, Over::Piece(42), &wins);
        assert!(
            !m.iter().any(|x| matches!(x, Msg::Move { .. })),
            "clicking inside overlap must not send the window back to display 1"
        );
        // 2. Selecting text / dragging scrollbar inside the overlap region (pointer moves, window does not)
        p.event(&g, (900, 300), LEFT, Over::Piece(42), &wins);
        p.event(&g, (1100, 420), LEFT, Over::Piece(42), &wins);
        let m = p.event(&g, (1100, 420), 0, Over::Piece(42), &wins);
        assert!(
            !m.iter().any(|x| matches!(x, Msg::Move { .. })),
            "in-window content drag inside overlap must not dock the window back"
        );
        // 3. Resizing from the left edge inside the overlap region (both origin and size change)
        let resized = vec![win(42, 0, 850, 200, 850, 600, 0)];
        p.event(&g, (802, 400), LEFT, Over::Piece(42), &wins);
        p.event(&g, (852, 400), LEFT, Over::Piece(42), &resized);
        let m = p.event(&g, (852, 400), 0, Over::Piece(42), &resized);
        assert!(
            !m.iter().any(|x| matches!(x, Msg::Move { .. })),
            "resizing an overlapping window must not dock it back"
        );
    }

    #[test]
    fn windows_only_keeps_display_2_beside_display_1() {
        let g = Geometry::new(Inputs {
            mode: Mode::Windows,
            ..geometry(desktop()).inputs
        })
        .unwrap();
        let mut p = Pointer::default();
        let m = p.event(&g, (10, 10), LEFT, Over::Piece(1), &[]);
        assert_eq!(
            m[1],
            Msg::Pointer {
                x: 1290.0,
                y: 10.0,
                buttons: 1
            },
            "display 2 at (1280, 0), display 1 main (option A)"
        );
        let m = p.event(&g, (10, 10), 0, Over::Piece(1), &[]);
        assert_eq!(m.len(), 1);
    }

    /// The windows-only mode on a 1920x1080 screen at 100%: the notional desktop at the work area's top left.
    fn windows_geometry() -> Geometry {
        Geometry::new(Inputs {
            win_virtual: Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            desktop: beringia_displays::layout::notional_desktop(
                Rect {
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1040,
                },
                96,
                1280,
                800,
            ),
            dpi: 96,
            d1_w: 1280,
            d1_h: 800,
            mode: Mode::Windows,
        })
        .unwrap()
    }

    #[test]
    fn display_1_menu_pieces_sit_where_the_notional_desktop_puts_them() {
        let g = windows_geometry();
        let p = pieces1(&g, &[win(19, 24, 0, 0, 1280, 24, 0)], (1280, 800), true);
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].wid, p[0].display, p[0].src), (19, 1, (0, 0, 1280, 24)));
        assert_eq!(
            p[0].dst,
            Rect {
                x: 0,
                y: 0,
                w: 1280,
                h: 24
            }
        );
        assert_eq!(
            pieces(&g, &[win(37, 0, 100, 100, 600, 500, 0)], (1920, 1080), true)[0].display,
            2
        );
    }

    #[test]
    fn menubar_hidden_drops_the_bar_but_keeps_open_menus() {
        let g = windows_geometry();
        let wins = [
            win(19, 24, 0, 0, 1280, 24, 0),
            win(21, 25, 1100, 0, 30, 24, 1),
            win(90, 101, 10, 24, 240, 300, 2),
        ];
        let ids: Vec<u32> = pieces1(&g, &wins, (1280, 800), false).iter().map(|p| p.wid).collect();
        assert_eq!(ids, vec![90]);
    }

    #[test]
    fn a_menu_is_cut_whole_wherever_it_opens() {
        let g = windows_geometry();
        let p = pieces1(&g, &[win(91, 101, 900, 500, 240, 300, 0)], (1280, 800), true);
        assert_eq!(p[0].src, (900, 500, 240, 300));
        assert_eq!(
            p[0].dst,
            Rect {
                x: 900,
                y: 500,
                w: 240,
                h: 300
            }
        );
    }

    #[test]
    fn a_press_on_a_display_1_piece_goes_to_display_1_points() {
        let g = windows_geometry();
        let mut p = Pointer::default();
        let m = p.event(&g, (20, 10), LEFT, Over::Piece1(19), &[]);
        assert_eq!(
            m,
            vec![Msg::Pointer {
                x: 20.0,
                y: 10.0,
                buttons: 1
            }],
            "display 1's point, no raise (menus are not AX windows)"
        );
        let m = p.event(&g, (40, 200), LEFT, Over::Nothing, &[]);
        assert_eq!(
            m,
            vec![Msg::Pointer {
                x: 40.0,
                y: 200.0,
                buttons: 1
            }],
            "a drag that began on a menu stays display 1's"
        );
    }

    #[test]
    fn the_pointer_over_nothing_sends_nothing() {
        let g = windows_geometry();
        let mut p = Pointer::default();
        assert!(p.event(&g, (1800, 1000), 0, Over::Nothing, &[]).is_empty());
        assert!(p.event(&g, (1800, 1000), LEFT, Over::Nothing, &[]).is_empty());
    }

    #[test]
    fn windows_only_never_drops_a_window_onto_display_1() {
        let g = windows_geometry();
        let wins = [win(37, 0, 100, 100, 600, 500, 0)];
        let mut p = Pointer::default();
        p.event(&g, (150, 110), LEFT, Over::Piece(37), &wins);
        let m = p.event(&g, (200, 150), 0, Over::Piece(37), &wins);
        assert!(m.iter().all(|m| !matches!(m, Msg::Move { .. })), "{m:?}");
    }

    #[test]
    fn display_2_is_mapped_from_where_macos_says_it_is() {
        let mut g = geometry(desktop());
        assert!(!g.placed(2048, 1152, 1280, -1), "another size is not display 2");
        assert!(g.placed(2560, 1440, 1280, -1));
        assert_eq!((g.arr.d2_x, g.arr.d2_y), (1280, -1));
        let p = pieces(&g, &[win(1, 0, 100, 101, 10, 10, 0)], (2560, 1440), true);
        assert_eq!(
            (p[0].dst.x, p[0].dst.y),
            (100, 101),
            "a window's place on display 2 is its place on the screen"
        );
    }
}
