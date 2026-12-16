// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check display-write-check`: the cases of tests/tools/test_display_write_check.py, then the branches it
//! left out and the command's output.
mod common;

use std::path::{Path, PathBuf};

use beringia_checks::display_write_check::{check, main, MIN_FPS};
use common::{dir, put, run};

const RING_OK: &str = "[1] ring 1 (display): 2105 sent, 2105 answers, 2105 shown, 0 unknown, 0 dropped, 0 bad, \
0 seq_gaps, 0 seq_gap_events, 0 seq_repeats, 0 seq_out_of_order, seed_eq 0, seed_lt 0, \
seed_none 0, pending_held 0, pending_shown 5, pending_dropped 0\n";
// The serving process prints a FRAME line every second from the first present; its pending counters start at 0, so
// the ring line's cumulative value is not the first match in a real gpud.log.
const FRAME_ZERO: &str = "[1] FRAME ring=1 seq=1 sid=1 seed=0x1 guest_ns=1 recv_ns=2 done_ns=3 \
sent=1 answers=1 shown=0 unknown=0 dropped=0 bad=0 pending_held=0 pending_shown=0 pending_dropped=0\n";
// the window's log: its per-second lines (--fps), then its last line (crates/windows/src/fps.rs)
const VIEWER: &str = "beringia-windows: 40.0 fps\nberingia-windows: 3875 frames in 322.9 s: 12.0 fps\n";
const BASELINE_VIEWER: &str = "beringia-windows: 40.0 fps\nberingia-windows: 2375 frames in 322.9 s: 7.4 fps\n";

fn evidence(ring: &str, viewer: &str, markers: &[&str]) -> PathBuf {
    let d = dir("z1");
    put(
        &d,
        &[
            ("gpud-acceptance.log", Some(ring)),
            ("windows-acceptance.log", Some(viewer)),
        ],
    );
    for m in markers {
        put(&d, &[(m, Some("recorded\n"))]);
    }
    d
}

fn verdict(d: &Path, injected: bool) -> (&'static str, Vec<String>) {
    check(d, MIN_FPS, injected).unwrap()
}

#[test]
fn clean_evidence_passes() {
    let (v, r) = verdict(&evidence(RING_OK, VIEWER, &[]), false);
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn pending_shown_uses_the_last_sample() {
    let (v, r) = verdict(&evidence(&format!("{FRAME_ZERO}{RING_OK}"), VIEWER, &[]), false);
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn baseline_viewer_rate_is_pending() {
    let (v, r) = verdict(&evidence(RING_OK, BASELINE_VIEWER, &[]), false);
    assert_eq!(v, "PENDING");
    assert!(r.iter().any(|r| r.contains("window")));
}

#[test]
fn unknown_surface_is_pending() {
    let (v, r) = verdict(
        &evidence(&RING_OK.replace("0 unknown", "1 unknown"), VIEWER, &[]),
        false,
    );
    assert_eq!(v, "PENDING");
    assert!(r.iter().any(|r| r.contains("unknown")));
}

#[test]
fn no_pending_shown_is_pending() {
    let (v, r) = verdict(
        &evidence(&RING_OK.replace("pending_shown 5", "pending_shown 0"), VIEWER, &[]),
        false,
    );
    assert_eq!(v, "PENDING");
    assert!(r.iter().any(|r| r.contains("pending_shown")));
}

#[test]
fn slow_viewer_is_pending() {
    let (v, r) = verdict(
        &evidence(RING_OK, "beringia-windows: 100 frames in 20.0 s: 5.0 fps\n", &[]),
        false,
    );
    assert_eq!(v, "PENDING");
    assert!(r.iter().any(|r| r.contains("window")));
}

#[test]
fn noise_marker_is_pending() {
    let (v, r) = verdict(&evidence(RING_OK, VIEWER, &["noise.txt"]), false);
    assert_eq!(v, "PENDING");
    assert!(r.iter().any(|r| r.contains("noise")));
}

#[test]
fn missing_ring_line_is_pending() {
    let (v, r) = verdict(&evidence("nothing here\n", VIEWER, &[]), false);
    assert_eq!(v, "PENDING");
    assert!(r.iter().any(|r| r.contains("display ring")));
}

fn injected_ring() -> String {
    RING_OK
        .replace("0 dropped", "1 dropped")
        .replace("pending_shown 5", "pending_shown 0")
}

#[test]
fn injected_drop_passes_with_the_injected_flag() {
    let (v, r) = verdict(&evidence(&injected_ring(), BASELINE_VIEWER, &[]), true);
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn injected_evidence_fails_the_normal_gate() {
    let (v, _) = verdict(&evidence(&injected_ring(), BASELINE_VIEWER, &[]), false);
    assert_eq!(v, "PENDING");
}

// ---- the branches the Python test left out ----

#[test]
fn every_reason_in_order() {
    let ring = RING_OK
        .replace("0 unknown", "2 unknown")
        .replace("0 seq_gaps", "3 seq_gaps")
        .replace("0 dropped", "4 dropped")
        .replace("pending_shown 5", "pending_shown 0");
    let d = evidence(&ring, BASELINE_VIEWER, &["noise.txt", "stale.txt"]);
    assert_eq!(
        verdict(&d, false).1,
        [
            "ring: unknown=2",
            "ring: seq_gaps=3",
            "ring: dropped=4",
            "pending_shown is 0 (the ACK path was not exercised)",
            "window 7.4 fps below 11.1",
            "noise.txt recorded",
            "stale.txt recorded",
        ]
    );
}

#[test]
fn an_injected_run_needs_a_drop_and_ignores_the_window() {
    let d = evidence(RING_OK, "no frame-count line\n", &[]);
    assert_eq!(
        verdict(&d, true).1,
        ["injected run: no dropped frame (the delay path was not exercised)"]
    );
    // pending_dropped counts too, its last value (with or without the =)
    let ring = format!("{RING_OK}pending_dropped = 2\n");
    assert_eq!(verdict(&evidence(&ring, "", &[]), true).0, "PASS");
}

#[test]
fn logs_are_found_by_name() {
    let d = dir("names");
    put(&d, &[("gpud.log", Some(RING_OK)), ("viewer.log", Some(VIEWER))]);
    assert_eq!(verdict(&d, false).0, "PASS");
    // gpud-*.log before gpud.log, the first readable by name
    put(&d, &[("gpud-a.log", None), ("gpud-b.log", Some("nothing\n"))]);
    assert_eq!(verdict(&d, false).1, ["gpud's log: no display ring line"]);
    let d = dir("none");
    assert_eq!(
        verdict(&d, false).1,
        [
            "gpud's log: no display ring line",
            "the window's log: no frame-count line"
        ]
    );
}

#[test]
fn the_last_ring_line_counts() {
    let ring = format!("{}{RING_OK}", RING_OK.replace("0 unknown", "3 unknown"));
    assert_eq!(verdict(&evidence(&ring, VIEWER, &[]), false).0, "PASS");
}

#[test]
fn the_command_takes_the_minimum_rate() {
    let d = evidence(RING_OK, VIEWER, &[]);
    let ev = d.to_str().unwrap();
    assert_eq!(run(main, &["--evidence", ev]), (0, "PASS\n".into(), String::new()));
    assert_eq!(
        run(main, &["--evidence", ev, "--min-fps", "20"]),
        (2, "PENDING\nwindow 12.0 fps below 20.0\n".into(), String::new())
    );
    assert_eq!(run(main, &["--evidence", ev, "--min=1e1"]).0, 0);
    let (code, _, err) = run(main, &["--evidence", ev, "--min-fps", "x"]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: argument --min-fps: invalid float value: 'x'\n"),
        "{err}"
    );
    // the bad number is found before the missing --evidence, as argparse found it
    let (_, _, err) = run(main, &["--min-fps", "x"]);
    assert!(err.ends_with("invalid float value: 'x'\n"), "{err}");
}

#[test]
fn a_rate_that_is_no_number_stops_with_a_message() {
    let d = evidence(RING_OK, "1 frames in 1.0 s: 1.2.3 fps\n", &[]);
    assert_eq!(
        run(main, &["--evidence", d.to_str().unwrap()]),
        (
            1,
            String::new(),
            "display-write-check: could not convert string to float: '1.2.3'\n".into()
        )
    );
}
