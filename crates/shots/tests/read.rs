// SPDX-License-Identifier: GPL-2.0-or-later
//! Reading screenshots back: PNGs of every filter, as the png crate (an independent encoder) writes them, RGB and RGBA;
//! this crate's own; and frames.tsv (was tools/debug/shots.py's readers and their tests).
use std::path::PathBuf;

use beringia_shots::{png, png_decode, read_frames, Recorded, Shots, PREV, TSV};

fn picture(w: u32, h: u32, bpp: usize) -> Vec<u8> {
    (0..w as usize * h as usize * bpp)
        .map(|i| (i * 37 % 251) as u8 ^ (i / 7) as u8)
        .collect()
}

fn encode(w: u32, h: u32, colour: ::png::ColorType, filter: ::png::Filter, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = ::png::Encoder::new(&mut out, w, h);
    e.set_color(colour);
    e.set_depth(::png::BitDepth::Eight);
    e.set_filter(filter);
    e.write_header().unwrap().write_image_data(data).unwrap();
    out
}

#[test]
fn every_filter_of_another_encoder_rgb_and_rgba() {
    let (w, h) = (13, 9);
    for filter in [
        ::png::Filter::NoFilter,
        ::png::Filter::Sub,
        ::png::Filter::Up,
        ::png::Filter::Avg,
        ::png::Filter::Paeth,
        ::png::Filter::Adaptive,
    ] {
        let rgba = picture(w, h, 4);
        let got = png_decode(&encode(w, h, ::png::ColorType::Rgba, filter, &rgba)).unwrap();
        assert_eq!(got, (w, h, rgba), "{filter:?} RGBA");
        let rgb = picture(w, h, 3);
        let (gw, gh, got) = png_decode(&encode(w, h, ::png::ColorType::Rgb, filter, &rgb)).unwrap();
        assert_eq!((gw, gh), (w, h));
        let want: Vec<u8> = rgb.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        assert_eq!(got, want, "{filter:?} RGB: alpha 255");
    }
}

#[test]
fn this_crates_png_reads_back_and_damage_is_refused() {
    let (w, h) = (5u32, 3u32);
    let bgra = picture(w, h, 4);
    let data = png(&bgra, w, h, w * 4).unwrap();
    let rgba: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    assert_eq!(png_decode(&data).unwrap(), (w, h, rgba));
    let mut bad = data.clone();
    let last = bad.len() - 20;
    bad[last] ^= 1;
    assert!(png_decode(&bad).unwrap_err().to_string().contains("bad CRC"));
    assert!(png_decode(&data[..data.len() - 30])
        .unwrap_err()
        .to_string()
        .contains("truncated"));
    assert!(png_decode(b"BM...").unwrap_err().to_string().contains("not a PNG"));
    let grey = encode(
        2,
        2,
        ::png::ColorType::Grayscale,
        ::png::Filter::NoFilter,
        &[1, 2, 3, 4],
    );
    assert!(png_decode(&grey)
        .unwrap_err()
        .to_string()
        .contains("only 8-bit RGB or RGBA"));
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("beringia-shots-read-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn frames_tsv_reads_back_with_each_repeat_naming_its_picture() {
    let d = dir("frames");
    let mut s = Shots::open(&d, "epoch_ms").unwrap();
    let (a, b) = (picture(4, 4, 4), vec![9u8; 64]);
    assert_eq!(s.frame(1000, "fb-1s.png", &a, 4, 4, 16).unwrap(), Recorded::File);
    assert_eq!(s.frame(2000, "fb-2s.png", &a, 4, 4, 16).unwrap(), Recorded::Repeat);
    assert_eq!(s.frame(3000, "fb-3s.png", &b, 4, 4, 16).unwrap(), Recorded::File);
    let (clock, frames) = read_frames(&d).unwrap();
    assert_eq!(clock, "epoch_ms");
    let got: Vec<_> = frames.iter().map(|f| (f.time, f.file.as_str(), f.repeat)).collect();
    assert_eq!(
        got,
        [
            (1000, "fb-1s.png", false),
            (2000, "fb-1s.png", true),
            (3000, "fb-3s.png", false)
        ]
    );

    let write = |text: &str| std::fs::write(d.join(TSV), text).unwrap();
    let sha = "a".repeat(64);
    write(&format!(
        "epoch_ms\tfile\tsha256\twidth\theight\n1\t{PREV}\t{sha}\t1\t1\n"
    ));
    assert!(read_frames(&d).unwrap_err().contains("=prev with no file before it"));
    write(&format!(
        "epoch_ms\tfile\tsha256\twidth\theight\n1\t../x.png\t{sha}\t1\t1\n"
    ));
    assert!(read_frames(&d).unwrap_err().contains("is not a name in the directory"));
    write(&format!(
        "epoch_ms\tfile\tsha256\twidth\theight\n1\tx.png\t{sha}\t1\t1\n2\t{PREV}\t{sha}\t2\t1\n"
    ));
    assert!(read_frames(&d)
        .unwrap_err()
        .contains("not the line before's pixels or size"));
    write(&format!(
        "epoch_ms\tfile\tsha256\twidth\theight\n1\tx.png\t{sha}\t1\t1\n2\tx.png\t{}\t1\t1\n",
        "b".repeat(64)
    ));
    assert!(read_frames(&d)
        .unwrap_err()
        .contains("named before with other pixels or size"));
    write("wall_ms\tfile\tsha256\twidth\theight\n");
    assert!(read_frames(&d).unwrap_err().contains("header"));
    write("");
    assert!(read_frames(&d).unwrap_err().contains("empty"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_resumed_series_repeats_the_last_line_another_writer_wrote() {
    let d = dir("resume");
    let a = picture(4, 4, 4);
    Shots::open(&d, "epoch_ms")
        .unwrap()
        .frame(1, "a.png", &a, 4, 4, 16)
        .unwrap();
    let mut r = Shots::resume(&d, "epoch_ms").unwrap();
    assert_eq!(r.frame(2, "b.png", &a, 4, 4, 16).unwrap(), Recorded::Repeat);
    assert!(!d.join("b.png").exists());
    assert!(Shots::resume(&d, "guest_ms")
        .err()
        .unwrap()
        .to_string()
        .contains("a epoch_ms series, not guest_ms"));
    let mut t = std::fs::read(d.join(TSV)).unwrap();
    t.extend_from_slice(b"3\tc.png");
    std::fs::write(d.join(TSV), t).unwrap();
    assert!(Shots::resume(&d, "epoch_ms")
        .err()
        .unwrap()
        .to_string()
        .contains("cut short"));
    let e = dir("resume-new");
    assert_eq!(
        Shots::resume(&e, "epoch_ms")
            .unwrap()
            .frame(1, "a.png", &a, 4, 4, 16)
            .unwrap(),
        Recorded::File
    );
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&e);
}
