// SPDX-License-Identifier: GPL-2.0-or-later
//! Screenshots as lossless PNGs, and a directory's frames.tsv, in which a frame with the pixels and the size of the one
//! before it is a line and not a file (the format in full: tools/debug/shots.py, which reads it). gpud's present dump
//! (BERINGIA_GPUD_PRESENT_DUMP) and the desktop window's (BERINGIA_WINDOWS_DUMP) both write it with this crate.
//!
//! The PNG: 8-bit RGBA, not interlaced, filter 0 on every row (on boot and desktop frames filter 0 came out smallest of
//! None, Sub and Up), zlib level 6, IDAT chunks of at most 64 KiB. The source is 32-bpp B, G, R, A (or X) bytes, rows
//! top-down `bytes_per_row` apart; the PNG holds R, G, B, A, each byte as it was (the fourth too, 0 included), and no
//! row padding. It is written to NAME.tmp and renamed, so a file under its real name is always whole.
//!
//! frames.tsv: the header "CLOCK\tfile\tsha256\twidth\theight", CLOCK naming the time column's clock (guest_ms or
//! epoch_ms, whole milliseconds), then "TIME\tFILE\tSHA256\tWIDTH\tHEIGHT" per frame. FILE is the PNG's name in the
//! directory, or "=prev" when the pixels and the size are the line before's (no file). SHA256 is lower-case hex of the
//! pixels' R, G, B, A bytes, rows top-down, nothing between rows: the PNG's decoded bytes. A line is written with one
//! write() to a file opened O_APPEND, after its file is whole; a torn line is cut back off.
use flate2::write::ZlibEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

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
            || name.contains(['/', '\t', '\n'])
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
