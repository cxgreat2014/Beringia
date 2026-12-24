// SPDX-License-Identifier: GPL-2.0-only
//! The keyboard and pointer, from Windows' terms to the guest's (native/include/beringia/abi.h's struct
//! beringia_input_event): keys by their position (the scan code, as a US keyboard has it), so that the layout is
//! macOS's to apply; the Windows key is Command and Alt is Option (the HID keyboard's GUI and Alt); the pointer on the
//! HID axes 0..32767 through the desktop window's letterbox; the wheel in 120 units a notch, as Windows gives it.
//! Nothing here depends on Windows.
use beringia_abi::{
    beringia_input_event, BERINGIA_INPUT_KEEP, BERINGIA_INPUT_KEY, BERINGIA_INPUT_POINTER, BERINGIA_INPUT_SCROLL,
};

pub const HID_MAX: u32 = 32767;

/// Where an image of `guest` pixels goes in a client area of `client` pixels: scaled to fit whole, the aspect kept,
/// centred; (x, y, width, height). Black fills the rest.
pub fn letterbox(client: (u32, u32), guest: (u32, u32)) -> (i32, i32, u32, u32) {
    let (cw, ch) = (client.0.max(1) as u64, client.1.max(1) as u64);
    let (gw, gh) = (guest.0.max(1) as u64, guest.1.max(1) as u64);
    // the larger image whose both sides fit: compare cw/gw with ch/gh without floats
    let (w, h) = if cw * gh <= ch * gw {
        (cw, (gh * cw + gw / 2) / gw)
    } else {
        ((gw * ch + gh / 2) / gh, ch)
    };
    let (w, h) = (w.clamp(1, cw), h.clamp(1, ch));
    (((cw - w) / 2) as i32, ((ch - h) / 2) as i32, w as u32, h as u32)
}

fn axis(p: i32, start: i32, len: u32) -> u32 {
    let last = len.max(2) as i64 - 1;
    let d = (p as i64 - start as i64).clamp(0, last);
    ((d * HID_MAX as i64 + last / 2) / last) as u32
}

/// A client point of the desktop window on the guest's HID axes (0..32767), through [`letterbox`]: the image's
/// first pixel is 0, its last 32767; a point on the black bars is clamped to the image's edge.
pub fn map_pointer(client: (i32, i32), client_size: (u32, u32), guest: (u32, u32)) -> (u32, u32) {
    let (x, y, w, h) = letterbox(client_size, guest);
    (axis(client.0, x, w), axis(client.1, y, h))
}

/// A window surface's client point (that window shows the guest window 1:1, its top-left at `origin` in guest screen
/// points) on the HID axes of a display of `display` points.
pub fn map_surface_point(local: (i32, i32), origin: (i32, i32), display: (u32, u32)) -> (u32, u32) {
    let scale = |g: i64, extent: u32| {
        let e = extent.max(1) as i64;
        let v = g * HID_MAX as i64;
        if v <= 0 {
            0
        } else {
            ((v + e / 2) / e).min(HID_MAX as i64) as u32
        }
    };
    (
        scale(origin.0 as i64 + local.0 as i64, display.0),
        scale(origin.1 as i64 + local.1 as i64, display.1),
    )
}

/// The HID Keyboard/Keypad usage of a key, from its scan code (set 1, as WM_KEYDOWN's lParam bits 16-23 carry it) and
/// whether it is an extended (E0) key (bit 24); 0 for a key the guest's keyboard does not have.
pub fn hid_usage(scan: u32, extended: bool) -> u32 {
    if extended {
        return match scan {
            0x1c => 0x58, // keypad Enter
            0x1d => 0xe4, // right Control
            0x35 => 0x54, // keypad /
            0x37 => 0x46, // Print Screen
            0x38 => 0xe6, // right Alt: right Option
            0x47 => 0x4a, // Home
            0x48 => 0x52, // Up
            0x49 => 0x4b, // Page Up
            0x4b => 0x50, // Left
            0x4d => 0x4f, // Right
            0x4f => 0x4d, // End
            0x50 => 0x51, // Down
            0x51 => 0x4e, // Page Down
            0x52 => 0x49, // Insert
            0x53 => 0x4c, // Delete
            0x5b => 0xe3, // left Windows: left Command
            0x5c => 0xe7, // right Windows: right Command
            0x5d => 0x65, // Application
            _ => 0,
        };
    }
    const TABLE: [u8; 0x59] = [
        0x00, 0x29, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, // 00: -, Esc, 1..6
        0x24, 0x25, 0x26, 0x27, 0x2d, 0x2e, 0x2a, 0x2b, // 08: 7, 8, 9, 0, -, =, Backspace, Tab
        0x14, 0x1a, 0x08, 0x15, 0x17, 0x1c, 0x18, 0x0c, // 10: Q W E R T Y U I
        0x12, 0x13, 0x2f, 0x30, 0x28, 0xe0, 0x04, 0x16, // 18: O P [ ] Enter LCtrl A S
        0x07, 0x09, 0x0a, 0x0b, 0x0d, 0x0e, 0x0f, 0x33, // 20: D F G H J K L ;
        0x34, 0x35, 0xe1, 0x31, 0x1d, 0x1b, 0x06, 0x19, // 28: ' ` LShift \ Z X C V
        0x05, 0x11, 0x10, 0x36, 0x37, 0x38, 0xe5, 0x55, // 30: B N M , . / RShift keypad*
        0xe2, 0x2c, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, // 38: LAlt(Option) Space CapsLock F1..F5
        0x3f, 0x40, 0x41, 0x42, 0x43, 0x53, 0x47, 0x5f, // 40: F6..F10 NumLock ScrollLock keypad7
        0x60, 0x61, 0x56, 0x5c, 0x5d, 0x5e, 0x57, 0x59, // 48: keypad 8 9 - 4 5 6 + 1
        0x5a, 0x5b, 0x62, 0x63, 0x00, 0x00, 0x64, 0x44, // 50: keypad 2 3 0 . - - NonUS\ F11
        0x45, // 58: F12
    ];
    TABLE.get(scan as usize).copied().unwrap_or(0) as u32
}

/// The configuration page's keyboard and wheel settings (beringia config's input.*, passed as flags by beringia-ui.exe).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    /// the Windows keys are Command (else they stay Windows' and macOS does not get them)
    pub win_key_command: bool,
    /// the wheel reversed (natural scrolling off: macOS keeps its own natural scrolling on)
    pub reverse_wheel: bool,
    /// the wheel's factor: 0.5, 1 or 2
    pub wheel_scale: f32,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            win_key_command: true,
            reverse_wheel: false,
            wheel_scale: 1.0,
        }
    }
}

impl Prefs {
    /// A wheel turn as macOS gets it.
    pub fn wheel(&self, dx: i32, dy: i32) -> (i32, i32) {
        let k = if self.reverse_wheel {
            -self.wheel_scale
        } else {
            self.wheel_scale
        };
        ((dx as f32 * k).round() as i32, (dy as f32 * k).round() as i32)
    }

    /// Whether a key's HID usage goes to macOS: the GUI keys only while the Windows keys are Command.
    pub fn passes(&self, usage: u32) -> bool {
        self.win_key_command || !(usage == 0xe3 || usage == 0xe7)
    }
}

/// Whether the low-level keyboard hook takes virtual key `vk` from Windows: the Windows keys, and only while the desktop
/// window has the focus (then they are Command for macOS and the Start menu does not open; otherwise they are
/// Windows').
pub fn hook_takes(vk: u32, focused: bool) -> bool {
    focused && (vk == 0x5b || vk == 0x5c) // VK_LWIN, VK_RWIN
}

pub fn key(usage: u32, down: bool) -> beringia_input_event {
    beringia_input_event {
        type_: BERINGIA_INPUT_KEY,
        code: usage,
        down: down as u32,
        ..Default::default()
    }
}

/// A pointer record; `xy` None keeps the axes, `buttons` None keeps the buttons.
pub fn pointer(xy: Option<(u32, u32)>, buttons: Option<u32>) -> beringia_input_event {
    let (x, y) = xy.map(|(x, y)| (x as i32, y as i32)).unwrap_or((-1, -1));
    beringia_input_event {
        type_: BERINGIA_INPUT_POINTER,
        x,
        y,
        buttons: buttons.unwrap_or(BERINGIA_INPUT_KEEP),
        ..Default::default()
    }
}

/// A wheel turn: `dx`, `dy` in Windows' units (WHEEL_DELTA 120 a notch); y > 0 away from the user, as both have it.
pub fn scroll(dx: i32, dy: i32) -> beringia_input_event {
    beringia_input_event {
        type_: BERINGIA_INPUT_SCROLL,
        x: dx,
        y: dy,
        ..Default::default()
    }
}

/// Virtual-key codes that indicate a keystroke was consumed by a Windows IME (`VK_PROCESSKEY`) or injected as
/// Unicode text (`VK_PACKET`, e.g. Windows Emoji Picker `Win+.` or Voice Typing `Win+H`).
pub const VK_PROCESSKEY: u32 = 0xE5;
pub const VK_PACKET: u32 = 0xE7;

/// Tracks Windows IME composition and suppressed physical scan codes so keystrokes consumed by the host Windows IME
/// never leak to macOS's HID keyboard (which otherwise causes double input / garbled pinyin when both Windows IME
/// and macOS IME are enabled).
#[derive(Default, Debug)]
pub struct ImeGuard {
    composing: bool,
    suppressed: Vec<(u32, bool)>,
    last_key_suppressed: bool,
}

impl ImeGuard {
    pub fn start_composition(&mut self) {
        self.composing = true;
    }

    pub fn end_composition(&mut self) {
        self.composing = false;
    }

    pub fn reset(&mut self) {
        self.composing = false;
        self.suppressed.clear();
        self.last_key_suppressed = false;
    }

    /// Returns `true` if a `WM_KEYDOWN` / `WM_SYSKEYDOWN` should be suppressed from macOS HID.
    pub fn suppress_key_down(&mut self, vk: u32, scan: u32, ext: bool, passthrough: bool) -> bool {
        if !passthrough {
            self.last_key_suppressed = false;
            return false;
        }
        let suppress = vk == VK_PROCESSKEY || vk == VK_PACKET || self.composing;
        self.last_key_suppressed = suppress;
        if suppress {
            if scan != 0 && !self.suppressed.contains(&(scan, ext)) {
                self.suppressed.push((scan, ext));
            }
            true
        } else {
            false
        }
    }

    /// Returns `true` if a `WM_KEYUP` / `WM_SYSKEYUP` should be suppressed from macOS HID.
    pub fn suppress_key_up(&mut self, vk: u32, scan: u32, ext: bool) -> bool {
        let mut suppress = vk == VK_PROCESSKEY || vk == VK_PACKET || self.composing;
        if let Some(pos) = self.suppressed.iter().position(|&k| k == (scan, ext)) {
            self.suppressed.remove(pos);
            suppress = true;
        }
        suppress
    }

    /// Whether a `WM_CHAR` BMP code unit should be forwarded as `Ev::Char` (non-ASCII always when passthrough is on;
    /// printable ASCII only when the preceding keydown was consumed by Windows IME, e.g. half-width punctuation).
    pub fn accepts_char(&self, unit: u16, passthrough: bool) -> bool {
        if !passthrough {
            return false;
        }
        unit >= 0x80 || (self.last_key_suppressed && (0x20..0x7F).contains(&unit))
    }
}

/// The keys and mouse buttons the guest was told are down, so that losing the focus (Alt+Tab, a click elsewhere)
/// releases them: otherwise macOS never sees their release and they stay down.
#[derive(Default)]
pub struct Held {
    keys: Vec<u32>,
    buttons: u32,
}

impl Held {
    /// A key's change; None for a repeat of a key already down (macOS repeats a held key itself) or a release of
    /// one it was never told of.
    pub fn key(&mut self, usage: u32, down: bool) -> Option<beringia_input_event> {
        if usage == 0 {
            return None;
        }
        let had = self.keys.iter().position(|&k| k == usage);
        match (down, had) {
            (true, None) => self.keys.push(usage),
            (false, Some(i)) => {
                self.keys.remove(i);
            }
            _ => return None,
        }
        Some(key(usage, down))
    }

    /// Mouse button `bit` (1 left, 2 right, 4 middle) down or up: the new mask.
    pub fn button(&mut self, bit: u32, down: bool) -> u32 {
        if down {
            self.buttons |= bit;
        } else {
            self.buttons &= !bit;
        }
        self.buttons
    }

    pub fn buttons(&self) -> u32 {
        self.buttons
    }

    /// Everything still down, released: the keys in the order they went down, then the buttons (the pointer kept where
    /// it is).
    pub fn release_all(&mut self) -> Vec<beringia_input_event> {
        let mut out: Vec<_> = self.keys.drain(..).map(|k| key(k, false)).collect();
        if self.buttons != 0 {
            self.buttons = 0;
            out.push(pointer(None, Some(0)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_pages_input_settings() {
        let d = Prefs::default();
        assert_eq!(d.wheel(0, 120), (0, 120));
        assert!(d.passes(0xe3) && d.passes(0x04));
        let p = Prefs {
            win_key_command: false,
            reverse_wheel: true,
            wheel_scale: 2.0,
        };
        assert_eq!(p.wheel(-120, 120), (240, -240));
        assert!(!p.passes(0xe3) && !p.passes(0xe7), "the Windows keys stay Windows'");
        assert!(p.passes(0xe2), "Alt is still Option");
        let slow = Prefs { wheel_scale: 0.5, ..d };
        assert_eq!(slow.wheel(0, -120), (0, -60));
    }

    #[test]
    fn pointer_maps_through_letterbox_at_150_percent() {
        // a 1600x1000-point window at 150 %: 2400x1500 pixels, the client coordinates a Per-Monitor V2 process gets;
        // a 1920x1080 display fills its width and leaves 75 pixels above and below
        let (client, guest) = ((2400, 1500), (1920, 1080));
        assert_eq!(letterbox(client, guest), (0, 75, 2400, 1350));
        assert_eq!(map_pointer((0, 75), client, guest), (0, 0));
        assert_eq!(map_pointer((2399, 1424), client, guest), (HID_MAX, HID_MAX));
        assert_eq!(
            map_pointer((1200, 750), client, guest),
            (16390, 16396),
            "about the middle"
        );
        // the black bars clamp to the image's edges
        assert_eq!(map_pointer((600, 10), client, guest).1, 0);
        assert_eq!(map_pointer((600, 1490), client, guest).1, HID_MAX);
        assert_eq!(map_pointer((-50, 2000), client, guest), (0, HID_MAX));
        // a tall window: bars at the sides
        assert_eq!(letterbox((1000, 1000), (1920, 1080)), (0, 218, 1000, 563));
        assert_eq!(letterbox((1000, 2000), (1080, 1920)).0, 0);
        assert_eq!(letterbox((2000, 1000), (1080, 1920)), (718, 0, 563, 1000));
    }

    #[test]
    fn focus_loss_releases_held_keys_and_buttons() {
        let mut h = Held::default();
        let a = hid_usage(0x1e, false);
        assert_eq!(a, 0x04);
        assert!(h.key(a, true).is_some());
        assert!(h.key(a, true).is_none(), "a repeat is not sent again");
        assert_eq!(h.button(1, true), 1);
        let out = h.release_all();
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].type_, out[0].code, out[0].down), (BERINGIA_INPUT_KEY, 0x04, 0));
        assert_eq!(
            (out[1].type_, out[1].buttons, out[1].x, out[1].y),
            (BERINGIA_INPUT_POINTER, 0, -1, -1)
        );
        assert!(h.release_all().is_empty(), "nothing twice");
        assert!(h.key(a, false).is_none(), "a release of a key already released");
    }

    #[test]
    fn windows_key_is_command_only_while_focused() {
        assert!(hook_takes(0x5b, true) && hook_takes(0x5c, true));
        assert!(!hook_takes(0x5b, false) && !hook_takes(0x5c, false));
        assert!(!hook_takes(0x41, true), "only the Windows keys");
        assert_eq!(hid_usage(0x5b, true), 0xe3, "left Windows: left GUI, Command");
        assert_eq!(hid_usage(0x5c, true), 0xe7);
        assert_eq!(hid_usage(0x38, false), 0xe2, "left Alt: left Alt, Option");
        assert_eq!(hid_usage(0x38, true), 0xe6);
    }

    #[test]
    fn keys_go_by_position() {
        // a few against the HID usage table (and `beringia input`'s names, crates/cli/src/input.rs)
        for (scan, ext, usage) in [
            (0x01, false, 0x29), // Esc
            (0x10, false, 0x14), // Q
            (0x1c, false, 0x28), // Enter
            (0x1c, true, 0x58),  // keypad Enter
            (0x39, false, 0x2c), // Space
            (0x57, false, 0x44), // F11
            (0x58, false, 0x45), // F12
            (0x48, true, 0x52),  // Up
            (0x48, false, 0x60), // keypad 8
            (0x53, true, 0x4c),  // Delete
            (0x56, false, 0x64), // the key between left Shift and Z
            (0x59, false, 0),    // none
        ] {
            assert_eq!(hid_usage(scan, ext), usage, "scan {scan:#x} ext {ext}");
        }
        for s in 0..0x100u32 {
            let u = hid_usage(s, false);
            assert!(
                u <= 0x65 || (0xe0..=0xe7).contains(&u),
                "{s:#x} -> {u:#x}: outside the host's keyboard"
            );
        }
    }

    #[test]
    fn a_window_surface_maps_with_its_origin() {
        // the window's client (10, 5) at guest origin (11, -7) on a 1920x1080 display
        assert_eq!(map_surface_point((10, 5), (11, -7), (1920, 1080)), (358, 0));
        assert_eq!(
            map_surface_point((1909, 1087), (11, -7), (1920, 1080)),
            (HID_MAX, HID_MAX)
        );
    }

    #[test]
    fn ime_guard_suppresses_composition_and_processkey_without_leaking_keyups() {
        let mut g = ImeGuard::default();
        // Normal English key when idle passes through; ASCII WM_CHAR is ignored.
        assert!(!g.suppress_key_down(0x41, 0x1e, false, true));
        assert!(!g.accepts_char(b'a' as u16, true));
        assert!(!g.suppress_key_up(0x41, 0x1e, false));

        // Windows IME starts composing "nihao" + Space: every VK_PROCESSKEY keydown and its keyup is suppressed,
        // including Space keyup arriving AFTER WM_IME_ENDCOMPOSITION.
        assert!(g.suppress_key_down(VK_PROCESSKEY, 0x31, false, true));
        g.start_composition();
        assert!(g.suppress_key_up(0x4e, 0x31, false));
        // Backspace during composition must not reach macOS even if vk != VK_PROCESSKEY.
        assert!(g.suppress_key_down(0x08, 0x0e, false, true));
        assert!(g.suppress_key_up(0x08, 0x0e, false));
        // Space commits composition: keydown suppressed, composition ends, keyup still suppressed.
        assert!(g.suppress_key_down(VK_PROCESSKEY, 0x39, false, true));
        g.end_composition();
        assert!(g.suppress_key_up(0x20, 0x39, false));
        // Next normal Space after composition passes through.
        assert!(!g.suppress_key_down(0x20, 0x39, false, true));
        assert!(!g.suppress_key_up(0x20, 0x39, false));

        // Direct Chinese punctuation (no composition) via VK_PROCESSKEY + WM_CHAR('，') and Emoji via VK_PACKET.
        assert!(g.suppress_key_down(VK_PROCESSKEY, 0x33, false, true));
        assert!(g.accepts_char('，' as u16, true));
        assert!(g.accepts_char(b',' as u16, true));
        assert!(g.suppress_key_up(0xbc, 0x33, false));
        assert!(g.suppress_key_down(VK_PACKET, 0, false, true));
        assert!(g.suppress_key_up(VK_PACKET, 0, false));

        // Focus loss resets everything so keys can never wedge suppressed.
        g.start_composition();
        g.reset();
        assert!(!g.suppress_key_down(0x41, 0x1e, false, true));
        // Passthrough disabled lets all keys pass through and rejects WM_CHAR.
        assert!(!g.suppress_key_down(VK_PROCESSKEY, 0x31, false, false));
        assert!(!g.accepts_char('你' as u16, false));
    }
}
