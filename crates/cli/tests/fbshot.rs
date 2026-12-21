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
        let geo = self.dir.join(format!("root/sys/class/beringia/beringia{instance}-fb"));
        fs::create_dir_all(&geo).unwrap();
        fs::write(geo.join("geometry"), format!("{W} {H} {STRIDE} xrgb8888\n")).unwrap();
        let devdir = self.dir.join(format!("root/dev/beringia/{instance}"));
        fs::create_dir_all(&devdir).unwrap();
        fs::write(devdir.join("fb"), frame(seed)).unwrap();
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
    assert_eq!(String::from_utf8_lossy(&o.stdout), "b.png =prev 3x2\n");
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
        String::from_utf8_lossy(&o.stderr).contains("beringia2-fb/geometry"),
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

/// Starts `--every SECONDS DIR` just after a second begins, so that the first shots share their second's name.
fn every_at_a_second(fb: &Fb, every: &str, dir: &Path) -> std::process::Child {
    let frac = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_millis();
    std::thread::sleep(std::time::Duration::from_millis(u64::from(1000 - frac) + 20));
    fb.command(&["--every", every, s(dir)])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

fn end(child: std::process::Child, signal: i32) -> Output {
    // SAFETY: the child is ours and still running (it only ends when told).
    unsafe { libc::kill(child.id() as i32, signal) };
    child.wait_with_output().unwrap()
}

#[test]
fn every_ends_with_sigterm_or_sigint_after_the_shot_in_hand() {
    for (name, signal) in [("term", libc::SIGTERM), ("int", libc::SIGINT)] {
        let fb = Fb::new(&format!("every-{name}"));
        fb.show(5, 0);
        let dir = fb.p("fb");
        let child = fb
            .command(&["--every", "0.2", s(&dir)])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(700));
        let o = end(child, signal);
        assert_eq!(o.status.code(), Some(0), "{name}: {o:?}");
        let out = String::from_utf8_lossy(&o.stdout);
        let first = out.lines().next().unwrap();
        assert!(
            first.starts_with(&format!("{}/fb-", dir.display())) && first.ends_with(".png 3x2"),
            "{first}"
        );
        assert!(out.lines().skip(1).all(|l| l.contains(" =prev 3x2")), "{out}");
        let tsv = fs::read_to_string(dir.join("frames.tsv")).unwrap();
        assert!(tsv.ends_with('\n'), "a whole last line: {tsv:?}");
    }
}

#[test]
fn every_skips_a_name_taken_in_the_same_second() {
    // names have whole seconds: below a second apart, a new picture can get the last file's name; it is skipped, not
    // written over, and the series goes on
    let fb = Fb::new("every-skip");
    fb.show(5, 0);
    let dir = fb.p("fb");
    let child = every_at_a_second(&fb, "0.2", &dir);
    std::thread::sleep(std::time::Duration::from_millis(250));
    fb.show(9, 0);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let o = end(child, libc::SIGTERM);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.lines()
            .all(|l| l.ends_with("exists: not written over (an earlier screenshot's file); skipped")),
        "{err}"
    );
    assert!(!err.is_empty(), "a new picture in the first file's second is skipped");
    let (_, frames) = beringia_shots::read_frames(&dir).unwrap();
    assert_eq!(
        beringia_shots::png_read(&dir.join(&frames[0].file)).unwrap().2,
        rgba(&frame(5))
    );
}

#[test]
fn a_bad_instance_or_usage_is_refused() {
    let fb = Fb::new("usage");
    fb.show(5, 0);
    let o = fb
        .command(&[s(&fb.p("x.png"))])
        .env("BERINGIA_INSTANCE", "x")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "beringia: not an instance number: x\n"
    );
    for args in [
        vec!["a.png", "b.png"],
        vec!["--series", "d"],
        vec!["--every", "1", "a", "b"],
        vec!["--every", "-1"],
    ] {
        let o = fb.run(&args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {o:?}");
    }
    // --every 0 is no series: one screenshot
    let out = fb.p("zero.png");
    let o = fb.run(&["--every", "0", s(&out)]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("{} 3x2\n", out.display()));
}

#[test]
fn a_short_device_or_another_format_in_the_scripts_words() {
    let fb = Fb::new("short");
    fs::create_dir_all(fb.p("root/sys/class/beringia/beringia0-fb")).unwrap();
    fs::write(
        fb.p("root/sys/class/beringia/beringia0-fb/geometry"),
        format!("{W} {H} {STRIDE} xrgb8888\n"),
    )
    .unwrap();
    fs::create_dir_all(fb.p("root/dev/beringia/0")).unwrap();
    fs::write(fb.p("root/dev/beringia/0/fb"), &frame(5)[..10]).unwrap();
    let o = fb.run(&[s(&fb.p("x.png"))]);
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "beringia: short read from /dev/beringia/0/fb\n"
    );
    fs::write(fb.p("root/sys/class/beringia/beringia0-fb/geometry"), "3 2 16 rgb565\n").unwrap();
    let o = fb.run(&[s(&fb.p("x.png"))]);
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "beringia: unsupported pixel format rgb565\n"
    );
    assert!(!fb.p("x.png").exists());
}
