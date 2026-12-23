// SPDX-License-Identifier: GPL-2.0-only
//! Windows -> macOS coordinate file drag-and-drop (v0.4.0):
//! accepts `WM_DROPFILES` on `BeringiaDesktop` and `BeringiaSurface` windows, converts each dropped Windows drive
//! path into its native zero-copy BeringiaFS mount path (`/Volumes/<Drive>/...`), and computes the corresponding
//! macOS global point `(x, y)` so `beringia-agent --gui` can drop files straight into the Finder window or app
//! beneath the cursor.

use crate::clipboard::win_path_to_guest;

/// Convert a batch of Windows dropped paths into valid zero-copy BeringiaFS guest paths (max 64 per drop).
pub fn map_dropped_paths(win_paths: &[String]) -> Vec<String> {
    win_paths.iter().take(64).filter_map(|p| win_path_to_guest(p)).collect()
}

/// Map a client-area drop coordinate `(cx, cy)` inside a desktop window of client size `(cw, ch)` showing guest
/// Display 1 of `(gw, gh)` (letterboxed) into macOS Display 1 point coordinates `(mx, my)`.
pub fn desktop_client_to_mac(cx: i32, cy: i32, cw: u32, ch: u32, gw: u32, gh: u32) -> (f64, f64) {
    if cw == 0 || ch == 0 || gw == 0 || gh == 0 {
        return (0.0, 0.0);
    }
    let (lx, ly, lw, lh) = crate::input::letterbox((cw, ch), (gw, gh));
    if lw == 0 || lh == 0 {
        return (0.0, 0.0);
    }
    let rx = ((cx - lx) as f64 / lw as f64).clamp(0.0, 1.0);
    let ry = ((cy - ly) as f64 / lh as f64).clamp(0.0, 1.0);
    (rx * gw as f64, ry * gh as f64)
}

#[cfg(windows)]
pub fn enable(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Shell::DragAcceptFiles;
    // SAFETY: enables WM_DROPFILES delivery to our own top-level HWND
    unsafe { DragAcceptFiles(hwnd, true) };
}

#[cfg(windows)]
pub fn extract(hdrop_raw: usize) -> ((i32, i32), Vec<String>) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, DragQueryPoint, HDROP};

    let hdrop = HDROP(hdrop_raw as *mut std::ffi::c_void);
    let mut pt = POINT { x: 0, y: 0 };
    let mut paths = Vec::new();
    // SAFETY: `hdrop` is the valid HDROP handle delivered in WM_DROPFILES wParam; released with DragFinish.
    unsafe {
        let _ = DragQueryPoint(hdrop, &mut pt);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count.min(64) {
            let need = DragQueryFileW(hdrop, i, None);
            if need == 0 {
                continue;
            }
            let mut buf = vec![0u16; (need + 1) as usize];
            let got = DragQueryFileW(hdrop, i, Some(&mut buf));
            if got > 0 {
                paths.push(String::from_utf16_lossy(&buf[..got as usize]));
            }
        }
        DragFinish(hdrop);
    }
    ((pt.x, pt.y), map_dropped_paths(&paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_dropped_drive_paths_and_ignores_unc() {
        let out = map_dropped_paths(&[
            r"C:\Users\solar\a.png".into(),
            r"\\server\share\ignored.txt".into(),
            r"D:\dir\中文.zip".into(),
        ]);
        assert_eq!(out, vec!["/Volumes/C/Users/solar/a.png", "/Volumes/D/dir/中文.zip"]);
    }

    #[test]
    fn desktop_drop_coordinate_maps_through_letterbox() {
        let (mx, my) = desktop_client_to_mac(640, 400, 1280, 800, 1280, 800);
        assert!((mx - 640.0).abs() < 0.01 && (my - 400.0).abs() < 0.01);
        // Pillarboxed 1600x800 showing 1280x800 -> letterbox starts at x=160, width=1280
        let (mx2, my2) = desktop_client_to_mac(160 + 640, 400, 1600, 800, 1280, 800);
        assert!((mx2 - 640.0).abs() < 0.01 && (my2 - 400.0).abs() < 0.01);
    }
}
