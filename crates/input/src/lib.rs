// SPDX-License-Identifier: GPL-2.0-only
//! The hosted macOS's input as Linux writes it to `/dev/beringia/<N>/input` (docs/adr/0019-dynamic-multi-instance.md):
//! struct beringia_input_event records (native/include/beringia/abi.h, beringia-abi)
//! and the US-layout keys as HID usages on the Keyboard/Keypad page (0x07). One copy for `beringia input`
//! (crates/cli/src/input.rs) and beringia-viewer (crates/viewer). Only this side reads key names: the ring and the kext
//! see HID usages.
use beringia_abi::{BERINGIA_INPUT_KEY, BERINGIA_INPUT_POINTER, BERINGIA_INPUT_SCROLL};

pub use beringia_abi::{beringia_input_event, BERINGIA_INPUT_KEEP, BERINGIA_INPUT_WHEEL_NOTCH};

/// Scroll units per wheel notch.
pub const NOTCH: i64 = BERINGIA_INPUT_WHEEL_NOTCH as i64;
/// The left shift key's usage.
pub const LSHIFT: u32 = 0xe1;

/// A record's 32 bytes as the device takes them: the struct's fields little-endian, in order, the timestamp 0.
pub fn bytes(e: &beringia_input_event) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0..4].copy_from_slice(&e.type_.to_le_bytes());
    b[4..8].copy_from_slice(&e.code.to_le_bytes());
    b[8..12].copy_from_slice(&e.x.to_le_bytes());
    b[12..16].copy_from_slice(&e.y.to_le_bytes());
    b[16..20].copy_from_slice(&e.buttons.to_le_bytes());
    b[20..24].copy_from_slice(&e.down.to_le_bytes());
    b[24..32].copy_from_slice(&e.timestamp.to_le_bytes());
    b
}

pub fn key_event(usage: u32, down: bool) -> beringia_input_event {
    beringia_input_event {
        type_: BERINGIA_INPUT_KEY,
        code: usage,
        down: down as u32,
        ..Default::default()
    }
}

/// x, y absolute 0..32767 (< 0: keep); buttons a bit mask, or BERINGIA_INPUT_KEEP.
pub fn pointer_event(x: i32, y: i32, buttons: u32) -> beringia_input_event {
    beringia_input_event {
        type_: BERINGIA_INPUT_POINTER,
        x,
        y,
        buttons,
        ..Default::default()
    }
}

/// dx, dy in 120ths of a notch: right and away from the user (up) are positive.
pub fn scroll_event(dx: i32, dy: i32) -> beringia_input_event {
    beringia_input_event {
        type_: BERINGIA_INPUT_SCROLL,
        x: dx,
        y: dy,
        ..Default::default()
    }
}

/// A US-layout character on the Keyboard/Keypad page (0x07): (usage, needs shift). The kext passes usages to
/// IOHIDDevice as report bytes; IOHIDEventDriver maps them to macOS keycodes.
pub fn usage_for_char(c: char) -> Option<(u32, bool)> {
    let plain = match c {
        '1' => 0x1e,
        '2' => 0x1f,
        '3' => 0x20,
        '4' => 0x21,
        '5' => 0x22,
        '6' => 0x23,
        '7' => 0x24,
        '8' => 0x25,
        '9' => 0x26,
        '0' => 0x27,
        '\n' => 0x28,
        '\x1b' => 0x29,
        '\x08' => 0x2a,
        '\t' => 0x2b,
        ' ' => 0x2c,
        '-' => 0x2d,
        '=' => 0x2e,
        '[' => 0x2f,
        ']' => 0x30,
        '\\' => 0x31,
        ';' => 0x33,
        '\'' => 0x34,
        '`' => 0x35,
        ',' => 0x36,
        '.' => 0x37,
        '/' => 0x38,
        'a'..='z' => 0x04 + (c as u32 - 'a' as u32),
        _ => 0,
    };
    if plain != 0 {
        return Some((plain, false));
    }
    let shifted = match c {
        '!' => 0x1e,
        '@' => 0x1f,
        '#' => 0x20,
        '$' => 0x21,
        '%' => 0x22,
        '^' => 0x23,
        '&' => 0x24,
        '*' => 0x25,
        '(' => 0x26,
        ')' => 0x27,
        '_' => 0x2d,
        '+' => 0x2e,
        '{' => 0x2f,
        '}' => 0x30,
        '|' => 0x31,
        ':' => 0x33,
        '"' => 0x34,
        '~' => 0x35,
        '<' => 0x36,
        '>' => 0x37,
        '?' => 0x38,
        'A'..='Z' => 0x04 + (c as u32 - 'A' as u32),
        _ => return None,
    };
    Some((shifted, true))
}

/// A named key (lower case) that is not one character.
fn named(key: &str) -> Option<u32> {
    Some(match key {
        "enter" | "return" => 0x28,
        "esc" | "escape" => 0x29,
        "backspace" => 0x2a,
        "tab" => 0x2b,
        "space" => 0x2c,
        "capslock" => 0x39,
        "f1" => 0x3a,
        "f2" => 0x3b,
        "f3" => 0x3c,
        "f4" => 0x3d,
        "f5" => 0x3e,
        "f6" => 0x3f,
        "f7" => 0x40,
        "f8" => 0x41,
        "f9" => 0x42,
        "f10" => 0x43,
        "f11" => 0x44,
        "f12" => 0x45,
        "insert" => 0x49,
        "home" => 0x4a,
        "pageup" => 0x4b,
        "delete" => 0x4c,
        "end" => 0x4d,
        "pagedown" => 0x4e,
        "right" => 0x4f,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        "numlock" => 0x53,
        "ctrl" | "control" | "lctrl" => 0xe0,
        "shift" | "lshift" => LSHIFT,
        "alt" | "option" | "lalt" | "loption" => 0xe2,
        "cmd" | "command" | "gui" | "super" | "win" => 0xe3,
        "rctrl" => 0xe4,
        "rshift" => 0xe5,
        "ralt" | "roption" => 0xe6,
        "rcmd" => 0xe7,
        _ => return None,
    })
}

/// A key by its name, any case: one character (its key, shift not included) or a name such as `cmd` or `f5`.
/// Err is the name the message gives: the lowered character, or the name as it was.
pub fn usage_for_name(name: &str) -> Result<u32, String> {
    let key = name.to_lowercase();
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return usage_for_char(c).map(|u| u.0).ok_or(key);
    }
    named(&key).ok_or_else(|| name.to_string())
}

/// Parse an instance number (`0..63`; empty is `0`).
pub fn instance_id(n: &str) -> Result<u32, String> {
    let n = if n.is_empty() { "0" } else { n };
    if !n.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("not an instance number: {n}"));
    }
    let id: u32 = n.parse().map_err(|_| format!("not an instance number: {n}"))?;
    if id >= beringia_abi::BERINGIA_MAX_INSTANCES {
        return Err(format!(
            "instance {id} out of range (0..{})",
            beringia_abi::BERINGIA_MAX_INSTANCES - 1
        ));
    }
    Ok(id)
}

/// The device suffix of instance `n`: none for instance 0, else its number.
pub fn instance_suffix(n: &str) -> Result<String, String> {
    let id = instance_id(n)?;
    Ok(if id == 0 { String::new() } else { id.to_string() })
}

/// Per-instance char device path under `/dev/beringia/<id>/<kind>` (ADR 0019).
pub fn device_path(id: u32, kind: &str) -> String {
    format!("/dev/beringia/{id}/{kind}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t: u32, code: u32, x: i32, y: i32, buttons: u32, down: u32) -> [u8; 32] {
        bytes(&beringia_input_event {
            type_: t,
            code,
            x,
            y,
            buttons,
            down,
            timestamp: 0,
        })
    }

    #[test]
    fn a_record_is_the_structs_fields_little_endian() {
        let r = rec(1, 0x04, -1, 2, BERINGIA_INPUT_KEEP, 1);
        assert_eq!(&r[0..4], &[1, 0, 0, 0]);
        assert_eq!(&r[4..8], &[4, 0, 0, 0]);
        assert_eq!(&r[8..12], &[0xff; 4]);
        assert_eq!(&r[12..16], &[2, 0, 0, 0]);
        assert_eq!(&r[16..20], &[0xff; 4]);
        assert_eq!(&r[20..24], &[1, 0, 0, 0]);
        assert_eq!(&r[24..32], &[0; 8]);
        assert_eq!(size_of::<beringia_input_event>(), 32);
    }

    #[test]
    fn names_and_characters() {
        assert_eq!(usage_for_name("a"), Ok(0x04));
        assert_eq!(usage_for_name("Z"), Ok(0x1d), "a letter's key, any case");
        assert_eq!(usage_for_name("!"), Ok(0x1e), "a shifted character's key");
        assert_eq!(usage_for_name("CMD"), Ok(0xe3));
        assert_eq!(usage_for_name("F12"), Ok(0x45));
        assert_eq!(usage_for_name("roption"), Ok(0xe6));
        assert_eq!(usage_for_name("nope"), Err("nope".into()));
        assert_eq!(usage_for_name("Nope"), Err("Nope".into()), "a name as it was given");
        assert_eq!(usage_for_name("É"), Err("é".into()), "a character lowered");
        assert_eq!(usage_for_name(""), Err("".into()));
        assert_eq!(usage_for_char('A'), Some((0x04, true)));
        assert_eq!(usage_for_char('\x08'), Some((0x2a, false)));
        assert_eq!(usage_for_char('"'), Some((0x34, true)));
        assert_eq!(usage_for_char('é'), None);
    }

    #[test]
    fn instance_numbers() {
        assert_eq!(instance_suffix("").unwrap(), "");
        assert_eq!(instance_suffix("0").unwrap(), "");
        assert_eq!(instance_suffix("00").unwrap(), "");
        assert_eq!(instance_suffix("01").unwrap(), "1");
        assert_eq!(instance_suffix("12").unwrap(), "12");
        assert_eq!(instance_suffix("x"), Err("not an instance number: x".into()));
        assert_eq!(instance_suffix("-1"), Err("not an instance number: -1".into()));
    }
}
