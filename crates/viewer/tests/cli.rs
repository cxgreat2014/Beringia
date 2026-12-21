// SPDX-License-Identifier: GPL-2.0-only
//! beringia-viewer as a script calls it, without a window: its options, the devices each instance gives, `--bench` on
//! synthetic framebuffers under BERINGIA_TEST_SYSROOT, and the messages and exit statuses of tools/input/viewer.py
//! (where it stopped with a traceback: `beringia-viewer: <message>`, exit 1).
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_beringia-viewer");

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Root {
        let p = std::env::temp_dir().join(format!("beringia-viewer-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("dev")).unwrap();
        Root(p)
    }

    /// Instance `id`'s framebuffer: its geometry file (None: none) and pixels (None: no device).
    fn fb(self, id: u32, geometry: Option<&[u8]>, pixels: Option<&[u8]>) -> Root {
        if let Some(g) = geometry {
            let d = self.0.join(format!("sys/class/beringia/beringia{id}-fb"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("geometry"), g).unwrap();
        }
        if let Some(p) = pixels {
            let d = self.0.join(format!("dev/beringia/{id}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("fb"), p).unwrap();
        }
        self
    }

    fn input(self, rel: &str) -> Root {
        let p = self.0.join("dev").join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, b"").unwrap();
        self
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(root: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut c = Command::new(BIN);
    c.args(args)
        .env("BERINGIA_TEST_SYSROOT", root)
        .env_remove("BERINGIA_INSTANCE")
        .env_remove("BERINGIA_INPUT_DEV")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET");
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8(o.stdout).unwrap(),
        String::from_utf8(o.stderr).unwrap(),
    )
}

/// A 4x3 framebuffer, 16 bytes a row.
fn ok(name: &str) -> Root {
    Root::new(name).fb(0, Some(b"4 3 16 xrgb8888\n"), Some(&[7u8; 48]))
}

const USAGE: &str = "usage: beringia-viewer [-h] [--fps FPS] [--scale SCALE] [--view-only]
                       [--bench N] [--instance N]
";

/// "WxH: X ms per frame (Y fps possible)", its numbers masked.
fn bench_line(out: &str) -> String {
    let (size, rest) = out.trim_end().split_once(": ").unwrap();
    let (ms, rest) = rest.split_once(" ms per frame (").unwrap();
    let fps = rest.strip_suffix(" fps possible)").unwrap();
    for n in [ms, fps] {
        let (_, frac) = n.split_once('.').unwrap();
        assert_eq!(frac.len(), 1, "{out}");
        n.parse::<f64>().unwrap();
    }
    format!("{size}: T ms per frame (F fps possible)\n")
}

#[test]
fn bench_times_the_grabs() {
    let r = ok("bench");
    let (code, out, err) = run(&r.0, &["--bench", "3"], &[]);
    assert_eq!(
        (code, bench_line(&out), err.as_str()),
        (0, "4x3: T ms per frame (F fps possible)\n".into(), "")
    );
    // a negative count: no grab, a negative time, as the script printed it
    let (code, out, _) = run(&r.0, &["--bench", "-2"], &[]);
    assert_eq!(code, 0);
    assert!(out.starts_with("4x3: -0.0 ms per frame (-"), "{out}");
    let (code, out, _) = run(&r.0, &["--bench=1", "--scale=2", "--fps=30", "--view-only"], &[]);
    assert_eq!(
        (code, bench_line(&out)),
        (0, "4x3: T ms per frame (F fps possible)\n".into())
    );
}

#[test]
fn help_and_usage_errors_are_argparses() {
    let r = ok("opts");
    let (code, out, err) = run(&r.0, &["-h"], &[]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.starts_with(USAGE) && out.contains("\n  --bench N      time N frame conversions without a window\n"));
    for (args, msg) in [
        (&["--fps", "x"][..], "argument --fps: invalid float value: 'x'"),
        (&["--bench", "1.5"], "argument --bench: invalid int value: '1.5'"),
        (
            &["--bench", "x", "--fps", "y"],
            "argument --bench: invalid int value: 'x'",
        ),
        (&["--instance"], "argument --instance: expected one argument"),
        (&["--nope"], "unrecognized arguments: --nope"),
        (&["--scale", "0", "--bench", "1"], "--scale and --fps must be positive"),
        (&["--fps=-inf", "--bench", "1"], "--scale and --fps must be positive"),
        (
            &["--fps", "-inf", "--bench", "1"],
            "argument --fps: expected one argument",
        ),
    ] {
        let (code, out, err) = run(&r.0, args, &[]);
        assert_eq!(
            (code, out.as_str(), err),
            (2, "", format!("{USAGE}beringia-viewer: error: {msg}\n")),
            "{args:?}"
        );
    }
    // NaN is not <= 0: it passes, as it did
    assert_eq!(run(&r.0, &["--fps", "nan", "--bench", "1"], &[]).0, 0);
}

#[test]
fn instances_and_their_devices() {
    let r = Root::new("inst")
        .fb(0, Some(b"1 1 4 xrgb8888"), Some(&[0; 4]))
        .fb(1, Some(b"2 1 8 xrgb8888"), Some(&[0; 8]))
        .fb(12, Some(b"3 1 12 xrgb8888"), Some(&[0; 12]));
    let size = |args: &[&str], env: &[(&str, &str)]| {
        let (code, out, err) = run(&r.0, args, env);
        (code, out.split(':').next().unwrap_or("").to_string(), err)
    };
    let ok = |s: &str| (0, s.to_string(), String::new());
    assert_eq!(size(&["--bench", "1"], &[]), ok("1x1"));
    assert_eq!(size(&["--bench", "1"], &[("BERINGIA_INSTANCE", "01")]), ok("2x1"));
    assert_eq!(size(&["--bench", "1"], &[("BERINGIA_INSTANCE", "00")]), ok("1x1"));
    assert_eq!(size(&["--instance", "12", "--bench", "1"], &[]), ok("3x1"));
    assert_eq!(
        size(&["--instance", "0", "--bench", "1"], &[("BERINGIA_INSTANCE", "1")]),
        ok("1x1")
    );
    // the script's own messages, without its name: a bad $BERINGIA_INSTANCE stops even -h
    let bad = |n: &str| (1, String::new(), format!("not an instance number: {n}\n"));
    assert_eq!(size(&["-h"], &[("BERINGIA_INSTANCE", "x")]), bad("x"));
    assert_eq!(
        size(&["--instance", "1", "--bench", "1"], &[("BERINGIA_INSTANCE", "-1")]),
        bad("-1")
    );
    assert_eq!(size(&["--instance", "x", "--bench", "1"], &[]), bad("x"));
    // the number before the other checks
    assert_eq!(size(&["--instance", "x", "--scale", "0"], &[]), bad("x"));
    let (code, _, err) = run(&r.0, &["--instance", "2", "--bench", "1"], &[]);
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "beringia-viewer: [Errno 2] No such file or directory: '/sys/class/beringia/beringia2-fb/geometry'\n"
        )
    );
}

#[test]
fn the_geometry_and_the_device_as_the_script_read_them() {
    let named = |m: &str| (1, String::new(), format!("beringia-viewer: {m}\n"));
    for (name, geometry, pixels, want) in [
        (
            "missing",
            None,
            Some(&[0u8; 48][..]),
            named("[Errno 2] No such file or directory: '/sys/class/beringia/beringia0-fb/geometry'"),
        ),
        (
            "empty",
            Some(&b""[..]),
            Some(&[0; 48][..]),
            named("not enough values to unpack (expected 4, got 0)"),
        ),
        (
            "5 fields",
            Some(b"4 3 16 xrgb8888 x"),
            Some(&[0; 48]),
            named("too many values to unpack (expected 4)"),
        ),
        (
            "rgb565",
            Some(b"x 3 8 rgb565\n"),
            Some(&[0; 48]),
            (1, String::new(), "unsupported pixel format rgb565\n".into()),
        ),
        (
            "not a number",
            Some(b"4 3 1.5 xrgb8888"),
            Some(&[0; 48]),
            named("invalid literal for int() with base 10: '1.5'"),
        ),
        (
            "not utf-8",
            Some(b"4 3 16 xrgb8888\xff"),
            Some(&[0; 48]),
            named("'utf-8' codec can't decode byte 0xff in position 15: invalid start byte"),
        ),
        (
            "negative",
            Some(b"4 -3 16 xrgb8888"),
            Some(&[0; 48]),
            named("negative count"),
        ),
        (
            "huge",
            Some(b"1 1 100000000000000000000000 xrgb8888"),
            Some(&[0; 48]),
            named("cannot fit 'int' into an index-sized integer"),
        ),
        (
            "short stride",
            Some(b"2 2 4 xrgb8888"),
            Some(&[0; 8]),
            named("attempt to assign bytes of size 3 to extended slice of size 4"),
        ),
        (
            "no device",
            Some(b"4 3 16 xrgb8888"),
            None,
            named("[Errno 2] No such file or directory: '/dev/beringia/0/fb'"),
        ),
        (
            "short",
            Some(b"4 3 16 xrgb8888"),
            Some(&[0; 47]),
            (1, String::new(), "short read from /dev/beringia/0/fb\n".into()),
        ),
        (
            "unicode digits and spaces",
            Some("\u{664}\u{a0}3\t+1_6 xrgb8888\r\n".as_bytes()),
            Some(&[0; 48]),
            (0, "4x3".into(), String::new()),
        ),
        (
            "zero",
            Some(b"0 0 0 xrgb8888"),
            Some(&[]),
            (0, "0x0".into(), String::new()),
        ),
    ] {
        let r = Root::new(name).fb(0, geometry, pixels);
        let (code, out, err) = run(&r.0, &["--bench", "2"], &[]);
        assert_eq!(
            (code, out.split(':').next().unwrap_or("").to_string(), err),
            want,
            "{name}"
        );
    }
}

#[test]
fn the_window_opens_its_devices_before_the_display() {
    let r = ok("window");
    // input on: the device first
    let (code, _, err) = run(&r.0, &[], &[]);
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "beringia-viewer: [Errno 2] No such file or directory: '/dev/beringia/0/input'\n"
        )
    );
    let (code, _, err) = run(&r.0, &["--bench", "0"], &[("BERINGIA_INPUT_DEV", "/dev/other")]);
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "beringia-viewer: [Errno 2] No such file or directory: '/dev/other'\n"
        ),
        "--bench 0 is the window"
    );
    // $BERINGIA_INPUT_DEV is not an instance's: --instance takes its own
    let r = ok("window1")
        .fb(1, Some(b"4 3 16 xrgb8888\n"), Some(&[7u8; 48]))
        .input("beringia/0/input");
    let (code, _, err) = run(
        &r.0,
        &["--instance", "1"],
        &[("BERINGIA_INPUT_DEV", "/dev/beringia/0/input")],
    );
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "beringia-viewer: [Errno 2] No such file or directory: '/dev/beringia/1/input'\n"
        )
    );
    // then the scale and the rate, then the display (here none)
    let (code, _, err) = run(&r.0, &["--view-only", "--scale", "nan"], &[]);
    assert_eq!(
        (code, err.as_str()),
        (1, "beringia-viewer: cannot convert float NaN to integer\n")
    );
    let (code, _, err) = run(&r.0, &["--view-only", "--scale", "1e9"], &[]);
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "beringia-viewer: a window of 4000000000x3000000000 pixels cannot be made\n"
        )
    );
    let (code, _, err) = run(&r.0, &["--view-only"], &[]);
    assert_eq!(code, 1);
    assert!(err.starts_with("beringia-viewer: ") && err.contains("DISPLAY"), "{err}");
    assert!(!err.contains(".rs:"), "no place in winit's source: {err}");
}
