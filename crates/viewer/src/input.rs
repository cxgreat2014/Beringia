// SPDX-License-Identifier: GPL-2.0-only
//! The window's keyboard and pointer as records on the input device, event by event as the script's Tk bindings wrote
//! them: keys by their X11 keysym (`Shift_L`, `a`, `exclam`), read as `beringia input`'s key names; buttons by X11's
//! numbers (1 left, 2 middle, 3 right, 4 to 7 the wheel's notches up, down, left and right).
use std::collections::BTreeSet;
use std::io::Write;

use beringia_input::{bytes, key_event, pointer_event, scroll_event, usage_for_name, BERINGIA_INPUT_KEEP, NOTCH};

use crate::{errno, machine, Devices, Stop};

/// Keysyms that differ from the key names.
pub const KEYSYMS: &[(&str, &str)] = &[
    ("Return", "return"),
    ("KP_Enter", "return"),
    ("BackSpace", "backspace"),
    ("Tab", "tab"),
    ("ISO_Left_Tab", "tab"),
    ("Escape", "escape"),
    ("space", "space"),
    ("Delete", "delete"),
    ("Insert", "insert"),
    ("Home", "home"),
    ("End", "end"),
    ("Prior", "pageup"),
    ("Next", "pagedown"),
    ("Up", "up"),
    ("Down", "down"),
    ("Left", "left"),
    ("Right", "right"),
    ("Caps_Lock", "capslock"),
    ("Shift_L", "lshift"),
    ("Shift_R", "rshift"),
    ("Control_L", "lctrl"),
    ("Control_R", "rctrl"),
    ("Alt_L", "lalt"),
    ("Alt_R", "ralt"),
    ("Meta_L", "cmd"),
    ("Meta_R", "rcmd"),
    ("Super_L", "cmd"),
    ("Super_R", "rcmd"),
    ("minus", "-"),
    ("equal", "="),
    ("bracketleft", "["),
    ("bracketright", "]"),
    ("backslash", "\\"),
    ("semicolon", ";"),
    ("apostrophe", "'"),
    ("grave", "`"),
    ("comma", ","),
    ("period", "."),
    ("slash", "/"),
    // shifted keysyms: the key position is the unshifted one (Shift is its own key event)
    ("exclam", "1"),
    ("at", "2"),
    ("numbersign", "3"),
    ("dollar", "4"),
    ("percent", "5"),
    ("asciicircum", "6"),
    ("ampersand", "7"),
    ("asterisk", "8"),
    ("parenleft", "9"),
    ("parenright", "0"),
    ("underscore", "-"),
    ("plus", "="),
    ("braceleft", "["),
    ("braceright", "]"),
    ("bar", "\\"),
    ("colon", ";"),
    ("quotedbl", "'"),
    ("asciitilde", "`"),
    ("less", ","),
    ("greater", "."),
    ("question", "/"),
];

/// A keysym's key: its name in KEYSYMS, else the keysym itself as a key name (`a`, `F5`); None for one that is
/// neither (`Num_Lock`, `KP_1`, `F13`).
pub fn keysym_usage(keysym: &str) -> Option<u32> {
    let name = KEYSYMS.iter().find(|(k, _)| *k == keysym).map_or(keysym, |(_, n)| n);
    usage_for_name(name).ok()
}

/// An X11 button's bit in the record's mask: left, right, middle.
pub fn button_bit(number: u32) -> Option<u32> {
    match number {
        1 => Some(1),
        3 => Some(2),
        2 => Some(4),
        _ => None,
    }
}

/// A wheel button's notch (x, y): X11 reports a notch as a press of button 4 (up), 5 (down), 6 (left) or 7 (right).
pub fn wheel(number: u32) -> Option<(i32, i32)> {
    let n = NOTCH as i32;
    match number {
        4 => Some((0, n)),
        5 => Some((0, -n)),
        6 => Some((-n, 0)),
        7 => Some((n, 0)),
        _ => None,
    }
}

/// The input device and what this window holds down on it. With no device (--view-only) nothing is written.
pub struct Input {
    width: i64,
    height: i64,
    out: Option<Box<dyn Write>>,
    buttons: u32,
    /// The keys held, by usage.
    down: BTreeSet<u32>,
}

impl Input {
    pub fn new(width: usize, height: usize, out: Option<Box<dyn Write>>) -> Input {
        Input {
            width: width as i64,
            height: height as i64,
            out,
            buttons: 0,
            down: BTreeSet::new(),
        }
    }

    /// The device, opened for writing once (never created), unless input is off.
    pub fn open(dev: &Devices, width: usize, height: usize, enabled: bool) -> Result<Input, Stop> {
        let out: Option<Box<dyn Write>> = if enabled {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(machine(&dev.input))
                .map_err(|e| Stop::Named(beringia_perf::py::os_error(&e, &dev.input)))?;
            Some(Box::new(f))
        } else {
            None
        };
        Ok(Input::new(width, height, out))
    }

    /// One record, one write; an error is Python's words for it.
    pub fn send(&mut self, e: beringia_input::beringia_input_event) -> Result<(), String> {
        let Some(out) = self.out.as_mut() else {
            return Ok(());
        };
        // one write(2), as the script's os.write: the device takes a record whole or refuses it
        #[allow(clippy::unused_io_amount)]
        match out.write(&bytes(&e)) {
            Ok(_) => Ok(()),
            Err(e) => Err(errno(&e)),
        }
    }

    /// The pointer to frame pixel (x, y), clamped to the frame, as the absolute 0..32767.
    pub fn move_to(&mut self, x: i64, y: i64) -> Result<(), String> {
        let x = x.max(0).min(self.width - 1);
        let y = y.max(0).min(self.height - 1);
        let ax = (x * 32767).div_euclid((self.width - 1).max(1));
        let ay = (y * 32767).div_euclid((self.height - 1).max(1));
        self.send(pointer_event(ax as i32, ay as i32, BERINGIA_INPUT_KEEP))
    }

    /// Button `number` pressed or released: a wheel notch on its press, else the buttons' new mask.
    pub fn button(&mut self, number: u32, down: bool) -> Result<(), String> {
        if let Some((dx, dy)) = wheel(number) {
            if down {
                return self.send(scroll_event(dx, dy));
            }
            return Ok(());
        }
        let Some(bit) = button_bit(number) else {
            return Ok(());
        };
        self.buttons = if down { self.buttons | bit } else { self.buttons & !bit };
        self.send(pointer_event(-1, -1, self.buttons))
    }

    /// A key pressed or released, by keysym; an auto-repeated press is sent once.
    pub fn key(&mut self, keysym: &str, down: bool) -> Result<(), String> {
        let Some(usage) = keysym_usage(keysym) else {
            return Ok(());
        };
        if down == self.down.contains(&usage) {
            return Ok(()); // detectable auto-repeat (press, press, ...): the press once
        }
        // plain X/XWayland auto-repeat sends release/press pairs: they reach macOS as repeated taps, like key repeat
        if down {
            self.down.insert(usage);
        } else {
            self.down.remove(&usage);
        }
        self.send(key_event(usage, down))
    }

    /// Everything held let go (the window lost the focus, or closed): the keys, lowest usage first, then the buttons.
    pub fn release_all(&mut self) -> Result<(), String> {
        for usage in self.down.clone() {
            self.send(key_event(usage, false))?;
        }
        self.down.clear();
        if self.buttons != 0 {
            self.buttons = 0;
            self.send(pointer_event(-1, -1, 0))?;
        }
        Ok(())
    }
}

/// The wheel's turns, in notches, as X11's buttons 4 to 7: a smooth wheel's or a touchpad's fractions add up to whole
/// notches, as X11 and XWayland made of them for the script's Tk.
#[derive(Debug, Default)]
pub struct Wheel {
    x: f64,
    y: f64,
}

impl Wheel {
    /// A turn of (x, y) notches, positive to the left and up (winit's line delta), as the buttons pressed.
    pub fn turn(&mut self, x: f64, y: f64) -> Vec<u32> {
        let mut out = Vec::new();
        for (acc, d, pos, neg) in [(&mut self.y, y, 4, 5), (&mut self.x, x, 6, 7)] {
            if !d.is_finite() {
                continue;
            }
            // a turn the other way starts afresh
            if *acc * d < 0.0 {
                *acc = 0.0;
            }
            *acc += d;
            while *acc >= 1.0 {
                out.push(pos);
                *acc -= 1.0;
            }
            while *acc <= -1.0 {
                out.push(neg);
                *acc += 1.0;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A device that keeps what it was given.
    #[derive(Clone, Default)]
    pub struct Tape(pub Arc<Mutex<Vec<u8>>>);

    impl Write for Tape {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn input(w: usize, h: usize) -> (Input, Tape) {
        let t = Tape::default();
        (Input::new(w, h, Some(Box::new(t.clone()))), t)
    }

    fn records(t: &Tape) -> Vec<[i64; 6]> {
        let b = t.0.lock().unwrap();
        b.chunks(32)
            .map(|r| {
                let u = |i: usize| u32::from_le_bytes(r[i..i + 4].try_into().unwrap());
                [
                    u(0) as i64,
                    u(4) as i64,
                    u(8) as i32 as i64,
                    u(12) as i32 as i64,
                    u(16) as i64,
                    u(20) as i64,
                ]
            })
            .collect()
    }

    #[test]
    fn keysyms_and_names() {
        assert_eq!(keysym_usage("a"), Some(0x04));
        assert_eq!(keysym_usage("A"), Some(0x04), "shifted, the same key");
        assert_eq!(keysym_usage("exclam"), Some(0x1e));
        assert_eq!(keysym_usage("Super_L"), Some(0xe3));
        assert_eq!(keysym_usage("KP_Enter"), Some(0x28));
        assert_eq!(keysym_usage("F12"), Some(0x45));
        assert_eq!(keysym_usage("Num_Lock"), None, "num_lock is not a name");
        assert_eq!(keysym_usage("KP_1"), None);
        assert_eq!(keysym_usage("F13"), None);
        assert_eq!(keysym_usage("ISO_Level3_Shift"), None);
    }

    #[test]
    fn a_key_held_is_pressed_once() {
        let (mut i, t) = input(10, 10);
        i.key("Shift_L", true).unwrap();
        i.key("Shift_L", true).unwrap();
        i.key("A", true).unwrap();
        i.key("a", false).unwrap();
        i.key("a", false).unwrap();
        i.key("Num_Lock", true).unwrap();
        assert_eq!(
            records(&t),
            [[1, 0xe1, 0, 0, 0, 1], [1, 0x04, 0, 0, 0, 1], [1, 0x04, 0, 0, 0, 0]]
        );
    }

    #[test]
    fn moves_are_clamped_and_scaled() {
        let (mut i, t) = input(1025, 769);
        i.move_to(512, 384).unwrap();
        i.move_to(-3, 5000).unwrap();
        i.move_to(1024, 0).unwrap();
        let k = BERINGIA_INPUT_KEEP as i64;
        assert_eq!(
            records(&t),
            [
                [2, 0, 16383, 16383, k, 0],
                [2, 0, 0, 32767, k, 0],
                [2, 0, 32767, 0, k, 0]
            ]
        );
        let (mut i, t) = input(1, 1);
        i.move_to(7, 7).unwrap();
        assert_eq!(records(&t), [[2, 0, 0, 0, k, 0]], "a one-pixel frame");
    }

    #[test]
    fn buttons_and_the_wheel() {
        let (mut i, t) = input(10, 10);
        i.button(1, true).unwrap();
        i.button(3, true).unwrap();
        i.button(1, false).unwrap();
        i.button(2, true).unwrap();
        i.button(4, true).unwrap();
        i.button(4, false).unwrap();
        i.button(5, true).unwrap();
        i.button(6, true).unwrap();
        i.button(7, true).unwrap();
        i.button(8, true).unwrap();
        assert_eq!(
            records(&t),
            [
                [2, 0, -1, -1, 1, 0],
                [2, 0, -1, -1, 3, 0],
                [2, 0, -1, -1, 2, 0],
                [2, 0, -1, -1, 6, 0],
                [3, 0, 0, 120, 0, 0],
                [3, 0, 0, -120, 0, 0],
                [3, 0, -120, 0, 0, 0],
                [3, 0, 120, 0, 0, 0],
            ]
        );
    }

    #[test]
    fn release_all_lets_go_of_keys_then_buttons() {
        let (mut i, t) = input(10, 10);
        i.key("Super_L", true).unwrap();
        i.key("q", true).unwrap();
        i.button(1, true).unwrap();
        i.release_all().unwrap();
        i.release_all().unwrap();
        assert_eq!(
            records(&t)[3..],
            [[1, 0x14, 0, 0, 0, 0], [1, 0xe3, 0, 0, 0, 0], [2, 0, -1, -1, 0, 0]]
        );
    }

    #[test]
    fn view_only_writes_nothing() {
        let mut i = Input::new(10, 10, None);
        i.key("a", true).unwrap();
        i.move_to(1, 1).unwrap();
        i.release_all().unwrap();
    }

    #[test]
    fn the_wheel_counts_whole_notches() {
        let mut w = Wheel::default();
        assert_eq!(w.turn(0.0, 1.0), [4]);
        assert_eq!(w.turn(0.0, -2.0), [5, 5]);
        assert_eq!(w.turn(1.0, 0.0), [6]);
        assert_eq!(w.turn(-1.0, 0.0), [7]);
        assert_eq!(w.turn(0.0, 0.5), Vec::<u32>::new());
        assert_eq!(w.turn(0.0, 0.5), [4]);
        assert_eq!(w.turn(0.0, 0.75), Vec::<u32>::new());
        assert_eq!(w.turn(0.0, -0.5), Vec::<u32>::new(), "the other way starts afresh");
        assert_eq!(w.turn(0.0, -0.5), [5]);
        assert_eq!(w.turn(f64::NAN, 0.0), Vec::<u32>::new());
    }
}
