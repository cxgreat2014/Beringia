// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check display-check`: the cases of tests/tools/test_display_check.py, then the branches it left out and
//! the command's output.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use beringia_checks::display_check::{check_evidence, main};
use common::{dir, put, run};

const PASS_A: &str = "capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=31 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=aa dirty=1 lock=0
capture-probe: SUMMARY frames=3333 complete=3311 idle=22 blank=0 started=0 stopped=0 other=0 seed_changes=2442 no_surface=22 lock_failed=0 avg_fps=55.4 best_fps=111.9 last_dirty=1 stoppedWithError=0
";

const TIMEOUT_A: &str = "capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=30 owner='redwindow' title='' 640x400
capture-probe: startCapture failed: timed out after 2 attempts
";

const SLOW_B: &str = "capture-probe: pid=1 user=501 exe=x seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=39 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=bb dirty=1 lock=0
capture-probe: SUMMARY frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404 no_surface=0 lock_failed=0 avg_fps=13.4 best_fps=18.2 last_dirty=2 stoppedWithError=0
";

const EVENTS: &str =
    "redwindow: resized to 800x500 at 45s;redwindow: shown (ordered front) at 60s;redwindow: closed at 85s;";

const REDWINDOW_LOG: &str = "redwindow: resized to 800x500 at 45s
redwindow: hidden (ordered out) at 55s
redwindow: shown (ordered front) at 60s
redwindow: closed at 85s
";

const TCCD_FAILED: &str = "Password:Could not find service \"com.apple.tccd\" in domain for system\n";

const RELAY_READY: &str = "09:37:28 beringia-relay --instance 0
VAIL2_RELAY_READY file=/mnt/shared_memory/beringia-vail2 bytes=268435456 slots=2 surfaces=17
VAIL2_RELAY_CONTROL connected
";
// display acceptance run 20261214-093724: a dead relay's section still open in Windows (the control panel's preview)
const RELAY_EEXIST: &str = "09:37:28 beringia-relay --instance 0
beringia-relay: open /mnt/shared_memory/beringia-vail2: File exists (os error 17)
";
const WINDOW_CONNECTED: &str = "beringia-windows: section open: 268435456 bytes, 0 surfaces
beringia-windows: control connected (1)
";
const WINDOW_UNCONNECTED: &str = "beringia-windows: section open: 268435456 bytes, 1 surfaces
beringia-windows: summary created=0 rebuilt=0 evicted=0 rejected=0 closed=0 acks=0 inputs=0 dropped=7 control_connects=0 hidden=0
";

/// The evidence write_evidence() made; each field None leaves its file out.
struct Ev<'a> {
    a: &'a str,
    b: &'a str,
    redwindow: Option<&'a str>,
    tccd: Option<&'a str>,
    relay: Option<&'a str>,
    window: Option<&'a str>,
    inputs: Option<&'a str>,
}

impl Default for Ev<'_> {
    fn default() -> Self {
        Ev {
            a: PASS_A,
            b: PASS_A,
            redwindow: Some(REDWINDOW_LOG),
            tccd: Some(""),
            relay: Some(RELAY_READY),
            window: Some(WINDOW_CONNECTED),
            inputs: Some("6"),
        }
    }
}

fn evidence(ev: Ev) -> PathBuf {
    let d = dir("display");
    let summary = format!(
        "redwindow_events={EVENTS}\n{}",
        ev.inputs.map_or(String::new(), |i| format!("input_inputs={i}\n"))
    );
    put(
        &d,
        &[
            ("probe1.log", Some(ev.a)),
            ("probe2.log", Some(ev.b)),
            ("summary.txt", Some(&summary)),
        ],
    );
    for (name, text) in [
        ("tccd-restart.log", ev.tccd),
        ("redwindow.log", ev.redwindow),
        ("relay-acceptance.log", ev.relay),
        ("windows-acceptance.log", ev.window),
    ] {
        if let Some(t) = text {
            fs::write(d.join(name), t).unwrap();
        }
    }
    d
}

fn verdict(d: &Path) -> (&'static str, Vec<String>) {
    check_evidence(d).unwrap()
}

fn has(reasons: &[String], f: impl Fn(&str) -> bool) -> bool {
    reasons.iter().any(|r| f(r))
}

#[test]
fn both_phases_pass() {
    let (v, r) = verdict(&evidence(Ev::default()));
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn a_relay_that_did_not_start_is_pending_with_its_error() {
    let (v, r) = verdict(&evidence(Ev {
        relay: Some(RELAY_EEXIST),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(
        has(&r, |r| r.contains("relay did not start") && r.contains("File exists")),
        "{r:?}"
    );
}

#[test]
fn a_window_whose_control_never_connected_is_pending() {
    let (v, r) = verdict(&evidence(Ev {
        window: Some(WINDOW_UNCONNECTED),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("control")), "{r:?}");
}

/// A window that was minimized when the run ended showed nothing for part of it: its rates are not the display's.
/// One that was restored again counts.
#[test]
fn a_window_left_minimized_is_pending() {
    let min = format!("{WINDOW_CONNECTED}beringia-windows: the window is minimized: frames are not shown or acknowledged until it is restored\n");
    let (v, r) = verdict(&evidence(Ev {
        window: Some(&min),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("minimized")), "{r:?}");
    let back = format!("{min}beringia-windows: the window is restored\n");
    let (_, r) = verdict(&evidence(Ev {
        window: Some(&back),
        ..Ev::default()
    }));
    assert!(!has(&r, |r| r.contains("minimized")), "{r:?}");
}

#[test]
fn clicks_that_never_reached_gpud_are_pending() {
    let (v, r) = verdict(&evidence(Ev {
        inputs: Some("0"),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("input")), "{r:?}");
}

#[test]
fn a_run_without_the_input_check_is_not_held_to_it() {
    let (v, r) = verdict(&evidence(Ev {
        inputs: Some(""),
        ..Ev::default()
    }));
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn missing_display_side_logs_are_named() {
    let (v, r) = verdict(&evidence(Ev {
        relay: None,
        window: None,
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("relay-acceptance.log")), "{r:?}");
    assert!(has(&r, |r| r.contains("windows-acceptance.log")), "{r:?}");
}

#[test]
fn phase_a_timeout_is_pending() {
    let (v, r) = verdict(&evidence(Ev {
        a: TIMEOUT_A,
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("phase A") && r.contains("timed out")));
}

#[test]
fn low_rate_is_pending_with_the_measured_number() {
    let (v, r) = verdict(&evidence(Ev {
        b: SLOW_B,
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r == "phase B: rate 13.40 below 55"), "{r:?}");
}

#[test]
fn missing_log_is_pending_not_a_traceback() {
    let (v, r) = verdict(&dir("empty"));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("probe1.log")));
}

#[test]
fn failed_tccd_restart_is_pending() {
    let (v, r) = verdict(&evidence(Ev {
        tccd: Some(TCCD_FAILED),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("tccd restart failed")
        && r.contains("Could not find service")));
}

#[test]
fn missing_tccd_restart_log_is_pending() {
    let (v, r) = verdict(&evidence(Ev {
        tccd: None,
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("tccd-restart.log missing")));
}

#[test]
fn redwindow_log_without_hidden_is_pending() {
    let without_hidden = "redwindow: resized to 800x500 at 45s
redwindow: shown (ordered front) at 60s
redwindow: closed at 85s
";
    let (v, r) = verdict(&evidence(Ev {
        redwindow: Some(without_hidden),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("window events missing")));
}

#[test]
fn summary_events_used_when_redwindow_log_is_absent() {
    let (v, r) = verdict(&evidence(Ev {
        redwindow: None,
        ..Ev::default()
    }));
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn marker_one_overrides_a_failed_log() {
    let d = evidence(Ev::default());
    fs::write(
        d.join("summary.txt"),
        format!("redwindow_events={EVENTS}\ntccd_restarted=1\n"),
    )
    .unwrap();
    fs::write(d.join("tccd-restart.log"), "Could not find service\n").unwrap();
    let (v, r) = verdict(&d);
    assert_eq!(v, "PASS", "{r:?}");
}

#[test]
fn marker_zero_is_pending() {
    let d = evidence(Ev::default());
    fs::write(
        d.join("summary.txt"),
        format!("redwindow_events={EVENTS}\ntccd_restarted=0\n"),
    )
    .unwrap();
    let (v, r) = verdict(&d);
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("tccd restart failed (marker)")));
}

#[test]
fn unchanged_tccd_pid_is_pending() {
    let (v, r) = verdict(&evidence(Ev {
        tccd: Some("before=140308 after=140308\n"),
        ..Ev::default()
    }));
    assert_eq!(v, "PENDING");
    assert!(has(&r, |r| r.contains("tccd did not restart") && r.contains("140308")));
}

#[test]
fn changed_tccd_pid_passes_without_marker() {
    let (v, r) = verdict(&evidence(Ev {
        tccd: Some("before=140308 after=140999\n"),
        ..Ev::default()
    }));
    assert_eq!(v, "PASS", "{r:?}");
}

// ---- the branches the Python test left out ----

#[test]
fn every_summary_rule_has_its_reason_in_order() {
    let b = PASS_A
        .replace("no_surface=22", "no_surface=23")
        .replace("lock_failed=0", "lock_failed=2")
        .replace("stoppedWithError=0", "stoppedWithError=1")
        .replace("seed_changes=2442", "seed_changes=0")
        .replace("TCC preflight=1", "TCC preflight=0")
        .replace("owner='redwindow'", "owner='Finder'");
    let (v, r) = verdict(&evidence(Ev { b: &b, ..Ev::default() }));
    assert_eq!(v, "PENDING");
    assert_eq!(
        r,
        [
            "phase B: TCC preflight is not 1",
            "phase B: redwindow is not the selected window",
            "phase B: no_surface 23 above idle 22",
            "phase B: lock_failed is 2",
            "phase B: stoppedWithError is 1",
            "phase B: seed_changes is 0",
        ]
    );
}

#[test]
fn no_frames_is_a_rate_of_zero() {
    let b = PASS_A.replace("frames=3333", "frames=0");
    let (_, r) = verdict(&evidence(Ev { b: &b, ..Ev::default() }));
    assert_eq!(r, ["phase B: rate 0.00 below 55"]);
}

#[test]
fn a_probe_without_summary_or_error_says_so() {
    let (_, r) = verdict(&evidence(Ev {
        a: "capture-probe: TCC preflight=1\ncapture-probe: selected id=1 owner='redwindow'\n",
        ..Ev::default()
    }));
    assert_eq!(r, ["phase A: no SUMMARY"]);
}

#[test]
fn only_a_frame_lines_dirty_count_counts() {
    let no_dirty = PASS_A.replace(" dirty=1 lock=0", " lock=0");
    let zero = PASS_A.replace(" dirty=1 lock=0", " xdirty=5 dirty=00 lock=0");
    let (_, r) = verdict(&evidence(Ev {
        a: &no_dirty,
        b: &zero,
        ..Ev::default()
    }));
    assert_eq!(r, ["phase B: no verbose dirty= line"]);
    let one_side = PASS_A.replace(" dirty=1 lock=0", " (dirty=\u{663})");
    let (v, _) = verdict(&evidence(Ev {
        a: &no_dirty,
        b: &one_side,
        ..Ev::default()
    }));
    assert_eq!(v, "PASS");
}

#[test]
fn the_tccd_log_rules() {
    for (log, want) in [
        (
            "ok\rCould not kickstart  \r\n",
            Some("phase B: tccd restart failed: Could not kickstart"),
        ),
        (
            "before=none after=12 \n",
            Some("phase B: tccd did not restart (before=none after=12)"),
        ),
        (
            "before=12 after=none\n",
            Some("phase B: tccd did not restart (before=12 after=none)"),
        ),
        ("", None),
    ] {
        let (_, r) = verdict(&evidence(Ev {
            tccd: Some(log),
            ..Ev::default()
        }));
        assert_eq!(r.first().map(String::as_str), want, "{log:?}");
    }
    // a marker other than 1 is a failure, also 01
    let d = evidence(Ev::default());
    fs::write(
        d.join("summary.txt"),
        format!("redwindow_events={EVENTS}\ntccd_restarted=01 \n"),
    )
    .unwrap();
    assert_eq!(verdict(&d).1, ["phase B: tccd restart failed (marker)"]);
}

#[test]
fn the_relay_reason_carries_its_last_error() {
    let relay = format!("{RELAY_EEXIST}beringia-relay:  last one \t\n");
    let (_, r) = verdict(&evidence(Ev {
        relay: Some(&relay),
        ..Ev::default()
    }));
    assert_eq!(r, ["the relay did not start: beringia-relay:  last one"]);
    let (_, r) = verdict(&evidence(Ev {
        relay: Some("nothing\n"),
        ..Ev::default()
    }));
    assert_eq!(r, ["the relay did not start"]);
}

#[test]
fn input_counts() {
    for (inputs, pending) in [("-0", true), ("-5\t", true), ("12", false), (&"9".repeat(60), false)] {
        let (v, r) = verdict(&evidence(Ev {
            inputs: Some(inputs),
            ..Ev::default()
        }));
        assert_eq!(v == "PENDING", pending, "{inputs}: {r:?}");
    }
    let (_, r) = verdict(&evidence(Ev {
        inputs: Some("-3"),
        ..Ev::default()
    }));
    assert_eq!(r, ["input: no click reached gpud (input_inputs=-3)"]);
}

#[test]
fn summary_events_need_all_three() {
    let d = evidence(Ev {
        redwindow: None,
        ..Ev::default()
    });
    fs::write(
        d.join("summary.txt"),
        "redwindow_events=resized;shown\nredwindow_events=closed\n",
    )
    .unwrap();
    assert_eq!(verdict(&d).1, ["phase B: window events missing"]);
}

#[test]
fn a_number_that_is_no_number_stops_with_a_message() {
    let b = PASS_A.replace("avg_fps=55.4", "avg_fps=1.2.3");
    let d = evidence(Ev { b: &b, ..Ev::default() });
    let (code, out, err) = run(main, &["--evidence", d.to_str().unwrap()]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(err, "display-check: could not convert string to float: '1.2.3'\n");
    let b = PASS_A.replace("avg_fps=55.4", &format!("avg_fps={}", "9".repeat(400)));
    let d = evidence(Ev { b: &b, ..Ev::default() });
    let (code, _, err) = run(main, &["--evidence", d.to_str().unwrap()]);
    assert_eq!((code, err.as_str()), (1, "display-check: float division by zero\n"));
}

#[test]
fn the_command_prints_the_verdict_and_the_reasons() {
    let d = evidence(Ev::default());
    assert_eq!(
        run(main, &["--evidence", d.to_str().unwrap()]),
        (0, "PASS\n".into(), String::new())
    );
    assert_eq!(
        run(main, &["--evid", d.to_str().unwrap(), "--json"]),
        (0, "{\"verdict\": \"PASS\", \"reasons\": []}\n".into(), String::new())
    );
    let d = evidence(Ev {
        inputs: Some("0"),
        relay: None,
        ..Ev::default()
    });
    assert_eq!(
        run(main, &["--evidence", d.to_str().unwrap()]).1,
        "PENDING\nrelay-acceptance.log missing\ninput: no click reached gpud (input_inputs=0)\n"
    );
    assert_eq!(
        run(main, &["--json", "--evidence", d.to_str().unwrap()]),
        (
            2,
            "{\"verdict\": \"PENDING\", \"reasons\": [\"relay-acceptance.log missing\", \"input: no click reached gpud (input_inputs=0)\"]}\n".into(),
            String::new()
        )
    );
}

#[test]
fn usage_errors() {
    let (code, out, err) = run(main, &[]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(
        err.ends_with("error: the following arguments are required: --evidence\n"),
        "{err}"
    );
    let (code, _, err) = run(main, &["--evidence", "x", "y"]);
    assert_eq!(code, 2);
    assert!(err.ends_with("error: unrecognized arguments: y\n"), "{err}");
    let (code, out, _) = run(main, &["-h"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("usage: beringia check display-check [-h] --evidence EVIDENCE [--json]\n"));
}
