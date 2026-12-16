// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf hcstats`: what each kind of host call costs. The expected outputs in tests/fixtures/hcstats/ are what
//! tools/perf/hcstats.py printed for the same trace.
use std::fs;

use beringia_perf::hcstats;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hcstats");

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = hcstats::main(&args, &mut out, &mut err);
    (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn run_dir(name: &str, trace: &str) -> String {
    let d = std::env::temp_dir().join(format!("beringia-perf-hcstats-{}-{name}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("trace.txt"), trace).unwrap();
    d.to_string_lossy().into_owned()
}

fn xnu(ix: u32, kind: &str, n: u64, mean: u64, p50: u64) -> String {
    format!(
        "[ 1.0] BERINGIA hc {ix} {kind}: {n} calls, mean {mean} ns, p50 {p50}, p90 {p50}, p99 {p50} (bucket floors)\n"
    )
}

fn ldr(kinds: &[(&str, u64, u64, u64)]) -> String {
    let parts: Vec<String> = kinds
        .iter()
        .map(|(k, n, m, p)| format!("{k} {n} calls mean {m} ns p50 {p} p90 {p} p99 {p}"))
        .collect();
    format!("[ 30.0] xnu: handling, all CPUs, 30.0 s: {}\n", parts.join("; "))
}

#[test]
fn both_sides_over_every_interval_and_a_range() {
    let dir = format!("{DATA}/run");
    for (args, golden) in [
        (vec![], "run.out"),
        (vec!["2"], "run2.out"),
        (vec!["2", "2"], "run2-2.out"),
    ] {
        let mut a = vec![dir.as_str()];
        a.extend(args);
        let (rc, out, err) = run(&a);
        assert_eq!((rc, err.as_str()), (0, ""));
        assert_eq!(out, fs::read_to_string(format!("{DATA}/{golden}")).unwrap(), "{golden}");
    }
    // the idle kind has no switch cost; a kind the loader alone saw has no XNU columns
    let (_, out, _) = run(&[&format!("{dir}/")]);
    assert!(out.contains("| idle | 900 | 1000000 / 800000 | 990000 / 790000 | - |\n"));
    assert!(out.contains("| yield | - | - | - | - |\n"));
    assert!(out.contains("| irq | 7 | 30001 / 29000 | - | - |\n"));
}

#[test]
fn medians_are_the_upper_one_and_means_are_of_the_calls() {
    let d = run_dir(
        "median",
        &(xnu(1, "timer", 2, 3, 1) + &xnu(2, "timer", 2, 4, 2) + &ldr(&[("timer", 4, 1, 5)]) + &xnu(1, "ipi", 3, 5, 9)),
    );
    let (rc, out, _) = run(&[&d]);
    assert_eq!(rc, 0);
    // timer: (2*3 + 2*4) / 4 = 3.5, which %.0f makes 4; the medians 1 and 2: the upper one
    assert!(out.contains("| timer | 4 | 4 / 2 | 1 / 5 | 2 |\n"), "{out}");
    assert!(out.contains("| ipi | 3 | 5 / 9 | - | - |\n"));
}

#[test]
fn zero_calls_and_equal_counts() {
    let d = run_dir(
        "zero",
        &(xnu(1, "timer", 0, 0, 0)
            + &ldr(&[("timer", 0, 0, 0), ("zeta", 1, 1, 1), ("alpha", 2, 2, 2)])
            + &xnu(1, "ipi", 3, 10, 9)),
    );
    let (rc, out, _) = run(&[&d]);
    assert_eq!(rc, 0);
    // the kinds of equal XNU counts by name (the Python's set order changed from run to run)
    let rows: Vec<&str> = out.lines().skip(2).collect();
    assert_eq!(
        rows,
        [
            "| ipi | 3 | 10 / 9 | - | - |",
            "| alpha | - | - | 2 / 2 | - |",
            "| timer | 0 | - | - | - |",
            "| zeta | - | - | 1 / 1 | - |",
        ]
    );
}

#[test]
fn nothing_in_the_range() {
    let dir = format!("{DATA}/run");
    let (rc, out, _) = run(&[&dir, "4"]);
    assert_eq!(rc, 1);
    assert_eq!(
        out,
        format!("no host-call statistics in {dir}/trace.txt (beringia_hcstats=1, stats_timing=1)\n")
    );
    let (rc, out, _) = run(&[&dir, "2", "1"]);
    assert_eq!(rc, 1);
    assert!(out.starts_with("no host-call statistics"));
    let (rc, _, _) = run(&[&dir, " -5 ", "+1_0"]);
    assert_eq!(rc, 0);
    let (rc, out, _) = run(&[&run_dir("none", "nothing\nxnu: handling, all CPUs, 1.0 s: bad\n")]);
    assert_eq!(rc, 1);
    assert!(out.starts_with("no host-call statistics in "));
}

#[test]
fn use_and_errors() {
    let (rc, out, _) = run(&[]);
    assert_eq!(rc, 2);
    assert!(out.starts_with("beringia perf hcstats: what a host call costs, from a run's trace.txt"));
    let (rc, out, err) = run(&[DATA, "1", "y"]);
    assert_eq!((rc, out.as_str()), (1, ""));
    assert_eq!(err, "hcstats: invalid literal for int() with base 10: 'y'\n");
    let (rc, _, err) = run(&["/nonexistent"]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("hcstats: /nonexistent/trace.txt: "), "{err}");
}
