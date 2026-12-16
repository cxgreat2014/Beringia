// SPDX-License-Identifier: GPL-2.0-or-later
//! PNGs of the texture snapshots crate::trace writes (BERINGIA_GPUD_SNAP; was crates/gpud/scripts/snap2png.py):
//! `beringia debug snap2png SNAPDIR [OUTDIR]`.
//!
//! Each cC-tT-WxH-fF-ROLE.raw becomes cC-tT-WxH-fF-ROLE.png (its red, green and blue, alpha left out, so that a
//! premultiplied texel shows what it adds) and, where alpha is not 1 everywhere, ...-alpha.png (alpha as grey).
//! Formats (Metal's numbers): 1 A8Unorm, 10 R8Unorm, 25 R16Float, 30 RG8Unorm, 55 R32Float, 65 RG16Float, 70/71
//! RGBA8Unorm(_sRGB), 80/81 BGRA8Unorm(_sRGB), 90 RGB10A2Unorm, 94 BGR10A2Unorm, 115 RGBA16Float, 125 RGBA32Float,
//! 552 BGRA10_XR, 554 BGR10_XR (extended range shown clamped to [0, 1]). Others are skipped. Values are the stored
//! codes: an sRGB format's bytes are shown as they are, a float format's values clamped. A file shorter than its texels
//! is skipped when a format of whole units holds whole texels, and stops the run otherwise (as the script stopped).
use beringia_shots::pytext::os_error;
use std::io::{self, Write};
use std::path::Path;

/// (width, height, format) from a snapshot's name: the last "c<digits>-t<digits>-<W>x<H>-f<F>-<one word
/// character>.raw" in it (a newline may end the name, as Python's `$` allowed).
pub fn parse_name(name: &str) -> Option<(u64, u64, u64)> {
    let name = name.strip_suffix('\n').unwrap_or(name);
    let stem = name.strip_suffix(".raw")?;
    // ...-<ROLE>: one word character at the end
    let mut it = stem.chars().rev();
    let role = it.next()?;
    if !(role.is_alphanumeric() || role == '_') || it.next()? != '-' {
        return None;
    }
    let rest = &stem[..stem.len() - role.len_utf8() - 1];
    // read backwards: f<digits>, -, <digits>x<digits>, -, t<digits>, -, c<digits>
    let digits_back = |s: &str| -> Option<(String, usize)> {
        let d: String = s.chars().rev().take_while(char::is_ascii_digit).collect();
        (!d.is_empty()).then(|| (d.chars().rev().collect(), d.len()))
    };
    let (f, k) = digits_back(rest)?;
    let rest = rest[..rest.len() - k].strip_suffix("-f")?;
    let (h, k) = digits_back(rest)?;
    let rest = rest[..rest.len() - k].strip_suffix('x')?;
    let (w, k) = digits_back(rest)?;
    let rest = rest[..rest.len() - k].strip_suffix('-')?;
    let (_, k) = digits_back(rest)?;
    let rest = rest[..rest.len() - k].strip_suffix("-t")?;
    let (_, k) = digits_back(rest)?;
    rest[..rest.len() - k].strip_suffix('c')?;
    Some((w.parse().ok()?, h.parse().ok()?, f.parse().ok()?))
}

/// A value in [0, 1] as a byte: NaN and below 0 are 0, 1 and above 255.
pub fn u8_of(x: f64) -> u8 {
    if x.is_nan() || x <= 0.0 {
        0
    } else if x >= 1.0 {
        255
    } else {
        (x * 255.0 + 0.5) as u8
    }
}

/// An IEEE half as a double.
pub fn half(v: u16) -> f64 {
    let sign = if v & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((v >> 10) & 0x1f) as i32;
    let frac = (v & 0x3ff) as f64;
    sign * match exp {
        0 => frac * 2f64.powi(-24),
        31 if frac == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        e => (1.0 + frac / 1024.0) * 2f64.powi(e - 15),
    }
}

/// Why a snapshot was not converted.
#[derive(Debug, PartialEq)]
pub enum Skip {
    /// A format this does not read, or fewer whole texels than the size: no PNG.
    Skipped,
    /// The data ends inside a texel: the run stops (the script's struct.error or IndexError).
    Broken(String),
}

/// (r, g, b, a) in [0, 1] (floats as they are) of the first `n` texels of `data` in format `fmt`.
pub fn texels(fmt: u64, data: &[u8], n: usize) -> Result<Vec<[f64; 4]>, Skip> {
    let unit = match fmt {
        1 | 10 => 1,
        25 | 30 => 2,
        55 | 65 | 70 | 71 | 80 | 81 | 90 | 94 | 554 => 4,
        115 | 552 => 8,
        125 => 16,
        _ => return Err(Skip::Skipped),
    };
    // fewer texels than asked for: the struct formats read what is there in whole units; the byte formats indexed
    // each texel and stopped at the first missing byte
    let take = data.len().min(n.saturating_mul(unit));
    let indexed = matches!(fmt, 1 | 10 | 30 | 70 | 71 | 80 | 81);
    if take % unit != 0 || (indexed && take < n.saturating_mul(unit)) {
        return Err(Skip::Broken(if indexed {
            "index out of range".to_string()
        } else {
            format!("iterative unpacking requires a buffer of a multiple of {unit} bytes")
        }));
    }
    let le16 = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let le32 = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f32_at = |b: &[u8], i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as f64;
    let xr = |c: u16| ((c >> 6) as f64 - 384.0) / 510.0;
    let mut out = Vec::with_capacity(take / unit);
    for p in data[..take].chunks_exact(unit) {
        out.push(match fmt {
            70 | 71 => [
                p[0] as f64 / 255.0,
                p[1] as f64 / 255.0,
                p[2] as f64 / 255.0,
                p[3] as f64 / 255.0,
            ],
            80 | 81 => [
                p[2] as f64 / 255.0,
                p[1] as f64 / 255.0,
                p[0] as f64 / 255.0,
                p[3] as f64 / 255.0,
            ],
            90 | 94 | 554 => {
                let v = le32(p, 0);
                let (lo, mid, hi) = ((v & 1023) as f64, ((v >> 10) & 1023) as f64, ((v >> 20) & 1023) as f64);
                let (r, b) = if fmt == 90 { (lo, hi) } else { (hi, lo) };
                if fmt == 554 {
                    [(r - 384.0) / 510.0, (mid - 384.0) / 510.0, (b - 384.0) / 510.0, 1.0]
                } else {
                    [r / 1023.0, mid / 1023.0, b / 1023.0, (v >> 30) as f64 / 3.0]
                }
            }
            552 => {
                let (b, g, r, a) = (le16(p, 0), le16(p, 2), le16(p, 4), le16(p, 6));
                [xr(r), xr(g), xr(b), xr(a)]
            }
            115 => [half(le16(p, 0)), half(le16(p, 2)), half(le16(p, 4)), half(le16(p, 6))],
            125 => [f32_at(p, 0), f32_at(p, 4), f32_at(p, 8), f32_at(p, 12)],
            25 => [half(le16(p, 0)), 0.0, 0.0, 1.0],
            65 => [half(le16(p, 0)), half(le16(p, 2)), 0.0, 1.0],
            55 => {
                let x = f32_at(p, 0);
                [x, x, x, 1.0]
            }
            1 => [0.0, 0.0, 0.0, p[0] as f64 / 255.0],
            10 => {
                let x = p[0] as f64 / 255.0;
                [x, x, x, 1.0]
            }
            30 => [p[0] as f64 / 255.0, p[1] as f64 / 255.0, 0.0, 1.0],
            _ => unreachable!(),
        });
    }
    Ok(out)
}

/// The PNGs of one snapshot `src` in `dst_dir`: Ok(Some(the colour PNG)) when written, Ok(None) when the name or the
/// format is not one this reads or the file is short; Err for an error that stops the run.
pub fn convert(src: &Path, dst_dir: &Path) -> Result<Option<std::path::PathBuf>, String> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some((w, h, fmt)) = parse_name(&name) else {
        return Ok(None);
    };
    let data = std::fs::read(src).map_err(|e| os_error(&e, &src.to_string_lossy()))?;
    // the texels named, however many: a short file is skipped (or stops the run) before anything is made of them
    let n = usize::try_from(w.saturating_mul(h)).unwrap_or(usize::MAX);
    let px = match texels(fmt, &data, n) {
        Ok(px) => px,
        Err(Skip::Skipped) => return Ok(None),
        Err(Skip::Broken(why)) => return Err(why),
    };
    if px.len() < n {
        return Ok(None);
    }
    let stem = &name[..name.len() - 4];
    let size = |v: u64| u32::try_from(v).map_err(|_| "'I' format requires 0 <= number <= 4294967295".to_string());
    let (w, h) = (size(w)?, size(h)?);
    let rgb: Vec<u8> = px
        .iter()
        .flat_map(|t| [u8_of(t[0]), u8_of(t[1]), u8_of(t[2])])
        .collect();
    let write = |file: String, colour: u8, rows: &[u8]| -> Result<std::path::PathBuf, String> {
        let p = dst_dir.join(file);
        beringia_shots::png_raw(w, h, colour, rows)
            .and_then(|png| std::fs::write(&p, png))
            .map_err(|e| os_error(&e, &p.to_string_lossy()))?;
        Ok(p)
    };
    let colour = write(format!("{stem}.png"), 2, &rgb)?;
    let alphas: Vec<u8> = px.iter().map(|t| u8_of(t[3])).collect();
    if fmt == 1 || alphas.iter().any(|&a| a != 255) {
        write(format!("{stem}-alpha.png"), 0, &alphas)?;
    }
    Ok(Some(colour))
}

/// os.makedirs(dst, exist_ok=True), its error the one of the first directory it could not make: the first one not
/// there, or the last (a file there is "File exists", a file above it "Not a directory").
fn makedirs(dst: &str) -> Result<(), String> {
    if std::fs::create_dir_all(dst).is_ok() {
        return Ok(());
    }
    let parts: Vec<_> = Path::new(dst).components().collect();
    let mut at = std::path::PathBuf::new();
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        if i + 1 == parts.len() || !at.exists() {
            match std::fs::create_dir(&at) {
                Err(e) if !(e.kind() == io::ErrorKind::AlreadyExists && at.is_dir()) => {
                    return Err(os_error(&e, &at.to_string_lossy()));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// `beringia debug snap2png SNAPDIR [OUTDIR]` (OUTDIR defaults to SNAPDIR; arguments after it are not looked at).
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let Some(src) = args.first() else {
        let _ = writeln!(err, "usage: beringia debug snap2png SNAPDIR [OUTDIR]");
        return 1;
    };
    let dst = args.get(1).unwrap_or(src);
    let run = || -> Result<usize, String> {
        makedirs(dst)?;
        let mut names: Vec<String> = std::fs::read_dir(src)
            .map_err(|e| os_error(&e, src))?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()
            .map_err(|e| os_error(&e, src))?;
        names.sort();
        let mut done = 0;
        for n in names.iter().filter(|n| n.ends_with(".raw")) {
            if convert(&Path::new(src).join(n), Path::new(dst))?.is_some() {
                done += 1;
            }
        }
        Ok(done)
    };
    match run() {
        Ok(done) => {
            let _ = writeln!(out, "{done} PNGs in {dst}");
            0
        }
        Err(e) => {
            let _ = writeln!(err, "snap2png: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(parse_name("c1-t2-3x4-f70-c.raw"), Some((3, 4, 70)));
        assert_eq!(parse_name("x-c10-t20-30x40-f115-_.raw"), Some((30, 40, 115)));
        assert_eq!(parse_name("c1-t2-3x4-f70-c.raw\n"), Some((3, 4, 70)));
        for bad in [
            "c1-t2-3x4-f70-cc.raw",
            "c1-t2-3x4-f70-c.raw.bak",
            "c1-t2-3x-f70-c.raw",
            "t2-3x4-f70-c.raw",
        ] {
            assert_eq!(parse_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn values_as_bytes() {
        assert_eq!(
            [
                u8_of(f64::NAN),
                u8_of(-1.0),
                u8_of(0.0),
                u8_of(0.5),
                u8_of(1.0),
                u8_of(2.0)
            ],
            [0, 0, 0, 128, 255, 255]
        );
        assert_eq!(u8_of(0.5 / 255.0), 1);
        assert_eq!(half(0x3c00), 1.0);
        assert_eq!(half(0xc000), -2.0);
        assert_eq!(half(0x0001), 2f64.powi(-24));
        assert_eq!(half(0x7c00), f64::INFINITY);
        assert!(half(0x7e00).is_nan());
    }

    #[test]
    fn every_format_and_the_short_ones() {
        assert_eq!(
            texels(80, &[1, 2, 3, 4], 1).unwrap(),
            [[3.0 / 255.0, 2.0 / 255.0, 1.0 / 255.0, 4.0 / 255.0]]
        );
        assert_eq!(
            texels(70, &[1, 2, 3, 4], 1).unwrap(),
            [[1.0 / 255.0, 2.0 / 255.0, 3.0 / 255.0, 4.0 / 255.0]]
        );
        assert_eq!(
            texels(90, &0xffff_ffffu32.to_le_bytes(), 1).unwrap(),
            [[1.0, 1.0, 1.0, 1.0]]
        );
        assert_eq!(texels(94, &0x3ffu32.to_le_bytes(), 1).unwrap(), [[0.0, 0.0, 1.0, 0.0]]);
        assert_eq!(texels(554, &(894u32 << 20).to_le_bytes(), 1).unwrap()[0][0], 1.0);
        assert_eq!(texels(1, &[255], 1).unwrap(), [[0.0, 0.0, 0.0, 1.0]]);
        assert_eq!(texels(30, &[255, 0], 1).unwrap(), [[1.0, 0.0, 0.0, 1.0]]);
        assert_eq!(texels(42, &[0; 4], 1), Err(Skip::Skipped));
        // a struct format short of texels reads the whole ones; a part of one stops the run
        assert_eq!(texels(90, &[0; 12], 4).unwrap().len(), 3);
        assert_eq!(
            texels(115, &[0; 12], 2),
            Err(Skip::Broken(
                "iterative unpacking requires a buffer of a multiple of 8 bytes".into()
            ))
        );
        // a byte format indexed each texel: short is the script's IndexError
        assert_eq!(texels(70, &[0; 12], 4), Err(Skip::Broken("index out of range".into())));
    }

    #[test]
    fn pngs_of_a_snapshot_directory() {
        let d = std::env::temp_dir().join(format!("beringia-snap2png-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("s")).unwrap();
        std::fs::write(d.join("s/c1-t2-2x1-f80-c.raw"), [0, 0, 255, 255, 255, 0, 0, 128]).unwrap();
        std::fs::write(d.join("s/c1-t3-1x1-f10-c.raw"), [7]).unwrap();
        std::fs::write(d.join("s/c1-t4-2x2-f90-c.raw"), [0; 12]).unwrap(); // short: skipped
        std::fs::write(d.join("s/notes.txt"), "x").unwrap();
        let args = [
            d.join("s").to_string_lossy().into_owned(),
            d.join("o/p").to_string_lossy().into_owned(),
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(main(&args, &mut out, &mut err), 0, "{}", String::from_utf8_lossy(&err));
        assert_eq!(String::from_utf8(out).unwrap(), format!("2 PNGs in {}\n", args[1]));
        let o = d.join("o/p");
        let (w, h, px) = beringia_shots::png_read(&o.join("c1-t2-2x1-f80-c.png")).unwrap();
        assert_eq!((w, h, px), (2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]));
        // the alpha PNG is grey (colour type 0), rows of filter 0
        let png = std::fs::read(o.join("c1-t2-2x1-f80-c-alpha.png")).unwrap();
        assert_eq!(png[25], 0, "colour type");
        let n = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let mut raw = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&png[41..41 + n]), &mut raw).unwrap();
        assert_eq!(raw, [0, 255, 128]);
        assert!(o.join("c1-t3-1x1-f10-c.png").exists());
        assert!(!o.join("c1-t3-1x1-f10-c-alpha.png").exists(), "opaque: no alpha PNG");
        assert!(!o.join("c1-t4-2x2-f90-c.png").exists());
        // an A8 file short of its texels stops the run, in Python's words
        std::fs::write(d.join("s/c1-t5-2x2-f1-c.raw"), [0]).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(main(&args, &mut out, &mut err), 1);
        assert_eq!(String::from_utf8(err).unwrap(), "snap2png: index out of range\n");
        // OUTDIR below a file
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let file = d.join("s/notes.txt/x").to_string_lossy().into_owned();
        assert_eq!(main(&[args[0].clone(), file.clone()], &mut out, &mut err), 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("snap2png: [Errno 20] Not a directory: '{file}'\n")
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
