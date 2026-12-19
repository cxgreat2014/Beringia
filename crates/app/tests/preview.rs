// SPDX-License-Identifier: GPL-2.0-only
//! The overview's picture: the desktop surface of the VAIL section, scaled down to a thumbnail, and the last one kept
//! as a PNG for the off state.
use beringia_app::preview::{from_view, load_png, save_png, Thumb};
use beringia_windows::vail::{fake, View, DESKTOP};
use beringia_wire::VAIL2_DATA_OFF;

const BYTES: usize = 1 << 20;

fn section(width: u32, height: u32) -> Vec<u64> {
    let mut buf = vec![0u64; BYTES / 8];
    let base = buf.as_mut_ptr() as *mut u8;
    let s = fake::Surface {
        id: DESKTOP,
        window_id: 0,
        window_x: 0,
        window_y: 0,
        epoch: 1,
        width,
        height,
        time: 0,
    };
    // SAFETY: buf is BYTES long, writable; the two slots fit after the header
    unsafe {
        fake::init(base, BYTES as u64);
        fake::publish(base, 0, VAIL2_DATA_OFF as u64, &s, 1, 0, &|px: &mut [u8]| {
            for (i, p) in px.chunks_mut(4).enumerate() {
                // BGRA: blue = column, green = row, red = 200
                let (x, y) = (i as u32 % width, i as u32 / width);
                p.copy_from_slice(&[x as u8, y as u8, 200, 0]);
            }
        });
    }
    buf
}

#[test]
fn the_desktop_scaled_down_in_rgba() {
    let buf = section(8, 4);
    // SAFETY: the buffer is the section
    let view = unsafe { View::new(buf.as_ptr() as *const u8, BYTES) }.unwrap();
    let t = from_view(&view, 4).expect("a frame");
    assert_eq!((t.width, t.height), (4, 2), "aspect kept");
    assert_eq!(t.rgba.len(), 4 * 2 * 4);
    assert_eq!(&t.rgba[0..4], &[200, 0, 0, 255], "BGRA to RGBA, opaque");
    // the second thumbnail pixel of row 1 samples source column 2, row 2
    let i = (4 + 1) * 4;
    assert_eq!(&t.rgba[i..i + 4], &[200, 2, 2, 255]);
    // never scaled up
    let t = from_view(&view, 64).unwrap();
    assert_eq!((t.width, t.height), (8, 4));
}

#[test]
fn no_frame_no_picture() {
    let mut buf = vec![0u64; BYTES / 8];
    // SAFETY: as above
    unsafe { fake::init(buf.as_mut_ptr() as *mut u8, BYTES as u64) };
    let view = unsafe { View::new(buf.as_ptr() as *const u8, BYTES) }.unwrap();
    assert_eq!(from_view(&view, 4), None);
}

#[test]
fn the_last_picture_survives_as_png() {
    let t = Thumb {
        width: 2,
        height: 1,
        rgba: vec![1, 2, 3, 255, 4, 5, 6, 255],
    };
    let dir = std::env::temp_dir().join(format!("beringia-preview-{}", std::process::id()));
    let path = dir.join("last-screen.png");
    save_png(&t, &path).unwrap();
    assert_eq!(load_png(&path), Some(t));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(load_png(&path), None);
}
