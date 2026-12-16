// SPDX-License-Identifier: GPL-2.0-only
//! Framebuffer checks for the end-to-end tests (`beringia check fbcheck CMD ARGS`; was tests/e2e/fbcheck.py, with the
//! same arguments, output and exit status): grab the framebuffer, count the colours in a region, compare two grabs.
//! Regions are fractions of the screen (X Y W H, 0..1), so the checks do not depend on the resolution.
//!
//!   grab OUT              OUT.png, lossless (crates/shots: the framebuffer's X byte kept as alpha, no row padding);
//!                         prints WIDTHxHEIGHT
//!   colours OUT [X Y W H] the number of distinct colours in OUT.png's region (every second pixel of every second row)
//!   changed A B [X Y W H] the fraction of the region's pixels whose colour differs between A.png and B.png
//!
//! Colours are R, G and B; the fourth byte (the framebuffer's unused X) is left out. The framebuffer is instance
//! $BERINGIA_INSTANCE's (/dev/beringia-fbN for N >= 1, /dev/beringia-fb for 0; docs/adr/0009-two-instances.md), its
//! geometry /sys/class/misc/beringia-fb[N]/geometry ("WIDTH HEIGHT STRIDE xrgb8888"), both under
//! $BERINGIA_TEST_SYSROOT when that is set (as for beringia's run, crates/cli/src/run/sys.rs), else under /. Reading
//! the device needs root. An error exits 1: the Python's own words where it said why (`empty region`, `unknown
//! command X`), else `fbcheck: <message>`, where it stopped with a traceback.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::py;

const USAGE: &str = "usage: beringia check fbcheck grab OUT | colours OUT [X Y W H] | changed A B X Y W H";

/// How a command ended without its figure: the Python's SystemExit (its text alone) or its traceback.
enum Fail {
    Exit(String),
    Traceback(String),
}

type R<T> = Result<T, Fail>;

fn tb<T>(msg: impl Into<String>) -> R<T> {
    Err(Fail::Traceback(msg.into()))
}

/// The instance's suffix: "" for instance 0, else its number ($BERINGIA_INSTANCE, empty for 0).
fn instance_suffix() -> R<String> {
    let n = std::env::var("BERINGIA_INSTANCE").unwrap_or_default();
    let n = if n.is_empty() { "0".to_string() } else { n };
    let digits = n
        .chars()
        .all(|c| c.is_ascii_digit() || (!c.is_ascii() && c.is_numeric()));
    if !digits {
        return Err(Fail::Exit(format!("not an instance number: {n}")));
    }
    match py::parse_int(&n, false) {
        py::Int::Ok(0) => Ok(String::new()),
        py::Int::Ok(v) => Ok(v.to_string()),
        py::Int::TooBig => Ok(n.trim_start_matches('0').to_string()),
        py::Int::Invalid => tb(format!("invalid literal for int() with base 10: {}", py::repr_str(&n))),
    }
}

/// The machine's root: $BERINGIA_TEST_SYSROOT (tests), else /.
fn sysroot() -> PathBuf {
    match std::env::var_os("BERINGIA_TEST_SYSROOT").filter(|r| !r.is_empty()) {
        Some(r) => PathBuf::from(r),
        None => PathBuf::from("/"),
    }
}

fn under(root: &Path, p: &str) -> PathBuf {
    root.join(p.trim_start_matches('/'))
}

fn int(s: &str) -> R<i128> {
    match py::parse_int(s, false) {
        py::Int::Ok(v) => Ok(v),
        _ => tb(format!("invalid literal for int() with base 10: {}", py::repr_str(s))),
    }
}

/// The framebuffer now: (width, height, stride, B, G, R, X bytes).
fn framebuffer(sfx: &str) -> R<(usize, usize, usize, Vec<u8>)> {
    let root = sysroot();
    let geometry = format!("/sys/class/misc/beringia-fb{sfx}/geometry");
    let text = py::read_text(&under(&root, &geometry)).or_else(|e| tb(py::os_error(&e, &geometry)))?;
    let f: Vec<&str> = text.split(py::is_space).filter(|s| !s.is_empty()).collect();
    if f.len() < 4 {
        return tb(format!("not enough values to unpack (expected 4, got {})", f.len()));
    }
    if f.len() > 4 {
        return tb("too many values to unpack (expected 4)");
    }
    if f[3] != "xrgb8888" {
        return Err(Fail::Exit(format!("unsupported pixel format {}", f[3])));
    }
    let (w, h, stride) = (int(f[0])?, int(f[1])?, int(f[2])?);
    if w < 1 || h < 1 || stride < 0 {
        return tb(format!("a framebuffer of {w}x{h}, stride {stride}"));
    }
    if stride < w * 4 {
        return tb(format!("row {} is short", h - 1));
    }
    let dev = format!("/dev/beringia-fb{sfx}");
    let want = usize::try_from(stride * h).or_else(|_| tb(format!("a framebuffer of {w}x{h}, stride {stride}")))?;
    let mut file = std::fs::File::open(under(&root, &dev)).or_else(|e| tb(py::os_error(&e, &dev)))?;
    let mut raw = vec![0u8; want];
    let mut got = 0;
    while got < want {
        match file.read(&mut raw[got..]) {
            Ok(0) => return Err(Fail::Exit(format!("short read from {dev}"))),
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return tb(py::os_error(&e, &dev)),
        }
    }
    Ok((w as usize, h as usize, stride as usize, raw))
}

/// The framebuffer as BASE.png; its (width, height).
fn grab(base: &str, sfx: &str) -> R<(usize, usize)> {
    let (w, h, stride, raw) = framebuffer(sfx)?;
    let path = format!("{base}.png");
    beringia_shots::png_write(Path::new(&path), &raw, w as u32, h as u32, stride as u32)
        .or_else(|e| tb(py::os_error(&e, &format!("{path}.tmp"))))?;
    Ok((w, h))
}

fn load(base: &str) -> R<(usize, usize, Vec<u8>)> {
    let path = format!("{base}.png");
    let data = std::fs::read(&path).or_else(|e| tb(py::os_error(&e, &path)))?;
    let (w, h, px) = beringia_shots::png_decode(&data).or_else(|e| tb(e.to_string()))?;
    Ok((w as usize, h as usize, px))
}

/// `int(x)` of a float.
fn trunc(x: f64) -> R<i128> {
    if x.is_nan() {
        tb("cannot convert float NaN to integer")
    } else if x.is_infinite() {
        tb("cannot convert float infinity to integer")
    } else {
        Ok(x as i128)
    }
}

/// The region X Y W H (fractions; none: the whole screen) as pixel bounds (x0, y0, x1, y1).
fn region(w: usize, h: usize, args: &[String]) -> R<(i128, i128, i128, i128)> {
    let (x, y, rw, rh) =
        if args.is_empty() {
            (0.0, 0.0, 1.0, 1.0)
        } else {
            let mut v = Vec::new();
            for a in args {
                v.push(py::parse_float(a).ok_or_else(|| {
                    Fail::Traceback(format!("could not convert string to float: {}", py::repr_str(a)))
                })?);
            }
            if v.len() < 4 {
                return tb(format!("not enough values to unpack (expected 4, got {})", v.len()));
            }
            (v[0], v[1], v[2], v[3])
        };
    let (wf, hf) = (w as f64, h as f64);
    let (x0, y0) = (trunc(x * wf)?, trunc(y * hf)?);
    let x1 = (w as i128).min(trunc((x + rw) * wf)?);
    let y1 = (h as i128).min(trunc((y + rh) * hf)?);
    if x1 <= x0 || y1 <= y0 {
        return Err(Fail::Exit("empty region".into()));
    }
    Ok((x0, y0, x1, y1))
}

/// Python's `seq[a:b]` of a sequence of `len` items, as a range.
fn slice(len: usize, a: i128, b: i128) -> std::ops::Range<usize> {
    let at = |i: i128| -> usize {
        if i < 0 {
            (len as i128 + i).max(0) as usize
        } else {
            i.min(len as i128) as usize
        }
    };
    let (s, e) = (at(a), at(b));
    s..e.max(s)
}

/// R, G, B of the box's pixels, every step-th of every step-th row, as the Python sliced them (a negative bound counts
/// from the end of the picture).
fn pixels(w: usize, rgba: &[u8], b: (i128, i128, i128, i128), step: usize) -> impl Iterator<Item = &[u8]> {
    let (x0, y0, x1, y1) = b;
    let w = w as i128;
    (y0..y1).step_by(step).flat_map(move |y| {
        let row = &rgba[slice(rgba.len(), (y * w + x0) * 4, (y * w + x1) * 4)];
        (0..row.len())
            .step_by(4 * step)
            .map(move |i| &row[i..(i + 3).min(row.len())])
    })
}

fn colours(base: &str, args: &[String]) -> R<usize> {
    let (w, h, rgba) = load(base)?;
    let b = region(w, h, args)?;
    let set: std::collections::HashSet<&[u8]> = pixels(w, &rgba, b, 2).collect();
    Ok(set.len())
}

fn changed(a: &str, b: &str, args: &[String]) -> R<f64> {
    let (wa, ha, pa) = load(a)?;
    let (wb, hb, pb) = load(b)?;
    if (wa, ha) != (wb, hb) {
        return Err(Fail::Exit(format!(
            "the frames differ in size: {wa}x{ha} and {wb}x{hb}"
        )));
    }
    let bx = region(wa, ha, args)?;
    let (mut n, mut diff) = (0u64, 0u64);
    for (ca, cb) in pixels(wa, &pa, bx, 1).zip(pixels(wb, &pb, bx, 1)) {
        n += 1;
        diff += (ca != cb) as u64;
    }
    Ok(if n == 0 { 0.0 } else { diff as f64 / n as f64 })
}

fn run(args: &[String]) -> R<String> {
    // the instance is read first, as fbshot.py read it when fbcheck.py loaded it
    let sfx = instance_suffix()?;
    if args.len() < 2 {
        return Err(Fail::Exit(USAGE.into()));
    }
    let (cmd, args) = (args[0].as_str(), &args[1..]);
    let upto = |a: usize, b: usize| &args[a.min(args.len())..b.min(args.len())];
    match cmd {
        "grab" => grab(&args[0], &sfx).map(|(w, h)| format!("{w}x{h}")),
        "colours" => colours(&args[0], upto(1, 5)).map(|n| n.to_string()),
        "changed" => {
            if args.len() < 2 {
                return tb("list index out of range");
            }
            changed(&args[0], &args[1], upto(2, 6)).map(|f| py::fixed(f, 3))
        }
        _ => Err(Fail::Exit(format!("unknown command {cmd}"))),
    }
}

/// `beringia check fbcheck grab OUT | colours OUT [X Y W H] | changed A B [X Y W H]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match run(args) {
        Ok(line) => {
            let _ = writeln!(out, "{line}");
            0
        }
        Err(Fail::Exit(msg)) => {
            let _ = writeln!(err, "{msg}");
            1
        }
        Err(Fail::Traceback(msg)) => {
            let _ = writeln!(err, "fbcheck: {msg}");
            1
        }
    }
}
