// SPDX-License-Identifier: GPL-2.0-only
//! What the agent does with each message, over a [`Platform`] (macOS's CoreGraphics and AX in mac.rs; a stand-in in
//! the tests).
use crate::logic::{on_display2, pointer_events, MouseEv, RawWin};
use beringia_displays::layout::{arrange, Arrangement, Inputs};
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
    /// Make display 2 (or change it) to the arrangement's size and set both displays' origins; its display id.
    fn arrange(&mut self, a: &Arrangement) -> Result<u32, String>;
    /// The on-screen windows, front to back.
    fn windows(&mut self) -> Vec<RawWin>;
    /// An action on a window (by its CG window number).
    fn act(&mut self, wid: u32, a: Action) -> Result<(), String>;
    /// A mouse event at a global point.
    fn post(&mut self, ev: MouseEv, x: f64, y: f64);
}

pub struct Agent<P: Platform> {
    pub p: P,
    display: Option<(Arrangement, u32)>,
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
            } => {
                let (d1_w, d1_h) = self.p.display1();
                let Some(a) = arrange(&Inputs {
                    win_virtual,
                    desktop,
                    dpi,
                    d1_w,
                    d1_h,
                }) else {
                    self.errors
                        .push(format!("layout {win_virtual:?} {desktop:?} {dpi}: no arrangement"));
                    return vec![];
                };
                if self.display.map(|(b, _)| b) == Some(a) {
                    return self.display_msg().into_iter().collect();
                }
                match self.p.arrange(&a) {
                    Ok(id) => {
                        self.display = Some((a, id));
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
            Msg::Display { .. } | Msg::Windows { .. } | Msg::Gone => {
                self.errors.push(format!("not a presenter's message: {m:?}"));
                vec![]
            }
        }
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
        pub fail_arrange: bool,
    }

    impl Platform for Fake {
        fn display1(&mut self) -> (u32, u32) {
            (1280, 800)
        }
        fn arrange(&mut self, a: &Arrangement) -> Result<u32, String> {
            if self.fail_arrange {
                return Err("no virtual display".into());
            }
            self.arranged.push(*a);
            Ok(0x3f0041)
        }
        fn windows(&mut self) -> Vec<RawWin> {
            self.wins.clone()
        }
        fn act(&mut self, wid: u32, a: Action) -> Result<(), String> {
            self.acts.push((wid, a));
            Ok(())
        }
        fn post(&mut self, ev: MouseEv, x: f64, y: f64) {
            self.posted.push((ev, x, y));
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
        };
        assert!(a.handle(bad).is_empty());
        assert!(a.errors[0].contains("no arrangement"));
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
}
