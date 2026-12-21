// SPDX-License-Identifier: GPL-2.0-only
//! tests/stress/desktop-30min.sh's screen sample (screen_sample), without a framebuffer (was
//! tests/tools/test_stress_screen.py).
//!
//! The function is taken out of the script as it is and run in bash with this crate's `beringia check fbcheck` behind
//! `fb`, on a fake framebuffer: files under a machine root of the test's (BERINGIA_TEST_SYSROOT: /dev/beringia-fb and
//! its geometry; no device file: the grab fails). This is what the monitor does every minute, so a sampler that looks
//! for files fbcheck does not write (the .raw and .geom it wrote before ff42829) shows here as every sample "first".
//! That the summary takes these samples is crates/cli/src/debug/stress_summary.rs's test (beringia debug
//! stress-summary).
#![cfg(unix)]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const W: usize = 8;
const H: usize = 4;
/// A pixel of row padding.
const STRIDE: usize = 36;

/// XRGB8888 (B, G, R, X), STRIDE apart; every pixel `colour` (r, g, b), the X byte `x_byte`.
fn frame(colour: (u8, u8, u8), x_byte: u8) -> Vec<u8> {
    let mut raw = vec![0xee; STRIDE * H];
    let (r, g, b) = colour;
    for y in 0..H {
        for x in 0..W {
            raw[y * STRIDE + 4 * x..y * STRIDE + 4 * x + 4].copy_from_slice(&[b, g, r, x_byte]);
        }
    }
    raw
}

/// gt() and screen_sample() as the script has them.
fn script_functions() -> String {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/stress/desktop-30min.sh");
    let text = fs::read_to_string(&script).unwrap();
    let gt = text
        .lines()
        .find(|l| l.starts_with("gt() {"))
        .unwrap_or_else(|| panic!("{}: no gt()", script.display()));
    let start = text
        .find("\nscreen_sample() {")
        .unwrap_or_else(|| panic!("{}: no screen_sample()", script.display()))
        + 1;
    let end = start + text[start..].find("\n}\n").expect("screen_sample's end") + 2;
    format!("{gt}\n{}\n", &text[start..end])
}

/// steps: (t, a frame, or None for a failed grab); the $fbres of each, in order, and what bash wrote to stderr.
fn sample(tmp: &Path, frames: &Path, steps: &[(u32, Option<Vec<u8>>)]) -> (Vec<String>, String) {
    let mut lines = vec![
        "set -u".to_string(),
        "fb() { \"$BERINGIA_CLI\" check fbcheck \"$@\"; }".to_string(),
        script_functions(),
        "lpng=-1000 fbres=".to_string(),
    ];
    for (i, (t, raw)) in steps.iter().enumerate() {
        let root = tmp.join(format!("root{i}"));
        fs::create_dir_all(root.join("sys/class/beringia/beringia0-fb")).unwrap();
        fs::create_dir_all(root.join("dev/beringia/0")).unwrap();
        fs::write(
            root.join("sys/class/beringia/beringia0-fb/geometry"),
            format!("{W} {H} {STRIDE} xrgb8888\n"),
        )
        .unwrap();
        if let Some(raw) = raw {
            fs::write(root.join("dev/beringia/0/fb"), raw).unwrap();
        }
        lines.push(format!(
            "BERINGIA_TEST_SYSROOT={} screen_sample \"$DIR\" {t}; echo \"$fbres\"",
            root.display()
        ));
    }
    let o = Command::new("bash")
        .arg("-c")
        .arg(lines.join("\n"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("BERINGIA_CLI", env!("CARGO_BIN_EXE_beringia"))
        .env("DIR", frames)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    let out = String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .map(String::from)
        .collect();
    (out, err)
}

#[test]
fn samples_against_fbchecks_png() {
    let tmp: PathBuf = std::env::temp_dir().join(format!("beringia-stress-screen-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let frames = tmp.join("frames");
    fs::create_dir_all(&frames).unwrap();
    let (grey, white) = (frame((90, 90, 90), 0), frame((255, 255, 255), 0));
    let (got, err) = sample(
        &tmp,
        &frames,
        &[
            (0, Some(grey.clone())),
            (60, Some(grey)),
            (120, Some(white)),
            (320, Some(frame((255, 255, 255), 7))),
            (380, None),
        ],
    );
    assert_eq!(got[0], "first");
    assert_eq!(got[1], "same", "the same screen twice");
    let changed = got[2].strip_prefix("changed:").unwrap_or_else(|| panic!("{}", got[2]));
    assert_eq!(changed.parse::<f64>().unwrap(), 1.0, "{}", got[2]);
    assert_eq!(got[3], "same", "only the unused fourth byte differs");
    assert_eq!(got[4], "no-grab");
    assert_eq!(err, "", "the sampler moves or reads files fbcheck did not write");
    // the last sample kept for the next one, a copy at 0 and at 320 (five minutes apart), nothing else
    let mut names: Vec<String> = fs::read_dir(&frames)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["prev.png", "t0000.png", "t0320.png"]);
    let _ = fs::remove_dir_all(&tmp);
}
