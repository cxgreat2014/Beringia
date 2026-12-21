// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check fbcheck`: the cases of tests/tools/test_fbcheck.py, then the branches it left out. A grab is
//! OUT.png alone (crates/shots' 8-bit RGBA: the framebuffer's B, G, R, X reordered, X kept, the row padding
//! dropped); colours and changed read the PNG. The framebuffer is a fake one under BERINGIA_TEST_SYSROOT.
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use beringia_checks::fbcheck::main;
use common::{dir, run};

// the tests set BERINGIA_TEST_SYSROOT and BERINGIA_INSTANCE, which the whole process shares
static ENV: Mutex<()> = Mutex::new(());

const W: usize = 4;
const H: usize = 4;
const STRIDE: usize = 20; // a pixel of padding a row

/// XRGB8888 bytes (B, G, R, X), STRIDE apart, padding 0xee; colour_at(x, y) -> (r, g, b).
fn framebuffer(colour_at: impl Fn(usize, usize) -> (u8, u8, u8), x_byte: u8) -> Vec<u8> {
    let mut raw = vec![0xee; STRIDE * H];
    for y in 0..H {
        for x in 0..W {
            let (r, g, b) = colour_at(x, y);
            let o = y * STRIDE + 4 * x;
            raw[o..o + 4].copy_from_slice(&[b, g, r, x_byte.wrapping_add((x + y) as u8)]);
        }
    }
    raw
}

/// Every second pixel of every second row: (0,0) red, (2,0) green, (0,2) blue, (2,2) red again: 3 colours.
fn base_colours(x: usize, y: usize) -> (u8, u8, u8) {
    match (x, y) {
        (0, 0) | (2, 2) => (255, 0, 0),
        (2, 0) => (0, 255, 0),
        (0, 2) => (0, 0, 255),
        _ => (9, 9, 9),
    }
}

/// A machine root with instance `id`'s framebuffer: its geometry and its bytes (None: not there).
fn sysroot(raw: Option<&[u8]>, geometry: Option<&str>, id: u32) -> PathBuf {
    let root = dir("fbroot");
    let cls = root.join(format!("sys/class/beringia/beringia{id}-fb"));
    fs::create_dir_all(&cls).unwrap();
    let devdir = root.join(format!("dev/beringia/{id}"));
    fs::create_dir_all(&devdir).unwrap();
    if let Some(g) = geometry {
        fs::write(cls.join("geometry"), g).unwrap();
    }
    if let Some(r) = raw {
        fs::write(devdir.join("fb"), r).unwrap();
    }
    root
}

fn geometry() -> String {
    format!("{W} {H} {STRIDE} xrgb8888\n")
}

/// fbcheck with this machine root and instance.
fn fb(root: &Path, instance: &str, args: &[&str]) -> (i32, String, String) {
    std::env::set_var("BERINGIA_TEST_SYSROOT", root);
    std::env::set_var("BERINGIA_INSTANCE", instance);
    run(main, args)
}

fn grab_fake(base: &Path, raw: &[u8]) -> (i32, String, String) {
    let root = sysroot(Some(raw), Some(&geometry()), 0);
    fb(&root, "", &["grab", base.to_str().unwrap()])
}

#[test]
fn grab_writes_only_a_lossless_png() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let d = dir("fbcheck");
    let raw = framebuffer(base_colours, 0);
    assert_eq!(grab_fake(&d.join("desktop"), &raw), (0, "4x4\n".into(), String::new()));
    let names: Vec<_> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["desktop.png"]);
    let mut want = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let p = &raw[y * STRIDE + 4 * x..][..4];
            want.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    assert_eq!(
        beringia_shots::png_read(&d.join("desktop.png")).unwrap(),
        (W as u32, H as u32, want)
    );
}

#[test]
fn colours_and_changed_read_the_png() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let d = dir("fbcheck");
    let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
    grab_fake(&a, &framebuffer(base_colours, 0));
    grab_fake(&b, &framebuffer(base_colours, 100)); // only the X bytes differ
    grab_fake(
        &c,
        &framebuffer(
            |x, y| {
                if (x, y) == (3, 3) {
                    (1, 2, 3)
                } else {
                    base_colours(x, y)
                }
            },
            0,
        ),
    );
    let (a, b, c) = (a.to_str().unwrap(), b.to_str().unwrap(), c.to_str().unwrap());
    let ok = |s: &str| (0, format!("{s}\n"), String::new());
    assert_eq!(run(main, &["colours", a]), ok("3"));
    assert_eq!(run(main, &["colours", a, "0", "0", "0.5", "0.5"]), ok("1")); // the top-left 2x2: (0,0) only
    assert_eq!(run(main, &["changed", a, b, "0", "0", "1", "1"]), ok("0.000"));
    assert_eq!(run(main, &["changed", a, c, "0", "0", "1", "1"]), ok("0.062")); // 1/16
    assert_eq!(run(main, &["changed", a, c, "0", "0", "0.5", "0.5"]), ok("0.000"));
    // no box: the whole screen; extra arguments past the box are not looked at
    assert_eq!(run(main, &["changed", a, c]), ok("0.062"));
    assert_eq!(run(main, &["colours", a, "0", "0", "1", "1", "junk"]), ok("3"));
    // a negative corner counts from the end, as Python's slices did
    assert_eq!(run(main, &["colours", a, "-0.5", "0", "1", "1"]), ok("2"));
}

#[test]
fn the_instance_and_the_framebuffer() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let d = dir("fbcheck");
    let out = d.join("x");
    let out = out.to_str().unwrap();
    let raw = framebuffer(base_colours, 0);
    // instance 1's device, instance 0's under /dev/beringia/0/fb; 00 is instance 0
    let one = sysroot(Some(&raw), Some(&geometry()), 1);
    assert_eq!(fb(&one, "1", &["grab", out]).0, 0);
    assert_eq!(fb(&one, "01", &["grab", out]).0, 0);
    let zero = sysroot(Some(&raw), Some(&geometry()), 0);
    assert_eq!(fb(&zero, "00", &["grab", out]).0, 0);
    // a bad instance stops any command, as fbshot.py's import did
    assert_eq!(
        fb(&zero, "x", &["colours", out]),
        (1, String::new(), "not an instance number: x\n".into())
    );
    assert_eq!(fb(&zero, "-1", &["grab", out]).2, "not an instance number: -1\n");
    // the framebuffer's faults
    let r = fb(&sysroot(Some(&raw), None, 0), "", &["grab", out]);
    assert_eq!(
        r,
        (
            1,
            String::new(),
            "fbcheck: [Errno 2] No such file or directory: '/sys/class/beringia/beringia0-fb/geometry'\n".into()
        )
    );
    let r = fb(&sysroot(Some(&raw), Some("4 4 20 rgb565\n"), 0), "", &["grab", out]);
    assert_eq!(r.2, "unsupported pixel format rgb565\n");
    let r = fb(&sysroot(Some(&raw), Some("4 4 20\n"), 0), "", &["grab", out]);
    assert_eq!(r.2, "fbcheck: not enough values to unpack (expected 4, got 3)\n");
    let r = fb(&sysroot(Some(&raw[..50]), Some(&geometry()), 0), "", &["grab", out]);
    assert_eq!((r.0, r.2.as_str()), (1, "short read from /dev/beringia/0/fb\n"));
    let r = fb(&sysroot(None, Some(&geometry()), 0), "", &["grab", out]);
    assert_eq!(
        r.2,
        "fbcheck: [Errno 2] No such file or directory: '/dev/beringia/0/fb'\n"
    );
    std::env::remove_var("BERINGIA_TEST_SYSROOT");
    std::env::remove_var("BERINGIA_INSTANCE");
}

#[test]
fn errors_in_the_pythons_words() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::remove_var("BERINGIA_INSTANCE");
    let d = dir("fbcheck");
    let a = d.join("a");
    let small = d.join("small");
    beringia_shots::png_write(&d.join("small.png"), &[0; 16], 2, 2, 8).unwrap();
    let root = sysroot(Some(&framebuffer(base_colours, 0)), Some(&geometry()), 0);
    fb(&root, "", &["grab", a.to_str().unwrap()]);
    std::env::remove_var("BERINGIA_TEST_SYSROOT");
    let (a, small) = (a.to_str().unwrap(), small.to_str().unwrap());
    let fail = |s: &str| (1, String::new(), format!("{s}\n"));
    assert_eq!(
        run(main, &[]).2,
        "usage: beringia check fbcheck grab OUT | colours OUT [X Y W H] | changed A B X Y W H\n"
    );
    assert_eq!(run(main, &["grab"]).0, 1);
    assert_eq!(run(main, &["paint", a]), fail("unknown command paint"));
    assert_eq!(run(main, &["colours", a, "0.5", "0", "0", "1"]), fail("empty region"));
    assert_eq!(
        run(main, &["colours", a, "0", "0", "1"]),
        fail("fbcheck: not enough values to unpack (expected 4, got 3)")
    );
    assert_eq!(
        run(main, &["colours", a, "x", "0", "1", "1"]),
        fail("fbcheck: could not convert string to float: 'x'")
    );
    assert_eq!(
        run(main, &["colours", a, "nan", "0", "1", "1"]),
        fail("fbcheck: cannot convert float NaN to integer")
    );
    assert_eq!(run(main, &["changed", a]), fail("fbcheck: list index out of range"));
    assert_eq!(
        run(main, &["changed", a, small, "0", "0", "1", "1"]),
        fail("the frames differ in size: 4x4 and 2x2")
    );
    let gone = d.join("gone");
    assert_eq!(
        run(main, &["colours", gone.to_str().unwrap()]),
        fail(&format!(
            "fbcheck: [Errno 2] No such file or directory: '{}.png'",
            gone.display()
        ))
    );
}
