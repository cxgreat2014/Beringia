// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug fbshot` on a framebuffer that is files under a test's root (BERINGIA_TEST_SYSROOT: /dev/beringia-fb
//! and its geometry), as beringia's run takes its screenshots (was tests/tools/test_fbshot.py): a lossless PNG of the
//! B, G, R, X rows without their padding; a series' frames.tsv, a repeated picture a "=prev" line even when each
//! screenshot is its own process; a file never written over; instance N's own device.
#![cfg(unix)]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const W: u32 = 3;
const H: u32 = 2;
const STRIDE: usize = 16; // one pixel of padding a row

/// B, G, R, X rows with padding (0xee); the X bytes vary and include 0.
fn frame(seed: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..H as u8 {
        for x in 0..W as u8 {
            out.extend_from_slice(&[
                seed.wrapping_add(x),
                seed.wrapping_mul(3).wrapping_add(y),
                seed.wrapping_add(7 * x + y),
                [0, 255, 128][((x + y) % 3) as usize],
            ]);
        }
        out.extend(std::iter::repeat_n(0xee, STRIDE - 4 * W as usize));
    }
    out
}

fn rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks(STRIDE)
        .flat_map(|row| {
            row[..4 * W as usize]
                .chunks(4)
                .flat_map(|p| [p[2], p[1], p[0], p[3]])
                .collect::<Vec<_>>()
        })
        .collect()
}

struct Fb {
    dir: PathBuf,
}

impl Fb {
    fn new(name: &str) -> Fb {
        let dir = std::env::temp_dir().join(format!("beringia-fbshot-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("root/dev")).unwrap();
        Fb { dir }
    }

    fn show(&self, seed: u8, instance: u32) {
        let sfx = if instance == 0 {
            String::new()
        } else {
            instance.to_string()
        };
        let geo = self.dir.join(format!("root/sys/class/misc/beringia-fb{sfx}"));
        fs::create_dir_all(&geo).unwrap();
        fs::write(geo.join("geometry"), format!("{W} {H} {STRIDE} xrgb8888\n")).unwrap();
        fs::write(self.dir.join(format!("root/dev/beringia-fb{sfx}")), frame(seed)).unwrap();
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_beringia"));
        c.args(["debug", "fbshot"])
            .args(args)
            .env("BERINGIA_TEST_SYSROOT", self.p("root"))
            .env_remove("BERINGIA_INSTANCE");
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

impl Drop for Fb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn one_shot_is_a_lossless_png() {
    let fb = Fb::new("one");
    fb.show(5, 0);
    let out = fb.p("shot.png");
    let o = fb.run(&[s(&out)]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("3x2"));
    assert_eq!(beringia_shots::png_read(&out).unwrap(), (W, H, rgba(&frame(5))));
}

#[test]
fn a_series_repeats_a_picture_as_a_line_even_one_shot_per_process() {
    let fb = Fb::new("series");
    fb.show(5, 0);
    let dir = fb.p("shots");
    assert!(fb.run(&["--series", s(&dir), "a.png"]).status.success());
    let o = fb.run(&["--series", s(&dir), "b.png"]);
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "b.png =prev");
    assert!(!dir.join("b.png").exists());
    fb.show(9, 0);
    assert!(fb.run(&["--series", s(&dir), "c.png"]).status.success());
    let (clock, frames) = beringia_shots::read_frames(&dir).unwrap();
    assert_eq!(clock, "epoch_ms");
    let got: Vec<_> = frames.iter().map(|f| (f.file.as_str(), f.repeat)).collect();
    assert_eq!(got, [("a.png", false), ("a.png", true), ("c.png", false)]);
    assert_eq!(beringia_shots::png_read(&dir.join("c.png")).unwrap().2, rgba(&frame(9)));
}

#[test]
fn a_series_never_writes_over_a_file() {
    let fb = Fb::new("over");
    fb.show(5, 0);
    let dir = fb.p("shots");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("x.png"), "old").unwrap();
    let o = fb.run(&["--series", s(&dir), "x.png"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("exists: not written over"),
        "{o:?}"
    );
    assert_eq!(fs::read_to_string(dir.join("x.png")).unwrap(), "old");
}

#[test]
fn instance_one_reads_its_own_device() {
    let fb = Fb::new("instance");
    fb.show(5, 0);
    fb.show(77, 1);
    let out = fb.p("one.png");
    assert!(fb.run(&["--instance", "1", s(&out)]).status.success());
    assert_eq!(beringia_shots::png_read(&out).unwrap().2, rgba(&frame(77)));
    let out = fb.p("env.png");
    assert!(fb
        .command(&[s(&out)])
        .env("BERINGIA_INSTANCE", "1")
        .output()
        .unwrap()
        .status
        .success());
    assert_eq!(beringia_shots::png_read(&out).unwrap().2, rgba(&frame(77)));
    let o = fb.run(&["--instance", "2", s(&fb.p("none.png"))]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("beringia-fb2/geometry"),
        "{o:?}"
    );
}

#[test]
fn every_keeps_a_series_until_ended() {
    let fb = Fb::new("every");
    fb.show(5, 0);
    let dir = fb.p("fb");
    let mut child = fb
        .command(&["--every", "0.3", s(&dir)])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let _ = child.kill();
    let _ = child.wait();
    let (_, frames) = beringia_shots::read_frames(&dir).unwrap();
    assert!(!frames.is_empty());
    let name = &frames[0].file;
    assert!(
        name.starts_with("fb-") && name.ends_with(".png") && name.len() == "fb-20261214-120000.png".len(),
        "{name}"
    );
    assert!(
        frames.iter().skip(1).all(|f| f.repeat || f.file != *name),
        "one picture, one file"
    );
}
