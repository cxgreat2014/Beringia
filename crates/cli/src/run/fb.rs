// SPDX-License-Identifier: GPL-2.0-only
//! The hosted XNU's framebuffer (/dev/beringia-fb, beringia_xnu.ko fb=WxH; instance N's /dev/beringia-fbN,
//! docs/adr/0009-two-instances.md) as a screenshot (was tools/debug/fbshot.py). The device is root-only (it shows
//! whatever macOS displays); its pixels are XRGB8888 (B, G, R, X bytes), its geometry
//! /sys/class/misc/beringia-fb[N]/geometry ("WIDTH HEIGHT STRIDE xrgb8888"). A screenshot is beringia-shots' lossless
//! PNG (R, G, B and the X byte as alpha, no row padding); a series also keeps DIR/frames.tsv (clock epoch_ms), where a
//! screenshot with the pixels and the size of the series' last line is that line alone, "=prev", and no file, also when
//! each screenshot is its own process.
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use beringia_shots::{Recorded, Shots, PREV};

use crate::run::sys::Sys;

/// The framebuffer's pixels now: B, G, R, X rows `stride` bytes apart.
pub struct Grab {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub bgra: Vec<u8>,
}

fn suffix(instance: u32) -> String {
    if instance == 0 {
        String::new()
    } else {
        instance.to_string()
    }
}

/// Instance `instance`'s framebuffer now.
pub fn grab(sys: &Sys, instance: u32) -> Result<Grab, String> {
    let sfx = suffix(instance);
    let geometry = format!("/sys/class/misc/beringia-fb{sfx}/geometry");
    let text = sys.read(&geometry).map_err(|e| format!("{geometry}: {e}"))?;
    let f: Vec<&str> = text.split_whitespace().collect();
    let [w, h, stride, format] = f[..] else {
        return Err(format!("{geometry}: {text:?}"));
    };
    if format != "xrgb8888" {
        return Err(format!("unsupported pixel format {format}"));
    }
    let num = |s: &str| s.parse::<u32>().map_err(|_| format!("{geometry}: {text:?}"));
    let (width, height, stride) = (num(w)?, num(h)?, num(stride)?);
    if width == 0 || height == 0 || (stride as u64) < width as u64 * 4 {
        return Err(format!("{geometry}: {text:?}"));
    }
    let dev = format!("/dev/beringia-fb{sfx}");
    let mut bgra = vec![0u8; stride as usize * height as usize];
    File::open(sys.path(&dev))
        .and_then(|mut f| f.read_exact(&mut bgra))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => format!("short read from {dev}"),
            _ => format!("{dev}: {e}"),
        })?;
    Ok(Grab {
        width,
        height,
        stride,
        bgra,
    })
}

/// One PNG of the framebuffer at `path`.
pub fn png_shot(sys: &Sys, instance: u32, path: &Path) -> Result<(u32, u32), String> {
    let g = grab(sys, instance)?;
    beringia_shots::png_write(path, &g.bgra, g.width, g.height, g.stride)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((g.width, g.height))
}

/// One screenshot into DIR's series as NAME; the file column written (NAME or "=prev"), the width and the height. A
/// NAME that exists is not written over (an earlier line may name it): that screenshot is not recorded, an error.
pub fn series_shot(sys: &Sys, instance: u32, dir: &Path, name: &str) -> Result<(String, u32, u32), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let g = grab(sys, instance)?;
    let mut series = Shots::resume(dir, "epoch_ms").map_err(|e| e.to_string())?;
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    match series.frame(ms, name, &g.bgra, g.width, g.height, g.stride) {
        Ok(Recorded::File) => Ok((name.to_string(), g.width, g.height)),
        Ok(Recorded::Repeat) => Ok((PREV.to_string(), g.width, g.height)),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "{} exists: not written over (an earlier screenshot's file)",
            dir.join(name).display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
            Err(format!("bad file name {}", beringia_shots::pytext::repr(name)))
        }
        Err(e) => Err(format!("{}: {e}", dir.join(name).display())),
    }
}

/// A series' file name for Unix time `secs`: fb-YYYYmmdd-HHMMSS.png, local time.
pub fn stamp(secs: i64) -> String {
    let t = secs as libc::time_t;
    // SAFETY: localtime_r writes the tm it is given; a zeroed tm is a valid one.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!(
        "fb-{:04}{:02}{:02}-{:02}{:02}{:02}.png",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// What a series prints of a screenshot recorded: "DIR/NAME WxH", or "NAME =prev WxH" for a repeat.
pub fn said(dir: &Path, name: &str, (column, w, h): &(String, u32, u32)) -> String {
    if column == name {
        format!("{} {w}x{h}", dir.join(name).display())
    } else {
        format!("{name} {column} {w}x{h}")
    }
}

/// Screenshots into DIR's series every `every` until `stop` says so, each named by its time (a name taken in the same
/// second is skipped, and so is a screenshot that fails); a line per screenshot to `say`, Err for one not recorded.
pub fn every(
    sys: &Sys,
    instance: u32,
    dir: &Path,
    every: std::time::Duration,
    stop: &dyn Fn() -> bool,
    say: &mut dyn FnMut(Result<String, String>),
) {
    while !stop() {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let name = stamp(secs);
        match series_shot(sys, instance, dir, &name) {
            Ok(shot) => say(Ok(said(dir, &name, &shot))),
            Err(e) => say(Err(format!("{e}; skipped"))),
        }
        // the wait, a little at a time so that an end asked for is not kept waiting
        let until = std::time::Instant::now() + every;
        while !stop() {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(std::time::Duration::from_millis(50)));
        }
    }
}
