// SPDX-License-Identifier: GPL-2.0-only
//! The overview's picture of macOS: the desktop surface of the VAIL section beringia-relay writes (crates/windows,
//! `vail`), scaled down to a thumbnail twice a second while macOS runs; the last one kept as a PNG, shown while it is
//! off (also after beringia-ui.exe starts again).
use std::path::Path;

use beringia_windows::vail::{View, DESKTOP};
use beringia_wire::VAIL2_FMT_BGRA;

/// An RGBA picture, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The desktop's latest frame, at most `max_w` wide (never scaled up; nearest pixel), or None without one.
pub fn from_view(view: &View, max_w: u32) -> Option<Thumb> {
    let (entry, _) = view.live().into_iter().find(|&(_, id)| id == DESKTOP)?;
    let s = view.latest(entry)?;
    if s.format != VAIL2_FMT_BGRA || s.width == 0 || s.height == 0 {
        return None;
    }
    let px = view.pixels(&s);
    let w = s.width.min(max_w.max(1));
    let h = ((s.height as u64 * w as u64) / s.width as u64).max(1) as u32;
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let sy = (y as u64 * s.height as u64 / h as u64) as usize;
        let row = &px[sy * s.stride as usize..];
        for x in 0..w {
            let sx = (x as u64 * s.width as u64 / w as u64) as usize;
            let p = &row[sx * 4..sx * 4 + 4];
            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Some(Thumb {
        width: w,
        height: h,
        rgba,
    })
}

pub fn save_png(t: &Thumb, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("png.tmp");
    let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), t.width, t.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&t.rgba).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// A PNG save_png wrote, or None (missing, unreadable, not 8-bit RGBA).
pub fn load_png(path: &Path) -> Option<Thumb> {
    let f = std::fs::File::open(path).ok()?;
    let mut r = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some(Thumb {
        width: info.width,
        height: info.height,
        rgba: buf,
    })
}

/// Where the last picture is kept: %LOCALAPPDATA%\Beringia\last-screen.png (elsewhere $HOME/.cache/beringia).
pub fn last_screen_path() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let dir = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("Beringia"));
    #[cfg(not(windows))]
    let dir = std::env::var_os("HOME").map(|d| std::path::PathBuf::from(d).join(".cache/beringia"));
    dir.map(|d| d.join("last-screen.png"))
}
