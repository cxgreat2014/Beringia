// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf rates`: the cases of tests/tools/test_rates.py, then the command's output on evidence directories.
use std::fs;
use std::path::{Path, PathBuf};

use beringia_perf::rates::{self, parse_gpud, parse_probe, parse_window, Value};

const PROBE_B: &str = "capture-probe: pid=2346 user=501 exe=/usr/local/libexec/beringia/capture-probe seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=39 owner='redwindow' title='' 640x400
capture-probe: capture started, running 60 s
capture-probe: frame 1 status=complete ios=58 seed=1 640x400 bpr=2560 rows=b4d58dcc94e7f85e dirty=1 lock=0
capture-probe: t=1755000001s fps=13.4 frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404
capture-probe: SUMMARY frames=807 complete=807 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=404 no_surface=0 lock_failed=0 avg_fps=13.4 best_fps=18.2 last_dirty=2 stoppedWithError=0
";

const PROBE_TIMEOUT: &str =
    "capture-probe: pid=485 user=501 exe=/usr/local/libexec/beringia/capture-probe seconds=60 fps=120
capture-probe: TCC preflight=1 request=-1
capture-probe: selected id=30 owner='redwindow' title='' 640x400
capture-probe: startCapture timed out
";

// Phase B hid the window: capture-probe prints last_dirty=-1 when it never saw a dirty sample.
const PROBE_HIDDEN: &str = "capture-probe: SUMMARY frames=725 complete=458 idle=267 blank=0 started=0 stopped=0 other=0 seed_changes=258 no_surface=267 lock_failed=0 avg_fps=12.0 best_fps=109.7 last_dirty=-1 stoppedWithError=0
";

const PROBE_ZERO: &str = "capture-probe: SUMMARY frames=0 complete=0 idle=0 blank=0 started=0 stopped=0 other=0 seed_changes=0 no_surface=0 lock_failed=0 avg_fps=0.0 best_fps=0.0 last_dirty=-1 stoppedWithError=1
";

const GPUD: &str = "[683467] ring 1 (display): 5523 sent, 5523 answers, 5523 shown, 0 unknown, 0 dropped, 0 bad
[683467] BUDGET display_process n=11 mean=1.275 ms p50<=0.750 ms p95<=6.944 ms p99<=6.944 ms max=6.820 ms
";

const GPUD_READBACK: &str = "[1] BUDGET display_process n=7 mean=0.935 ms p50<=0.750 ms
[1] BUDGET readback n=120 mean=8.734 ms p50<=6.944 ms p95<=33.333 ms max=42.1 ms bins=0,0,0,0,0,0,1,2,3,4,5,6,7,8,9,10
";

const GPUD_READBACK_MULTI: &str = "[100] BUDGET readback n=10 mean=9.0 ms p50<=1 ms
[100] BUDGET readback n=10 mean=9.2 ms p50<=1 ms
[200] BUDGET readback n=1 mean=2.0 ms p50<=1 ms
";

const VIEWER: &str =
    "beringia-viewer: 6492 frames in 1009.2 s: 6.4 fps; per look 0.09 ms (0.4% of the tiles changed)\n";
// crates/windows/src/fps.rs's end line, after its per-second lines (--fps)
const WINDOW: &str = "beringia-windows: section WSL\\x\\wslg\\beringia-vail2, instance 0, view only
beringia-windows: 41.0 fps
beringia-windows: 2531 frames in 66.0 s: 38.3 fps
beringia-windows: summary created=0 rebuilt=0 evicted=0 rejected=0 closed=0 acks=2531
";

fn close(a: f64, b: f64, places: i32) -> bool {
    ((a - b) * 10f64.powi(places)).round() == 0.0
}

/// A fresh evidence directory with these files (None: a directory of that name).
fn evidence(name: &str, files: &[(&str, Option<&str>)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("perf-rates-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for (f, text) in files {
        match text {
            Some(t) => fs::write(dir.join(f), t).unwrap(),
            None => fs::create_dir(dir.join(f)).unwrap(),
        }
    }
    dir
}

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = rates::main(&args, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn text(dir: &Path) -> String {
    let (code, out, err) = run(&[dir.to_str().unwrap()]);
    assert_eq!((code, err.as_str()), (0, ""));
    out
}

#[test]
fn probe_summary_and_derived_rate() {
    let p = parse_probe(PROBE_B).unwrap();
    assert_eq!(p.seconds, Some(60));
    let s = p.summary.unwrap();
    assert_eq!(s.get("frames"), Value::Int(807));
    assert_eq!(s.get("seed_changes"), Value::Int(404));
    assert_eq!(s.get("avg_fps"), Value::Float(13.4));
    assert_eq!(p.fps_series, [13.4]);
    assert_eq!(p.start_error, None);
}

#[test]
fn probe_timeout_is_an_error_not_a_summary() {
    let p = parse_probe(PROBE_TIMEOUT).unwrap();
    assert_eq!(p.summary, None);
    assert_eq!(p.start_error.as_deref(), Some("startCapture timed out"));
}

#[test]
fn probe_summary_accepts_negative_last_dirty() {
    let s = parse_probe(PROBE_HIDDEN).unwrap().summary.unwrap();
    assert_eq!(s.get("frames"), Value::Int(725));
    assert_eq!(s.get("last_dirty"), Value::Int(-1));
}

#[test]
fn gpud_and_viewer() {
    let g = parse_gpud(GPUD).unwrap();
    assert_eq!(g.display_presents, Some(5523));
    assert!(close(g.display_process_ms.unwrap(), 1.275, 7));
    let v = parse_window(VIEWER).unwrap().unwrap();
    assert_eq!(v.frames, 6492);
    assert!(close(v.seconds, 1009.2, 7));
    assert!(close(v.fps, 6.4, 7));
}

#[test]
fn frame_count_line_parses() {
    let w = parse_window(WINDOW).unwrap().unwrap();
    assert_eq!((w.frames, w.seconds, w.fps), (2531, 66.0, 38.3));
}

#[test]
fn the_window_log_and_gpud_tag_log_are_read() {
    let d = evidence(
        "tag",
        &[
            ("gpud-acceptance.log", Some(GPUD)),
            ("windows-acceptance.log", Some(WINDOW)),
        ],
    );
    let r = rates::rates(&d).unwrap();
    assert_eq!(r.window.unwrap().frames, 2531);
    assert_eq!(r.derived.presents_basis, Some("window"));
    assert!(close(r.derived.display_presents_per_s.unwrap(), 5523.0 / 66.0, 3));
}

#[test]
fn gpud_parses_readback_budget() {
    assert!(close(parse_gpud(GPUD_READBACK).unwrap().readback_ms.unwrap(), 8.734, 7));
}

#[test]
fn readback_uses_the_dominant_serving_pid() {
    assert!(close(
        parse_gpud(GPUD_READBACK_MULTI).unwrap().readback_ms.unwrap(),
        9.1,
        7
    ));
}

#[test]
fn rates_degrades_when_files_are_missing() {
    let d = evidence("missing", &[("probe2.log", Some(PROBE_B))]);
    let r = rates::rates(&d).unwrap();
    assert_eq!(r.probe_b.unwrap().summary.unwrap().get("frames"), Value::Int(807));
    assert_eq!(r.probe_a, None);
    assert_eq!(r.gpud.display_presents, None);
    assert_eq!(r.window, None);
    assert!(close(r.derived.probe_b_rate.unwrap(), 13.4, 1));
}

#[test]
fn presents_rate_uses_an_older_runs_viewer_seconds() {
    let d = evidence("viewer", &[("gpud.log", Some(GPUD)), ("viewer.log", Some(VIEWER))]);
    let r = rates::rates(&d).unwrap();
    assert_eq!(r.derived.presents_basis, Some("window"));
    assert!(close(r.derived.display_presents_per_s.unwrap(), 5523.0 / 1009.2, 3));
}

#[test]
fn presents_rate_uses_probe_b_elapsed_without_viewer() {
    let d = evidence("probe-b", &[("gpud.log", Some(GPUD)), ("probe2.log", Some(PROBE_B))]);
    let r = rates::rates(&d).unwrap();
    assert_eq!(r.derived.presents_basis, Some("probe_b"));
    assert!(close(
        r.derived.display_presents_per_s.unwrap(),
        5523.0 / (807.0 / 13.4),
        2
    ));
}

#[test]
fn readback_ties_go_to_the_first_pid_and_lines_without_a_pid_are_one_process() {
    let g = parse_gpud(
        "[300] BUDGET readback n=5 mean=1.1 ms\nBUDGET readback n=5 mean=3.3 ms\n[200] BUDGET readback n=5 mean=2.2 ms\n",
    )
    .unwrap();
    assert_eq!(g.readback_ms, Some(1.1));
    let g = parse_gpud("[1] BUDGET readback n=0 mean=0.000 ms\n").unwrap();
    assert_eq!(g.readback_ms, None, "no samples, no mean");
}

#[test]
fn the_text_report() {
    let d = evidence(
        "all",
        &[
            ("probe1.log", Some(PROBE_TIMEOUT)),
            ("probe2.log", Some(PROBE_HIDDEN)),
            ("gpud-a.log", Some(&format!("{GPUD}{GPUD_READBACK}"))),
            ("windows-a.log", Some(WINDOW)),
        ],
    );
    assert_eq!(
        text(&d),
        "probe A: startCapture timed out\n\
         probe B: 7.6/s frames=725 idle=267 avg_fps=12.0 seed_changes=258 seconds=missing\n\
         seed_changes: 4.3/s\n\
         guest presents: 5523 (83.7/s over window)\n\
         gpud display_process: 0.935 ms\n\
         window: 38.3 fps (2531 frames in 66.0 s)\n"
    );
}

#[test]
fn seed_changes_and_presents_fall_back_to_phase_a() {
    let d = evidence(
        "fallback",
        &[
            ("probe1.log", Some(PROBE_HIDDEN)),
            ("probe2.log", Some(PROBE_TIMEOUT)),
            ("gpud.log", Some(GPUD)),
        ],
    );
    assert_eq!(
        text(&d),
        "probe A: 7.6/s frames=725 idle=267 avg_fps=12.0 seed_changes=258 seconds=missing\n\
         probe B: startCapture timed out\n\
         seed_changes: 4.3/s\n\
         guest presents: 5523 (91.4/s over probe_a)\n\
         gpud display_process: 1.275 ms\n\
         window: missing\n"
    );
}

#[test]
fn a_zero_rate_probe_has_no_elapsed_time_and_presents_no_basis() {
    let d = evidence(
        "zero",
        &[
            ("probe1.log", Some(PROBE_ZERO)),
            ("probe2.log", Some(PROBE_ZERO)),
            ("gpud.log", Some(GPUD)),
        ],
    );
    assert_eq!(
        text(&d),
        "probe A: no SUMMARY\nprobe B: no SUMMARY\nseed_changes: missing\nguest presents: 5523\n\
         gpud display_process: 1.275 ms\nwindow: missing\n"
    );
    let d = evidence(
        "zero-window",
        &[
            ("gpud.log", Some(GPUD)),
            ("windows-x.log", Some("0 frames in 0.0 s: 0.0 fps\n")),
        ],
    );
    assert!(text(&d).contains("guest presents: 5523\n"));
}

#[test]
fn logs_by_name_and_an_unreadable_one_skipped() {
    // gpud-*.log by name before gpud.log; a directory of that name cannot be read and the next one is.
    let d = evidence(
        "glob",
        &[
            ("gpud-b.log", Some(GPUD_READBACK_MULTI)),
            ("gpud-a.log", Some(GPUD)),
            ("gpud.log", Some("")),
        ],
    );
    assert_eq!(rates::rates(&d).unwrap().gpud.display_presents, Some(5523));
    let d = evidence("glob-dir", &[("gpud-a.log", None), ("gpud.log", Some(GPUD_READBACK))]);
    assert!(close(rates::rates(&d).unwrap().gpud.readback_ms.unwrap(), 8.734, 7));
    let d = evidence(
        "windows-order",
        &[("windows-z.log", Some(VIEWER)), ("windows-b.log", Some(WINDOW))],
    );
    assert_eq!(rates::rates(&d).unwrap().window.unwrap().frames, 2531);
    let d = evidence("probe-dir", &[("probe1.log", None)]);
    assert!(text(&d).starts_with("probe A: missing\n"));
}

#[test]
fn json_is_sorted_with_two_space_indent() {
    let series = PROBE_B.replace(
        "t=1755000001s fps=13.4",
        "t=1755000001s fps=13.4 x\ncapture-probe: t=1755000002.5s fps=20.25 y\ncapture-probe: t=1755000003s fps=7",
    );
    let d = evidence(
        "json",
        &[
            (
                "probe1.log",
                Some("capture-probe: pid=1 seconds=30 fps=60\ncapture-probe: shareable content failed: denied  \t\n"),
            ),
            ("probe2.log", Some(&series)),
        ],
    );
    let (code, out, _) = run(&["--json", d.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(out.starts_with(
        "{\n  \"derived\": {\n    \"display_presents_per_s\": null,\n    \"presents_basis\": null,\n    \
         \"probe_a_rate\": null,\n    \"probe_b_rate\": 13.4,\n    \"seed_changes_per_s\": 6.708302354399009\n  },\n"
    ));
    assert!(out.contains(
        "  \"probe_a\": {\n    \"fps_series\": [],\n    \"seconds\": 30,\n    \"start_error\": \"shareable content failed: denied\",\n    \"summary\": null\n  },"
    ));
    assert!(out.contains("\"fps_series\": [\n      13.4,\n      20.25,\n      7.0\n    ],"));
    assert!(out.contains("      \"last_dirty\": 2,\n      \"lock_failed\": 0,"));
    assert!(out.ends_with("  \"window\": null\n}\n"));
}

#[test]
fn errors_and_usage() {
    let d = evidence(
        "bad",
        &[(
            "probe2.log",
            Some(&PROBE_B.replace("fps=13.4 frames", "fps=1.2.3 frames")),
        )],
    );
    let (code, out, err) = run(&[d.to_str().unwrap()]);
    assert_eq!(
        (code, out.as_str(), err.as_str()),
        (1, "", "rates: could not convert string to float: '1.2.3'\n")
    );
    let (code, out, _) = run(&["/nonexistent/evidence"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("probe A: missing\nprobe B: missing\n"));
    let (code, _, err) = run(&[]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "usage: beringia perf rates [-h] [--json] evidence_dir\n\
         beringia perf rates: error: the following arguments are required: evidence_dir\n"
    );
    let (code, _, err) = run(&["-x", "d"]);
    assert_eq!(
        (code, err.lines().last().unwrap()),
        (2, "beringia perf rates: error: unrecognized arguments: -x")
    );
    let (code, out, _) = run(&["--he"]);
    assert_eq!(code, 0);
    assert!(out.contains("\n  evidence_dir  run evidence directory\n"));
}
