// SPDX-License-Identifier: GPL-2.0-only
//! A key by its position (winit's KeyCode, named after the US layout) as the keysym X11's US layout gives it unshifted:
//! the keysyms the script's Tk saw on that layout. Keys whose keysym input.rs has no key for (the keypad but Enter,
//! F13 and up, Num Lock, Print, ...) are None, as the script dropped them.
use winit::keyboard::KeyCode;

pub fn keysym(code: KeyCode) -> Option<&'static str> {
    use KeyCode::*;
    Some(match code {
        KeyA => "a",
        KeyB => "b",
        KeyC => "c",
        KeyD => "d",
        KeyE => "e",
        KeyF => "f",
        KeyG => "g",
        KeyH => "h",
        KeyI => "i",
        KeyJ => "j",
        KeyK => "k",
        KeyL => "l",
        KeyM => "m",
        KeyN => "n",
        KeyO => "o",
        KeyP => "p",
        KeyQ => "q",
        KeyR => "r",
        KeyS => "s",
        KeyT => "t",
        KeyU => "u",
        KeyV => "v",
        KeyW => "w",
        KeyX => "x",
        KeyY => "y",
        KeyZ => "z",
        Digit0 => "0",
        Digit1 => "1",
        Digit2 => "2",
        Digit3 => "3",
        Digit4 => "4",
        Digit5 => "5",
        Digit6 => "6",
        Digit7 => "7",
        Digit8 => "8",
        Digit9 => "9",
        Enter => "Return",
        NumpadEnter => "KP_Enter",
        Backspace => "BackSpace",
        Tab => "Tab",
        Escape => "Escape",
        Space => "space",
        Delete => "Delete",
        Insert => "Insert",
        Home => "Home",
        End => "End",
        PageUp => "Prior",
        PageDown => "Next",
        ArrowUp => "Up",
        ArrowDown => "Down",
        ArrowLeft => "Left",
        ArrowRight => "Right",
        CapsLock => "Caps_Lock",
        ShiftLeft => "Shift_L",
        ShiftRight => "Shift_R",
        ControlLeft => "Control_L",
        ControlRight => "Control_R",
        AltLeft => "Alt_L",
        AltRight => "Alt_R",
        SuperLeft => "Super_L",
        SuperRight => "Super_R",
        Meta => "Meta_L",
        Minus => "minus",
        Equal => "equal",
        BracketLeft => "bracketleft",
        BracketRight => "bracketright",
        Backslash => "backslash",
        Semicolon => "semicolon",
        Quote => "apostrophe",
        Backquote => "grave",
        Comma => "comma",
        Period => "period",
        Slash => "slash",
        // the 105-key keyboard's key beside the left shift: on the US layout, < and >
        IntlBackslash => "less",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keysym_usage;

    #[test]
    fn every_key_given_a_keysym_has_a_usage() {
        let all = [
            KeyCode::KeyA,
            KeyCode::KeyZ,
            KeyCode::Digit0,
            KeyCode::Digit9,
            KeyCode::NumpadEnter,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
            KeyCode::Meta,
            KeyCode::IntlBackslash,
            KeyCode::F1,
            KeyCode::F12,
            KeyCode::Quote,
        ];
        for k in all {
            let s = keysym(k).unwrap();
            assert!(keysym_usage(s).is_some(), "{k:?} {s}");
        }
        assert_eq!(keysym(KeyCode::Numpad1), None);
        assert_eq!(keysym(KeyCode::NumLock), None);
        assert_eq!(keysym(KeyCode::F13), None);
    }
}
