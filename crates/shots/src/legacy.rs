// SPDX-License-Identifier: GPL-2.0-or-later
//! What older producers wrote and how a series of any age is read (was tools/debug/shots.py's bmp_decode, image_read
//! and series): BMPs from before the PNGs (cap-<epoch_ms>.bmp from the Windows capture and the viewer's dump,
//! present-g<guest_ms>-....bmp from beringia-gpud's present dump), and pictures as R, G, B, A bytes, rows top-down,
//! nothing between them (what [`crate::png_decode`] gives).
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::{corrupt, png_decode, read_frames, Frame, TSV};

/// The clocks a series' times may be on.
pub const CLOCKS: [&str; 2] = ["guest_ms", "epoch_ms"];

/// R, G, B, A bytes, rows top-down and unpadded, from 32-bpp B, G, R, A rows `bytes_per_row` apart.
pub fn rgba_from_bgra(bgra: &[u8], width: u32, height: u32, bytes_per_row: u32) -> io::Result<Vec<u8>> {
    let (n, bpr) = (width as usize * 4, bytes_per_row as usize);
    let mut out = Vec::with_capacity(n * height as usize);
    for y in 0..height as usize {
        let row = bgra
            .get(y * bpr..y * bpr + n)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("row {y} is short")))?;
        for p in row.as_chunks::<4>().0 {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    Ok(out)
}

/// B, G, R, A bytes of R, G, B, A ones (what [`crate::png`] and [`crate::Shots::frame`] take, rows `width` * 4 apart).
pub fn bgra_from_rgba(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect()
}

/// The PNG of `width` x `height` R, G, B, A bytes, rows top-down. InvalidInput when the bytes are not that size.
pub fn png_rgba(width: u32, height: u32, rgba: &[u8]) -> io::Result<Vec<u8>> {
    if width == 0 || height == 0 || rgba.len() as u64 != width as u64 * height as u64 * 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{width}x{height} does not match {} bytes", rgba.len()),
        ));
    }
    crate::png(&bgra_from_rgba(rgba), width, height, width * 4)
}

/// [`png_rgba`] written to `path` as [`crate::png_write`] writes: path.tmp, then renamed (over path, if it exists).
pub fn png_write_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
    if width == 0 || height == 0 || rgba.len() as u64 != width as u64 * height as u64 * 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{width}x{height} does not match {} bytes", rgba.len()),
        ));
    }
    crate::png_write(path, &bgra_from_rgba(rgba), width, height, width * 4)
}

/// frames.tsv's sha256 column of R, G, B, A bytes: lower-case hex.
pub fn rgba_sha256(rgba: &[u8]) -> String {
    Sha256::digest(rgba).iter().map(|b| format!("{b:02x}")).collect()
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

/// (width, height, rgba) of a BMP as the producers wrote them before the PNGs: 32 bpp, BI_RGB, rows bottom-up; also
/// top-down, any info header of 40 bytes or more, and 24 bpp (given alpha 255). The fourth byte is kept as it was
/// (the viewer's dump wrote 0, gpud 255, GDI+ whatever alpha the scaled capture had). InvalidData for anything else or
/// a short file, worded as the Python reader worded it.
pub fn bmp_decode(data: &[u8]) -> io::Result<(u32, u32, Vec<u8>)> {
    if data.len() < 2 || &data[..2] != b"BM" {
        return Err(corrupt("not a BMP"));
    }
    let short = |need: usize, size: usize, at: usize| {
        corrupt(format!(
            "truncated BMP header: unpack_from requires a buffer of at least {need} bytes for unpacking {size} bytes \
             at offset {at} (actual buffer size is {})",
            data.len()
        ))
    };
    if data.len() < 14 {
        return Err(short(14, 4, 10));
    }
    if data.len() < 34 {
        return Err(short(34, 20, 14));
    }
    let off = le32(data, 10) as i128;
    let size = le32(data, 14);
    let width = le32(data, 18) as i32 as i128;
    let height = le32(data, 22) as i32 as i128;
    let bpp = u16::from_le_bytes([data[28], data[29]]) as i128;
    let compression = le32(data, 30);
    if size < 40 || compression != 0 || !(bpp == 24 || bpp == 32) || width < 1 || height == 0 || height == -(1 << 31) {
        return Err(corrupt(format!(
            "BMP of {width}x{height}, {bpp} bpp, compression {compression}, info header {size}: only 24 or 32 bpp BI_RGB"
        )));
    }
    let h = height.abs();
    let n = width * bpp / 8;
    let stride = (n + 3) / 4 * 4;
    if off + stride * (h - 1) + n > data.len() as i128 {
        return Err(corrupt(format!("BMP of {width}x{h}: pixel data short")));
    }
    // the top row: the file's first row when height < 0, its last otherwise
    let (first, step) = if height < 0 {
        (off, stride)
    } else {
        (off + stride * (h - 1), -stride)
    };
    let mut out = Vec::with_capacity((width * h * 4) as usize);
    for y in 0..h {
        let o = (first + y * step) as usize;
        let row = &data[o..o + n as usize];
        if bpp == 32 {
            for p in row.as_chunks::<4>().0 {
                out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
            }
        } else {
            for p in row.as_chunks::<3>().0 {
                out.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
    }
    Ok((width as u32, h as u32, out))
}

/// [`bmp_decode`] of a file.
pub fn bmp_read(path: &Path) -> io::Result<(u32, u32, Vec<u8>)> {
    bmp_decode(&std::fs::read(path)?)
}

/// (width, height, rgba) of a screenshot file: a PNG (any of today's, or fbshot's RGB ones) or an older BMP.
pub fn image_read(path: &Path) -> io::Result<(u32, u32, Vec<u8>)> {
    let data = std::fs::read(path)?;
    if data.starts_with(b"BM") {
        bmp_decode(&data)
    } else {
        png_decode(&data)
    }
}

/// The clock and the time an older producer's BMP has in its name: ("epoch_ms", T) for cap-T.bmp, ("guest_ms", T)
/// for present-gT-....bmp (as Python's `$` matched, a newline may end the name). The time is None when it does not
/// fit in 64 bits.
pub fn legacy_time(name: &OsStr) -> Option<(&'static str, Option<u64>)> {
    let b = name.as_bytes();
    let b = b.strip_suffix(b"\n").unwrap_or(b);
    let digits = |s: &[u8]| -> Option<Option<u64>> {
        (!s.is_empty() && s.iter().all(u8::is_ascii_digit))
            .then(|| std::str::from_utf8(s).ok().and_then(|s| s.parse().ok()))
    };
    if let Some(t) = b.strip_prefix(b"cap-").and_then(|r| r.strip_suffix(b".bmp")) {
        return digits(t).map(|t| ("epoch_ms", t));
    }
    let rest = b.strip_prefix(b"present-g")?.strip_suffix(b".bmp")?;
    // present-g<digits>-<anything but '/'>: the first '-' after the digits
    let end = rest.iter().position(|c| !c.is_ascii_digit())?;
    if rest[end] != b'-' || rest[end..].contains(&b'/') {
        return None;
    }
    digits(&rest[..end]).map(|t| ("guest_ms", t))
}

/// (clock, frames) of a screenshot directory of any age, in time order: frames.tsv's lines ([`read_frames`]), and each
/// older producer's BMP whose time frames.tsv does not list, on frames.tsv's clock (a directory from before the PNGs,
/// the rest of one a migration has not finished, a BMP that failed a migration's check and stayed). A BMP's frame has
/// `file` its name, `repeat` false, an empty sha256 and a size of 0x0. (None, []) when there is nothing to read; Err
/// for a broken frames.tsv or BMPs of two clocks.
pub fn series(dir: &Path) -> Result<(Option<String>, Vec<Frame>), String> {
    let (mut clock, mut rows) = if dir.join(TSV).exists() {
        let (c, f) = read_frames(dir)?;
        (Some(c), f)
    } else {
        (None, Vec::new())
    };
    let mut bmps: Vec<(&str, Vec<(u64, String)>)> = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let name = e.map_err(|e| format!("{}: {e}", dir.display()))?.file_name();
        if let Some((c, t)) = legacy_time(&name) {
            let t = t.ok_or_else(|| format!("{}: {}: the time does not fit", dir.display(), name.display()))?;
            let name = name.to_string_lossy().into_owned();
            match bmps.iter_mut().find(|(k, _)| *k == c) {
                Some(slot) => slot.1.push((t, name)),
                None => bmps.push((c, vec![(t, name)])),
            }
        }
    }
    let foreign = clock
        .as_deref()
        .is_some_and(|c| !bmps.is_empty() && !bmps.iter().any(|(k, _)| *k == c));
    if bmps.len() > 1 || foreign {
        let mut names: Vec<String> = bmps.iter().map(|(k, _)| format!("'{k}'")).collect();
        names.sort();
        return Err(format!(
            "{}: BMPs [{}] on another clock than {}",
            dir.display(),
            names.join(", "),
            clock.as_deref().unwrap_or("each other's")
        ));
    }
    if let Some((c, mut list)) = bmps.into_iter().next() {
        clock.get_or_insert_with(|| c.to_string());
        let listed: std::collections::HashSet<u64> = rows.iter().map(|r| r.time).collect();
        list.sort();
        rows.extend(
            list.into_iter()
                .filter(|(t, _)| !listed.contains(t))
                .map(|(time, file)| Frame {
                    time,
                    file,
                    repeat: false,
                    sha256: String::new(),
                    width: 0,
                    height: 0,
                }),
        );
        // by time, ties in their order
        rows.sort_by_key(|r| r.time);
    }
    Ok((clock, rows))
}
