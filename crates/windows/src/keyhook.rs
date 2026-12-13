// SPDX-License-Identifier: GPL-2.0-only
//! The Windows keys as Command: while the desktop window has the focus, a low-level keyboard hook takes them before
//! Windows does (no Start menu) and hands them to the window as keys; when it loses the focus the hook goes, and they
//! are Windows' again ([`crate::input::hook_takes`]).
use crate::events::{push, Ev};
use crate::input::hook_takes;
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

thread_local! {
    static TARGET: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: a WH_KEYBOARD_LL hook's lParam is a KBDLLHOOKSTRUCT
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let hwnd = TARGET.with(|t| t.get());
        if !hwnd.0.is_null() && hook_takes(k.vkCode, true) {
            let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            push(Ev::Key {
                hwnd,
                scan: k.scanCode,
                ext: k.flags.0 & LLKHF_EXTENDED.0 != 0,
                down,
                repeat: false,
            });
            return LRESULT(1); // taken: Windows does not see it
        }
    }
    // SAFETY: the next hook in the chain
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// The hook, installed while a window has the focus.
#[derive(Default)]
pub struct KeyHook(Option<HHOOK>);

impl KeyHook {
    /// The window `hwnd` gained (`Some`) or lost (`None`) the focus.
    pub fn focus(&mut self, hwnd: Option<HWND>) {
        match hwnd {
            Some(h) if self.0.is_none() => {
                TARGET.with(|t| t.set(h));
                // SAFETY: a low-level hook of this thread's module (this thread pumps messages)
                self.0 = unsafe {
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(hook),
                        GetModuleHandleW(None).ok().map(|m| m.into()),
                        0,
                    )
                    .ok()
                };
            }
            None => {
                if let Some(h) = self.0.take() {
                    // SAFETY: the hook set above
                    let _ = unsafe { UnhookWindowsHookEx(h) };
                }
                TARGET.with(|t| t.set(HWND(std::ptr::null_mut())));
            }
            _ => {}
        }
    }
}

impl Drop for KeyHook {
    fn drop(&mut self) {
        self.focus(None);
    }
}
