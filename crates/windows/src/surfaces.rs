// SPDX-License-Identifier: GPL-2.0-only
//! The captured windows (surfaces 1..16, Route C): one borderless, topmost window and swap chain per surface, the
//! surface's size, its whole client area macOS's (Alt+drag moves it). A surface that appears gets a window; a new epoch
//! or geometry rebuilds it (the old epoch's frames are forgotten); a surface that leaves the section takes its window
//! with it. At most 16 (--window-cap for the tests): a new surface past the cap first evicts a closed, minimized or
//! hidden window, else it is refused and counted until one frees (the relay's stall policy releases its frames).
//! Alt+F11 hides all of them (they still show and ACK frames) and shows them again. Closing one only hides it and
//! stops its ACKs (the window stays open in macOS); it does not come back, evicted or not, while its surface lives.
use crate::events::SURFACE_CLASS;
use crate::render::{Gpu, Target};
use crate::vail::{Snapshot, View};
use std::collections::HashSet;
use windows::core::HSTRING;
use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, IsIconic, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, WINDOW_STYLE,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

pub struct Win {
    pub id: u32,
    pub origin: (i32, i32),
    pub hwnd: HWND,
    width: u32,
    height: u32,
    epoch: u64,
    target: Option<Target>,
    pub closed: bool,
    last: Option<(u64, u64)>, // the frame and epoch shown last
    pub shown: u64,
}

impl Drop for Win {
    fn drop(&mut self) {
        self.target = None;
        // SAFETY: this window
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

pub struct Surfaces {
    instance: HINSTANCE,
    cap: usize,
    pub hidden: bool, // Alt+F11
    wins: Vec<Win>,
    blocked: HashSet<u32>,    // refused at the cap until a window frees
    closed_ids: HashSet<u32>, // closed by the user: no window again while the surface lives
    counted: HashSet<u32>,    // refusals already counted
    next_pos: u32,
    pub created: u64,
    pub rebuilt: u64,
    pub evicted: u64,
    pub rejected: u64,
    pub closed: u64,
}

impl Surfaces {
    pub fn new(instance: HINSTANCE, cap: usize) -> Surfaces {
        Surfaces {
            instance,
            cap,
            hidden: false,
            wins: Vec::new(),
            blocked: HashSet::new(),
            closed_ids: HashSet::new(),
            counted: HashSet::new(),
            next_pos: 0,
            created: 0,
            rebuilt: 0,
            evicted: 0,
            rejected: 0,
            closed: 0,
        }
    }

    pub fn by_hwnd(&self, hwnd: HWND) -> Option<&Win> {
        self.wins.iter().find(|w| w.hwnd == hwnd)
    }

    pub fn wins(&self) -> &[Win] {
        &self.wins
    }

    fn window(&mut self, s: &Snapshot) -> Result<HWND, String> {
        // cascade over a few offsets, so that rebuilds never walk a window off the screen
        let off = (self.next_pos % 8) as i32 * 32;
        self.next_pos += 1;
        let style = WS_POPUP | if self.hidden { WINDOW_STYLE(0) } else { WS_VISIBLE };
        // SAFETY: a window of the registered class
        unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                SURFACE_CLASS,
                &HSTRING::from(format!("Beringia surface {}", s.id)),
                style,
                64 + off,
                64 + off,
                s.width as i32,
                s.height as i32,
                None,
                None,
                Some(self.instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))
    }

    fn victim(&self) -> Option<usize> {
        // SAFETY: the windows' state
        let iconic = |w: &Win| unsafe { IsIconic(w.hwnd).as_bool() };
        let visible = |w: &Win| unsafe { IsWindowVisible(w.hwnd).as_bool() };
        self.wins
            .iter()
            .position(|w| w.closed)
            .or_else(|| self.wins.iter().position(iconic))
            .or_else(|| self.wins.iter().position(|w| !visible(w)))
    }

    /// The window of a live surface, made when there is none: Ok(None) when the cap refuses it, Err when Windows
    /// would not make a window (the caller ends).
    pub fn ensure(&mut self, gpu: &Gpu, s: &Snapshot) -> Result<Option<usize>, String> {
        if let Some(i) = self.wins.iter().position(|w| w.id == s.id) {
            self.wins[i].origin = (s.window_x, s.window_y);
            return Ok(Some(i));
        }
        if self.blocked.contains(&s.id) || self.closed_ids.contains(&s.id) {
            return Ok(None);
        }
        if self.wins.len() >= self.cap {
            let Some(v) = self.victim() else {
                self.blocked.insert(s.id);
                if self.counted.insert(s.id) {
                    self.rejected += 1;
                }
                return Ok(None);
            };
            println!(
                "beringia-windows: window cap {}: evicting surface {} for surface {}",
                self.cap, self.wins[v].id, s.id
            );
            self.wins.remove(v);
            self.evicted += 1;
            self.blocked.clear();
        }
        let hwnd = self.window(s)?;
        let target = Target::new(gpu, hwnd, s.width, s.height).inspect_err(|_| {
            // SAFETY: the window just made
            let _ = unsafe { DestroyWindow(hwnd) };
        })?;
        self.wins.push(Win {
            id: s.id,
            origin: (s.window_x, s.window_y),
            hwnd,
            width: s.width,
            height: s.height,
            epoch: s.epoch,
            target: Some(target),
            closed: false,
            last: None,
            shown: 0,
        });
        self.created += 1;
        println!(
            "beringia-windows: surface {} epoch {} window {:#x} {}x{}",
            s.id, s.epoch, hwnd.0 as usize, s.width, s.height
        );
        Ok(Some(self.wins.len() - 1))
    }

    /// Shows the surface's latest frame in its window unless it is closed or shown already (a new epoch or geometry
    /// rebuilds the window first): true when it was presented, and is the caller's to ACK.
    pub fn show(&mut self, gpu: &Gpu, i: usize, view: &View, s: &Snapshot) -> Result<bool, String> {
        if self.wins[i].closed {
            return Ok(false);
        }
        let w = &self.wins[i];
        if w.epoch != s.epoch || (w.width, w.height) != (s.width, s.height) {
            let hwnd = self.window(s)?;
            let target = Target::new(gpu, hwnd, s.width, s.height)?;
            let w = &mut self.wins[i];
            w.target = None;
            // SAFETY: the old window
            let _ = unsafe { DestroyWindow(w.hwnd) };
            (w.hwnd, w.width, w.height, w.epoch, w.target, w.last) =
                (hwnd, s.width, s.height, s.epoch, Some(target), None);
            self.rebuilt += 1;
            println!(
                "beringia-windows: surface {} epoch {} window {:#x} {}x{} (rebuilt)",
                s.id, s.epoch, hwnd.0 as usize, s.width, s.height
            );
        }
        let w = &mut self.wins[i];
        if w.last == Some((s.frame, s.epoch)) {
            return Ok(false);
        }
        let t = w.target.as_mut().unwrap();
        t.upload(gpu, view.pixels(s), s.width, s.height, s.stride)?;
        if !t.draw(gpu, (0, 0, s.width, s.height)) {
            return Err(format!("surface {}: Present failed", s.id));
        }
        w.last = Some((s.frame, s.epoch));
        w.shown += 1;
        Ok(true)
    }

    /// The windows of surfaces no longer in the section are destroyed; refusals of those are forgotten.
    pub fn retain(&mut self, live: &[u32]) {
        let before = self.wins.len();
        self.wins.retain(|w| {
            let keep = live.contains(&w.id);
            if !keep {
                println!("beringia-windows: surface {} gone, its window closed", w.id);
            }
            keep
        });
        if self.wins.len() != before {
            self.blocked.clear();
        }
        self.blocked.retain(|id| live.contains(id));
        self.closed_ids.retain(|id| live.contains(id));
        let blocked = &self.blocked;
        self.counted.retain(|id| blocked.contains(id) || live.contains(id));
    }

    /// Alt+F11.
    pub fn toggle(&mut self) {
        self.hidden = !self.hidden;
        for w in self.wins.iter().filter(|w| !w.closed) {
            // SAFETY: the window
            let _ = unsafe { ShowWindow(w.hwnd, if self.hidden { SW_HIDE } else { SW_SHOWNOACTIVATE }) };
        }
        println!(
            "beringia-windows: window surfaces {}",
            if self.hidden { "hidden" } else { "shown" }
        );
    }

    /// A close request: the window hidden, its surface no longer shown or ACKed.
    pub fn close(&mut self, hwnd: HWND) {
        if let Some(w) = self.wins.iter_mut().find(|w| w.hwnd == hwnd && !w.closed) {
            w.closed = true;
            self.closed += 1;
            self.closed_ids.insert(w.id); // an eviction must not bring it back
                                          // SAFETY: the window
            let _ = unsafe { ShowWindow(w.hwnd, SW_HIDE) };
            println!(
                "beringia-windows: surface {} closed: hidden, no longer shown (macOS keeps the window)",
                w.id
            );
        }
    }
}
