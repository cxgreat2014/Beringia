// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check readback-ab`: the cases of tests/tools/test_readback_ab.py, then the branches it left out and the
//! command's output.
mod common;

use std::fs;
use std::path::PathBuf;

use beringia_checks::readback_ab::{main, side, Side};
use common::{dir, put, run};

fn summary(frames: u32, idle: u32, avg: &str) -> String {
    format!(
        "capture-probe: SUMMARY frames={frames} complete={frames} idle={idle} blank=0 started=0 stopped=0 other=0 \
         seed_changes=300 no_surface=0 lock_failed=0 avg_fps={avg} best_fps=12.0 last_dirty=2 stoppedWithError=0\n"
    )
}

fn xcm(n: u32, mean: &str) -> String {
    format!(
        "2026-12-05 10:00:43.123456-0800 0x1 Error 0x0 139 0 WindowServer: (XnuCpuMetal) XCM PERF get_bytes \
         n={n} mean={mean} ms p50<private> p95<private> p99<private> max=30.000 ms bins=0,0,0,0,0,0,1,2,3\n"
    )
}

/// make_evidence(): idle=0, so the rate is avg_fps.
fn evidence(rate: f64, get_bytes: f64, readback: f64) -> PathBuf {
    let d = dir("ab");
    let frames = (rate * 60.0) as u32;
    let probe = format!(
        "capture-probe: pid=1 user=501 exe=x seconds=60 fps=120\n{}",
        summary(frames, 0, &format!("{rate:.1}"))
    );
    put(
        &d,
        &[
            ("probe2.log", Some(&probe)),
            ("xcm-perf.log", Some(&xcm(100, &format!("{get_bytes:.3}")))),
            (
                "gpud.log",
                Some(&format!("[1] BUDGET readback n=10 mean={readback:.3} ms\n")),
            ),
        ],
    );
    d
}

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-7)
}

#[test]
fn compare_reports_both_sides() {
    let off = side(&evidence(9.0, 10.0, 9.5)).unwrap();
    let on = side(&evidence(10.5, 8.0, 7.5)).unwrap();
    assert!(close(off.rate, 9.0) && close(on.rate, 10.5), "{off:?} {on:?}");
    assert!(close(off.get_bytes_ms, 10.0) && close(on.get_bytes_ms, 8.0));
    assert!(close(off.readback_ms, 9.5) && close(on.readback_ms, 7.5));
}

#[test]
fn compare_reads_the_switch_state() {
    let (off, on) = (evidence(9.0, 10.0, 9.5), evidence(10.5, 8.0, 7.5));
    fs::write(off.join("summary.txt"), "read_whole=0\n").unwrap();
    fs::write(on.join("summary.txt"), "read_whole=1\n").unwrap();
    assert_eq!(side(&off).unwrap().read_whole, Some(0));
    assert_eq!(side(&on).unwrap().read_whole, Some(1));
}

#[test]
fn missing_files_degrade_to_none() {
    assert_eq!(side(&dir("empty")).unwrap(), Side::default());
}

// ---- the branches the Python test left out ----

#[test]
fn probe1_stands_in_for_a_probe2_without_a_summary() {
    let d = dir("fallback");
    put(
        &d,
        &[
            ("probe2.log", Some("no summary\n")),
            ("probe1.log", Some(&summary(600, 60, "10.0"))),
        ],
    );
    assert!(close(side(&d).unwrap().rate, 9.0));
    // no frames is no rate either
    put(
        &d,
        &[("probe2.log", Some(&summary(0, 0, "0.0"))), ("probe1.log", Some("x\n"))],
    );
    assert_eq!(side(&d).unwrap().rate, None);
    // a directory is not a file
    let d = dir("dirs");
    put(
        &d,
        &[
            ("probe2.log", None),
            ("gpud.log", None),
            ("xcm-perf.log", None),
            ("summary.txt", None),
        ],
    );
    assert_eq!(side(&d).unwrap(), Side::default());
}

#[test]
fn get_bytes_is_weighted_by_n() {
    let d = dir("xcm");
    let text = xcm(3, "1.5") + &xcm(7, "2.25") + &xcm(1, "0.1");
    put(&d, &[("xcm-perf.log", Some(&text))]);
    assert!(close(side(&d).unwrap().get_bytes_ms, (4.5 + 15.75 + 0.1) / 11.0));
    put(&d, &[("xcm-perf.log", Some(&xcm(0, "5.0")))]);
    assert_eq!(side(&d).unwrap().get_bytes_ms, None);
}

#[test]
fn read_whole_must_begin_a_line_and_be_0_or_1() {
    let d = dir("switch");
    for (text, want) in [
        ("x\nread_whole=1 more\n", Some(1)),
        ("read_whole=2\n", None),
        (" read_whole=1\n", None),
        ("read_whole=0\r\n", Some(0)),
    ] {
        put(&d, &[("summary.txt", Some(text))]);
        assert_eq!(side(&d).unwrap().read_whole, want, "{text:?}");
    }
}

#[test]
fn the_command_prints_both_sides() {
    let (off, on) = (evidence(9.0, 10.0, 9.5), evidence(10.5, 8.0, 7.5));
    fs::write(off.join("summary.txt"), "read_whole=1\n").unwrap();
    fs::write(on.join("summary.txt"), "read_whole=1\n").unwrap();
    let (code, out, err) = run(main, &["--off", off.to_str().unwrap(), "--on", on.to_str().unwrap()]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "probe rate: off 9.00 -> on 10.50 (fps)
get_bytes:  off 10.00 -> on 8.00 (ms)
readback:   off 9.50 -> on 7.50 (ms)
read_whole: off 1 -> on 1
warning: both sides have the same read_whole state
"
    );
    let empty = dir("e");
    let (code, out, _) = run(
        main,
        &["--off", empty.to_str().unwrap(), "--on", empty.to_str().unwrap()],
    );
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "probe rate: off n/a -> on n/a (fps)
get_bytes:  off n/a -> on n/a (ms)
readback:   off n/a -> on n/a (ms)
read_whole: off n/a -> on n/a
"
    );
}

#[test]
fn a_number_that_is_no_number_stops_with_a_message() {
    let d = dir("bad");
    put(&d, &[("xcm-perf.log", Some(&xcm(3, "1.2.3")))]);
    let (code, out, err) = run(main, &["--off", d.to_str().unwrap(), "--on", d.to_str().unwrap()]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(err, "readback-ab: could not convert string to float: '1.2.3'\n");
}

#[test]
fn both_sides_are_required() {
    let (code, _, err) = run(main, &[]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: the following arguments are required: --off, --on\n"),
        "{err}"
    );
    let (code, _, err) = run(main, &["--o", "x"]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: ambiguous option: --o could match --off, --on\n"),
        "{err}"
    );
}
