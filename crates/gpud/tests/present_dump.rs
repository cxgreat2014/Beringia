// SPDX-License-Identifier: GPL-2.0-or-later
//! The dump of presented images (src/present_dump.rs over src/shots.rs; was tests/gpu/present-dump.c): the window, the
//! rate, the cap, padded rows, repeats as lines, a reused directory's earlier files kept, and the PNGs decoded back to
//! the source's pixels (R, G, B, A of B, G, R, A, alpha kept).
use beringia_gpud::present_dump::PresentDump;
use beringia_gpud::shots::pixel_sha256;
use flate2::read::ZlibDecoder;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MS: u64 = 1_000_000;
const HEADER: &str = "guest_ms\tfile\tsha256\twidth\theight\n";
static ENV: Mutex<()> = Mutex::new(()); // the cases set the same variables

fn setup(name: &str, vars: &[(&str, &str)]) -> (std::sync::MutexGuard<'static, ()>, PathBuf) {
    let g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir()
        .join(format!("gpud-present-dump-{}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    for v in [
        "BERINGIA_GPUD_PRESENT_DUMP_WINDOW",
        "BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS",
        "BERINGIA_GPUD_PRESENT_DUMP_MAX",
    ] {
        std::env::remove_var(v);
    }
    std::env::set_var("BERINGIA_GPUD_PRESENT_DUMP", &dir);
    for (k, v) in vars {
        std::env::set_var(k, v);
    }
    (g, dir)
}

/// 32-bit B,G,R,A pixels (0xAARRGGBB words, little-endian) as bytes.
fn bytes(px: &[u32]) -> Vec<u8> {
    px.iter().flat_map(|p| p.to_le_bytes()).collect()
}

/// A PNG of ours read back: width, height, R,G,B,A rows (filter 0 on every row, as written).
fn png_read(path: &Path) -> (u32, u32, Vec<u8>) {
    let b = std::fs::read(path).unwrap();
    assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
    let (mut i, mut w, mut h, mut idat) = (8, 0, 0, Vec::new());
    while i < b.len() {
        let len = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let ty = &b[i + 4..i + 8];
        let data = &b[i + 8..i + 8 + len];
        let mut crc = crc32fast::Hasher::new();
        crc.update(ty);
        crc.update(data);
        assert_eq!(crc.finalize().to_be_bytes(), b[i + 8 + len..i + 12 + len], "chunk CRC");
        match ty {
            b"IHDR" => {
                w = u32::from_be_bytes(data[..4].try_into().unwrap());
                h = u32::from_be_bytes(data[4..8].try_into().unwrap());
                assert_eq!(&data[8..], &[8, 6, 0, 0, 0], "8-bit RGBA, not interlaced");
            }
            b"IDAT" => idat.extend_from_slice(data),
            _ => {}
        }
        i += 12 + len;
    }
    let mut raw = Vec::new();
    ZlibDecoder::new(&idat[..]).read_to_end(&mut raw).unwrap();
    let row = 1 + w as usize * 4;
    assert_eq!(raw.len(), row * h as usize);
    let mut rgba = Vec::new();
    for r in raw.chunks(row) {
        assert_eq!(r[0], 0, "filter 0");
        rgba.extend_from_slice(&r[1..]);
    }
    (w, h, rgba)
}

/// R, G, B, A of a source pixel (0xAARRGGBB).
fn rgba(px: u32) -> [u8; 4] {
    [(px >> 16) as u8, (px >> 8) as u8, px as u8, (px >> 24) as u8]
}

fn hex(sha: [u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

fn tsv(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("frames.tsv")).unwrap()
}

fn files(dir: &Path, suffix: &str) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(suffix))
        .count()
}

#[test]
fn unset_is_none() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::remove_var("BERINGIA_GPUD_PRESENT_DUMP");
    assert!(PresentDump::from_env().is_none());
}

#[test]
fn sha256_vectors() {
    let h = |m: &[u8]| hex(Sha256::digest(m).into());
    assert_eq!(
        h(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        h(&vec![b'a'; 1_000_000]),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
}

#[test]
fn writes_in_window() {
    let (_g, dir) = setup(
        "writes_in_window",
        &[("BERINGIA_GPUD_PRESENT_DUMP_WINDOW", "10000-60000")],
    );
    let mut d = PresentDump::from_env().expect("a dump");
    assert_eq!(tsv(&dir), HEADER);
    let mut px: Vec<u32> = (0..8).map(|i| 0xff00_0000 | ((i + 1) * 0x0001_0203)).collect();
    px[0] = 0x1122_3344; // the source's top-left pixel
    px[5] = 0x00ab_cdef; // alpha (or X) 0: kept as 0
    assert_eq!(d.maybe(20000 * MS, 3, 0x2a, &bytes(&px), 4, 2, 16), 1);
    let (w, h, got) = png_read(&dir.join("present-g00020000-sid3-seed0000002a-4x2.png"));
    assert_eq!((w, h), (4, 2));
    let want: Vec<u8> = px.iter().flat_map(|&p| rgba(p)).collect();
    assert_eq!(got, want);
    let sha = hex(Sha256::digest(&got).into());
    assert_eq!(sha, hex(pixel_sha256(&bytes(&px), 4, 2, 16)));
    assert_eq!(
        tsv(&dir),
        format!("{HEADER}20000\tpresent-g00020000-sid3-seed0000002a-4x2.png\t{sha}\t4\t2\n")
    );
    assert_eq!(files(&dir, ""), 2, "the PNG and frames.tsv, no temporary left behind");
}

#[test]
fn outside_window() {
    let (_g, dir) = setup(
        "outside_window",
        &[("BERINGIA_GPUD_PRESENT_DUMP_WINDOW", "10000-60000")],
    );
    let mut d = PresentDump::from_env().expect("a dump");
    let px = bytes(&[0; 8]);
    for g in [70000 * MS, 60000 * MS, 10000 * MS - 1, 5000 * MS, 0] {
        assert_eq!(d.maybe(g, 3, 0x2a, &px, 4, 2, 16), 0, "guest_ns {g}: [FROM, TO) only");
    }
    assert_eq!(files(&dir, ".png"), 0);
    assert_eq!(tsv(&dir), HEADER);
}

#[test]
fn rate_limited() {
    let (_g, dir) = setup("rate_limited", &[("BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS", "250")]);
    let mut d = PresentDump::from_env().expect("a dump");
    let mut px = [0u32; 8];
    let mut at = |px: &[u32; 8], g: u64, sid: u32, seed: u32| d.maybe(g, sid, seed, &bytes(px), 4, 2, 16);
    px[0] = 1;
    assert_eq!(at(&px, 20000 * MS, 3, 1), 1);
    px[0] = 2;
    assert_eq!(at(&px, 20100 * MS, 3, 2), 0, "100 ms later");
    px[0] = 3;
    assert_eq!(at(&px, 20250 * MS - 1, 5, 3), 0, "249.999999 ms later, another surface");
    px[0] = 4;
    assert_eq!(at(&px, 20250 * MS, 3, 4), 1, "250 ms after the last written");
    assert_eq!(
        at(&px, 20500 * MS, 3, 5),
        2,
        "the same pixels: a line, which takes its slot as well"
    );
    px[0] = 6;
    assert_eq!(at(&px, 20600 * MS, 3, 6), 0, "100 ms after a repeated one");
    assert_eq!(files(&dir, ".png"), 2);
    assert_eq!(tsv(&dir).lines().count(), 4, "the header and 3");
}

#[test]
fn cap_reached() {
    let (_g, dir) = setup("cap_reached", &[("BERINGIA_GPUD_PRESENT_DUMP_MAX", "2")]);
    let mut d = PresentDump::from_env().expect("a dump");
    let mut px = [0u32; 8];
    px[0] = 1;
    assert_eq!(d.maybe(20000 * MS, 3, 1, &bytes(&px), 4, 2, 16), 1);
    assert_eq!(
        d.maybe(21000 * MS, 3, 2, &bytes(&px), 4, 2, 16),
        2,
        "a line, which MAX does not count"
    );
    px[0] = 2;
    assert_eq!(d.maybe(22000 * MS, 3, 3, &bytes(&px), 4, 2, 16), 1);
    assert_eq!(
        d.maybe(23000 * MS, 3, 4, &bytes(&px), 4, 2, 16),
        0,
        "past MAX: nothing more, a repeat neither"
    );
    px[0] = 3;
    assert_eq!(d.maybe(24000 * MS, 3, 5, &bytes(&px), 4, 2, 16), 0);
    assert_eq!(files(&dir, ".png"), 2);
    assert_eq!(tsv(&dir).lines().count(), 4);
}

#[test]
fn padded_rows() {
    let (_g, dir) = setup("padded_rows", &[]);
    let mut d = PresentDump::from_env().expect("a dump");
    let mut px = [0xeeee_eeeeu32; 16]; // the padding, which must not be written
    for x in 0..4 {
        px[x] = 0xff00_0000 | x as u32; // row 0
        px[8 + x] = 0x0001_0000 | x as u32; // row 1, alpha 0
    }
    px[8] = 0xaabb_ccdd;
    assert_eq!(d.maybe(30000 * MS, 7, 0x10, &bytes(&px), 4, 2, 32), 1);
    let (w, h, got) = png_read(&dir.join("present-g00030000-sid7-seed00000010-4x2.png"));
    assert_eq!((w, h), (4, 2), "rows of width pixels, no padding");
    let want: Vec<u8> = (0..2)
        .flat_map(|y| (0..4).flat_map(move |x| rgba(px[y * 8 + x])))
        .collect();
    assert_eq!(got, want);
    assert_eq!(
        d.maybe(31000 * MS, 7, 0x11, &bytes(&px), 4, 2, 12),
        0,
        "a row under width * 4 bytes is not 32-bpp"
    );
    assert_eq!(files(&dir, ".png"), 1);
}

#[test]
fn repeated_frame_is_a_line() {
    let (_g, dir) = setup("repeated_frame_is_a_line", &[]);
    let mut d = PresentDump::from_env().expect("a dump");
    let a: Vec<u32> = (0..8).map(|i| 0x8000_0000 | i).collect();
    let b: Vec<u32> = (0..8).map(|i| 0x8000_0000 | (i + 100)).collect();
    assert_eq!(d.maybe(20000 * MS, 3, 1, &bytes(&a), 4, 2, 16), 1);
    assert_eq!(
        d.maybe(20250 * MS, 4, 2, &bytes(&a), 4, 2, 16),
        2,
        "another surface, the same pixels"
    );
    assert_eq!(d.maybe(20500 * MS, 3, 3, &bytes(&b), 4, 2, 16), 1);
    assert_eq!(
        d.maybe(20750 * MS, 3, 4, &bytes(&a), 4, 2, 16),
        1,
        "A again, but not the line before's pixels"
    );
    assert_eq!(
        d.maybe(21000 * MS, 3, 5, &bytes(&a), 2, 4, 8),
        1,
        "A's 32 bytes as 2x4: another picture"
    );
    assert_eq!(files(&dir, ".png"), 4);
    let ha = hex(pixel_sha256(&bytes(&a), 4, 2, 16));
    let hb = hex(pixel_sha256(&bytes(&b), 4, 2, 16));
    assert_eq!(
        tsv(&dir),
        format!(
            "{HEADER}20000\tpresent-g00020000-sid3-seed00000001-4x2.png\t{ha}\t4\t2\n20250\t=prev\t{ha}\t4\t2\n\
             20500\tpresent-g00020500-sid3-seed00000003-4x2.png\t{hb}\t4\t2\n\
             20750\tpresent-g00020750-sid3-seed00000004-4x2.png\t{ha}\t4\t2\n\
             21000\tpresent-g00021000-sid3-seed00000005-2x4.png\t{ha}\t2\t4\n"
        )
    );
}

#[test]
fn reused_dir_keeps_earlier_files() {
    let (_g, dir) = setup("reused_dir_keeps_earlier_files", &[]);
    let a: Vec<u32> = (0..8).map(|i| 0xff00_0000 | i).collect();
    let b: Vec<u32> = (0..8).map(|i| 0xff00_0000 | (i + 50)).collect();
    let mut d1 = PresentDump::from_env().expect("a dump");
    assert_eq!(d1.maybe(20000 * MS, 3, 1, &bytes(&a), 4, 2, 16), 1);
    let mut d2 = PresentDump::from_env().expect("the next boot's dump, the same directory");
    assert_eq!(
        d2.maybe(20000 * MS, 3, 1, &bytes(&b), 4, 2, 16),
        -1,
        "under the first boot's name: refused"
    );
    assert_eq!(d2.maybe(20500 * MS, 3, 2, &bytes(&b), 4, 2, 16), 1, "a new name");
    let (_, _, got) = png_read(&dir.join("present-g00020000-sid3-seed00000001-4x2.png"));
    assert_eq!(
        got,
        a.iter().flat_map(|&p| rgba(p)).collect::<Vec<u8>>(),
        "not written over"
    );
    let (ha, hb) = (
        hex(pixel_sha256(&bytes(&a), 4, 2, 16)),
        hex(pixel_sha256(&bytes(&b), 4, 2, 16)),
    );
    assert_eq!(
        tsv(&dir),
        format!(
            "{HEADER}20000\tpresent-g00020000-sid3-seed00000001-4x2.png\t{ha}\t4\t2\n\
             20500\tpresent-g00020500-sid3-seed00000002-4x2.png\t{hb}\t4\t2\n"
        )
    );
    assert_eq!(files(&dir, ""), 3, "2 PNGs and frames.tsv, no temporary left behind");
}

#[test]
fn frames_tsv_unwritable_is_off() {
    let (_g, dir) = setup("frames_tsv_unwritable_is_off", &[]);
    std::fs::create_dir_all(dir.join("frames.tsv")).unwrap(); // a directory: even root cannot write it
    assert!(PresentDump::from_env().is_none());
}
