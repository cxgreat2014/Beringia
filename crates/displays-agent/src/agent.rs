// SPDX-License-Identifier: GPL-2.0-only
//! What the agent does with each message, over a [`Platform`] (macOS's CoreGraphics and AX in mac.rs; a stand-in in
//! the tests).
use crate::logic::{on_display2, pointer_events, MouseEv, RawWin};
#[cfg(test)]
use beringia_displays::layout::Mode;
use beringia_displays::layout::{arrange, d1_to_d2, Arrangement, Inputs};
use beringia_displays::proto::{Msg, Win};

/// The window actions the presenter asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Raise,
    Move(f64, f64),
    Close,
    Minimize,
}

pub trait Platform {
    /// Display 1's mode, points.
    fn display1(&mut self) -> (u32, u32);
    /// Make display 2 (or change it) to the arrangement's size and set both displays' origins: its display id and
    /// the origin WindowServer gave it (it may move a display off the asked origin: run 20261215-003014).
    fn arrange(&mut self, a: &Arrangement) -> Result<(u32, i32, i32), String>;
    /// The on-screen windows, front to back.
    fn windows(&mut self) -> Vec<RawWin>;
    /// An action on a window (by its CG window number).
    fn act(&mut self, wid: u32, a: Action) -> Result<(), String>;
    /// A mouse event at a global point.
    fn post(&mut self, ev: MouseEv, x: f64, y: f64);
    /// The wheel, lines.
    fn scroll(&mut self, dx: i32, dy: i32);
    /// Let the window server work for `d` (the run loop turns).
    fn wait(&mut self, d: std::time::Duration);
}

pub struct Agent<P: Platform> {
    pub p: P,
    /// display 2 as WindowServer placed it, and its id
    display: Option<(Arrangement, u32)>,
    /// the arrangement last asked for
    asked: Option<Arrangement>,
    inputs: Option<Inputs>,
    last: Option<Vec<Win>>,
    seq: u64,
    buttons: u32,
    pub menubar: bool,
    /// What went wrong last (logged by the caller).
    pub errors: Vec<String>,
}

impl<P: Platform> Agent<P> {
    pub fn new(p: P) -> Agent<P> {
        Agent {
            p,
            display: None,
            asked: None,
            inputs: None,
            last: None,
            seq: 0,
            buttons: 0,
            menubar: true,
            errors: Vec::new(),
        }
    }

    fn display_msg(&self) -> Option<Msg> {
        self.display.map(|(a, id)| Msg::Display {
            w: a.d2_w,
            h: a.d2_h,
            x: a.d2_x,
            y: a.d2_y,
            id,
        })
    }

    /// What a new client gets first: display 2 as it is, and its windows.
    pub fn hello(&mut self) -> Vec<Msg> {
        let mut v: Vec<Msg> = self.display_msg().into_iter().collect();
        if let Some(list) = self.current() {
            v.push(Msg::Windows { seq: self.seq, list });
        }
        v
    }

    fn current(&mut self) -> Option<Vec<Win>> {
        let (a, _) = self.display?;
        Some(on_display2(&self.p.windows(), (a.d2_x, a.d2_y, a.d2_w, a.d2_h)))
    }

    /// The windows block when display 2's windows changed since the last one sent.
    pub fn poll(&mut self) -> Option<Msg> {
        let list = self.current()?;
        if self.last.as_ref() == Some(&list) {
            return None;
        }
        self.seq += 1;
        self.last = Some(list.clone());
        Some(Msg::Windows { seq: self.seq, list })
    }

    /// A message from the presenter; the replies for every client.
    pub fn handle(&mut self, m: Msg) -> Vec<Msg> {
        match m {
            Msg::Layout {
                win_virtual,
                desktop,
                dpi,
                mode,
            } => {
                let (d1_w, d1_h) = self.p.display1();
                let inputs = Inputs {
                    win_virtual,
                    desktop,
                    dpi,
                    d1_w,
                    d1_h,
                    mode,
                };
                let Some(a) = arrange(&inputs) else {
                    self.errors
                        .push(format!("layout {win_virtual:?} {desktop:?} {dpi}: no arrangement"));
                    return vec![];
                };
                if self.display.is_some() && self.asked == Some(a) {
                    return self.display_msg().into_iter().collect();
                }
                match self.p.arrange(&a) {
                    Ok((id, x, y)) if (x - a.d2_x).abs() > 2 || (y - a.d2_y).abs() > 2 => {
                        self.errors.push(format!(
                            "display 2: WindowServer put it at {x},{y}, asked {},{}",
                            a.d2_x, a.d2_y
                        ));
                        let _ = id;
                        vec![]
                    }
                    Ok((id, x, y)) => {
                        self.asked = Some(a);
                        self.display = Some((Arrangement { d2_x: x, d2_y: y, ..a }, id));
                        self.inputs = Some(inputs);
                        self.last = None;
                        let mut v: Vec<Msg> = self.display_msg().into_iter().collect();
                        v.extend(self.poll());
                        v
                    }
                    Err(e) => {
                        self.errors.push(format!("display 2: {e}"));
                        vec![]
                    }
                }
            }
            Msg::Raise(w) => self.act(w, Action::Raise),
            Msg::Move { wid, x, y } => self.act(wid, Action::Move(x, y)),
            Msg::Close(w) => self.act(w, Action::Close),
            Msg::Minimize(w) => self.act(w, Action::Minimize),
            Msg::Pointer { x, y, buttons } => {
                for ev in pointer_events(self.buttons, buttons) {
                    self.p.post(ev, x, y);
                }
                self.buttons = buttons;
                vec![]
            }
            Msg::Menubar(shown) => {
                self.menubar = shown;
                vec![]
            }
            Msg::Scroll { dx, dy } => {
                self.p.scroll(dx, dy);
                vec![]
            }
            Msg::Carry { x, y } => {
                self.carry(x, y);
                vec![]
            }
            Msg::Display { .. } | Msg::Windows { .. } | Msg::Gone => {
                self.errors.push(format!("not a presenter's message: {m:?}"));
                vec![]
            }
        }
    }

    /// The front window of layer 0 on display 1 under (x, y): its drag there ends, it moves to display 2 at the same
    /// Windows screen place, and the drag goes on there from the same point of its title bar.
    fn carry(&mut self, x: f64, y: f64) {
        let (Some((a, _)), Some(i)) = (self.display, self.inputs) else {
            self.errors.push("carry before a layout".into());
            return;
        };
        let (d1w, d1h) = (i.d1_w as f64, i.d1_h as f64);
        let on_d1 = |r: &RawWin| {
            r.x < a.d1_x as f64 + d1w
                && r.x + r.w > a.d1_x as f64
                && r.y < a.d1_y as f64 + d1h
                && r.y + r.h > a.d1_y as f64
        };
        let Some(w) = self.p.windows().into_iter().find(|r| {
            r.layer == 0 && r.alpha > 0.0 && on_d1(r) && x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
        }) else {
            self.errors.push(format!("carry {x} {y}: no window there"));
            return;
        };
        self.p.post(MouseEv::LeftUp, x, y);
        let to = d1_to_d2(&i, &a, w.x, w.y);
        if let Err(e) = self.p.act(w.wid, Action::Move(to.0, to.1)) {
            self.errors.push(format!("carry {}: {e}", w.wid));
            self.buttons = 0;
            return;
        }
        // WindowServer shows an AX move some time after it returns (up to 300 ms, run 20261214-232734): the press on
        // display 2 waits for the window, else it lands beside it and the drag moves nothing (run 20261215-010124)
        let there = |p: &mut P| {
            p.windows()
                .iter()
                .any(|r| r.wid == w.wid && (r.x - to.0).abs() < 2.0 && (r.y - to.1).abs() < 2.0)
        };
        let mut n = 0;
        while !there(&mut self.p) {
            n += 1;
            if n > 60 {
                self.errors
                    .push(format!("carry {}: the window did not reach {},{}", w.wid, to.0, to.1));
                self.buttons = 0;
                return;
            }
            self.p.wait(std::time::Duration::from_millis(10));
        }
        let p = d1_to_d2(&i, &a, x, y);
        self.p.post(MouseEv::LeftDown, p.0, p.1);
        self.buttons = crate::logic::LEFT;
        self.last = None;
    }

    fn act(&mut self, wid: u32, a: Action) -> Vec<Msg> {
        if let Err(e) = self.p.act(wid, a) {
            self.errors.push(format!("{a:?} {wid}: {e}"));
        }
        vec![]
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use beringia_displays::layout::Rect;

    #[derive(Default)]
    pub struct Fake {
        pub wins: Vec<RawWin>,
        pub arranged: Vec<Arrangement>,
        pub acts: Vec<(u32, Action)>,
        pub posted: Vec<(MouseEv, f64, f64)>,
        pub scrolled: Vec<(i32, i32)>,
        pub fail_arrange: bool,
        /// where WindowServer puts display 2, from the asked origin
        pub shift: (i32, i32),
        /// an AX move the window server never shows
        pub stuck: bool,
        pub waited: u32,
    }

    impl Platform for Fake {
        fn display1(&mut self) -> (u32, u32) {
            (1280, 800)
        }
        fn arrange(&mut self, a: &Arrangement) -> Result<(u32, i32, i32), String> {
            if self.fail_arrange {
                return Err("no virtual display".into());
            }
            self.arranged.push(*a);
            Ok((0x3f0041, a.d2_x + self.shift.0, a.d2_y + self.shift.1))
        }
        fn windows(&mut self) -> Vec<RawWin> {
            self.wins.clone()
        }
        fn act(&mut self, wid: u32, a: Action) -> Result<(), String> {
            self.acts.push((wid, a));
            if let (Action::Move(x, y), false) = (a, self.stuck) {
                for w in self.wins.iter_mut().filter(|w| w.wid == wid) {
                    (w.x, w.y) = (x, y);
                }
            }
            Ok(())
        }
        fn wait(&mut self, _d: std::time::Duration) {
            self.waited += 1;
        }
        fn post(&mut self, ev: MouseEv, x: f64, y: f64) {
            self.posted.push((ev, x, y));
        }
        fn scroll(&mut self, dx: i32, dy: i32) {
            self.scrolled.push((dx, dy));
        }
    }

    pub fn layout() -> Msg {
        Msg::Layout {
            win_virtual: Rect {
                x: 0,
                y: 0,
                w: 2560,
                h: 1440,
            },
            desktop: Rect {
                x: 100,
                y: 100,
                w: 1280,
                h: 800,
            },
            dpi: 96,
            mode: Mode::Borderless,
        }
    }

    pub fn textedit(x: f64) -> RawWin {
        RawWin {
            wid: 37,
            pid: 527,
            layer: 0,
            x,
            y: 300.0,
            w: 603.0,
            h: 505.0,
            alpha: 1.0,
            owner: "TextEdit".into(),
            title: "Untitled".into(),
        }
    }

    #[test]
    fn layout_makes_display_2_and_reports_it_with_its_windows() {
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            ..Default::default()
        });
        assert_eq!(a.poll(), None, "nothing before a layout");
        let r = a.handle(layout());
        assert_eq!(
            r[0],
            Msg::Display {
                w: 2560,
                h: 1440,
                x: 1280,
                y: 0,
                id: 0x3f0041
            }
        );
        match &r[1] {
            Msg::Windows { seq: 1, list } => assert_eq!((list[0].wid, list[0].x), (37, 220)),
            other => panic!("{other:?}"),
        }
        assert_eq!(a.p.arranged.len(), 1);
        assert_eq!(
            a.handle(layout()).len(),
            1,
            "the same layout again: display 2 as it is, nothing remade"
        );
        assert_eq!(a.p.arranged.len(), 1);
    }

    #[test]
    fn windows_are_sent_only_when_they_change() {
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            ..Default::default()
        });
        a.handle(layout());
        assert_eq!(a.poll(), None);
        a.p.wins = vec![textedit(1600.0)];
        assert!(matches!(a.poll(), Some(Msg::Windows { seq: 2, .. })));
        assert_eq!(a.poll(), None);
        a.p.wins = vec![textedit(100.0)]; // moved back onto display 1
        assert_eq!(a.poll(), Some(Msg::Windows { seq: 3, list: vec![] }));
    }

    #[test]
    fn window_actions_and_the_pointer_reach_the_platform() {
        let mut a = Agent::new(Fake::default());
        a.handle(Msg::Raise(37));
        a.handle(Msg::Move {
            wid: 37,
            x: 2380.0,
            y: 300.0,
        });
        a.handle(Msg::Close(37));
        a.handle(Msg::Minimize(37));
        assert_eq!(
            a.p.acts,
            vec![
                (37, Action::Raise),
                (37, Action::Move(2380.0, 300.0)),
                (37, Action::Close),
                (37, Action::Minimize)
            ]
        );
        a.handle(Msg::Pointer {
            x: 10.0,
            y: 20.0,
            buttons: 1,
        });
        a.handle(Msg::Pointer {
            x: 30.0,
            y: 20.0,
            buttons: 1,
        });
        a.handle(Msg::Pointer {
            x: 30.0,
            y: 20.0,
            buttons: 0,
        });
        let evs: Vec<MouseEv> = a.p.posted.iter().map(|p| p.0).collect();
        assert_eq!(evs, vec![MouseEv::LeftDown, MouseEv::LeftDragged, MouseEv::LeftUp]);
    }

    #[test]
    fn a_failed_display_or_a_bad_layout_is_an_error_not_a_reply() {
        let mut a = Agent::new(Fake {
            fail_arrange: true,
            ..Default::default()
        });
        assert!(a.handle(layout()).is_empty());
        assert_eq!(a.errors.len(), 1);
        let mut a = Agent::new(Fake::default());
        let bad = Msg::Layout {
            win_virtual: Rect::default(),
            desktop: Rect::default(),
            dpi: 96,
            mode: Mode::Borderless,
        };
        assert!(a.handle(bad).is_empty());
        assert!(a.errors[0].contains("no arrangement"));
    }

    #[test]
    fn carry_moves_the_window_under_the_point_to_display_2_and_goes_on_dragging_it() {
        // TextEdit on display 1 at (1000, 200) 603x505, the desktop window's client area at (100, 100), 100 %
        let te = RawWin {
            x: 1000.0,
            y: 200.0,
            ..textedit(0.0)
        };
        let mut a = Agent::new(Fake {
            wins: vec![te],
            ..Default::default()
        });
        a.handle(layout());
        a.handle(Msg::Pointer {
            x: 1100.0,
            y: 210.0,
            buttons: 1,
        }); // down on its title bar
        a.handle(Msg::Carry { x: 1279.0, y: 215.0 });
        // display 1 (1000, 200) is Windows (1100, 300) is display 2 (1280 + 1100, 300)
        assert_eq!(a.p.acts, vec![(37, Action::Move(2380.0, 300.0))]);
        let evs: Vec<(MouseEv, f64, f64)> = a.p.posted.clone();
        assert_eq!(evs[0].0, MouseEv::LeftDown);
        assert_eq!(
            evs[1],
            (MouseEv::LeftUp, 1279.0, 215.0),
            "the drag on display 1 ends where the pointer left"
        );
        assert_eq!(
            evs[2],
            (MouseEv::LeftDown, 2659.0, 315.0),
            "and goes on at the same screen place on display 2"
        );
        a.handle(Msg::Pointer {
            x: 2700.0,
            y: 320.0,
            buttons: 1,
        });
        assert_eq!(a.p.posted[3].0, MouseEv::LeftDragged);
    }

    #[test]
    fn carry_with_nothing_under_the_point_or_no_layout_does_nothing() {
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            ..Default::default()
        });
        a.handle(Msg::Carry { x: 10.0, y: 10.0 });
        assert!(a.p.acts.is_empty() && a.p.posted.is_empty());
        a.handle(layout());
        a.handle(Msg::Carry { x: 10.0, y: 10.0 }); // TextEdit is on display 2, nothing of display 1 there
        assert!(a.p.acts.is_empty() && a.p.posted.is_empty());
    }

    #[test]
    fn scroll_reaches_the_platform() {
        let mut a = Agent::new(Fake::default());
        a.handle(Msg::Scroll { dx: 0, dy: -2 });
        assert_eq!(a.p.scrolled, vec![(0, -2)]);
    }

    #[test]
    fn a_new_client_gets_the_display_and_its_windows() {
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            ..Default::default()
        });
        assert!(a.hello().is_empty());
        a.handle(layout());
        let h = a.hello();
        assert_eq!(h.len(), 2);
        assert!(matches!(h[0], Msg::Display { .. }));
    }

    #[test]
    fn display_2_is_where_windowserver_put_it_within_two_points() {
        let mut a = Agent::new(Fake {
            shift: (0, -1),
            ..Fake::default()
        });
        let m = a.handle(layout());
        let asked = a.p.arranged[0];
        assert!(
            matches!(m.first(), Some(&Msg::Display { x, y, .. }) if (x, y) == (asked.d2_x, asked.d2_y - 1)),
            "{m:?}"
        );
        a.handle(layout());
        assert_eq!(a.p.arranged.len(), 1, "the same layout again is not arranged again");
        let mut b = Agent::new(Fake {
            shift: (0, -5),
            ..Fake::default()
        });
        assert!(b.handle(layout()).is_empty());
        assert!(b.errors.iter().any(|e| e.contains("1280,-5")), "{:?}", b.errors);
    }

    #[test]
    fn a_carry_presses_on_display_2_only_once_the_window_is_there() {
        let te = RawWin {
            x: 1000.0,
            y: 200.0,
            ..textedit(0.0)
        };
        let mut a = Agent::new(Fake {
            wins: vec![te.clone()],
            stuck: true,
            ..Default::default()
        });
        a.handle(layout());
        a.handle(Msg::Pointer {
            x: 1100.0,
            y: 210.0,
            buttons: 1,
        });
        a.handle(Msg::Carry { x: 1279.0, y: 215.0 });
        assert!(a.p.waited > 10, "it waited for the window ({} times)", a.p.waited);
        assert_eq!(
            a.p.posted.last().map(|e| e.0),
            Some(MouseEv::LeftUp),
            "no press beside a window that is not there"
        );
        assert!(a.errors.iter().any(|e| e.contains("did not reach")), "{:?}", a.errors);
        a.handle(Msg::Pointer {
            x: 2700.0,
            y: 320.0,
            buttons: 1,
        });
        assert_eq!(
            a.p.posted.last().map(|e| e.0),
            Some(MouseEv::LeftDown),
            "the drag is over: the next press is new"
        );
    }
}
