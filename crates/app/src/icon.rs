// SPDX-License-Identifier: GPL-2.0-only
//! The programs' icon (crates/icon) as the window and the tray take it: RGBA pixels.

/// An 8-bit RGBA PNG's pixels, width and height; None for anything else (crates/icon's PNGs are all 8-bit RGBA).
pub fn rgba(png_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut r = png::Decoder::new(std::io::Cursor::new(png_bytes)).read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some((buf, info.width, info.height))
}

/// The window's icon (the taskbar and Alt+Tab show it).
pub fn window() -> egui::IconData {
    let (rgba, width, height) = rgba(beringia_icon::WINDOW_PNG).expect("crates/icon's window PNG is 8-bit RGBA");
    egui::IconData { rgba, width, height }
}

/// The tray's icon for a small icon `metric` pixels wide; `on` while macOS runs.
pub fn tray(metric: u32, on: bool) -> (Vec<u8>, u32, u32) {
    rgba(beringia_icon::tray_png(metric, on)).expect("crates/icon's tray PNGs are 8-bit RGBA")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_icon_is_256_px_of_rgba() {
        let i = window();
        assert_eq!((i.width, i.height, i.rgba.len()), (256, 256, 256 * 256 * 4));
    }

    #[test]
    fn every_tray_image_decodes_at_its_size() {
        for s in beringia_icon::TRAY_SIZES {
            for on in [false, true] {
                let (px, w, h) = tray(s, on);
                assert_eq!((w, h, px.len()), (s, s, (s * s * 4) as usize));
            }
        }
    }

    #[test]
    fn a_png_that_is_not_rgba_is_refused() {
        assert_eq!(rgba(b"not a png"), None);
    }
}
