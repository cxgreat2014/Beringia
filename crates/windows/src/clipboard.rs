// SPDX-License-Identifier: GPL-2.0-only
//! Bidirectional Windows <-> macOS clipboard synchronization (v0.4.0):
//!   - UTF-8 text (`CF_UNICODETEXT` <-> `NSPasteboard` `public.utf8-plain-text`)
//!   - Zero-copy BeringiaFS file list (`CF_HDROP` `C:\foo\bar` <-> `/Volumes/C/foo/bar`)
//!   - PNG / DIB images (`PNG` clipboard format / `CF_DIB` <-> base64 PNG)
//!
//! Loop prevention uses Windows' `GetClipboardSequenceNumber`: after writing guest clipboard data into Windows, we
//! record the resulting sequence number so our own poll never echoes it back to macOS.

use beringia_displays::proto::Msg;

/// Convert a Windows absolute drive path (`C:\Users\alice\doc.txt` or `\\?\C:\...`) into its native BeringiaFS
/// guest mount path (`/Volumes/C/Users/alice/doc.txt`). Returns `None` for non-drive paths (UNC shares, relative).
pub fn win_path_to_guest(win: &str) -> Option<String> {
    let s = win.trim();
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    let bytes = s.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || (bytes[2] != b'\\' && bytes[2] != b'/')
    {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_uppercase();
    let rest = s[3..].replace('\\', "/");
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        Some(format!("/Volumes/{drive}"))
    } else {
        Some(format!("/Volumes/{drive}/{rest}"))
    }
}

/// Convert a macOS BeringiaFS path (`/Volumes/C/Users/alice/doc.txt`) back into its native Windows drive path
/// (`C:\Users\alice\doc.txt`). Returns `None` for guest-internal paths outside `/Volumes/<SingleLetter>`.
pub fn guest_path_to_win(guest: &str) -> Option<String> {
    let rest = guest.trim().strip_prefix("/Volumes/")?;
    let mut parts = rest.splitn(2, '/');
    let drive = parts.next()?;
    if drive.len() != 1 || !drive.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let letter = drive.chars().next()?.to_ascii_uppercase();
    match parts.next() {
        None | Some("") => Some(format!(r"{letter}:\")),
        Some(sub) => Some(format!(r"{letter}:\{}", sub.replace('/', "\\"))),
    }
}

/// Minimal RFC-4648 base64 encoder (no external dependency needed in `beringia-windows`).
pub fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Minimal RFC-4648 base64 decoder.
pub fn b64_decode(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = val(chunk[0])? as u32;
        let b = val(chunk[1])? as u32;
        let c = if chunk[2] == b'=' { 0 } else { val(chunk[2])? as u32 };
        let d = if chunk[3] == b'=' { 0 } else { val(chunk[3])? as u32 };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}

/// Windows clipboard watcher & writer with echo-loop protection.
pub struct Bridge {
    pub enabled: bool,
    pub files_enabled: bool,
    last_seq: u32,
}

impl Default for Bridge {
    fn default() -> Self {
        Self::new(true, true)
    }
}

impl Bridge {
    pub fn new(enabled: bool, files_enabled: bool) -> Self {
        Self {
            enabled,
            files_enabled,
            last_seq: current_seq(),
        }
    }

    /// Hot-toggle clipboard syncing; refreshes sequence counter on enable so stale clipboard items are not echoed.
    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled && !self.enabled {
            self.last_seq = current_seq();
        }
        self.enabled = enabled;
    }

    /// Poll Windows clipboard for external changes and convert to a protocol `Msg`.
    pub fn poll(&mut self) -> Option<Msg> {
        if !self.enabled {
            return None;
        }
        let seq = current_seq();
        if seq == self.last_seq {
            return None;
        }
        // Only advance last_seq when OpenClipboard succeeds so transient contention retries next tick.
        let read = read_host_clipboard(self.files_enabled)?;
        self.last_seq = seq;
        read
    }

    /// Apply a clipboard message received from macOS onto the Windows clipboard.
    pub fn apply(&mut self, msg: &Msg) {
        if !self.enabled {
            return;
        }
        if write_host_clipboard(msg, self.files_enabled) {
            self.last_seq = current_seq();
        }
    }
}

#[cfg(not(windows))]
fn current_seq() -> u32 {
    0
}

#[cfg(not(windows))]
fn read_host_clipboard(_files_enabled: bool) -> Option<Option<Msg>> {
    Some(None)
}

#[cfg(not(windows))]
fn write_host_clipboard(_msg: &Msg, _files_enabled: bool) -> bool {
    false
}

#[cfg(windows)]
fn current_seq() -> u32 {
    use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
    // SAFETY: stateless Win32 query
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(windows)]
fn png_format() -> u32 {
    use std::sync::OnceLock;
    use windows::core::w;
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    static FMT: OnceLock<u32> = OnceLock::new();
    *FMT.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("PNG")) })
}

#[cfg(windows)]
fn open_clipboard_retry() -> bool {
    use windows::Win32::System::DataExchange::OpenClipboard;
    for attempt in 0..6 {
        // SAFETY: HWND(None) associates clipboard access with the current task.
        if unsafe { OpenClipboard(None).is_ok() } {
            return true;
        }
        if attempt < 5 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    false
}

#[cfg(windows)]
fn read_host_clipboard(files_enabled: bool) -> Option<Option<Msg>> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    if !open_clipboard_retry() {
        return None;
    }
    unsafe {
        let res = (|| -> Option<Msg> {
            // 1. Files (zero-copy BeringiaFS mapping)
            if files_enabled && IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
                if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) {
                    let hdrop = HDROP(h.0);
                    let count = DragQueryFileW(hdrop, u32::MAX, None);
                    let mut guest_paths = Vec::new();
                    for i in 0..count.min(256) {
                        let need = DragQueryFileW(hdrop, i, None);
                        if need == 0 {
                            continue;
                        }
                        let mut buf = vec![0u16; (need + 1) as usize];
                        let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                        if got > 0 {
                            let win_path = String::from_utf16_lossy(&buf[..got as usize]);
                            if let Some(gp) = win_path_to_guest(&win_path) {
                                guest_paths.push(gp);
                            }
                        }
                    }
                    if !guest_paths.is_empty() {
                        return Some(Msg::ClipFiles(guest_paths));
                    }
                }
            }

            // 2. Registered PNG clipboard image
            let png_fmt = png_format();
            if png_fmt != 0 && IsClipboardFormatAvailable(png_fmt).is_ok() {
                if let Ok(h) = GetClipboardData(png_fmt) {
                    let hg = HGLOBAL(h.0);
                    let len = GlobalSize(hg);
                    if len > 0 && len <= 12 * 1024 * 1024 {
                        let ptr = GlobalLock(hg) as *const u8;
                        if !ptr.is_null() {
                            let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
                            let _ = GlobalUnlock(hg);
                            return Some(Msg::ClipImage(b64_encode(&bytes)));
                        }
                    }
                }
            }

            // 3. UTF-16 text
            if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok() {
                if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
                    let hg = HGLOBAL(h.0);
                    let len_bytes = GlobalSize(hg);
                    if (2..=8 * 1024 * 1024).contains(&len_bytes) {
                        let ptr = GlobalLock(hg) as *const u16;
                        if !ptr.is_null() {
                            let max_u16 = len_bytes / 2;
                            let slice = std::slice::from_raw_parts(ptr, max_u16);
                            let nul = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                            let text = String::from_utf16_lossy(&slice[..nul]);
                            let _ = GlobalUnlock(hg);
                            if !text.is_empty() {
                                return Some(Msg::ClipText(text));
                            }
                        }
                    }
                }
            }
            None
        })();
        let _ = CloseClipboard();
        Some(res)
    }
}

#[cfg(windows)]
fn alloc_global(bytes: &[u8]) -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    unsafe {
        let hg = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
        let ptr = GlobalLock(hg) as *mut u8;
        if ptr.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(hg);
        Some(HANDLE(hg.0))
    }
}

#[cfg(windows)]
fn write_host_clipboard(msg: &Msg, files_enabled: bool) -> bool {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
    use windows::Win32::UI::Shell::DROPFILES;

    if !open_clipboard_retry() {
        return false;
    }
    unsafe {
        let ok = (|| -> bool {
            match msg {
                Msg::ClipText(text) => {
                    let mut u16s: Vec<u16> = text.encode_utf16().collect();
                    u16s.push(0);
                    let bytes = std::slice::from_raw_parts(u16s.as_ptr() as *const u8, u16s.len() * 2);
                    let Some(h) = alloc_global(bytes) else { return false };
                    if EmptyClipboard().is_err() {
                        return false;
                    }
                    SetClipboardData(CF_UNICODETEXT.0 as u32, Some(h)).is_ok()
                }
                Msg::ClipImage(b64) => {
                    let png_fmt = png_format();
                    let Some(png) = b64_decode(b64) else { return false };
                    if png_fmt == 0 || png.is_empty() {
                        return false;
                    }
                    let Some(h) = alloc_global(&png) else { return false };
                    if EmptyClipboard().is_err() {
                        return false;
                    }
                    SetClipboardData(png_fmt, Some(h)).is_ok()
                }
                Msg::ClipFiles(paths) if files_enabled => {
                    let win_paths: Vec<String> = paths.iter().filter_map(|p| guest_path_to_win(p)).collect();
                    if win_paths.is_empty() {
                        return false;
                    }
                    let hdr_size = std::mem::size_of::<DROPFILES>();
                    let mut u16s: Vec<u16> = Vec::new();
                    for wp in &win_paths {
                        u16s.extend(wp.encode_utf16());
                        u16s.push(0);
                    }
                    u16s.push(0); // double NUL terminator
                    let mut buf = vec![0u8; hdr_size + u16s.len() * 2];
                    let hdr = DROPFILES {
                        pFiles: hdr_size as u32,
                        pt: windows::Win32::Foundation::POINT { x: 0, y: 0 },
                        fNC: false.into(),
                        fWide: true.into(),
                    };
                    std::ptr::copy_nonoverlapping(&hdr as *const DROPFILES as *const u8, buf.as_mut_ptr(), hdr_size);
                    std::ptr::copy_nonoverlapping(
                        u16s.as_ptr() as *const u8,
                        buf.as_mut_ptr().add(hdr_size),
                        u16s.len() * 2,
                    );
                    let Some(h) = alloc_global(&buf) else { return false };
                    if EmptyClipboard().is_err() {
                        return false;
                    }
                    SetClipboardData(CF_HDROP.0 as u32, Some(h)).is_ok()
                }
                _ => false,
            }
        })();
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_and_guest_beringiafs_paths_round_trip() {
        assert_eq!(
            win_path_to_guest(r"C:\Users\solar\Desktop\测试 文档.pdf").as_deref(),
            Some("/Volumes/C/Users/solar/Desktop/测试 文档.pdf")
        );
        assert_eq!(
            win_path_to_guest(r"\\?\d:\work\a.dmg").as_deref(),
            Some("/Volumes/D/work/a.dmg")
        );
        assert_eq!(win_path_to_guest(r"E:\").as_deref(), Some("/Volumes/E"));
        assert_eq!(win_path_to_guest(r"\\server\share\a.txt"), None);
        assert_eq!(win_path_to_guest("relative\\path.txt"), None);

        assert_eq!(
            guest_path_to_win("/Volumes/C/Users/solar/Desktop/测试 文档.pdf").as_deref(),
            Some(r"C:\Users\solar\Desktop\测试 文档.pdf")
        );
        assert_eq!(guest_path_to_win("/Volumes/d").as_deref(), Some(r"D:\"));
        assert_eq!(guest_path_to_win("/Users/solar/Desktop/a.txt"), None);
        assert_eq!(guest_path_to_win("/Volumes/Macintosh HD/a.txt"), None);
    }

    #[test]
    fn base64_round_trips_binary_png_header() {
        let sample = [0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 1, 2, 255];
        let enc = b64_encode(&sample);
        assert_eq!(b64_decode(&enc).as_deref(), Some(sample.as_slice()));
        assert_eq!(b64_decode("not!valid"), None);
    }

    #[test]
    fn base64_round_trips_large_32kib_payload() {
        let payload: Vec<u8> = (0..32768u32).map(|i| ((i * 31 + 17) & 0xff) as u8).collect();
        let enc = b64_encode(&payload);
        assert_eq!(b64_decode(&enc).as_deref(), Some(payload.as_slice()));
    }

    /// Real Win32 clipboard round-trip (32 KiB multiline UTF-8 CJK text + PNG image) with save/restore.
    /// Run explicitly via `cargo test -p beringia-windows --lib live_win32_clipboard_round_trip -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore = "live-win32"]
    fn live_win32_clipboard_round_trip() {
        // Save any existing text on the user's clipboard so we restore it afterward.
        let prev = read_host_clipboard(false).flatten();

        let mut bridge = Bridge::new(true, true);
        let big_text = "Beringia-中文-Clipboard-测试-🚀\r\n".repeat(1200);
        assert!(big_text.len() > 32 * 1024);
        bridge.apply(&Msg::ClipText(big_text.clone()));
        // Applying our own message must NOT echo back on poll() (loop prevention).
        assert_eq!(bridge.poll(), None);
        // Directly reading the host clipboard must return the exact 32+ KiB UTF-8 string.
        assert_eq!(read_host_clipboard(false), Some(Some(Msg::ClipText(big_text))));

        // PNG image round-trip (minimal valid 1x1 PNG header+chunks payload via registered "PNG" format).
        let png_bytes: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R', 0x00, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
            0x0a, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d,
            0xb4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ];
        let b64 = b64_encode(&png_bytes);
        bridge.apply(&Msg::ClipImage(b64.clone()));
        assert_eq!(bridge.poll(), None);
        assert_eq!(read_host_clipboard(false), Some(Some(Msg::ClipImage(b64))));

        if let Some(prev_msg) = prev {
            let _ = write_host_clipboard(&prev_msg, false);
        }
    }
}
