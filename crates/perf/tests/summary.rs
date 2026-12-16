// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf summary`: several runs' display measurements side by side. The expected output in
//! tests/fixtures/summary/ is what tools/perf/summary.py printed for the same run directories.
use std::fs;

use beringia_perf::summary;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/summary");

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = summary::main(&args, &mut out, &mut err);
    (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

/// A run directory named `name` whose perf/perf.jsonl is `jsonl`.
fn run_dir(name: &str, jsonl: &str) -> String {
    let d = std::env::temp_dir()
        .join(format!("beringia-perf-summary-{}", std::process::id()))
        .join(name);
    fs::create_dir_all(d.join("perf")).unwrap();
    fs::write(d.join("perf/perf.jsonl"), jsonl).unwrap();
    d.to_string_lossy().into_owned()
}

#[test]
fn runs_side_by_side() {
    let (rc, out, err) = run(&[&format!("{DATA}/run-a"), &format!("{DATA}/run-b/")]);
    assert_eq!((rc, err.as_str()), (0, ""));
    assert_eq!(out, fs::read_to_string(format!("{DATA}/a-b.out")).unwrap());
    // the later record of a label measured twice; a run without the label has an empty cell
    assert!(out.contains("| scroll | 61.0/s (51.0-50.0) |  |\n"));
    // 49.25 is a little under in binary: %.1f gives 49.2
    assert!(out.contains("| typing | 49.2 / 80.3 ms | 39.0 / 70.0 ms (2 timed out) |\n"));
}

#[test]
fn a_prefix_is_dropped_only_when_every_label_has_the_same_one() {
    let mixed = run_dir(
        "mixed",
        "{\"label\": \"a-idle\", \"ups\": 1, \"fps\": 2}\n{\"label\": \"b-idle\", \"ups\": 3, \"fps\": 4}\n",
    );
    let plain = run_dir(
        "plain",
        "{\"label\": \"p-idle\", \"ups\": 1, \"fps\": 2}\n{\"label\": \"idle\", \"ups\": 5, \"fps\": 6}\n",
    );
    let one = run_dir(
        "one",
        "\n  \n{\"label\": \"p-idle-x\", \"ups\": 1.25, \"fps\": 2.35}\r\n{\"label\": \"p-idle\", \"ups\": 1, \"fps\": 2}\r",
    );
    let (rc, out, _) = run(&[&mixed, &plain, &one]);
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        "| measurement | mixed | plain | one |\n|---|---|---|---|\n\
         | a-idle | 1.0/s (2.0) |  |  |\n| b-idle | 3.0/s (4.0) |  |  |\n\
         | p-idle |  | 1.0/s (2.0) |  |\n| idle |  | 5.0/s (6.0) | 1.0/s (2.0) |\n| idle-x |  |  | 1.2/s (2.4) |\n"
    );
}

#[test]
fn cells() {
    let d = run_dir(
        "cells",
        concat!(
            "{\"label\": \"b\", \"ups\": 1, \"fps\": true, \"hosted_busy_mean_pct\": 2.5}\n",
            "{\"label\": \"c\", \"ups\": 1, \"fps\": 2, \"est_fps\": 0.05, \"hosted_busy_mean_pct\": null}\n",
            "{\"label\": \"l\", \"mode\": \"latency\", \"timeouts\": 2.7, \"latency_ms\": {\"median\": 0, \"p90\": -0.0}}\n",
            "{\"label\": \"m\", \"mode\": \"latency\", \"timeouts\": true, \"latency_ms\": {\"median\": 1, \"p90\": 2}}\n",
            "{\"label\": \"n\", \"mode\": \"latency\", \"timeouts\": \"\", \"latency_ms\": {\"median\": 1, \"p90\": 2}}\n",
            "{\"label\": \"o\", \"mode\": \"latency\"}\n",
            "{\"label\": \"p\", \"mode\": \"latency\", \"latency_ms\": {\"median\": null, \"p90\": 1}, \"timeouts\": 4}\n",
            "{\"label\": \"q\", \"mode\": \"latency\", \"timeouts\": 12345678901234567890, \"latency_ms\": {\"median\": 1, \"p90\": 2}}\n",
        ),
    );
    let (rc, out, _) = run(&[&d]);
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        "| measurement | cells |\n|---|---|\n| b | 1.0/s (1.0), CPUs 2% |\n| c | 0.1/s (1.0-2.0) |\n\
         | l | 0.0 / -0.0 ms (2 timed out) |\n| m | 1.0 / 2.0 ms (1 timed out) |\n| n | 1.0 / 2.0 ms |\n\
         | o | no change |\n| p | no change |\n| q | 1.0 / 2.0 ms (12345678901234567890 timed out) |\n"
    );
}

#[test]
fn run_names() {
    assert_eq!(summary::run_name("runs/a/"), "a");
    assert_eq!(summary::run_name("runs/a/b/.."), "a");
    assert_eq!(summary::run_name("."), ".");
    assert_eq!(summary::run_name("/"), "");
}

#[test]
fn errors() {
    let (rc, out, _) = run(&[]);
    assert_eq!(rc, 2);
    assert!(
        out.starts_with("beringia perf summary: tools/perf's numbers from one or more run directories side by side")
    );
    let good = run_dir("good", "{\"label\": \"x\", \"ups\": 1, \"fps\": 2}\n");
    for (name, jsonl) in [
        ("notjson", "{\"label\": \"x\"\n"),
        ("list", "[1]\n"),
        ("intlabel", "{\"label\": 5}\n"),
        ("nan", "{\"label\": \"x\", \"ups\": NaN, \"fps\": 2}\n"),
    ] {
        let (rc, out, err) = run(&[&good, &run_dir(name, jsonl)]);
        assert_eq!((rc, out.as_str()), (1, ""), "{name}");
        assert!(err.starts_with("summary: "), "{name}: {err}");
    }
    let (rc, out, err) = run(&[&good, "/nonexistent/run"]);
    assert_eq!((rc, out.as_str()), (1, ""));
    assert!(err.starts_with("summary: /nonexistent/run/perf/perf.jsonl: "), "{err}");
    // a cell that cannot be made stops the table there, as the Python's traceback did
    for (name, rec) in [
        ("noups", "{\"label\": \"y\", \"fps\": 2}"),
        ("strups", "{\"label\": \"y\", \"ups\": \"1\", \"fps\": 2}"),
        ("nullfps", "{\"label\": \"y\", \"ups\": 1, \"fps\": null}"),
        ("busy", "{\"label\": \"y\", \"ups\": 1, \"fps\": 1, \"hosted_busy_mean_pct\": [1]}"),
        ("nop90", "{\"label\": \"y\", \"mode\": \"latency\", \"latency_ms\": {\"median\": 1}}"),
        ("latlist", "{\"label\": \"y\", \"mode\": \"latency\", \"latency_ms\": [1]}"),
        ("latnull", "{\"label\": \"y\", \"mode\": \"latency\", \"latency_ms\": null}"),
        ("timeouts", "{\"label\": \"y\", \"mode\": \"latency\", \"timeouts\": \"3\", \"latency_ms\": {\"median\": 1, \"p90\": 2}}"),
    ] {
        let d = run_dir(name, &format!("{{\"label\": \"x\", \"ups\": 1, \"fps\": 2}}\n{rec}\n"));
        let (rc, out, err) = run(&[&d]);
        assert_eq!(rc, 1, "{name}");
        assert_eq!(out, format!("| measurement | {name} |\n|---|---|\n| x | 1.0/s (2.0) |\n"), "{name}");
        assert!(err.starts_with("summary: y: "), "{name}: {err}");
    }
}
