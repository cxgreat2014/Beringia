// SPDX-License-Identifier: GPL-2.0-only
//! The framebuffer's frames: /sys/class/misc/beringia-fb[N]/geometry ("WIDTH HEIGHT STRIDE xrgb8888",
//! native/linux/host/fb.c) and the device's pixels, B, G, R, X bytes in rows `stride` apart, as R, G, B bytes for the
//! window (the script's PPM body). `--bench` times them without a window.
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::time::Instant;

use beringia_perf::py;

use crate::{errno, machine, Devices, Stop};

/// The framebuffer's size: pixels, and bytes from one row to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

/// The geometry file's text read as the script read it.
pub fn parse_geometry(text: &str) -> Result<Geometry, Stop> {
    let f = py::split_ws(text);
    if f.len() < 4 {
        return Err(Stop::Named(format!(
            "not enough values to unpack (expected 4, got {})",
            f.len()
        )));
    }
    if f.len() > 4 {
        return Err(Stop::Named("too many values to unpack (expected 4)".into()));
    }
    if f[3] != "xrgb8888" {
        return Err(Stop::Bare(format!("unsupported pixel format {}", f[3])));
    }
    let mut v = [0i128; 3];
    for (slot, s) in v.iter_mut().zip(&f) {
        *slot = match py::parse_int(s, false) {
            py::Int::Ok(n) => n,
            py::Int::TooBig => return Err(Stop::Named("cannot fit 'int' into an index-sized integer".into())),
            py::Int::Invalid => {
                return Err(Stop::Named(format!(
                    "invalid literal for int() with base 10: {}",
                    py::repr_str(s)
                )))
            }
        };
    }
    let [w, h, stride] = v;
    // the buffers the script made: stride * height bytes, then width * height * 3
    for n in [stride * h, w * h * 3] {
        if n < 0 || w < 0 || h < 0 || stride < 0 {
            return Err(Stop::Named("negative count".into()));
        }
        if n > isize::MAX as i128 {
            return Err(Stop::Named("cannot fit 'int' into an index-sized integer".into()));
        }
    }
    Ok(Geometry {
        width: w as usize,
        height: h as usize,
        stride: stride as usize,
    })
}

/// Why a grab failed.
#[derive(Debug, Clone, PartialEq)]
pub enum GrabError {
    /// The device gave fewer bytes than a frame: the script's own message, "short read from DEV".
    Short(String),
    /// A read failed (`[Errno 5] Input/output error`).
    Os(String),
    /// The pixels do not fill the image (a stride shorter than a row): Python's ValueError.
    Size(String),
}

impl GrabError {
    /// The message, as the window's closing line gives it.
    pub fn text(&self) -> &str {
        match self {
            GrabError::Short(m) | GrabError::Os(m) | GrabError::Size(m) => m,
        }
    }

    pub fn stop(self) -> Stop {
        match self {
            GrabError::Short(m) => Stop::Bare(m),
            GrabError::Os(m) | GrabError::Size(m) => Stop::Named(m),
        }
    }
}

/// `bgrx`'s pixels (rows `stride` apart) into `rgb` (`width * height * 3` bytes, no padding).
pub fn decode(bgrx: &[u8], g: Geometry, rgb: &mut [u8]) -> Result<(), GrabError> {
    let (w, h, stride) = (g.width, g.height, g.stride);
    let row = w * 4;
    if stride >= row {
        for y in 0..h {
            let src = &bgrx[y * stride..y * stride + row];
            let dst = &mut rgb[y * w * 3..(y + 1) * w * 3];
            for (d, s) in dst.as_chunks_mut::<3>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
            }
        }
        return Ok(());
    }
    // A stride shorter than a row: the script's rows overlapped and the last ones ran past the end; its slices of
    // every 4th byte then did not match the image's, unless the bytes happened to line up.
    let mut src = Vec::new();
    for y in 0..h {
        let a = (y * stride).min(bgrx.len());
        let b = (y * stride + row).min(bgrx.len());
        src.extend_from_slice(&bgrx[a..b]);
    }
    let every4 = |k: usize| src.len().saturating_sub(k).div_ceil(4);
    for k in [2, 1, 0] {
        if every4(k) != w * h {
            return Err(GrabError::Size(format!(
                "attempt to assign bytes of size {} to extended slice of size {}",
                every4(k),
                w * h
            )));
        }
    }
    for (d, s) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(src.chunks(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
    }
    Ok(())
}

/// The framebuffer, open, and the buffers a frame goes through.
pub struct Frames {
    pub geometry: Geometry,
    name: String,
    file: File,
    raw: Vec<u8>,
    pub rgb: Vec<u8>,
}

impl Frames {
    pub fn open(dev: &Devices) -> Result<Frames, Stop> {
        let text = std::fs::read(machine(&dev.geometry)).map_err(|e| Stop::Named(py::os_error(&e, &dev.geometry)))?;
        let geometry = parse_geometry(py::utf8(&text).map_err(Stop::Named)?)?;
        let file = File::open(machine(&dev.fb)).map_err(|e| Stop::Named(py::os_error(&e, &dev.fb)))?;
        let alloc = |n: usize| {
            let mut v = Vec::new();
            v.try_reserve_exact(n).map_err(|_| Stop::Named("MemoryError".into()))?;
            v.resize(n, 0u8);
            Ok::<_, Stop>(v)
        };
        let raw = alloc(geometry.stride * geometry.height)?;
        let rgb = alloc(geometry.width * geometry.height * 3)?;
        Ok(Frames {
            geometry,
            name: dev.fb.clone(),
            file,
            raw,
            rgb,
        })
    }

    /// The pixels now, into `rgb`.
    pub fn grab(&mut self) -> Result<&[u8], GrabError> {
        let mut done = 0;
        while done < self.raw.len() {
            match self.file.read_at(&mut self.raw[done..], done as u64) {
                Ok(0) => return Err(GrabError::Short(format!("short read from {}", self.name))),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(GrabError::Os(errno(&e))),
            }
        }
        decode(&self.raw, self.geometry, &mut self.rgb)?;
        Ok(&self.rgb)
    }
}

/// `--bench N`: N grabs timed; "WxH: X ms per frame (Y fps possible)".
pub fn bench(dev: &Devices, n: i128, out: &mut dyn Write) -> Result<(), Stop> {
    let mut frames = Frames::open(dev)?;
    let t = Instant::now();
    for _ in 0..n.max(0) {
        frames.grab().map_err(GrabError::stop)?;
    }
    let dt = t.elapsed().as_secs_f64() / n as f64;
    if dt == 0.0 {
        return Err(Stop::Named("float division by zero".into()));
    }
    let g = frames.geometry;
    let _ = writeln!(
        out,
        "{}x{}: {} ms per frame ({} fps possible)",
        g.width,
        g.height,
        py::fixed(dt * 1000.0, 1),
        py::fixed(1.0 / dt, 1)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(w: usize, h: usize, stride: usize) -> Geometry {
        Geometry {
            width: w,
            height: h,
            stride,
        }
    }

    #[test]
    fn geometry_as_the_script_read_it() {
        assert_eq!(parse_geometry("1024 768 4096 xrgb8888\n"), Ok(geo(1024, 768, 4096)));
        assert_eq!(parse_geometry(" +2\t3 0_8 xrgb8888"), Ok(geo(2, 3, 8)), "int() of each");
        assert_eq!(
            parse_geometry("1 2 3"),
            Err(Stop::Named("not enough values to unpack (expected 4, got 3)".into()))
        );
        assert_eq!(
            parse_geometry(""),
            Err(Stop::Named("not enough values to unpack (expected 4, got 0)".into()))
        );
        assert_eq!(
            parse_geometry("1 2 3 xrgb8888 x"),
            Err(Stop::Named("too many values to unpack (expected 4)".into()))
        );
        assert_eq!(
            parse_geometry("x 2 3 rgb565"),
            Err(Stop::Bare("unsupported pixel format rgb565".into())),
            "the format first"
        );
        assert_eq!(
            parse_geometry("1 x 3 xrgb8888"),
            Err(Stop::Named("invalid literal for int() with base 10: 'x'".into()))
        );
        assert_eq!(
            parse_geometry("-1 2 8 xrgb8888"),
            Err(Stop::Named("negative count".into()))
        );
        assert_eq!(parse_geometry("0 0 0 xrgb8888"), Ok(geo(0, 0, 0)));
    }

    #[test]
    fn pixels_are_bgrx_rows_stride_apart() {
        // 2x2, stride 12: a padding word after each row
        let raw = [
            1, 2, 3, 0, 4, 5, 6, 0, 0xee, 0xee, 0xee, 0xee, //
            7, 8, 9, 0, 10, 11, 12, 0, 0xee, 0xee, 0xee, 0xee,
        ];
        let mut rgb = [0u8; 12];
        decode(&raw, geo(2, 2, 12), &mut rgb).unwrap();
        assert_eq!(rgb, [3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]);
        let mut rgb = [0u8; 12];
        decode(&raw[..16], geo(2, 2, 8), &mut rgb).unwrap();
        assert_eq!(rgb, [3, 2, 1, 6, 5, 4, 0xee, 0xee, 0xee, 9, 8, 7]);
    }

    #[test]
    fn a_short_stride_fails_as_the_scripts_slices_did() {
        // one row of 2 pixels in a 4-byte frame: 4 bytes, 1 of every 4th from byte 2 for 2 pixels
        let mut rgb = [0u8; 6];
        assert_eq!(
            decode(&[0u8; 4], geo(2, 1, 4), &mut rgb),
            Err(GrabError::Size(
                "attempt to assign bytes of size 1 to extended slice of size 2".into()
            ))
        );
        // rows of 8 bytes, 4 apart, in 8: 8 + 4 bytes, 3 of every 4th from byte 2 for 4 pixels
        let raw = [0u8; 8];
        let mut rgb = [0u8; 12];
        assert_eq!(
            decode(&raw, geo(2, 2, 4), &mut rgb),
            Err(GrabError::Size(
                "attempt to assign bytes of size 3 to extended slice of size 4".into()
            ))
        );
    }
}
