// SPDX-License-Identifier: GPL-2.0-or-later
//! Screenshots as lossless PNGs, and a directory's frames.tsv, in which a frame with the pixels and the size of one
//! before it is a line and not a file: the format every screenshot series of Beringia's is written in (this crate's
//! writers: gpud's present dump BERINGIA_GPUD_PRESENT_DUMP, the desktop window's frame dump BERINGIA_WINDOWS_DUMP and
//! `beringia debug fbshot`; tools/debug/shots.cs for the Windows capture, boot-visual.ps1), and read back here by the
//! same rules (png_decode, read_frames, series: beringia's run summary, its boot timeline and the frame checks).
//! Directories from before the PNGs hold BMPs (cap-<epoch_ms>.bmp, present-g<guest_ms>-....bmp, [`legacy`]);
//! [`series`] and [`image_read`] read those as well, and [`migrate`] (`beringia debug shots-to-png`) turns them into
//! this format.
//!
//! The PNG: 8-bit RGBA (colour type 6), not interlaced, one zlib stream in IDAT. A pixel's four bytes are the source's
//! B, G, R and A (or X) bytes reordered to R, G, B, A and otherwise unchanged: the fourth byte is kept as it was, also
//! where the source calls it X and it is 0 (an image viewer then shows the pixel transparent; the bytes are what was
//! captured). No row padding. Writers may use any PNG row filter; readers undo all five. This crate writes filter 0 on
//! every row (on boot and desktop frames it came out smallest of None, Sub and Up), zlib level 6, IDAT chunks of at
//! most 64 KiB, to NAME.tmp and then renamed, so that a file under its real name is always whole.
//!
//! frames.tsv, next to the PNGs: a header line, then a line per frame, fields separated by a tab, lines by LF:
//!
//! ```text
//! CLOCK   file    sha256  width   height
//! ```
//!
//! - CLOCK names the first column's clock, whole milliseconds: guest_ms (beringia-gpud: the PRESENT's guest_ns // 10^6,
//!   the guest's mach_absolute_time since early boot) or epoch_ms (the window, fbshot and the Windows capture: Unix
//!   time).
//! - file: the PNG's name in the directory, or =prev when the frame's pixels and size are those of the line before.
//!   Such a frame has no file: its picture is the nearest earlier line's file. A writer's first line is always a
//!   file. A line may also name a PNG an earlier line names, with that line's pixels and size (a migration keeps each
//!   distinct picture once): readers take the picture from the file a line names, never from the line before. A file
//!   is never written over: a writer refuses a frame whose name exists.
//! - sha256: lower-case hex SHA-256 of the pixels as the PNG decodes: R, G, B, A of each pixel, left to right, rows top
//!   to bottom, nothing between rows (what png_decode returns).
//! - width, height: the frame's, in pixels.
//!
//! A line is written with one write() to a file opened O_APPEND, after its file is whole; a torn line is cut back off.
use flate2::write::ZlibEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub mod legacy;
pub mod migrate;
/// Python's words for errors, kept by the tools ported from Python scripts.
#[doc(hidden)]
pub mod pytext;

pub use legacy::{bmp_decode, image_read, rgba_sha256, series};

pub const TSV: &str = "frames.tsv";
pub const PREV: &str = "=prev";
pub const NAME_MAX: usize = 255;
const IDAT_MAX: usize = 65536;

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidInput)
}

/// What [`Shots::frame`] recorded.
#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    File,
    Repeat,
}

/// A directory's frames.tsv and the last frame recorded in it. One writer per directory.
pub struct Shots {
    dir: PathBuf,
    tsv: File,
    last: Option<([u8; 32], u32, u32)>,
}

fn rgba_rows(bgra: &[u8], width: u32, height: u32, bpr: u32) -> impl Iterator<Item = Vec<u8>> + '_ {
    (0..height as usize).map(move |y| {
        let row = &bgra[y * bpr as usize..][..width as usize * 4];
        let mut out = Vec::with_capacity(row.len());
        for p in row.as_chunks::<4>().0 {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        out
    })
}

fn valid(bgra: &[u8], width: u32, height: u32, bpr: u32) -> bool {
    width != 0
        && height != 0
        && width <= 0x7fff_ffff
        && height <= 0x7fff_ffff
        && bpr as u64 >= width as u64 * 4
        && bgra.len() as u64 >= (height as u64 - 1) * bpr as u64 + width as u64 * 4
}

/// SHA-256 of the frame's pixels in frames.tsv's order (R, G, B, A, rows top-down).
pub fn pixel_sha256(bgra: &[u8], width: u32, height: u32, bpr: u32) -> [u8; 32] {
    let mut h = Sha256::new();
    for row in rgba_rows(bgra, width, height, bpr) {
        h.update(&row);
    }
    h.finalize().into()
}

fn chunk(out: &mut impl Write, ty: &[u8; 4], data: &[u8]) -> io::Result<()> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(ty);
    crc.update(data);
    out.write_all(&(data.len() as u32).to_be_bytes())?;
    out.write_all(ty)?;
    out.write_all(data)?;
    out.write_all(&crc.finalize().to_be_bytes())
}

/// The frame as a PNG's bytes.
pub fn png(bgra: &[u8], width: u32, height: u32, bpr: u32) -> io::Result<Vec<u8>> {
    if !valid(bgra, width, height, bpr) {
        return Err(invalid());
    }
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    for row in rgba_rows(bgra, width, height, bpr) {
        z.write_all(&[0])?; // filter: None
        z.write_all(&row)?;
    }
    let idat = z.finish()?;
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // colour type: RGBA; compression, filter, interlace: 0
    chunk(&mut out, b"IHDR", &ihdr)?;
    for part in idat.chunks(IDAT_MAX) {
        chunk(&mut out, b"IDAT", part)?;
    }
    chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

/// A PNG of 8-bit rows as they are: `colour` is the PNG colour type (0 grey, 2 RGB, 6 RGBA), `rows` the rows one after
/// another, each width times the colour's channels bytes, filter 0 on every row. Nothing is checked: a width or a
/// height of 0 makes the (empty) PNG it says.
pub fn png_raw(width: u32, height: u32, colour: u8, rows: &[u8]) -> io::Result<Vec<u8>> {
    let channels = match colour {
        0 => 1,
        2 => 3,
        6 => 4,
        _ => return Err(invalid()),
    };
    let n = width as usize * channels;
    if rows.len() != n * height as usize {
        return Err(invalid());
    }
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    for y in 0..height as usize {
        z.write_all(&[0])?;
        z.write_all(&rows[y * n..(y + 1) * n])?;
    }
    let idat = z.finish()?;
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = colour;
    chunk(&mut out, b"IHDR", &ihdr)?;
    for part in idat.chunks(IDAT_MAX) {
        chunk(&mut out, b"IDAT", part)?;
    }
    chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

/// `path` as a PNG (path.tmp, then renamed), and nothing else.
pub fn png_write(path: &Path, bgra: &[u8], width: u32, height: u32, bpr: u32) -> io::Result<()> {
    let bytes = png(bgra, width, height, bpr)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let r = File::create(&tmp)
        .and_then(|mut f| f.write_all(&bytes))
        .and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

impl Shots {
    /// DIR/frames.tsv opened for appending, made with the header when it is missing or empty (`dir` must exist);
    /// `clock` is "guest_ms" or "epoch_ms". The first frame after an open is always a file.
    pub fn open(dir: &Path, clock: &str) -> io::Result<Shots> {
        if clock != "guest_ms" && clock != "epoch_ms" {
            return Err(invalid());
        }
        let mut tsv = OpenOptions::new().append(true).create(true).open(dir.join(TSV))?;
        if tsv.metadata()?.len() == 0 {
            tsv.write_all(format!("{clock}\tfile\tsha256\twidth\theight\n").as_bytes())?;
        }
        Ok(Shots {
            dir: dir.to_path_buf(),
            tsv,
            last: None,
        })
    }

    /// The frame at `time` (the clock's ms): when its size and pixels are the last recorded frame's, a "=prev" line
    /// alone; otherwise DIR/name written as a PNG, then its line. `name` is a bare file name. Err(AlreadyExists) when
    /// DIR/name exists, which is never written over (an earlier line may name it); on any error, no line and no file.
    pub fn frame(
        &mut self,
        time: u64,
        name: &str,
        bgra: &[u8],
        width: u32,
        height: u32,
        bpr: u32,
    ) -> io::Result<Recorded> {
        if name.is_empty()
            || name.len() > NAME_MAX
            // what read_frames takes as a name in the directory: no '\\' or '\r' either
            || name.contains(['/', '\\', '\t', '\n', '\r'])
            || name == PREV
            || !valid(bgra, width, height, bpr)
        {
            return Err(invalid());
        }
        let sha = pixel_sha256(bgra, width, height, bpr);
        let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
        let repeat = self.last == Some((sha, width, height));
        let line = format!(
            "{time}\t{}\t{hex}\t{width}\t{height}\n",
            if repeat { PREV } else { name }
        );
        let path = self.dir.join(name);
        if !repeat {
            // never over a file an earlier line may name (a directory reused: the guest's clock starts again)
            match std::fs::symlink_metadata(&path) {
                Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                Err(_) => png_write(&path, bgra, width, height, bpr)?,
            }
        }
        let end = self.tsv.seek(SeekFrom::End(0));
        // one write of the whole line to the append-only file
        let failed = match self.tsv.write(line.as_bytes()) {
            Ok(n) if n == line.len() => None,
            Ok(n) => {
                if let (true, Ok(end)) = (n > 0, end) {
                    let _ = self.tsv.set_len(end); // a torn line is cut back off
                }
                Some(io::Error::from(io::ErrorKind::WriteZero))
            }
            Err(e) => Some(e),
        };
        if let Some(e) = failed {
            if !repeat {
                let _ = std::fs::remove_file(&path);
            }
            return Err(e);
        }
        self.last = Some((sha, width, height));
        Ok(if repeat { Recorded::Repeat } else { Recorded::File })
    }
}

// ---- reading: png_decode and read_frames (were tools/debug/shots.py's) -------------------------------------------

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// The largest picture read: 16384 x 8192 RGBA.
const PIXELS_MAX: usize = 1 << 29;

fn corrupt(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

/// One row of a PNG undone in place: its filter `kind` against the row above (`prev`, zeros for the first).
fn unfilter(kind: u8, line: &mut [u8], prev: &[u8], bpp: usize) -> io::Result<()> {
    let left = |line: &[u8], i: usize| if i >= bpp { line[i - bpp] } else { 0 };
    match kind {
        0 => {}
        1 => {
            for i in bpp..line.len() {
                line[i] = line[i].wrapping_add(line[i - bpp]);
            }
        }
        2 => {
            for (x, p) in line.iter_mut().zip(prev) {
                *x = x.wrapping_add(*p);
            }
        }
        3 => {
            for i in 0..line.len() {
                let avg = ((left(line, i) as u16 + prev[i] as u16) >> 1) as u8;
                line[i] = line[i].wrapping_add(avg);
            }
        }
        4 => {
            for i in 0..line.len() {
                let (a, b) = (left(line, i) as i16, prev[i] as i16);
                let c = if i >= bpp { prev[i - bpp] as i16 } else { 0 };
                let p = a + b - c;
                let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                let pred = if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                };
                line[i] = line[i].wrapping_add(pred as u8);
            }
        }
        k => return Err(corrupt(format!("unknown PNG filter type {k}"))),
    }
    Ok(())
}

/// (width, height, rgba) of a PNG: 8-bit RGBA (this crate's), or 8-bit RGB (the framebuffer screenshots' before the
/// series, given alpha 255), not interlaced. InvalidData for anything else, a bad CRC, a short or corrupt image.
pub fn png_decode(data: &[u8]) -> io::Result<(u32, u32, Vec<u8>)> {
    if data.len() < 8 || &data[..8] != SIGNATURE {
        return Err(corrupt("not a PNG"));
    }
    let (mut i, mut ihdr, mut idat) = (8usize, None::<&[u8]>, Vec::new());
    loop {
        if i + 12 > data.len() {
            return Err(corrupt("truncated PNG"));
        }
        let n = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        let kind = &data[i + 4..i + 8];
        // the chunk's type as the Python reader named it, repr(bytes): b'IDAT'
        let name = bytes_repr(kind);
        let end = (i + 12)
            .checked_add(n)
            .filter(|&e| e <= data.len())
            .ok_or_else(|| corrupt(format!("truncated {name} chunk")))?;
        let body = &data[i + 8..i + 8 + n];
        let mut crc = crc32fast::Hasher::new();
        crc.update(kind);
        crc.update(body);
        if crc.finalize() != u32::from_be_bytes(data[i + 8 + n..end].try_into().unwrap()) {
            return Err(corrupt(format!("bad CRC in {name}")));
        }
        i = end;
        match kind {
            b"IHDR" if body.len() != 13 => return Err(corrupt("corrupt PNG: unpack requires a buffer of 13 bytes")),
            b"IHDR" => ihdr = Some(body),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
    }
    let h = ihdr.ok_or_else(|| corrupt("no IHDR"))?;
    let width = u32::from_be_bytes(h[0..4].try_into().unwrap());
    let height = u32::from_be_bytes(h[4..8].try_into().unwrap());
    let (depth, colour, interlace) = (h[8], h[9], h[12]);
    if depth != 8 || !(colour == 2 || colour == 6) || h[10] != 0 || h[11] != 0 || interlace != 0 {
        return Err(corrupt(format!(
            "PNG of depth {depth}, colour type {colour}, interlace {interlace}: only 8-bit RGB or RGBA, not interlaced"
        )));
    }
    if width == 0 || height == 0 || width as usize * height as usize > PIXELS_MAX {
        return Err(corrupt(format!("PNG of {width}x{height}")));
    }
    if idat.is_empty() {
        return Err(corrupt("no IDAT"));
    }
    let bpp = if colour == 6 { 4 } else { 3 };
    let (n, h) = (width as usize * bpp, height as usize);
    let want = (n + 1) * h;
    let (raw, total) = inflate(&idat, want)?;
    if total != want {
        return Err(corrupt(format!("image data of {total} bytes, want {want}")));
    }
    let mut pixels = vec![0u8; n * h];
    for y in 0..h {
        let row = &raw[y * (n + 1)..(y + 1) * (n + 1)];
        let (done, rest) = pixels.split_at_mut(y * n);
        let line = &mut rest[..n];
        line.copy_from_slice(&row[1..]);
        let zeros;
        let prev = if y == 0 {
            zeros = vec![0u8; n];
            &zeros[..]
        } else {
            &done[(y - 1) * n..]
        };
        unfilter(row[0], line, prev, bpp)?;
    }
    if colour == 2 {
        let mut rgba = vec![255u8; width as usize * h * 4];
        for (o, p) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(pixels.as_chunks::<3>().0) {
            o[..3].copy_from_slice(p);
        }
        pixels = rgba;
    }
    Ok((width, height, pixels))
}

/// `repr()` of a bytes object, as Python's reader named a chunk in its errors: `b'IDAT'`, `b'\x00ab'`.
pub fn bytes_repr(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut s = format!("b{quote}");
    for &c in b {
        match c {
            b'\\' => s.push_str("\\\\"),
            b'\t' => s.push_str("\\t"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            c if c as char == quote => {
                s.push('\\');
                s.push(quote);
            }
            0x20..0x7f => s.push(c as char),
            c => s.push_str(&format!("\\x{c:02x}")),
        }
    }
    s.push(quote);
    s
}

/// The zlib stream of a PNG's IDAT chunks inflated: the first `want` + 1 bytes of it and its whole length (the rest
/// is counted, not kept). Its errors are worded as Python's zlib.decompress words them, where the reason can be told:
/// a bad header, a stream cut short; any other damage is "invalid data".
fn inflate(z: &[u8], want: usize) -> io::Result<(Vec<u8>, usize)> {
    let error = |what: &str| corrupt(format!("corrupt PNG: Error {what}"));
    let truncated = || error("-5 while decompressing data: incomplete or truncated stream");
    if z.len() >= 2 {
        let (cmf, flg) = (z[0] as u32, z[1] as u32);
        if (cmf << 8 | flg) % 31 != 0 {
            return Err(error("-3 while decompressing data: incorrect header check"));
        }
        if cmf & 15 != 8 {
            return Err(error("-3 while decompressing data: unknown compression method"));
        }
        if (cmf >> 4) + 8 > 15 {
            return Err(error("-3 while decompressing data: invalid window size"));
        }
        if flg & 0x20 != 0 {
            return Err(error("2 while decompressing data"));
        }
    }
    let mut d = flate2::Decompress::new(true);
    let mut out = Vec::with_capacity(want + 1);
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0usize;
    loop {
        let (inp, outp) = (d.total_in(), d.total_out());
        let status = d
            .decompress(&z[inp as usize..], &mut buf, flate2::FlushDecompress::None)
            .map_err(|_| error("-3 while decompressing data: invalid data"))?;
        let made = (d.total_out() - outp) as usize;
        let keep = made.min((want + 1).saturating_sub(out.len()));
        out.extend_from_slice(&buf[..keep]);
        total += made;
        match status {
            flate2::Status::StreamEnd => return Ok((out, total)),
            _ if made == 0 && d.total_in() == inp => return Err(truncated()),
            _ => {}
        }
    }
}

/// [`png_decode`] of a file.
pub fn png_read(path: &Path) -> io::Result<(u32, u32, Vec<u8>)> {
    png_decode(&std::fs::read(path)?)
}

/// One line of frames.tsv: `file` is the PNG that holds its picture (the line's own, or for a =prev line the nearest
/// earlier line's), `repeat` whether the line was =prev.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub time: u64,
    pub file: String,
    pub repeat: bool,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

/// (clock, frames) of DIR/frames.tsv. Err for a broken list: a bad header or field, a file name that is not a bare
/// name, a leading =prev, a =prev that is not the line before's pixels and size, or one file named with two pictures.
pub fn read_frames(dir: &Path) -> Result<(String, Vec<Frame>), String> {
    let text = std::fs::read(dir.join(TSV)).map_err(|e| format!("{TSV}: {e}"))?;
    let text = pytext::utf8(&text)?.to_string();
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let Some(head) = lines.first() else {
        return Err(format!("{TSV}: empty"));
    };
    let cols: Vec<&str> = head.split('\t').collect();
    if cols.len() != 5
        || !["guest_ms", "epoch_ms"].contains(&cols[0])
        || cols[1..] != ["file", "sha256", "width", "height"]
    {
        return Err(format!("{TSV}: header {}", pytext::repr(head)));
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut frames: Vec<Frame> = Vec::new();
    let mut named: std::collections::HashMap<String, (String, u32, u32)> = Default::default();
    let mut last: Option<String> = None;
    for (i, line) in lines[1..].iter().enumerate() {
        let n = i + 2;
        let f: Vec<&str> = line.split('\t').collect();
        let ok = f.len() == 5
            && digits(f[0])
            && digits(f[3])
            && digits(f[4])
            && f[2].len() == 64
            && f[2].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let parsed = ok.then(|| (f[0].parse::<u64>(), f[3].parse::<u32>(), f[4].parse::<u32>()));
        let Some((Ok(time), Ok(width), Ok(height))) = parsed else {
            return Err(format!("{TSV}:{n}: {}", pytext::repr(line)));
        };
        let picture = (f[2].to_string(), width, height);
        let repeat = f[1] == PREV;
        if repeat {
            let Some(before) = frames.last() else {
                return Err(format!("{TSV}:{n}: =prev with no file before it"));
            };
            if (before.sha256.clone(), before.width, before.height) != picture {
                return Err(format!("{TSV}:{n}: =prev, but not the line before's pixels or size"));
            }
        } else {
            if f[1].is_empty() || f[1] == "." || f[1] == ".." || f[1].contains(['/', '\\', '\r']) {
                return Err(format!(
                    "{TSV}:{n}: file {} is not a name in the directory",
                    pytext::repr(f[1])
                ));
            }
            if named.entry(f[1].to_string()).or_insert_with(|| picture.clone()) != &picture {
                return Err(format!("{TSV}:{n}: {}, named before with other pixels or size", f[1]));
            }
            last = Some(f[1].to_string());
        }
        frames.push(Frame {
            time,
            file: last.clone().unwrap_or_default(),
            repeat,
            sha256: picture.0,
            width,
            height,
        });
    }
    Ok((cols[0].to_string(), frames))
}

impl Shots {
    /// DIR/frames.tsv as [`Shots::open`] makes it, resumed: one that exists must be a series on `clock` that ends with a
    /// whole line, and a frame with the pixels and the size of its last line is a "=prev" line, also when each frame
    /// is its own process (beringia experiment's screenshots). Err(InvalidData) otherwise, before anything is written.
    pub fn resume(dir: &Path, clock: &str) -> io::Result<Shots> {
        let path = dir.join(TSV);
        let mut last = None;
        let text = match std::fs::read(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        if !text.is_empty() {
            let head = text.split(|&b| b == b'\n').next().unwrap_or_default();
            let head = String::from_utf8_lossy(head);
            let head = head.split('\t').next().unwrap_or_default();
            if head != clock {
                return Err(corrupt(format!("{}: a {head} series, not {clock}", path.display())));
            }
            if text.last() != Some(&b'\n') {
                return Err(corrupt(format!("{}: the last line is cut short", path.display())));
            }
            let (_, frames) = read_frames(dir).map_err(corrupt)?;
            if let Some(f) = frames.last() {
                let mut sha = [0u8; 32];
                for (i, b) in sha.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&f.sha256[2 * i..2 * i + 2], 16).map_err(|_| corrupt("sha256"))?;
                }
                last = Some((sha, f.width, f.height));
            }
        }
        let mut s = Shots::open(dir, clock)?;
        s.last = last;
        Ok(s)
    }
}
