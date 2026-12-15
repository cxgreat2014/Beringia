// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask icons [--check]`: crates/icon's ICO and PNGs, rendered from its SVGs with resvg (crates/icon/README.md).
//! With --check it renders them in memory and names each committed file that no longer matches its source.
use beringia_icon::{ASSETS, ICO_IMAGES, SVG, TRAY_SIZES, WINDOW_SIZE};
use std::path::Path;

pub fn run(check: bool) -> i32 {
    let files = match files() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("xtask icons: {e}");
            return 1;
        }
    };
    if check {
        let stale = stale(&files);
        for name in &stale {
            eprintln!("xtask icons: crates/icon/assets/{name} does not match its source; run cargo xtask icons");
        }
        return i32::from(!stale.is_empty());
    }
    for (name, bytes) in &files {
        let path = Path::new(ASSETS).join(name);
        if let Err(e) = std::fs::write(&path, bytes) {
            eprintln!("xtask icons: {}: {e}", path.display());
            return 1;
        }
    }
    println!("==> {ASSETS}: {} files", files.len());
    0
}

/// The names of the rendered files that differ from what is in crates/icon/assets (or are missing there).
pub fn stale(files: &[(String, Vec<u8>)]) -> Vec<String> {
    files
        .iter()
        .filter(|(name, bytes)| std::fs::read(Path::new(ASSETS).join(name)).ok().as_ref() != Some(bytes))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Every rendered file: its name in crates/icon/assets and its bytes.
pub fn files() -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut images = Vec::new();
    for (size, name) in ICO_IMAGES {
        images.push((size, png(name, size)?));
    }
    let mut out = vec![
        ("beringia.ico".to_string(), ico(&images)),
        (format!("beringia-{WINDOW_SIZE}.png"), png("beringia.svg", WINDOW_SIZE)?),
    ];
    for size in TRAY_SIZES {
        for state in ["off", "on"] {
            out.push((
                format!("tray-{size}-{state}.png"),
                png(&format!("tray-{size}-{state}.svg"), size)?,
            ));
        }
    }
    Ok(out)
}

/// crates/icon/svg/NAME rendered at SIZE × SIZE pixels, as a PNG.
pub fn png(name: &str, size: u32) -> Result<Vec<u8>, String> {
    let path = Path::new(SVG).join(name);
    let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or_else(|| format!("{name}: a {size} px image"))?;
    let s = tree.size();
    let scale = resvg::tiny_skia::Transform::from_scale(size as f32 / s.width(), size as f32 / s.height());
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|e| format!("{name}: {e}"))
}

/// An ICO of PNG images (Windows reads PNG at every size since Vista): the header, one directory entry per image
/// (a width and height of 0 mean 256), then the images.
pub fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut v = vec![0, 0, 1, 0];
    v.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (size, data) in images {
        let b = if *size >= 256 { 0 } else { *size as u8 };
        v.extend([b, b, 0, 0]);
        v.extend(1u16.to_le_bytes()); // colour planes
        v.extend(32u16.to_le_bytes()); // bits per pixel
        v.extend((data.len() as u32).to_le_bytes());
        v.extend((offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in images {
        v.extend(data);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ico_lists_its_images_then_holds_them() {
        let v = ico(&[(16, vec![1, 2, 3]), (256, vec![4, 5])]);
        assert_eq!(&v[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(&v[6..10], &[16, 16, 0, 0]);
        assert_eq!(&v[14..18], &3u32.to_le_bytes());
        assert_eq!(&v[18..22], &38u32.to_le_bytes());
        assert_eq!(&v[22..26], &[0, 0, 0, 0]);
        assert_eq!(&v[34..38], &41u32.to_le_bytes());
        assert_eq!(&v[38..], &[1, 2, 3, 4, 5]);
    }

    #[test]
    fn the_committed_icons_match_their_sources() {
        let files = files().unwrap();
        assert_eq!(stale(&files), Vec::<String>::new(), "run cargo xtask icons");
    }
}
