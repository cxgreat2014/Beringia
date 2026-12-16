// SPDX-License-Identifier: GPL-2.0-or-later
//! The format as tools/debug/shots.py's tests had it (was tests/tools/test_shots.py): an 8-bit RGBA PNG whose decoded
//! bytes are the source's B, G, R, A reordered and otherwise unchanged (the fourth byte too, 0 included); frames.tsv's
//! lines, "=prev" for a repeat, a name never written over; the BMPs of the producers before the PNGs, and series() of
//! a directory of any age.
use std::fs;
use std::path::{Path, PathBuf};

use beringia_shots::legacy::{bgra_from_rgba, png_rgba, png_write_rgba, rgba_from_bgra};
use beringia_shots::{
    bmp_decode, image_read, png_decode, png_read, read_frames, rgba_sha256, series, Frame, Recorded, Shots,
};

/// RGBA bytes, rows top-down, every byte value of a channel distinct enough to catch a swap, alpha 0 and 255 among the
/// rest.
fn pattern(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            out.extend_from_slice(&[
                ((x * 37 + y) & 255) as u8,
                ((y * 53 + 7) & 255) as u8,
                ((x * y + 101) & 255) as u8,
                [0, 1, 128, 255, 77][((x + y) % 5) as usize],
            ]);
        }
    }
    out
}

fn crc(kind: &[u8], data: &[u8]) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(kind);
    h.update(data);
    h.finalize()
}

fn chunk(kind: &[u8], data: &[u8], good: bool) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&(crc(kind, data) ^ u32::from(!good)).to_be_bytes());
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// A PNG of rows already filtered as `filters[y]` says, built by hand for the decoder's tests.
struct ByHand {
    colour: u8,
    depth: u8,
    interlace: u8,
    filters: Vec<u8>,
    crc_ok: bool,
}

impl Default for ByHand {
    fn default() -> ByHand {
        ByHand {
            colour: 6,
            depth: 8,
            interlace: 0,
            filters: Vec::new(),
            crc_ok: true,
        }
    }
}

fn png_by_hand(w: u32, h: u32, rows: &[Vec<u8>], o: ByHand) -> Vec<u8> {
    let mut body = Vec::new();
    for (y, row) in rows.iter().enumerate().take(h as usize) {
        body.push(o.filters.get(y).copied().unwrap_or(0));
        body.extend_from_slice(row);
    }
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[o.depth, o.colour, 0, 0, o.interlace]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(b"IHDR", &ihdr, true));
    out.extend(chunk(b"IDAT", &zlib(&body), o.crc_ok));
    out.extend(chunk(b"IEND", b"", true));
    out
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// `row` filtered with filter type `kind` against `prev`, 4 bytes a pixel.
fn filter_row(kind: u8, row: &[u8], prev: &[u8]) -> Vec<u8> {
    (0..row.len())
        .map(|i| {
            let a = if i >= 4 { row[i - 4] } else { 0 };
            let b = prev[i];
            let c = if i >= 4 { prev[i - 4] } else { 0 };
            let pred = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                _ => paeth(a, b, c),
            };
            row[i].wrapping_sub(pred)
        })
        .collect()
}

/// The PNG's chunks: (kind, data).
fn chunks(data: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
    let (mut i, mut out) = (8, Vec::new());
    while i < data.len() {
        let n = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        out.push((data[i + 4..i + 8].to_vec(), data[i + 8..i + 8 + n].to_vec()));
        i += 12 + n;
    }
    out
}

/// A BMP as the producers wrote them before the PNGs (boot-visual.ps1 through GDI+, the viewer's dump and
/// beringia-gpud's: BITMAPINFOHEADER, BI_RGB, 32 bpp, rows bottom-up), or a variant of it. `rgba`: rows top-down.
fn bmp_by_hand(w: u32, h: u32, rgba: &[u8], bpp: u32, top_down: bool, info: u32, compression: u32) -> Vec<u8> {
    let stride = ((w * bpp / 8).div_ceil(4) * 4) as usize;
    let mut rows = Vec::new();
    for y in 0..h as usize {
        let mut line = Vec::new();
        for p in rgba[y * w as usize * 4..(y + 1) * w as usize * 4].chunks(4) {
            line.extend_from_slice(&[p[2], p[1], p[0]]);
            if bpp == 32 {
                line.push(p[3]);
            }
        }
        line.resize(stride, 0xee); // padding: nonzero, must not leak in
        rows.push(line);
    }
    if !top_down {
        rows.reverse();
    }
    let data: Vec<u8> = rows.concat();
    let mut head = Vec::new();
    head.extend_from_slice(&info.to_le_bytes());
    head.extend_from_slice(&(w as i32).to_le_bytes());
    head.extend_from_slice(&(if top_down { -(h as i32) } else { h as i32 }).to_le_bytes());
    head.extend_from_slice(&1u16.to_le_bytes());
    head.extend_from_slice(&(bpp as u16).to_le_bytes());
    head.extend_from_slice(&compression.to_le_bytes());
    head.extend_from_slice(&(data.len() as u32).to_le_bytes());
    head.extend_from_slice(&2835i32.to_le_bytes());
    head.extend_from_slice(&2835i32.to_le_bytes());
    head.extend_from_slice(&[0; 8]);
    head.resize(info as usize, 0);
    let mut out = b"BM".to_vec();
    out.extend_from_slice(&(14 + info + data.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(14 + info).to_le_bytes());
    out.extend(head);
    out.extend(data);
    out
}

fn bmp(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    bmp_by_hand(w, h, rgba, 32, false, 40, 0)
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-shots-series-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// A frame of RGBA pixels recorded as the producers hand theirs: B, G, R, A rows of w * 4 bytes.
fn add(s: &mut Shots, time: u64, name: &str, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<Recorded> {
    s.frame(time, name, &bgra_from_rgba(rgba), w, h, w * 4)
}

fn read_tsv(d: &Path) -> Vec<Vec<String>> {
    fs::read_to_string(d.join("frames.tsv"))
        .unwrap()
        .lines()
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// A frames.tsv line: time, file, sha256, width, height.
type Line<'a> = (u64, &'a str, String, u32, u32);

fn write_tsv(d: &Path, clock: &str, lines: &[Line]) {
    let mut text = format!("{clock}\tfile\tsha256\twidth\theight\n");
    for (t, f, s, w, h) in lines {
        text += &format!("{t}\t{f}\t{s}\t{w}\t{h}\n");
    }
    fs::write(d.join("frames.tsv"), text).unwrap();
}

fn names(d: &Path) -> Vec<String> {
    let mut n: Vec<String> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    n.sort();
    n
}

#[test]
fn png_is_8bit_rgba_and_decodes_to_the_same_bytes() {
    let (w, h) = (7, 5);
    let rgba = pattern(w, h);
    let data = png_rgba(w, h, &rgba).unwrap();
    let c = chunks(&data);
    assert_eq!(c[0].0, b"IHDR");
    assert_eq!(c.last().unwrap().0, b"IEND");
    let mut want = w.to_be_bytes().to_vec();
    want.extend_from_slice(&h.to_be_bytes());
    want.extend_from_slice(&[8, 6, 0, 0, 0]);
    assert_eq!(c[0].1, want);
    assert_eq!(png_decode(&data).unwrap(), (w, h, rgba));
}

#[test]
fn rgba_from_bgra_reorders_channels_keeps_alpha_and_drops_row_padding() {
    // 3x2, bytes_per_row 16 (one pixel of padding a row), rows top-down as the producers hand them
    let bgra = [
        1, 2, 3, 0, 4, 5, 6, 255, 7, 8, 9, 128, 0xee, 0xee, 0xee, 0xee, 10, 11, 12, 1, 13, 14, 15, 0, 16, 17, 18, 77,
        0xee, 0xee, 0xee, 0xee,
    ];
    let rgba = rgba_from_bgra(&bgra, 3, 2, 16).unwrap();
    assert_eq!(
        rgba,
        [3, 2, 1, 0, 6, 5, 4, 255, 9, 8, 7, 128, 12, 11, 10, 1, 15, 14, 13, 0, 18, 17, 16, 77]
    );
    // a row cut short is an error, not a short picture
    assert!(rgba_from_bgra(&bgra[..27], 3, 2, 16).is_err());
    // the last row's padding may be missing
    assert_eq!(rgba_from_bgra(&bgra[..28], 3, 2, 16).unwrap(), rgba);
}

#[test]
fn decoder_undoes_every_filter_type() {
    let (w, h) = (6, 5);
    let rgba = pattern(w, h);
    let rows: Vec<&[u8]> = rgba.chunks(w as usize * 4).collect();
    let filters = vec![0, 1, 2, 3, 4];
    let mut prev = vec![0u8; w as usize * 4];
    let mut raw = Vec::new();
    for y in 0..h as usize {
        raw.push(filter_row(filters[y], rows[y], &prev));
        prev = rows[y].to_vec();
    }
    let data = png_by_hand(
        w,
        h,
        &raw,
        ByHand {
            filters,
            ..ByHand::default()
        },
    );
    assert_eq!(png_decode(&data).unwrap(), (w, h, rgba));
}

#[test]
fn decoder_reads_old_fbshot_rgb_png_as_opaque_rgba() {
    // fbshot.py wrote 8-bit RGB with filter 0 rows until it wrote shots.py's PNGs; old runs keep those (fb-*.png)
    let rgb = vec![
        vec![3, 2, 1, 6, 5, 4, 9, 8, 7],
        vec![12, 11, 10, 15, 14, 13, 18, 17, 16],
    ];
    let got = png_decode(&png_by_hand(
        3,
        2,
        &rgb,
        ByHand {
            colour: 2,
            ..ByHand::default()
        },
    ))
    .unwrap();
    assert_eq!(
        got,
        (
            3,
            2,
            vec![3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255, 15, 14, 13, 255, 18, 17, 16, 255]
        )
    );
}

#[test]
fn decoder_errors_are_invalid_data_with_pythons_words() {
    // A corrupt file must come out as InvalidData (a migration's check counts it and goes on), in shots.py's words.
    let sig = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr_body = 2u32.to_be_bytes().to_vec();
    ihdr_body.extend_from_slice(&1u32.to_be_bytes());
    ihdr_body.extend_from_slice(&[8, 6, 0, 0, 0]);
    let ihdr = chunk(b"IHDR", &ihdr_body, true);
    let row = zlib(&[0; 9]);
    let iend = chunk(b"IEND", b"", true);
    let cat = |parts: &[&[u8]]| parts.concat();
    let mut w0 = 0u32.to_be_bytes().to_vec();
    w0.extend_from_slice(&1u32.to_be_bytes());
    w0.extend_from_slice(&[8, 6, 0, 0, 0]);
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "an IHDR of 12 bytes",
            cat(&[
                &sig,
                &chunk(b"IHDR", &[0; 12], true),
                &chunk(b"IDAT", &row, true),
                &iend,
            ]),
            "corrupt PNG: unpack requires a buffer of 13 bytes",
        ),
        ("no IDAT", cat(&[&sig, &ihdr, &iend]), "no IDAT"),
        (
            "IDAT not zlib",
            cat(&[&sig, &ihdr, &chunk(b"IDAT", b"not a zlib stream", true), &iend]),
            "corrupt PNG: Error -3 while decompressing data: incorrect header check",
        ),
        (
            "IDAT cut short",
            cat(&[&sig, &ihdr, &chunk(b"IDAT", &row[..row.len() - 6], true), &iend]),
            "corrupt PNG: Error -5 while decompressing data: incomplete or truncated stream",
        ),
        (
            "no IEND",
            cat(&[&sig, &ihdr, &chunk(b"IDAT", &row, true)]),
            "truncated PNG",
        ),
        (
            "width 0",
            cat(&[
                &sig,
                &chunk(b"IHDR", &w0, true),
                &chunk(b"IDAT", &zlib(&[0]), true),
                &iend,
            ]),
            "",
        ),
        (
            "filter type 5",
            png_by_hand(
                2,
                1,
                &[vec![0; 8]],
                ByHand {
                    filters: vec![5],
                    ..ByHand::default()
                },
            ),
            "",
        ),
        ("nothing", Vec::new(), "not a PNG"),
    ];
    for (what, data, words) in cases {
        let e = png_decode(&data).expect_err(what);
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{what}: {e}");
        assert!(e.to_string().starts_with(words), "{what}: {e}");
    }
}

#[test]
fn bmp_decoder_keeps_every_byte_in_the_png_order() {
    // the old frames: 32 bpp bottom-up, alpha 0 (the viewer's), 255 (gpud's) or anything (GDI+'s scaled edges); a
    // width of 3 gives 24 bpp rows padding
    let (w, h) = (3, 4);
    let rgba = pattern(w, h);
    for (top_down, info) in [(false, 40), (true, 40), (false, 124), (true, 108)] {
        let got = bmp_decode(&bmp_by_hand(w, h, &rgba, 32, top_down, info, 0)).unwrap();
        assert_eq!(got, (w, h, rgba.clone()), "top_down {top_down}, info {info}");
    }
    let mut opaque = rgba.clone();
    for a in opaque.iter_mut().skip(3).step_by(4) {
        *a = 255;
    }
    assert_eq!(
        bmp_decode(&bmp_by_hand(w, h, &rgba, 24, false, 40, 0)).unwrap(),
        (w, h, opaque.clone())
    );
    assert_eq!(
        bmp_decode(&bmp_by_hand(w, h, &rgba, 24, true, 40, 0)).unwrap(),
        (w, h, opaque)
    );
}

#[test]
fn bmp_decoder_refuses_what_it_does_not_read() {
    let (w, h) = (2, 2);
    let rgba = pattern(w, h);
    let good = bmp(w, h, &rgba);
    let mut width0 = good.clone();
    width0[18..22].copy_from_slice(&0i32.to_le_bytes());
    let mut not_bm = good.clone();
    not_bm[..2].copy_from_slice(b"XX");
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "RLE",
            bmp_by_hand(w, h, &rgba, 32, false, 40, 1),
            "BMP of 2x2, 32 bpp, compression 1, info header 40: only 24 or 32 bpp BI_RGB",
        ),
        (
            "16 bpp",
            bmp_by_hand(w, h, &rgba, 16, false, 40, 0),
            "BMP of 2x2, 16 bpp, compression 0, info header 40: only 24 or 32 bpp BI_RGB",
        ),
        ("pixels cut short", good[..good.len() - 3].to_vec(), "BMP of 2x2: pixel data short"),
        (
            "header cut short",
            good[..30].to_vec(),
            "truncated BMP header: unpack_from requires a buffer of at least 34 bytes for unpacking 20 bytes at offset \
             14 (actual buffer size is 30)",
        ),
        ("not BM", not_bm, "not a BMP"),
        ("width 0", width0, "BMP of 0x2"),
        ("nothing", Vec::new(), "not a BMP"),
    ];
    for (what, data, words) in cases {
        let e = bmp_decode(&data).expect_err(what);
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{what}: {e}");
        assert!(e.to_string().starts_with(words), "{what}: {e}");
    }
}

#[test]
fn image_read_takes_a_png_or_a_bmp() {
    let d = tmp("image");
    let (w, h) = (5, 3);
    let rgba = pattern(w, h);
    png_write_rgba(&d.join("a.png"), w, h, &rgba).unwrap();
    fs::write(d.join("a.bmp"), bmp(w, h, &rgba)).unwrap();
    assert_eq!(image_read(&d.join("a.png")).unwrap(), (w, h, rgba.clone()));
    assert_eq!(image_read(&d.join("a.bmp")).unwrap(), (w, h, rgba));
    assert!(
        png_write_rgba(&d.join("b.png"), w, h, &[0; 4]).is_err(),
        "a size that is not the pixels'"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn decoder_refuses_what_it_does_not_read() {
    let row = [vec![0u8; 8]];
    let bad = [
        png_by_hand(
            2,
            1,
            &row,
            ByHand {
                crc_ok: false,
                ..ByHand::default()
            },
        ),
        png_by_hand(
            2,
            1,
            &row,
            ByHand {
                interlace: 1,
                ..ByHand::default()
            },
        ),
        png_by_hand(
            2,
            1,
            &[vec![0; 16]],
            ByHand {
                depth: 16,
                ..ByHand::default()
            },
        ),
        png_by_hand(
            2,
            1,
            &[vec![0; 2]],
            ByHand {
                colour: 3,
                ..ByHand::default()
            },
        ),
        [b"BM".as_slice(), &[0; 60]].concat(),
    ];
    for (i, data) in bad.iter().enumerate() {
        let e = png_decode(data).expect_err(&format!("case {i}"));
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "case {i}: {e}");
    }
    assert!(png_decode(&bad[0])
        .unwrap_err()
        .to_string()
        .contains("bad CRC in b'IDAT'"));
}

#[test]
fn pixel_sha256_is_of_the_decoded_rgba_bytes() {
    use sha2::Digest;
    let rgba = pattern(4, 3);
    let want: String = sha2::Sha256::digest(&rgba).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(rgba_sha256(&rgba), want);
    // the writer's hash of B, G, R, A rows is the same one
    let bgra = bgra_from_rgba(&rgba);
    let w: String = beringia_shots::pixel_sha256(&bgra, 4, 3, 16)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(w, want);
}

#[test]
fn a_repeated_frame_is_a_line_not_a_file() {
    let d = tmp("repeat");
    let (a, b) = (pattern(4, 2), pattern(2, 4));
    let same_bytes_other_size = a.clone(); // 4x2's 32 bytes as a 2x4 picture: the same hash, another frame
    let mut f = Shots::open(&d, "epoch_ms").unwrap();
    assert_eq!(add(&mut f, 1000, "cap-1000.png", 4, 2, &a).unwrap(), Recorded::File);
    assert_eq!(add(&mut f, 1250, "cap-1250.png", 4, 2, &a).unwrap(), Recorded::Repeat);
    assert_eq!(
        add(&mut f, 1500, "cap-1500.png", 2, 4, &same_bytes_other_size).unwrap(),
        Recorded::File
    );
    assert_eq!(add(&mut f, 1750, "cap-1750.png", 2, 4, &b).unwrap(), Recorded::File);
    assert_eq!(add(&mut f, 2000, "cap-2000.png", 2, 4, &b).unwrap(), Recorded::Repeat);
    let pngs: Vec<String> = names(&d).into_iter().filter(|n| n.ends_with(".png")).collect();
    assert_eq!(pngs, ["cap-1000.png", "cap-1500.png", "cap-1750.png"]);
    let (sa, sb) = (rgba_sha256(&a), rgba_sha256(&b));
    let row = |t: &str, f: &str, s: &str, w: &str, h: &str| vec![t.into(), f.into(), s.to_string(), w.into(), h.into()];
    assert_eq!(
        read_tsv(&d),
        vec![
            row("epoch_ms", "file", "sha256", "width", "height"),
            row("1000", "cap-1000.png", &sa, "4", "2"),
            row("1250", "=prev", &sa, "4", "2"),
            row("1500", "cap-1500.png", &sa, "2", "4"),
            row("1750", "cap-1750.png", &sb, "2", "4"),
            row("2000", "=prev", &sb, "2", "4"),
        ]
    );
    assert_eq!(png_read(&d.join("cap-1500.png")).unwrap(), (2, 4, a.clone()));
    let (clock, rows) = read_frames(&d).unwrap();
    assert_eq!(clock, "epoch_ms");
    let got: Vec<_> = rows.iter().map(|r| (r.time, r.file.as_str(), r.repeat)).collect();
    assert_eq!(
        got,
        [
            (1000, "cap-1000.png", false),
            (1250, "cap-1000.png", true),
            (1500, "cap-1500.png", false),
            (1750, "cap-1750.png", false),
            (2000, "cap-1750.png", true)
        ]
    );
    assert_eq!(
        (rows[1].sha256.as_str(), rows[1].width, rows[1].height),
        (sa.as_str(), 4, 2)
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn frames_reopened_appends_under_one_header_and_starts_with_a_file() {
    let d = tmp("reopen");
    let a = pattern(3, 3);
    add(&mut Shots::open(&d, "guest_ms").unwrap(), 5, "present-a.png", 3, 3, &a).unwrap();
    // a second writer (a restarted producer) has no last frame: its first frame is a file, even an equal one
    let again = add(&mut Shots::open(&d, "guest_ms").unwrap(), 9, "present-b.png", 3, 3, &a).unwrap();
    assert_eq!(again, Recorded::File);
    let t: Vec<String> = read_tsv(&d).into_iter().map(|r| r[0].clone()).collect();
    assert_eq!(t, ["guest_ms", "5", "9"]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn read_frames_refuses_a_broken_list() {
    let (z, o) = ("0".repeat(64), "1".repeat(64));
    let cases = [
        (
            format!("epoch_ms\tfile\tsha256\twidth\theight\n1\t=prev\t{z}\t1\t1\n"),
            "frames.tsv:2: =prev with no file before it".to_string(),
        ),
        (
            "when\tfile\tsha256\twidth\theight\n".to_string(),
            "frames.tsv: header 'when\\tfile\\tsha256\\twidth\\theight'".to_string(),
        ),
        (
            "epoch_ms\tfile\tsha256\twidth\theight\n1\tcap-1.png\txyz\t1\t1\n".to_string(),
            "frames.tsv:2: '1\\tcap-1.png\\txyz\\t1\\t1'".to_string(),
        ),
        (
            format!("epoch_ms\tfile\tsha256\twidth\theight\n1\tcap-1.png\t{z}\t1\t1\n2\t=prev\t{o}\t1\t1\n"),
            "frames.tsv:3: =prev, but not the line before's pixels or size".to_string(),
        ),
        (String::new(), "frames.tsv: empty".to_string()),
    ];
    for (text, words) in cases {
        let d = tmp("broken");
        fs::write(d.join("frames.tsv"), &text).unwrap();
        assert_eq!(read_frames(&d).unwrap_err(), words, "{text:?}");
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn read_frames_resolves_each_line_by_its_file_name() {
    // A line may name any earlier PNG of the directory, not only through =prev (ruling AD-3: a migration keeps each
    // distinct picture once, so A, B, A names A's file twice).
    let d = tmp("resolve");
    let (a, b) = (pattern(3, 2), pattern(2, 3));
    let (sa, sb) = (rgba_sha256(&a), rgba_sha256(&b));
    png_write_rgba(&d.join("cap-1000.png"), 3, 2, &a).unwrap();
    png_write_rgba(&d.join("cap-2000.png"), 2, 3, &b).unwrap();
    write_tsv(
        &d,
        "epoch_ms",
        &[
            (1000, "cap-1000.png", sa.clone(), 3, 2),
            (2000, "cap-2000.png", sb, 2, 3),
            (3000, "cap-1000.png", sa.clone(), 3, 2),
            (4000, "=prev", sa, 3, 2),
        ],
    );
    let (clock, rows) = read_frames(&d).unwrap();
    assert_eq!(clock, "epoch_ms");
    let got: Vec<_> = rows.iter().map(|r| (r.time, r.file.as_str(), r.repeat)).collect();
    assert_eq!(
        got,
        [
            (1000, "cap-1000.png", false),
            (2000, "cap-2000.png", false),
            (3000, "cap-1000.png", false),
            (4000, "cap-1000.png", true)
        ]
    );
    for r in &rows {
        let (w, h, px) = png_read(&d.join(&r.file)).unwrap();
        assert_eq!((rgba_sha256(&px), w, h), (r.sha256.clone(), r.width, r.height));
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn read_frames_refuses_a_name_with_two_pictures_or_a_path() {
    let (z, o) = ("0".repeat(64), "1".repeat(64));
    let cases: Vec<Vec<Line>> = vec![
        vec![(1, "a.png", z.clone(), 1, 1), (2, "a.png", o, 1, 1)], // one file, two pictures
        vec![(1, "a.png", z.clone(), 1, 1), (2, "a.png", z.clone(), 2, 1)],
        vec![(1, "../a.png", z.clone(), 1, 1)],
        vec![(1, "sub/a.png", z.clone(), 1, 1)],
        vec![(1, "", z.clone(), 1, 1)],
        vec![(1, "a\\b.png", z.clone(), 1, 1)],
        vec![(1, "..", z, 1, 1)],
    ];
    for lines in cases {
        let d = tmp("names");
        write_tsv(&d, "epoch_ms", &lines);
        assert!(read_frames(&d).is_err(), "{lines:?}");
        let _ = fs::remove_dir_all(&d);
    }
}

#[test]
fn frames_never_replace_a_file_and_leave_no_temporary() {
    // A directory reused (a second boot of beringia-gpud, g starting again) must not lose the picture an earlier line
    // names: the frame is refused, and nothing of it is left.
    let d = tmp("never");
    let a = pattern(3, 3);
    let b: Vec<u8> = a.iter().rev().copied().collect();
    add(&mut Shots::open(&d, "guest_ms").unwrap(), 5, "present-g5.png", 3, 3, &a).unwrap();
    let mut again = Shots::open(&d, "guest_ms").unwrap();
    let e = add(&mut again, 5, "present-g5.png", 3, 3, &b).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(png_read(&d.join("present-g5.png")).unwrap(), (3, 3, a));
    assert_eq!(add(&mut again, 9, "present-g9.png", 3, 3, &b).unwrap(), Recorded::File);
    let got: Vec<_> = read_frames(&d)
        .unwrap()
        .1
        .into_iter()
        .map(|r| (r.time, r.file))
        .collect();
    assert_eq!(
        got,
        [(5, "present-g5.png".to_string()), (9, "present-g9.png".to_string())]
    );
    assert_eq!(names(&d), ["frames.tsv", "present-g5.png", "present-g9.png"]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_bad_name_is_refused_before_anything_is_written() {
    // what read_frames would refuse as a name is never written: a path, a backslash, a CR, =prev, nothing
    let d = tmp("badname");
    let mut f = Shots::open(&d, "epoch_ms").unwrap();
    for name in ["", "=prev", "a/b.png", "a\\b.png", "a\r.png", "a\tb.png", "a\nb.png"] {
        let e = add(&mut f, 1, name, 2, 2, &pattern(2, 2)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{name:?}");
    }
    assert_eq!(names(&d), ["frames.tsv"]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_failed_png_write_leaves_no_temporary() {
    let d = tmp("failed-png");
    fs::create_dir(d.join("x.png")).unwrap(); // the rename onto it fails after the file is written
    assert!(png_write_rgba(&d.join("x.png"), 2, 2, &pattern(2, 2)).is_err());
    assert_eq!(names(&d), ["x.png"]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_failed_line_leaves_no_file() {
    use std::os::fd::AsRawFd;
    let d = tmp("failed-line");
    let mut f = Shots::open(&d, "epoch_ms").unwrap();
    // frames.tsv cannot be appended to any more: the writer's descriptor of it made /dev/full's
    let tsv = d.join("frames.tsv").canonicalize().unwrap();
    let full = fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let mut swapped = 0;
    for e in fs::read_dir("/proc/self/fd").unwrap() {
        let e = e.unwrap();
        if fs::read_link(e.path()).is_ok_and(|p| p == tsv) {
            let fd: i32 = e.file_name().to_str().unwrap().parse().unwrap();
            // SAFETY: fd is this process's descriptor of frames.tsv; dup2 points it at /dev/full instead.
            assert!(unsafe { libc::dup2(full.as_raw_fd(), fd) } >= 0);
            swapped += 1;
        }
    }
    assert_eq!(swapped, 1);
    assert!(
        add(&mut f, 1, "cap-1.png", 2, 2, &pattern(2, 2)).is_err(),
        "recorded a frame with no line"
    );
    assert_eq!(names(&d), ["frames.tsv"]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn frames_reopened_on_another_clock_or_a_torn_line_refuse() {
    let d = tmp("refuse");
    add(
        &mut Shots::open(&d, "epoch_ms").unwrap(),
        1,
        "cap-1.png",
        2,
        2,
        &pattern(2, 2),
    )
    .unwrap();
    let e = Shots::resume(&d, "guest_ms")
        .err()
        .expect("appended guest_ms lines to an epoch_ms series");
    assert!(
        e.to_string().ends_with("frames.tsv: a epoch_ms series, not guest_ms"),
        "{e}"
    );
    let mut tsv = fs::OpenOptions::new().append(true).open(d.join("frames.tsv")).unwrap();
    std::io::Write::write_all(&mut tsv, b"2\tcap-2.p").unwrap(); // a line cut short: the next would be glued to it
    let e = Shots::resume(&d, "epoch_ms").err().expect("appended to a torn line");
    assert!(e.to_string().ends_with("frames.tsv: the last line is cut short"), "{e}");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn frames_resume_takes_the_series_last_line() {
    // One frame per process (beringia experiment's screenshots): with resume, a frame equal to the series' last line
    // is =prev, so a repeated shot is a line even across processes.
    let d = tmp("resume");
    let (a, b) = (pattern(2, 2), pattern(2, 3));
    let one = |t, name: &str, w, h, px: &[u8]| add(&mut Shots::resume(&d, "epoch_ms").unwrap(), t, name, w, h, px);
    assert_eq!(one(1, "fb-60s.png", 2, 2, &a).unwrap(), Recorded::File);
    assert_eq!(one(2, "fb-120s.png", 2, 2, &a).unwrap(), Recorded::Repeat);
    assert_eq!(one(3, "fb-180s.png", 2, 3, &b).unwrap(), Recorded::File);
    assert_eq!(one(4, "fb-240s.png", 2, 3, &b).unwrap(), Recorded::Repeat);
    assert_eq!(names(&d), ["fb-180s.png", "fb-60s.png", "frames.tsv"]);
    let got: Vec<_> = read_frames(&d)
        .unwrap()
        .1
        .into_iter()
        .map(|r| (r.time, r.file, r.repeat))
        .collect();
    assert_eq!(
        got,
        [
            (1, "fb-60s.png".to_string(), false),
            (2, "fb-60s.png".to_string(), true),
            (3, "fb-180s.png".to_string(), false),
            (4, "fb-180s.png".to_string(), true)
        ]
    );
    let _ = fs::remove_dir_all(&d);
}

fn bmp_frame(time: u64, file: &str) -> Frame {
    Frame {
        time,
        file: file.to_string(),
        repeat: false,
        sha256: String::new(),
        width: 0,
        height: 0,
    }
}

#[test]
fn series_reads_frames_tsv_old_bmps_and_a_mix() {
    let (a, b, c) = (pattern(2, 2), pattern(3, 1), pattern(1, 3));
    let sa = rgba_sha256(&a);
    let frame = |time, file: &str, repeat| Frame {
        time,
        file: file.to_string(),
        repeat,
        sha256: sa.clone(),
        width: 2,
        height: 2,
    };
    // frames.tsv alone
    let d = tmp("series-tsv");
    let mut f = Shots::open(&d, "epoch_ms").unwrap();
    add(&mut f, 1000, "cap-1000.png", 2, 2, &a).unwrap();
    add(&mut f, 2000, "cap-2000.png", 2, 2, &a).unwrap();
    assert_eq!(
        series(&d).unwrap(),
        (
            Some("epoch_ms".to_string()),
            vec![frame(1000, "cap-1000.png", false), frame(2000, "cap-1000.png", true)]
        )
    );
    let _ = fs::remove_dir_all(&d);
    // a directory from before the PNGs: the BMPs by their names' clock, in time order
    let d = tmp("series-bmp");
    for (ms, px, w, h) in [(20, &b, 3, 1), (3, &a, 2, 2), (100, &c, 1, 3)] {
        fs::write(d.join(format!("cap-{ms}.bmp")), bmp(w, h, px)).unwrap();
    }
    fs::write(d.join("captures.log"), "3\t\tBeringia\n").unwrap();
    let (clock, rows) = series(&d).unwrap();
    assert_eq!(clock.as_deref(), Some("epoch_ms"));
    let got: Vec<_> = rows.iter().map(|r| (r.time, r.file.as_str(), r.repeat)).collect();
    assert_eq!(
        got,
        [
            (3, "cap-3.bmp", false),
            (20, "cap-20.bmp", false),
            (100, "cap-100.bmp", false)
        ]
    );
    assert_eq!(image_read(&d.join(&rows[1].file)).unwrap(), (3, 1, b.clone()));
    let _ = fs::remove_dir_all(&d);
    let d = tmp("series-guest");
    let name = "present-g00027740-sid3-seed0000000f-2x2.bmp";
    fs::write(d.join(name), bmp(2, 2, &a)).unwrap();
    assert_eq!(
        series(&d).unwrap(),
        (Some("guest_ms".to_string()), vec![bmp_frame(27740, name)])
    );
    let _ = fs::remove_dir_all(&d);
    // a migration not finished (or a BMP that failed its check and stays): the BMPs frames.tsv does not list at their
    // time are frames too; one it lists is its line's
    let d = tmp("series-mix");
    let mut f = Shots::open(&d, "epoch_ms").unwrap();
    add(&mut f, 1000, "cap-1000.png", 2, 2, &a).unwrap();
    add(&mut f, 2000, "cap-2000.png", 2, 2, &a).unwrap();
    for (ms, px, w, h) in [(1000, &a, 2, 2), (1500, &b, 3, 1), (3000, &c, 1, 3)] {
        fs::write(d.join(format!("cap-{ms}.bmp")), bmp(w, h, px)).unwrap();
    }
    let got: Vec<_> = series(&d)
        .unwrap()
        .1
        .into_iter()
        .map(|r| (r.time, r.file, r.repeat))
        .collect();
    assert_eq!(
        got,
        [
            (1000, "cap-1000.png".to_string(), false),
            (1500, "cap-1500.bmp".to_string(), false),
            (2000, "cap-1000.png".to_string(), true),
            (3000, "cap-3000.bmp".to_string(), false)
        ]
    );
    let _ = fs::remove_dir_all(&d);
    // nothing to read
    let d = tmp("series-none");
    assert_eq!(series(&d).unwrap(), (None, Vec::new()));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn series_refuses_two_clocks() {
    let a = pattern(2, 2);
    let d = tmp("clocks-bmp");
    for name in ["cap-5.bmp", "present-g00000005-sid1-seed00000001-2x2.bmp"] {
        fs::write(d.join(name), bmp(2, 2, &a)).unwrap();
    }
    let e = series(&d).unwrap_err();
    assert!(
        e.ends_with(": BMPs ['epoch_ms', 'guest_ms'] on another clock than each other's"),
        "{e}"
    );
    let _ = fs::remove_dir_all(&d);
    let d = tmp("clocks-tsv");
    add(&mut Shots::open(&d, "guest_ms").unwrap(), 5, "present-a.png", 2, 2, &a).unwrap();
    fs::write(d.join("cap-9.bmp"), bmp(2, 2, &a)).unwrap();
    let e = series(&d).unwrap_err();
    assert!(e.ends_with(": BMPs ['epoch_ms'] on another clock than guest_ms"), "{e}");
    let _ = fs::remove_dir_all(&d);
}
