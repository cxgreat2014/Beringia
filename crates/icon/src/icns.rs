// SPDX-License-Identifier: GPL-2.0-only
//! Pure-Rust Apple `.icns` -> Windows `.ico` icon converter (v0.5.0).
//!
//! macOS `.app` bundles store modern icons as PNG chunks inside `.icns` containers (`ic07` 128px, `ic08` 256px,
//! `ic09` 512px, `ic10` 1024px, `ic11` 32px@2x, `ic12` 64px@2x, `ic13` 256px@2x, `ic14` 512px@2x, `icp4` 16px,
//! `icp5` 32px, `icp6` 64px). Windows Vista+ natively supports PNG-encoded entries directly inside `.ico` files
//! (identical to `crates/icon`'s own `beringia.ico`), so we extract valid PNG chunks <= 256 px (or the smallest
//! available PNG chunk when only larger Retina sizes exist) and pack a clean multi-size `.ico` without external tools.

const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Extract `(width, height)` from a PNG IHDR chunk, returning `None` if `data` is not a valid PNG header.
pub fn png_dims(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != PNG_SIG || &data[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

/// Extract all embedded PNG images from an Apple `.icns` byte buffer, sorted ascending by pixel dimension.
pub fn extract_icns_pngs(icns: &[u8]) -> Result<Vec<(u32, u32, Vec<u8>)>, String> {
    if icns.len() < 8 || &icns[..4] != b"icns" {
        return Err("not an Apple .icns file (missing 'icns' magic)".into());
    }
    let declared_len = u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize;
    let end = declared_len.min(icns.len());
    let mut pos = 8usize;
    let mut pngs: Vec<(u32, u32, Vec<u8>)> = Vec::new();

    while pos + 8 <= end {
        let len = u32::from_be_bytes(icns[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if len < 8 || pos + len > end {
            break;
        }
        let payload = &icns[pos + 8..pos + len];
        if let Some((w, h)) = png_dims(payload) {
            if !pngs.iter().any(|(ew, eh, _)| *ew == w && *eh == h) {
                pngs.push((w, h, payload.to_vec()));
            }
        }
        pos += len;
    }

    pngs.sort_by_key(|(w, h, _)| (*w, *h));
    if pngs.is_empty() {
        return Err("no PNG icon chunks found inside .icns".into());
    }
    Ok(pngs)
}

/// Pack one or more PNG images into a Windows `.ico` file. Sizes >= 256 are encoded as `0` in the ICO directory
/// per Microsoft's ICO specification.
pub fn pack_ico_from_pngs(images: &[(u32, u32, &[u8])]) -> Result<Vec<u8>, String> {
    if images.is_empty() {
        return Err("cannot build an empty .ico".into());
    }
    let count = images.len().min(u16::MAX as usize);
    let header_len = 6 + 16 * count;
    let total_payload: usize = images[..count].iter().map(|(_, _, b)| b.len()).sum();
    let mut out = Vec::with_capacity(header_len + total_payload);

    // ICONDIR: reserved(0), type(1=ICO), count
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());

    let mut offset = header_len as u32;
    for &(w, h, data) in &images[..count] {
        let bw = if w >= 256 { 0u8 } else { w as u8 };
        let bh = if h >= 256 { 0u8 } else { h as u8 };
        out.push(bw);
        out.push(bh);
        out.push(0); // color count
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // color planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset = offset
            .checked_add(data.len() as u32)
            .ok_or_else(|| "ico size overflow".to_string())?;
    }
    for &(_, _, data) in &images[..count] {
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// Convert an Apple `.icns` buffer into a Windows `.ico` buffer suitable for Start Menu `.lnk` shortcuts.
pub fn icns_to_ico(icns: &[u8]) -> Result<Vec<u8>, String> {
    let all = extract_icns_pngs(icns)?;
    // Prefer standard Windows ICO sizes (<= 256px); if only 512/1024 exist, keep the smallest PNG chunk.
    let mut chosen: Vec<(u32, u32, &[u8])> = all
        .iter()
        .filter(|(w, h, _)| *w <= 256 && *h <= 256)
        .map(|(w, h, b)| (*w, *h, b.as_slice()))
        .collect();
    if chosen.is_empty() {
        let (w, h, b) = &all[0];
        chosen.push((*w, *h, b.as_slice()));
    }
    pack_ico_from_pngs(&chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_png(w: u32, h: u32) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(PNG_SIG);
        p.extend_from_slice(&13u32.to_be_bytes());
        p.extend_from_slice(b"IHDR");
        p.extend_from_slice(&w.to_be_bytes());
        p.extend_from_slice(&h.to_be_bytes());
        p.extend_from_slice(&[8, 6, 0, 0, 0]);
        p.extend_from_slice(&0u32.to_be_bytes());
        p
    }

    fn make_icns(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (tag, payload) in chunks {
            body.extend_from_slice(*tag);
            body.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            body.extend_from_slice(payload);
        }
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"icns");
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn converts_multi_resolution_icns_to_valid_windows_ico() {
        let p32 = fake_png(32, 32);
        let p256 = fake_png(256, 256);
        let p512 = fake_png(512, 512);
        let icns = make_icns(&[
            (b"TOC ", b"ignored"),
            (b"ic09", &p512),
            (b"ic08", &p256),
            (b"icp5", &p32),
        ]);

        let ico = icns_to_ico(&icns).unwrap();
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0);
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1);
        // 32px and 256px kept; 512px omitted because <=256 entries exist
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), 2);
        assert_eq!((ico[6], ico[7]), (32, 32));
        assert_eq!((ico[22], ico[23]), (0, 0)); // 256 encoded as 0
    }

    #[test]
    fn rejects_invalid_icns() {
        assert!(icns_to_ico(b"not-icns").is_err());
        let empty = make_icns(&[(b"TOC ", b"no-png")]);
        assert!(icns_to_ico(&empty).is_err());
    }
}
