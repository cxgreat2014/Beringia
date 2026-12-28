// SPDX-License-Identifier: GPL-2.0-only
//! What the agent does with each message, over a [`Platform`] (macOS's CoreGraphics and AX in mac.rs; a stand-in in
//! the tests).
use crate::logic::{menus_on, on_display, pointer_events, to_carry, MouseEv, RawWin};
use beringia_displays::layout::{arrange, d1_to_d2, d2_to_d1, Arrangement, Inputs, Mode};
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
    /// The machine's time-stamp counter now (0: none), and its rate (0: not known). The counter is the one clock
    /// macOS and beringia-gpud both read: a list and a frame of display 2 are put in order by it.
    fn ticks(&mut self) -> u64 {
        0
    }
    fn tick_hz(&mut self) -> u64 {
        0
    }
    /// Release virtual display 2 when no presenter client is attached (e.g. live switch back to Desktop mode),
    /// letting macOS automatically return every window back onto display 1.
    fn release_display(&mut self) {}
    /// Enable/restore macOS Dock auto-hide (enabled automatically while in Coherence / Windows mode).
    fn set_dock_autohide(&mut self, _enable: bool) {}
    /// Visible Dock pill bar bounds on display 1 (queried via Dock's AXList on macOS Tahoe, where the Dock's
    /// CGWindow covers the entire display). Returns `None` when auto-hidden or unavailable.
    fn dock_bar(&mut self, _d1: (i32, i32, u32, u32)) -> Option<RawWin> {
        None
    }
    /// Dynamically switch Display 1's resolution via `BeringiaFramebuffer.kext` custom mode slot + CoreGraphics
    /// display configuration (VMware-style auto-fit, v0.3.0 / 6.1). Returns the applied `(w, h)`.
    fn set_display1_mode(&mut self, _w: u32, _h: u32) -> Result<(u32, u32), String> {
        Err("dynamic display 1 resize unsupported".into())
    }
    /// Poll macOS pasteboard for external changes (text, PNG image, or file URLs) to forward to Windows (v0.4.0).
    fn poll_clipboard(&mut self) -> Option<Msg> {
        None
    }
    /// Write clipboard content received from Windows into macOS NSPasteboard without triggering a self-echo (v0.4.0).
    fn set_clipboard(&mut self, _msg: &Msg) -> Result<(), String> {
        Ok(())
    }
    /// Zero-TCC UTF-8 / CJK / Emoji IME injection: stage in NSPasteboard, post Cmd+V, restore pasteboard (v0.4.0).
    fn inject_text(&mut self, _text: &str) -> Result<(), String> {
        Ok(())
    }
    /// Deliver Windows files dropped at macOS global point `(x, y)` (zero-copy via BeringiaFS `/Volumes/...`, v0.4.0).
    fn drop_files(&mut self, _x: f64, _y: f64, _paths: &[String]) -> Result<(), String> {
        Ok(())
    }
    /// Configure mutually exclusive IME ASCII lock (v1.2.0 Option A): when `true` (Windows IME mode), immediately
    /// lock macOS to an ASCII-capable layout (`ABC`/`U.S.`) and keep it locked; when `false` (macOS IME mode), leave
    /// macOS's input source untouched.
    fn set_ime_lock_ascii(&mut self, _lock: bool) {}
    /// Periodic enforcement hook called while a presenter is connected so accidental macOS IME switches in Windows
    /// IME mode snap back to ASCII immediately.
    fn enforce_ime_lock(&mut self) {}
    /// Render a 64x64 RGBA PNG (RFC-4648 base64) for the macOS app owning `pid` so Windows taskbar buttons show
    /// each detached macOS window's own app icon.
    fn app_icon(&mut self, _pid: i32) -> Option<String> {
        None
    }
}

/// A press on a window of display 1: the window, where it was then, the pointer's last display 1 point.
#[derive(Clone, Copy)]
struct Drag1 {
    wid: u32,
    was: (f64, f64),
    at: (f64, f64),
    /// the pressed point within the window
    grab: (f64, f64),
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
    /// the counter just before display 2's windows were last read
    pub read: u64,
    /// windows-only: display 1's menus last sent, their sequence, and the windows moved off display 1 that have not
    /// yet been seen off it
    last1: Option<Vec<Win>>,
    seq1: u64,
    carried: Vec<u32>,
    buttons: u32,
    /// borderless: the window of display 1 the left button went down on
    drag1: Option<Drag1>,
    /// the window carried to display 2 because its edge left display 1 ([`Agent::carry_at_the_edge`]), until the
    /// button is let go: the presenter's display 1 points are display 2's meanwhile
    edge: Option<u32>,
    pub menubar: bool,
    /// PIDs for which `Msg::AppIcon` has already been sent during the current client/layout session.
    sent_icons: std::collections::HashSet<i32>,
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
            last1: None,
            seq1: 0,
            read: 0,
            carried: Vec::new(),
            buttons: 0,
            drag1: None,
            edge: None,
            menubar: true,
            sent_icons: std::collections::HashSet::new(),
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

    /// Display 2 as it is, and the counter's rate when macOS tells it.
    fn greeting(&mut self) -> Vec<Msg> {
        let mut v: Vec<Msg> = self.display_msg().into_iter().collect();
        match self.p.tick_hz() {
            0 => {}
            hz if !v.is_empty() => v.push(Msg::Clock { hz }),
            _ => {}
        }
        v
    }

    /// Whether display 2 is arranged (a layout was taken).
    pub fn arranged(&self) -> bool {
        self.display.is_some()
    }

    /// Collect `Msg::AppIcon` messages for any layer-0 macOS app PIDs in `list` not yet sent this session.
    pub fn take_missing_icons(&mut self, list: &[Win]) -> Vec<Msg> {
        let mut out = Vec::new();
        for w in list {
            if w.layer != 0 || w.pid <= 0 || !self.sent_icons.insert(w.pid) {
                continue;
            }
            if let Some(png_b64) = self.p.app_icon(w.pid) {
                if !png_b64.is_empty() {
                    out.push(Msg::AppIcon { pid: w.pid, png_b64 });
                }
            }
        }
        out
    }

    /// What a new client gets first: display 2 as it is, and its windows.
    pub fn hello(&mut self) -> Vec<Msg> {
        self.sent_icons.clear();
        let mut v = self.greeting();
        if let Some(list) = self.current() {
            v.extend(self.take_missing_icons(&list));
            v.push(Msg::Windows {
                seq: self.seq,
                time: self.read,
                list,
            });
        }
        if let Some(list) = self.last1.clone() {
            v.push(Msg::Windows1 { seq: self.seq1, list });
        }
        v
    }

    fn current(&mut self) -> Option<Vec<Win>> {
        let (a, _) = self.display?;
        self.read = self.p.ticks();
        let mut raws = self.p.windows();
        if self.carry_at_the_edge(&raws) {
            self.read = self.p.ticks();
            raws = self.p.windows();
        }
        Some(on_display(&raws, (a.d2_x, a.d2_y, a.d2_w, a.d2_h)))
    }

    /// Borderless: the window being dragged on display 1 has an edge beyond it. It is carried to display 2 now, at
    /// the same Windows screen place, and not when the pointer leaves the desktop window: what of it is beyond
    /// display 1's right edge is on display 2's left columns, which are the Windows screen's left side, and nothing
    /// of macOS is beyond the other edges, so until the carry that part showed at the wrong place or not at all (the
    /// user's report, 2026-12-19). True when a window was carried.
    fn carry_at_the_edge(&mut self, raws: &[RawWin]) -> bool {
        let (Some((a, _)), Some(i), Some(Drag1 { wid, was, at, grab })) = (self.display, self.inputs, self.drag1)
        else {
            return false;
        };
        if i.mode != Mode::Borderless || self.edge.is_some() || self.buttons & crate::logic::LEFT == 0 {
            return false;
        }
        let Some(w) = raws.iter().find(|r| r.wid == wid) else {
            return false;
        };
        let moved = (w.x - was.0).abs() >= 1.0 || (w.y - was.1).abs() >= 1.0;
        let (left, top) = (a.d1_x as f64, a.d1_y as f64);
        let beyond = w.x < left || w.y < top || w.x + w.w > left + i.d1_w as f64 || w.y + w.h > top + i.d1_h as f64;
        if !moved || !beyond {
            return false;
        }
        let w = w.clone();
        if self.carry_window(&i, &a, &w, at, grab) {
            self.edge = Some(wid);
        }
        self.drag1 = None;
        true
    }

    /// The windows-only mode's display 1: each window that appeared on it is moved to display 2 at the Windows place
    /// the notional desktop gives it (once; again only after it was seen off display 1), and display 1's menus when
    /// they changed. Nothing in the borderless mode.
    pub fn poll_display1(&mut self) -> Option<Msg> {
        let (Some((a, _)), Some(i)) = (self.display, self.inputs) else {
            return None;
        };
        if i.mode != Mode::Windows {
            return None;
        }
        let raws = self.p.windows();
        let d1 = (a.d1_x, a.d1_y, i.d1_w, i.d1_h);
        let carry = to_carry(&raws, d1);
        self.carried.retain(|w| carry.iter().any(|c| c.0 == *w));
        for (wid, x, y) in carry {
            if self.carried.contains(&wid) {
                continue;
            }
            self.carried.push(wid);
            let to = d1_to_d2(&i, &a, x, y);
            if let Err(e) = self.p.act(wid, Action::Move(to.0, to.1)) {
                self.errors.push(format!("window {wid} to display 2: {e}"));
            }
        }
        let mut list = menus_on(&raws, d1);
        if !list.iter().any(|w| w.layer == 20) {
            if let Some(dock) = self.p.dock_bar(d1) {
                if crate::logic::is_dock_bar(&dock, d1) {
                    let (dx, dy) = (d1.0 as f64, d1.1 as f64);
                    list.push(Win {
                        wid: dock.wid,
                        pid: dock.pid,
                        layer: dock.layer,
                        x: (dock.x - dx).round() as i32,
                        y: (dock.y - dy).round() as i32,
                        w: dock.w.round() as u32,
                        h: dock.h.round() as u32,
                        order: list.len() as u32,
                        title: if dock.title.is_empty() { dock.owner } else { dock.title },
                    });
                }
            }
        }
        if self.last1.as_ref() == Some(&list) {
            return None;
        }
        self.seq1 += 1;
        self.last1 = Some(list.clone());
        Some(Msg::Windows1 { seq: self.seq1, list })
    }

    /// The windows block when display 2's windows changed since the last one sent.
    pub fn poll(&mut self) -> Option<Msg> {
        let list = self.current()?;
        if self.last.as_ref() == Some(&list) {
            return None;
        }
        self.seq += 1;
        self.last = Some(list.clone());
        Some(Msg::Windows {
            seq: self.seq,
            time: self.read,
            list,
        })
    }

    /// Poll display 2's windows and prepend `Msg::AppIcon` for any unsent layer-0 app PIDs.
    fn poll_with_icons(&mut self) -> Vec<Msg> {
        let mut out = Vec::new();
        if let Some(m) = self.poll() {
            if let Msg::Windows { ref list, .. } = m {
                out.extend(self.take_missing_icons(list));
            }
            out.push(m);
        }
        out
    }

    /// Called when the last presenter client disconnects (e.g. live switch back to Desktop mode): release virtual
    /// display 2 so macOS returns all windows to display 1, and restore Dock auto-hide if we enabled it for Coherence.
    pub fn on_idle(&mut self) {
        self.p.set_dock_autohide(false);
        self.p.release_display();
        self.display = None;
        self.asked = None;
        self.inputs = None;
        self.last = None;
        self.last1 = None;
        self.carried.clear();
        self.buttons = 0;
        self.drag1 = None;
        self.edge = None;
        self.sent_icons.clear();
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
                    let prev_mode = self.inputs.map(|i| i.mode);
                    if self.inputs == Some(inputs) {
                        return self.greeting();
                    }
                    self.inputs = Some(inputs);
                    let mut v = self.greeting();
                    if prev_mode != Some(mode) {
                        self.p.set_dock_autohide(mode == Mode::Windows);
                        self.carried.clear();
                        self.drag1 = None;
                        self.edge = None;
                        self.last = None;
                        self.last1 = None;
                        self.sent_icons.clear();
                        if mode == Mode::Windows {
                            v.extend(self.poll_display1());
                        } else {
                            self.seq1 += 1;
                            v.push(Msg::Windows1 {
                                seq: self.seq1,
                                list: Vec::new(),
                            });
                        }
                        v.extend(self.poll_with_icons());
                    }
                    return v;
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
                        self.p.set_dock_autohide(mode == Mode::Windows);
                        self.asked = Some(a);
                        self.display = Some((Arrangement { d2_x: x, d2_y: y, ..a }, id));
                        self.inputs = Some(inputs);
                        self.carried.clear();
                        self.drag1 = None;
                        self.edge = None;
                        self.last = None;
                        self.last1 = None;
                        self.sent_icons.clear();
                        let mut v = self.greeting();
                        v.extend(self.poll_display1());
                        v.extend(self.poll_with_icons());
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
                self.pointer(x, y, buttons);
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
                // the window the pointer leaves the desktop window with was carried when its edge left display 1
                if self.edge.is_none() {
                    self.carry(x, y);
                }
                self.drag1 = None;
                vec![]
            }
            Msg::Resize { w, h } => {
                let tw = w.clamp(640, 3840) & !7;
                let th = h.clamp(480, 2160) & !1;
                if self.p.display1() == (tw, th) {
                    return vec![];
                }
                match self.p.set_display1_mode(tw, th) {
                    Ok((nw, nh)) => {
                        if let Some(mut inputs) = self.inputs {
                            inputs.d1_w = nw;
                            inputs.d1_h = nh;
                            if let Some(a) = arrange(&inputs) {
                                if self.asked != Some(a) {
                                    if let Ok((id, x, y)) = self.p.arrange(&a) {
                                        self.asked = Some(a);
                                        self.display = Some((Arrangement { d2_x: x, d2_y: y, ..a }, id));
                                        self.inputs = Some(inputs);
                                        self.last = None;
                                        self.last1 = None;
                                        let mut v = self.greeting();
                                        v.extend(self.poll_display1());
                                        v.extend(self.poll_with_icons());
                                        return v;
                                    }
                                } else {
                                    self.inputs = Some(inputs);
                                }
                            }
                        }
                        vec![]
                    }
                    Err(e) => {
                        self.errors.push(format!("resize {tw}x{th}: {e}"));
                        vec![]
                    }
                }
            }
            Msg::Release => {
                self.on_idle();
                vec![]
            }
            Msg::ClipText(_) | Msg::ClipImage(_) | Msg::ClipFiles(_) => {
                if let Err(e) = self.p.set_clipboard(&m) {
                    self.errors.push(format!("clipboard: {e}"));
                }
                vec![]
            }
            Msg::TextInput(text) => {
                if let Err(e) = self.p.inject_text(&text) {
                    self.errors.push(format!("text-input: {e}"));
                }
                vec![]
            }
            Msg::DropFiles { x, y, paths } => {
                if let Err(e) = self.p.drop_files(x, y, &paths) {
                    self.errors.push(format!("drop-files: {e}"));
                }
                vec![]
            }
            Msg::ImeWindows(lock) => {
                self.p.set_ime_lock_ascii(lock);
                vec![]
            }
            Msg::Display { .. }
            | Msg::Clock { .. }
            | Msg::Windows { .. }
            | Msg::Tick { .. }
            | Msg::Windows1 { .. }
            | Msg::AppIcon { .. }
            | Msg::Gone => {
                self.errors.push(format!("not a presenter's message: {m:?}"));
                vec![]
            }
        }
    }

    /// The front window of layer 0 on display 1 under (x, y).
    fn on_display1(&mut self, i: &Inputs, a: &Arrangement, x: f64, y: f64) -> Option<RawWin> {
        let (d1w, d1h) = (i.d1_w as f64, i.d1_h as f64);
        let on_d1 = |r: &RawWin| {
            r.x < a.d1_x as f64 + d1w
                && r.x + r.w > a.d1_x as f64
                && r.y < a.d1_y as f64 + d1h
                && r.y + r.h > a.d1_y as f64
        };
        self.p.windows().into_iter().find(|r| {
            r.layer == 0 && r.alpha > 0.0 && on_d1(r) && x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
        })
    }

    /// The pointer at (x, y) with `buttons` held. Borderless: a press on a window of display 1 is remembered (its
    /// drag may take the window over display 1's edge), and once that window was carried there the presenter's
    /// display 1 points are display 2's until the button is let go; let go with the window wholly inside the desktop
    /// window, it goes back to display 1.
    fn pointer(&mut self, x: f64, y: f64, buttons: u32) {
        use crate::logic::LEFT;
        let geometry = self.display.map(|(a, _)| a).zip(self.inputs);
        let in_d1 = |i: &Inputs, a: &Arrangement| {
            x >= a.d1_x as f64
                && x < a.d1_x as f64 + i.d1_w as f64
                && y >= a.d1_y as f64
                && y < a.d1_y as f64 + i.d1_h as f64
        };
        let (mut px, mut py) = (x, y);
        if let (Some(_), Some((a, i))) = (self.edge, geometry) {
            if in_d1(&i, &a) {
                (px, py) = d1_to_d2(&i, &a, x, y);
            }
        }
        for ev in pointer_events(self.buttons, buttons) {
            self.p.post(ev, px, py);
        }
        let (pressed, released) = (buttons & !self.buttons & LEFT != 0, self.buttons & !buttons & LEFT != 0);
        self.buttons = buttons;
        let Some((a, i)) = geometry else { return };
        if i.mode != Mode::Borderless {
            return;
        }
        if pressed && self.edge.is_none() {
            self.drag1 = match in_d1(&i, &a) {
                true => self.on_display1(&i, &a, x, y).map(|w| Drag1 {
                    wid: w.wid,
                    was: (w.x, w.y),
                    at: (x, y),
                    grab: (x - w.x, y - w.y),
                }),
                false => None,
            };
        } else if let (Some(d), true) = (self.drag1.as_mut(), in_d1(&i, &a)) {
            d.at = (x, y);
        }
        if released {
            self.drag1 = None;
            if let Some(wid) = self.edge.take() {
                self.back_to_display1(&i, &a, wid);
            }
        }
    }

    /// The window on display 2 goes to display 1 at the same Windows screen place when all of it is within the
    /// desktop window there; else it stays the window of its own it is.
    fn back_to_display1(&mut self, i: &Inputs, a: &Arrangement, wid: u32) {
        let Some(w) = self.p.windows().into_iter().find(|r| r.wid == wid) else {
            return;
        };
        let to = d2_to_d1(i, a, w.x, w.y);
        let (left, top) = (a.d1_x as f64, a.d1_y as f64);
        if to.0 >= left && to.1 >= top && to.0 + w.w <= left + i.d1_w as f64 && to.1 + w.h <= top + i.d1_h as f64 {
            if let Err(e) = self.p.act(wid, Action::Move(to.0, to.1)) {
                self.errors.push(format!("window {wid} back to display 1: {e}"));
            }
            self.last = None;
        }
    }

    /// The front window of layer 0 on display 1 under (x, y): its drag there ends, it moves to display 2 at the same
    /// Windows screen place, and the drag goes on there from the same point of its title bar.
    fn carry(&mut self, x: f64, y: f64) {
        let (Some((a, _)), Some(i)) = (self.display, self.inputs) else {
            self.errors.push("carry before a layout".into());
            return;
        };
        let Some(w) = self.on_display1(&i, &a, x, y) else {
            self.errors.push(format!("carry {x} {y}: no window there"));
            return;
        };
        self.carry_window(&i, &a, &w, (x, y), (x - w.x, y - w.y));
    }

    /// `w` of display 1, dragged by its point `grab` with the pointer now at `at`: see [`Agent::carry`]. The press on
    /// display 2 is at `grab` in the window where it then is, not at the pointer's place: the window follows the
    /// pointer late, and a press beside the grabbed point can be on a button. False when it could not be moved.
    fn carry_window(&mut self, i: &Inputs, a: &Arrangement, w: &RawWin, at: (f64, f64), grab: (f64, f64)) -> bool {
        self.p.post(MouseEv::LeftUp, at.0, at.1);
        let to = d1_to_d2(i, a, w.x, w.y);
        if let Err(e) = self.p.act(w.wid, Action::Move(to.0, to.1)) {
            self.errors.push(format!("carry {}: {e}", w.wid));
            self.buttons = 0;
            return false;
        }
        // WindowServer shows an AX move some time after it returns (up to 300 ms, run 20261214-232734): the press on
        // display 2 waits for the window, else it lands beside it and the drag moves nothing (run 20261215-010124)
        let wid = w.wid;
        let there = |p: &mut P| {
            p.windows()
                .iter()
                .any(|r| r.wid == wid && (r.x - to.0).abs() < 2.0 && (r.y - to.1).abs() < 2.0)
        };
        let mut n = 0;
        while !there(&mut self.p) {
            n += 1;
            if n > 60 {
                self.errors
                    .push(format!("carry {wid}: the window did not reach {},{}", to.0, to.1));
                self.buttons = 0;
                return false;
            }
            self.p.wait(std::time::Duration::from_millis(10));
        }
        self.p.post(MouseEv::LeftDown, to.0 + grab.0, to.1 + grab.1);
        self.buttons = crate::logic::LEFT;
        self.last = None;
        true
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
        /// how long an action on a window takes
        pub slow: std::time::Duration,
        /// the counter, stepped by 10 at each read; 0 rate: no counter
        pub ticks: u64,
        pub hz: u64,
        pub dock_autohide: Vec<bool>,
        pub d1_size: Option<(u32, u32)>,
        pub resizes: Vec<(u32, u32)>,
        pub released: u32,
        pub pending_clip: Option<Msg>,
        pub icons: std::collections::HashMap<i32, String>,
    }

    impl Platform for Fake {
        fn app_icon(&mut self, pid: i32) -> Option<String> {
            self.icons.get(&pid).cloned()
        }
        fn poll_clipboard(&mut self) -> Option<Msg> {
            self.pending_clip.take()
        }
        fn set_dock_autohide(&mut self, enable: bool) {
            self.dock_autohide.push(enable);
        }
        fn release_display(&mut self) {
            self.released += 1;
        }
        fn set_display1_mode(&mut self, w: u32, h: u32) -> Result<(u32, u32), String> {
            self.resizes.push((w, h));
            self.d1_size = Some((w, h));
            Ok((w, h))
        }
        fn display1(&mut self) -> (u32, u32) {
            self.d1_size.unwrap_or((1280, 800))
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
        fn ticks(&mut self) -> u64 {
            self.ticks += 10;
            self.ticks
        }
        fn tick_hz(&mut self) -> u64 {
            self.hz
        }
        fn act(&mut self, wid: u32, a: Action) -> Result<(), String> {
            self.acts.push((wid, a));
            std::thread::sleep(self.slow);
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
            Msg::Windows { seq: 1, list, .. } => assert_eq!((list[0].wid, list[0].x), (37, 220)),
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
    fn a_list_carries_the_counter_read_just_before_its_windows() {
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            hz: 1000,
            ..Default::default()
        });
        let r = a.handle(layout());
        assert_eq!(r[1], Msg::Clock { hz: 1000 }, "the rate after display 2: {r:?}");
        assert!(matches!(r[2], Msg::Windows { time: 10, .. }), "{r:?}");
        assert_eq!(a.poll(), None);
        assert_eq!(a.read, 20, "a read that found nothing new has its time too");
        a.p.wins = vec![textedit(1600.0)];
        assert!(matches!(a.poll(), Some(Msg::Windows { seq: 2, time: 30, .. })));
        let quiet = Agent::new(Fake::default()).hello();
        assert!(
            !quiet.iter().any(|m| matches!(m, Msg::Clock { .. })),
            "no rate known: no clock line"
        );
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
        assert!(matches!(a.poll(), Some(Msg::Windows { seq: 3, list, .. }) if list.is_empty()));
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

    /// A window 400 wide on display 1 at (x, 200), pressed on its title bar and dragged by `by`: WindowServer has
    /// moved it when the windows are next read.
    fn dragged(x: f64, by: f64) -> Agent<Fake> {
        let mut te = textedit(x);
        (te.y, te.w, te.h) = (200.0, 400.0, 300.0);
        let mut a = Agent::new(Fake {
            wins: vec![te],
            ..Default::default()
        });
        a.handle(layout());
        let press = (x + 100.0, 215.0);
        a.handle(Msg::Pointer {
            x: press.0,
            y: press.1,
            buttons: 1,
        });
        a.handle(Msg::Pointer {
            x: press.0 + by,
            y: press.1,
            buttons: 1,
        });
        a.p.wins[0].x = x + by;
        a.p.acts.clear();
        a.p.posted.clear();
        a
    }

    #[test]
    fn a_window_dragged_over_display_1s_right_edge_is_carried_when_its_edge_crosses() {
        // 800..1200, dragged 100 to the right: 80 of it past display 1's 1280, the pointer still at 1000
        let mut a = dragged(800.0, 100.0);
        a.poll();
        // display 1 (900, 200) is Windows (1000, 300) is display 2 (1280 + 1000, 300)
        assert_eq!(a.p.acts, vec![(37, Action::Move(2280.0, 300.0))]);
        assert_eq!(
            a.p.posted,
            vec![(MouseEv::LeftUp, 1000.0, 215.0), (MouseEv::LeftDown, 2380.0, 315.0)],
            "the drag goes on from the same point of the title bar"
        );
        // the presenter still sends display 1's points while the pointer is in the desktop window
        a.handle(Msg::Pointer {
            x: 1010.0,
            y: 220.0,
            buttons: 1,
        });
        assert_eq!(a.p.posted[2], (MouseEv::LeftDragged, 2390.0, 320.0));
        // and its own carry, when the pointer leaves the desktop window, is this one: not made again
        a.handle(Msg::Carry { x: 1279.0, y: 220.0 });
        a.handle(Msg::Pointer {
            x: 2700.0,
            y: 320.0,
            buttons: 1,
        });
        assert_eq!(a.p.acts.len(), 1);
        assert_eq!(
            a.p.posted[3],
            (MouseEv::LeftDragged, 2700.0, 320.0),
            "display 2's points as they are"
        );
        assert!(a.errors.is_empty(), "{:?}", a.errors);
    }

    #[test]
    fn the_press_on_display_2_is_at_the_point_of_the_window_the_drag_began_at() {
        // the window follows the pointer a frame late: the pointer is 30 further than the window has come. A press
        // at the pointer's place would be 30 off in the window, on a button of its title bar (run 20261219-024637:
        // the calculator was carried and then stood still)
        let mut a = dragged(800.0, 100.0);
        a.handle(Msg::Pointer {
            x: 1030.0,
            y: 215.0,
            buttons: 1,
        });
        a.p.posted.clear();
        a.poll();
        assert_eq!(a.p.acts, vec![(37, Action::Move(2280.0, 300.0))]);
        assert_eq!(
            a.p.posted,
            vec![(MouseEv::LeftUp, 1030.0, 215.0), (MouseEv::LeftDown, 2380.0, 315.0)]
        );
    }

    #[test]
    fn a_window_dragged_over_display_1s_left_edge_is_carried_too() {
        // nothing of macOS is left of display 1: the part beyond the edge was not drawn at all
        let mut a = dragged(50.0, -100.0);
        a.poll();
        // display 1 (-50, 200) is Windows (50, 300) is display 2 (1280 + 50, 300)
        assert_eq!(a.p.acts, vec![(37, Action::Move(1330.0, 300.0))]);
    }

    #[test]
    fn a_window_within_display_1_or_one_only_pressed_is_not_carried() {
        let mut a = dragged(300.0, 100.0);
        a.poll();
        assert!(a.p.acts.is_empty(), "wholly on display 1");
        // over the edge already and pressed, not moved: a click in it
        let mut a = dragged(1000.0, 0.0);
        a.poll();
        assert!(a.p.acts.is_empty());
        // the button let go before the windows were read
        let mut a = dragged(800.0, 100.0);
        a.handle(Msg::Pointer {
            x: 1000.0,
            y: 215.0,
            buttons: 0,
        });
        a.poll();
        assert!(a.p.acts.is_empty());
    }

    #[test]
    fn a_window_carried_by_its_edge_and_let_go_wholly_inside_goes_back_to_display_1() {
        let mut a = dragged(800.0, 100.0);
        a.poll();
        a.p.acts.clear();
        // dragged back: at display 2 (2000, 300), Windows (720, 300), display 1 (620, 200): 620..1020 of 1280
        a.p.wins[0].x = 2000.0;
        a.handle(Msg::Pointer {
            x: 720.0,
            y: 215.0,
            buttons: 0,
        });
        assert_eq!(a.p.acts, vec![(37, Action::Move(620.0, 200.0))]);
        // let go with a part outside: it stays the window of its own it is
        let mut a = dragged(800.0, 100.0);
        a.poll();
        a.p.acts.clear();
        a.handle(Msg::Pointer {
            x: 1000.0,
            y: 215.0,
            buttons: 0,
        });
        assert!(a.p.acts.is_empty());
        // and a later press is a new one: display 1's points are display 1's again
        a.handle(Msg::Pointer {
            x: 500.0,
            y: 500.0,
            buttons: 0,
        });
        assert_eq!(a.p.posted.last(), Some(&(MouseEv::Moved, 500.0, 500.0)));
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

    /// The windows-only mode's layout: a 1920x1080 screen, the notional desktop at the work area's top left, 100%.
    fn windows_layout() -> Msg {
        Msg::Layout {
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
            mode: Mode::Windows,
        }
    }

    fn on_d1(wid: u32, layer: i32, (x, y, w, h): (f64, f64, f64, f64), owner: &str, title: &str) -> RawWin {
        RawWin {
            wid,
            layer,
            x,
            y,
            w,
            h,
            owner: owner.into(),
            title: title.into(),
            ..textedit(0.0)
        }
    }

    #[test]
    fn windows_mode_moves_a_new_window_to_display_2() {
        let mut a = Agent::new(Fake {
            wins: vec![on_d1(37, 0, (100.0, 100.0, 603.0, 505.0), "TextEdit", "Untitled")],
            ..Default::default()
        });
        let r = a.handle(windows_layout());
        assert_eq!(a.p.acts, vec![(37, Action::Move(1380.0, 100.0))]);
        assert!(
            r.iter()
                .any(|m| matches!(m, Msg::Windows { list, .. } if list.len() == 1 && list[0].x == 100)),
            "initial window is on display 2 immediately: {r:?}"
        );
        // A new window appearing later on display 1 is also moved on poll_display1 and reported by poll.
        a.p.wins
            .push(on_d1(38, 0, (200.0, 150.0, 400.0, 300.0), "Finder", "Finder"));
        a.poll_display1();
        assert_eq!(a.p.acts.last(), Some(&(38, Action::Move(1480.0, 150.0))));
        assert!(
            matches!(a.poll(), Some(Msg::Windows { list, .. }) if list.len() == 2 && list.iter().any(|w| w.wid == 38 && w.x == 200)),
            "new window is display 2's now"
        );
    }

    #[test]
    fn an_alert_on_display_1_is_carried_too() {
        let mut a = Agent::new(Fake {
            wins: vec![on_d1(44, 0, (490.0, 325.0, 300.0, 150.0), "TextEdit", "")],
            ..Default::default()
        });
        a.handle(windows_layout());
        a.poll_display1();
        assert_eq!(a.p.acts, vec![(44, Action::Move(1770.0, 325.0))]);
    }

    #[test]
    fn a_carried_window_is_not_moved_again() {
        let mut a = Agent::new(Fake {
            wins: vec![on_d1(37, 0, (100.0, 100.0, 603.0, 505.0), "TextEdit", "Untitled")],
            stuck: true,
            ..Default::default()
        });
        a.handle(windows_layout());
        a.poll_display1();
        a.poll_display1();
        assert_eq!(a.p.acts.len(), 1, "{:?}", a.p.acts);
    }

    #[test]
    fn borderless_mode_carries_nothing_by_itself() {
        let mut a = Agent::new(Fake {
            wins: vec![
                on_d1(37, 0, (100.0, 100.0, 603.0, 505.0), "TextEdit", "Untitled"),
                on_d1(19, 24, (0.0, 0.0, 1280.0, 24.0), "Window Server", "Menubar"),
            ],
            ..Default::default()
        });
        a.handle(layout());
        assert_eq!(a.poll_display1(), None);
        assert!(a.p.acts.is_empty());
    }

    #[test]
    fn windows_mode_reports_display_1s_menus() {
        let mut a = Agent::new(Fake {
            wins: vec![
                on_d1(19, 24, (0.0, 0.0, 1280.0, 24.0), "Window Server", "Menubar"),
                on_d1(90, 101, (10.0, 24.0, 240.0, 300.0), "TextEdit", ""),
            ],
            ..Default::default()
        });
        let r = a.handle(windows_layout());
        let w1: Vec<&Msg> = r.iter().filter(|m| matches!(m, Msg::Windows1 { .. })).collect();
        match w1.as_slice() {
            [Msg::Windows1 { seq: 1, list }] => {
                assert_eq!(list.iter().map(|w| w.wid).collect::<Vec<_>>(), vec![19, 90]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(a.poll_display1(), None, "no change, nothing sent");
        a.p.wins.pop();
        assert_eq!(
            a.poll_display1(),
            Some(Msg::Windows1 {
                seq: 2,
                list: vec![Win {
                    order: 0,
                    ..on_display(&a.p.wins, (0, 0, 1280, 800))[0].clone()
                }]
            })
        );
        assert!(
            a.hello().iter().any(|m| matches!(m, Msg::Windows1 { seq: 2, .. })),
            "a new client gets them too"
        );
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

    #[test]
    fn borderless_to_windows_same_arrangement_migrates_display1_windows() {
        // Regression guard for v0.3.0 / 6.4: hot-switching Hybrid (Borderless) -> Coherence (Windows) keeps the
        // same Arrangement (same virtual screen and DPI), so handle(Msg::Layout) must NOT early-return before
        // updating inputs.mode, toggling Dock auto-hide, and moving Display 1 windows onto Display 2.
        let mut a = Agent::new(Fake {
            wins: vec![
                on_d1(37, 0, (100.0, 100.0, 603.0, 505.0), "TextEdit", "Untitled"),
                on_d1(19, 24, (0.0, 0.0, 1280.0, 24.0), "Window Server", "Menubar"),
            ],
            ..Default::default()
        });
        let borderless = Msg::Layout {
            win_virtual: Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            desktop: Rect {
                x: 200,
                y: 120,
                w: 1280,
                h: 800,
            },
            dpi: 96,
            mode: Mode::Borderless,
        };
        a.handle(borderless);
        assert_eq!(a.p.arranged.len(), 1);
        assert_eq!(a.p.dock_autohide, vec![false]);
        assert!(a.p.acts.is_empty(), "borderless keeps windows on display 1");

        // Switch to Coherence (Windows) on the same monitor: identical Arrangement, different mode & notional desktop.
        let replies = a.handle(windows_layout());
        assert_eq!(a.p.arranged.len(), 1, "display 2 does not need to be re-arranged");
        assert_eq!(
            a.p.dock_autohide,
            vec![false, true],
            "Dock auto-hide enabled for Coherence"
        );
        assert_eq!(
            a.p.acts,
            vec![(37, Action::Move(1380.0, 100.0))],
            "Display 1 app window migrated to Display 2 immediately"
        );
        assert!(
            replies
                .iter()
                .any(|m| matches!(m, Msg::Windows { list, .. } if list.iter().any(|w| w.wid == 37))),
            "migrated window reported in Msg::Windows immediately: {replies:?}"
        );
        assert!(
            replies
                .iter()
                .any(|m| matches!(m, Msg::Windows1 { list, .. } if list.iter().any(|w| w.wid == 19))),
            "Display 1 menubar reported in Msg::Windows1 immediately: {replies:?}"
        );
    }

    #[test]
    fn windows_to_borderless_same_arrangement_restores_dock_and_stops_carrying() {
        let mut a = Agent::new(Fake {
            wins: vec![
                on_d1(37, 0, (100.0, 100.0, 603.0, 505.0), "TextEdit", "Untitled"),
                on_d1(19, 24, (0.0, 0.0, 1280.0, 24.0), "Window Server", "Menubar"),
            ],
            ..Default::default()
        });
        a.handle(windows_layout());
        assert_eq!(a.p.dock_autohide, vec![true]);
        a.p.acts.clear();

        // Switch back to Hybrid (Borderless) on the same monitor.
        let replies = a.handle(Msg::Layout {
            win_virtual: Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            desktop: Rect {
                x: 200,
                y: 120,
                w: 1280,
                h: 800,
            },
            dpi: 96,
            mode: Mode::Borderless,
        });
        assert_eq!(a.p.dock_autohide, vec![true, false]);
        assert!(
            replies
                .iter()
                .any(|m| matches!(m, Msg::Windows1 { list, .. } if list.is_empty())),
            "Display 1 menu overlays cleared on switch back to Borderless: {replies:?}"
        );
        // A new window appearing on Display 1 is no longer auto-carried to Display 2.
        a.p.wins
            .push(on_d1(55, 0, (120.0, 120.0, 400.0, 300.0), "Finder", "Finder"));
        assert_eq!(a.poll_display1(), None);
        assert!(a.p.acts.is_empty());
    }

    #[test]
    fn borderless_desktop_move_updates_inputs_without_rearranging() {
        let mut a = Agent::new(Fake {
            wins: vec![on_d1(37, 0, (100.0, 100.0, 400.0, 300.0), "TextEdit", "Untitled")],
            ..Default::default()
        });
        a.handle(layout());
        assert_eq!(a.p.arranged.len(), 1);
        // Move the Windows desktop window from (100, 100) to (400, 250) on the same virtual screen.
        a.handle(Msg::Layout {
            win_virtual: Rect {
                x: 0,
                y: 0,
                w: 2560,
                h: 1440,
            },
            desktop: Rect {
                x: 400,
                y: 250,
                w: 1280,
                h: 800,
            },
            dpi: 96,
            mode: Mode::Borderless,
        });
        assert_eq!(a.p.arranged.len(), 1, "desktop move does not re-arrange display 2");
        a.handle(Msg::Pointer {
            x: 150.0,
            y: 115.0,
            buttons: 1,
        });
        a.handle(Msg::Carry { x: 150.0, y: 115.0 });
        // Display 1 (100, 100) + desktop origin (400, 250) = Windows (500, 350) -> Display 2 (1280 + 500, 350).
        assert_eq!(a.p.acts, vec![(37, Action::Move(1780.0, 350.0))]);
    }

    #[test]
    fn resize_aligns_width_updates_display1_and_release_clears_display2() {
        let mut a = Agent::new(Fake::default());
        a.handle(layout());
        assert!(a.arranged());
        // Width 1605 is aligned down to 1600 (multiple of 8); height 950 kept.
        let r = a.handle(Msg::Resize { w: 1605, h: 950 });
        assert_eq!(a.p.resizes, vec![(1600, 950)]);
        assert_eq!(a.p.display1(), (1600, 950));
        // Since d1_w changed from 1280 -> 1600, display 2 shifted right to x=1600 and greeting was emitted.
        assert!(
            r.iter().any(|m| matches!(m, Msg::Display { x: 1600, .. })),
            "expected updated Display after d1 resize: {r:?}"
        );
        // Same size again is a no-op.
        a.handle(Msg::Resize { w: 1600, h: 950 });
        assert_eq!(a.p.resizes.len(), 1);
        // Msg::Release drops virtual display 2 cleanly while keeping the link alive.
        a.handle(Msg::Release);
        assert!(!a.arranged());
        assert_eq!(a.p.released, 1);
    }

    #[test]
    fn app_icon_is_sent_on_layout_and_resent_after_mode_switch_and_idle() {
        let mut icons = std::collections::HashMap::new();
        icons.insert(527, "iVBORw0KGgo=".to_string());
        let mut a = Agent::new(Fake {
            wins: vec![textedit(1500.0)],
            icons,
            ..Default::default()
        });
        // 1. First Borderless layout emits AppIcon before Windows.
        let r1 = a.handle(layout());
        assert!(
            r1.iter()
                .any(|m| matches!(m, Msg::AppIcon { pid: 527, png_b64 } if png_b64 == "iVBORw0KGgo=")),
            "expected AppIcon on initial layout: {r1:?}"
        );
        // 2. Switching Borderless -> Windows -> Borderless re-emits AppIcon so the presenter always has it.
        let win_layout = Msg::Layout {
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
            mode: Mode::Windows,
        };
        let r2 = a.handle(win_layout);
        assert!(
            r2.iter().any(|m| matches!(m, Msg::AppIcon { pid: 527, .. })),
            "expected AppIcon after switch to Windows: {r2:?}"
        );
        let r3 = a.handle(layout());
        assert!(
            r3.iter().any(|m| matches!(m, Msg::AppIcon { pid: 527, .. })),
            "expected AppIcon after switch back to Borderless: {r3:?}"
        );
        // 3. Msg::Release (Desktop mode) -> Borderless also re-emits AppIcon.
        a.handle(Msg::Release);
        let r4 = a.handle(layout());
        assert!(
            r4.iter().any(|m| matches!(m, Msg::AppIcon { pid: 527, .. })),
            "expected AppIcon after Release -> Borderless: {r4:?}"
        );
    }
}
