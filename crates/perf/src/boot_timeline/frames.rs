// SPDX-License-Identifier: GPL-2.0-only
//! Screenshot series on g (--frames, with --bridge for epoch_ms ones) and gpud's first PRESENT (--gpud-log).
//!
//! A series is read as beringia-shots' series() reads it (once tools/debug/shots.py's): frames.tsv through its
//! read_frames, and each BMP of an older producer whose time frames.tsv does not list (cap-<epoch_ms>.bmp,
//! present-g<guest_ms>-....bmp). The series is read here and not through beringia_shots::series, for the errors in the
//! words of Python's exceptions that this tool prints and for names that are not UTF-8; a picture is read by
//! beringia_shots::image_read (a PNG, or an older BMP).
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::bytes::Regex as BytesRegex;
use regex::Regex;

use super::py::{self, V};
use super::{rx, BLACK_MEAN, R};

/// [(host_realtime_ms, host - guest ms)] from a TSV with host_realtime_ms and guest_ms columns, sorted.
pub fn read_bridge(path: &str) -> R<Vec<(f64, f64)>> {
    let data = std::fs::read(path).map_err(|e| py::os_error(&e, path))?;
    if std::str::from_utf8(&data).is_err() {
        return Err(format!("UnicodeDecodeError: {path}: not UTF-8"));
    }
    let mut lines = Vec::new();
    py::each_line(&data[..], |l| {
        lines.push(l.to_string());
        Ok(())
    })?;
    let head: Vec<&str> = lines.first().map_or(vec![""], |h| h.split('\t').collect());
    let index = |name: &str| {
        head.iter()
            .position(|h| *h == name)
            .ok_or_else(|| format!("ValueError: {} is not in list", py::repr_str(name)))
    };
    let (hi, gi) = (index("host_realtime_ms")?, index("guest_ms")?);
    let float = |s: &str| {
        py::float(s).ok_or_else(|| format!("ValueError: could not convert string to float: {}", py::repr_str(s)))
    };
    let mut rows = Vec::new();
    for line in lines.iter().skip(1) {
        let x: Vec<&str> = line.split('\t').collect();
        if x.len() > hi.max(gi) {
            let (h, g) = (float(x[hi])?, float(x[gi])?);
            rows.push((h, h - g));
        }
    }
    rows.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Ok(rows)
}

/// A frame of a series: its time on the series' clock and the file holding its picture.
#[derive(Clone, Debug)]
pub struct Frame {
    pub time: u64,
    pub file: OsString,
}

fn legacy() -> &'static [(&'static str, BytesRegex); 2] {
    static RX: OnceLock<[(&'static str, BytesRegex); 2]> = OnceLock::new();
    RX.get_or_init(|| {
        // Python's "$" also matches before a final newline
        [
            ("epoch_ms", BytesRegex::new(r"(?-u)^cap-([0-9]+)\.bmp\n?\z").unwrap()),
            (
                "guest_ms",
                BytesRegex::new(r"(?-u)^present-g([0-9]+)-[^/]*\.bmp\n?\z").unwrap(),
            ),
        ]
    })
}

/// (clock, frames) of a screenshot directory of any age, in time order (beringia_shots::series's reading).
pub fn series(dir: &str) -> R<(Option<String>, Vec<Frame>)> {
    let tsv = Path::new(dir).join(beringia_shots::TSV);
    let (mut clock, mut rows) = if tsv.exists() {
        let (c, frames) = beringia_shots::read_frames(Path::new(dir)).map_err(|e| format!("ValueError: {e}"))?;
        (
            Some(c),
            frames
                .into_iter()
                .map(|f| Frame {
                    time: f.time,
                    file: f.file.into(),
                })
                .collect(),
        )
    } else {
        (None, Vec::new())
    };
    let mut bmps: Vec<(&str, Vec<(u64, OsString)>)> = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| py::os_error(&e, dir))?;
    for e in entries {
        let name = e.map_err(|e| py::os_error(&e, dir))?.file_name();
        for (c, pattern) in legacy() {
            if let Some(m) = pattern.captures(name.as_bytes()) {
                let t: u64 = std::str::from_utf8(&m[1])
                    .unwrap()
                    .parse()
                    .map_err(|_| format!("OverflowError: {dir}: a BMP's time is too large"))?;
                match bmps.iter_mut().find(|(k, _)| k == c) {
                    Some(slot) => slot.1.push((t, name.clone())),
                    None => bmps.push((c, vec![(t, name.clone())])),
                }
            }
        }
    }
    let foreign = clock
        .as_deref()
        .is_some_and(|c| !bmps.is_empty() && !bmps.iter().any(|(k, _)| *k == c));
    if bmps.len() > 1 || foreign {
        let mut names: Vec<String> = bmps.iter().map(|(k, _)| py::repr_str(k)).collect();
        names.sort();
        return Err(format!(
            "ValueError: {dir}: BMPs [{}] on another clock than {}",
            names.join(", "),
            clock.as_deref().unwrap_or("each other's")
        ));
    }
    if let Some((c, list)) = bmps.into_iter().next() {
        clock.get_or_insert_with(|| c.to_string());
        let listed: std::collections::HashSet<u64> = rows.iter().map(|r: &Frame| r.time).collect();
        let mut list = list;
        list.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.as_bytes().cmp(b.1.as_bytes())));
        rows.extend(
            list.into_iter()
                .filter(|(t, _)| !listed.contains(t))
                .map(|(time, file)| Frame { time, file }),
        );
        // sorted by time, ties in their order
        rows.sort_by_key(|r| r.time);
    }
    Ok((clock, rows))
}

/// (width, height, rgba) of a BMP as the producers wrote them before the PNGs (shots.py's bmp_decode): 32 bpp, BI_RGB,
/// rows bottom-up or top-down, any info header of 40 bytes or more, and 24 bpp given alpha 255. Anything else is an
/// error, in shots.py's words.
pub fn bmp_decode(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if data.len() < 2 || &data[..2] != b"BM" {
        return Err("not a BMP".into());
    }
    // struct.unpack_from's complaint about a short header
    let short = |need: usize, unpack: usize, at: usize| {
        format!(
            "truncated BMP header: unpack_from requires a buffer of at least {need} bytes for unpacking {unpack} bytes at \
             offset {at} (actual buffer size is {})",
            data.len()
        )
    };
    if data.len() < 14 {
        return Err(short(14, 4, 10));
    }
    if data.len() < 34 {
        return Err(short(34, 20, 14));
    }
    let u32_at = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let off = u32_at(10) as i128;
    let size = u32_at(14);
    let width = u32_at(18) as i32 as i128;
    let height = u32_at(22) as i32 as i128;
    let bpp = u16::from_le_bytes([data[28], data[29]]) as i128;
    let compression = u32_at(30);
    if size < 40 || compression != 0 || !(bpp == 24 || bpp == 32) || width < 1 || height == 0 || height == -(1 << 31) {
        return Err(format!(
            "BMP of {width}x{height}, {bpp} bpp, compression {compression}, info header {size}: only 24 or 32 bpp BI_RGB"
        ));
    }
    let h = height.abs();
    let stride = (width * bpp / 8 + 3) / 4 * 4;
    if off + stride * (h - 1) + width * bpp / 8 > data.len() as i128 {
        return Err(format!("BMP of {width}x{h}: pixel data short"));
    }
    let (first, step) = if height < 0 {
        (off, stride)
    } else {
        (off + stride * (h - 1), -stride)
    };
    let n = (width * bpp / 8) as usize;
    let mut out = Vec::with_capacity((width * h * 4) as usize);
    for y in 0..h {
        let o = (first + y * step) as usize;
        let row = &data[o..o + n];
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

/// The mean of a screenshot's R, G and B (a PNG through beringia-shots, or an older BMP); None for a file that cannot
/// be read or decoded.
fn mean(path: &Path) -> Option<f64> {
    let (w, h, px) = beringia_shots::image_read(path).ok()?;
    let mut sum = 0u64;
    for p in px.as_chunks::<4>().0 {
        sum += p[0] as u64 + p[1] as u64 + p[2] as u64;
    }
    Some(sum as f64 / (3.0 * w as f64 * h as f64))
}

/// A screenshot series on g: its first frame, and its longest stretch of black frames (black_start, the first
/// non-black frame after it, black_s).
pub fn frame_series(dir: &str, label: &str, bridge: Option<&[(f64, f64)]>) -> R<V> {
    let mut res = V::Dict(vec![
        ("label".into(), V::str(label)),
        ("dir".into(), V::str(dir)),
        ("clock".into(), V::Null),
        ("n".into(), V::Int(0)),
        ("first".into(), V::Null),
        ("black_start".into(), V::Null),
        ("first_nonblack".into(), V::Null),
        ("black_s".into(), V::Null),
        ("note".into(), V::str("")),
    ]);
    let (clock, frames) = series(dir)?;
    res.set("clock", clock.clone().map_or(V::Null, V::Str));
    res.set("n", V::Int(frames.len() as i128));
    if frames.is_empty() {
        res.set("note", V::str("no frames"));
        return Ok(res);
    }
    let bridge = bridge.unwrap_or(&[]);
    if clock.as_deref() == Some("epoch_ms") && bridge.is_empty() {
        res.set("note", V::str("epoch_ms frames need a bridge to guest time (--bridge)"));
        return Ok(res);
    }
    let keys: Vec<f64> = bridge.iter().map(|b| b.0).collect();
    let g_of = |t: u64| {
        if clock.as_deref() == Some("guest_ms") {
            return t as f64 / 1000.0;
        }
        let t = t as f64;
        // bisect_left
        let (mut lo, mut hi) = (0, keys.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if keys[mid] < t {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut near: Option<usize> = None;
        for j in [lo as isize - 1, lo as isize] {
            if j >= 0 && (j as usize) < keys.len() {
                let j = j as usize;
                if near.is_none_or(|n| (keys[j] - t).abs() < (keys[n] - t).abs()) {
                    near = Some(j);
                }
            }
        }
        (t - bridge[near.unwrap()].1) / 1000.0
    };
    let mut cache: HashMap<PathBuf, Option<f64>> = HashMap::new();
    let mut pts: Vec<(f64, bool)> = Vec::new();
    for f in &frames {
        let path = if dir.is_empty() {
            PathBuf::from(&f.file)
        } else {
            Path::new(dir).join(&f.file)
        };
        let m = *cache.entry(path.clone()).or_insert_with(|| mean(&path));
        if let Some(m) = m {
            pts.push((g_of(f.time), m < BLACK_MEAN));
        }
    }
    pts.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
    });
    if pts.is_empty() {
        res.set("note", V::str("no readable frames"));
        return Ok(res);
    }
    res.set("first", V::Float(py::round(pts[0].0, 3)));
    let mut best: Option<(f64, f64, Option<f64>)> = None;
    let mut i = 0;
    while i < pts.len() {
        if !pts[i].1 {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < pts.len() && pts[j].1 {
            j += 1;
        }
        let after = pts.get(j).map(|p| p.0);
        let dur = after.unwrap_or(pts[pts.len() - 1].0) - pts[i].0;
        if best.is_none_or(|b| dur > b.0) {
            best = Some((dur, pts[i].0, after));
        }
        i = j;
    }
    match best {
        Some((dur, start, after)) => {
            res.set("black_start", V::Float(py::round(start, 3)));
            res.set("black_s", V::Float(py::round(dur, 3)));
            res.set("first_nonblack", V::opt(after.map(|a| py::round(a, 3))));
            if after.is_none() {
                res.set("note", V::str("the series ends black"));
            }
        }
        None => res.set("note", V::str("no black frame")),
    }
    Ok(res)
}

/// gpud's first PRESENT on g and the number of FRAME lines.
pub fn gpud_first_present(path: &str) -> R<(Option<f64>, usize)> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let r = RX.get_or_init(|| rx(r"FRAME ring=\d+ seq=\d+ .*?guest_ns=(\d+)"));
    let (mut min, mut n): (Option<f64>, usize) = (None, 0);
    for line in py::read_lines(path)? {
        if let Some(m) = r.captures(&line) {
            let g = super::console::digits_f64(&m[1]) / 1e9;
            if min.is_none_or(|x| g < x) {
                min = Some(g);
            }
            n += 1;
        }
    }
    Ok((min, n))
}
