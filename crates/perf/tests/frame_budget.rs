// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf frame-budget`. frame-budget.py had no test of its own: the reports, CSV and JSON of the fixtures
//! under tests/fixtures/frame_budget/ (*.expected.*) are what the Python printed and wrote for them, with the log
//! named as given on its command line; the rest is read from the code, and from the lines run together that
//! docs/current-issues.md reports (runtogether-*.log, made in the shape of gpud's lines: crates/gpud/src/budget.rs,
//! crates/gpud/src/display/mod.rs).
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use beringia_perf::frame_budget::{self, binned_percentile, number, split_run_together, sum, EDGES_MS, V};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/frame_budget");

fn fixture(name: &str) -> String {
    format!("{FIXTURES}/{name}")
}

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = frame_budget::main(&args, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("perf-frame-budget-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A log with this text in a fresh directory.
fn log(name: &str, text: &str) -> String {
    let p = temp_dir(name).join("gpud.log");
    fs::write(&p, text).unwrap();
    p.to_str().unwrap().to_string()
}

/// The Python's report, CSV and JSON for the fixtures, against the port's.
fn golden(name: &str, logs: &[&str]) {
    let dir = temp_dir(&format!("golden-{name}"));
    let (csv, json) = (dir.join("f.csv"), dir.join("r.json"));
    let paths: Vec<String> = logs.iter().map(|l| fixture(l)).collect();
    let mut args: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
    args.extend(["--csv", csv.to_str().unwrap(), "--json", json.to_str().unwrap()]);
    let (code, out, err) = run(&args);
    assert_eq!((code, err.as_str()), (0, ""));
    // The Python ran in the fixtures' directory on the bare names.
    let named = |text: String| logs.iter().fold(text, |t, l| t.replace(&fixture(l), l));
    let expected = |ext: &str| fs::read_to_string(fixture(&format!("{name}.expected.{ext}"))).unwrap();
    assert_eq!(named(out), expected("md"));
    assert_eq!(named(fs::read_to_string(csv).unwrap()), expected("csv"));
    assert_eq!(named(fs::read_to_string(json).unwrap()), expected("json"));
}

#[test]
fn a_gpud_log_as_the_python_reported_it() {
    golden("gpud", &["gpud.log"]);
}

#[test]
fn bench_and_guest_lines_as_the_python_reported_them() {
    golden("bench-xcm", &["bench-xcm.log"]);
}

#[test]
fn two_logs_as_the_python_reported_them() {
    golden("both", &["gpud.log", "bench-xcm.log"]);
}

#[test]
fn a_gzip_log_reads_as_the_plain_one() {
    let dir = temp_dir("gz");
    let gz = dir.join("gpud.log.gz");
    let mut e = flate2::write::GzEncoder::new(fs::File::create(&gz).unwrap(), flate2::Compression::fast());
    e.write_all(&fs::read(fixture("gpud.log")).unwrap()).unwrap();
    e.finish().unwrap();
    let (code, out, _) = run(&[gz.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(out, fs::read_to_string(fixture("gpud.expected.md")).unwrap());
}

#[test]
fn a_line_is_split_where_another_processs_pid_follows_its_text() {
    assert_eq!(
        split_run_together("[1635225] BUDGET readback n=0[1635226] beringia-gpud: x\n"),
        ["[1635225] BUDGET readback n=0\n", "[1635226] beringia-gpud: x\n"]
    );
    assert_eq!(
        split_run_together("[1] a[2] b[3] c\n"),
        ["[1] a\n", "[2] b\n", "[3] c\n"]
    );
    // At the start, after whitespace, or without the space after the bracket, it is no pid prefix run on.
    for line in [
        "[1] [2] BUDGET x n=0\n",
        "[1] BUDGET x n=0 [2] y\n",
        "x=a[12]b\n",
        "[67419.175610] beringia: z\n",
    ] {
        assert_eq!(split_run_together(line), [line]);
    }
}

#[test]
fn the_c_daemons_n_0_line_run_together_is_read_as_two() {
    // Python: n=0[1635226] was text; the readback row took register_total's n=3 and bins, and register_total was lost.
    let (code, out, err) = run(&[&fixture("runtogether-c.log")]);
    assert_eq!(code, 0);
    assert!(out.contains(
        "| readback | 0 | 0 | n/a | n/a | n/a | n/a | n/a | worst reported window; no whole-run percentile without bins |\n\
         | register_total | 1 | 3 | 0.500 | <=0.500 | <=0.500 | <=0.500 | 0.700 | whole-run bin upper bounds |\n"
    ));
    assert!(
        out.contains("| 1 | 2 | 1.000 | 60.000 | 60 | 0 | 0 | 0 | 20 | 0 | 0 | 0.761 | 0.761 | 0.761 |\n"),
        "{out}"
    );
    assert_eq!(err, "frame-budget: 1 line had another line run into them; read apart\n");
}

#[test]
fn the_rust_daemons_lines_run_together_lose_no_frame() {
    // Python stopped: ValueError: invalid literal for int() with base 10: '0[1882663]'.
    let (code, out, err) = run(&[&fixture("runtogether-rust.log")]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("| 1 | 2 | 1.000 | 60.000 | 60 |"),
        "the second process's FRAME anchor is read: {out}"
    );
    assert!(out.contains("| display_process | 0 | 0 | n/a |"));
    assert!(out.contains("| viewer_publish | 0 | 0 | n/a |"));
    assert_eq!(
        err,
        "frame-budget: 2 lines had another line run into them; read apart\n"
    );
    let parsed = frame_budget::parse(&[fixture("runtogether-rust.log")]).unwrap();
    assert_eq!(
        parsed.display.len(),
        1,
        "the display line after the second n=0 is read too"
    );
    assert_eq!(parsed.display[0].get("sent"), Some(&V::Int(5)));
    assert_eq!((parsed.split, parsed.not_understood), (2, 0));
}

#[test]
fn a_budget_record_whose_fields_cannot_be_read_is_skipped_and_counted() {
    let text = "[1] BUDGET f n=2.7 mean=1 ms max=3 ms\n\
                [1] BUDGET f n=0.0 mean=x ms\n\
                [1] BUDGET g n=nan mean=1 ms max=1 ms\n\
                [1] BUDGET h n=3 mean=abc ms max=1 ms\n\
                [1] BUDGET i n=3 max=1 ms\n\
                [1] BUDGET j n=2 mean=1 ms max=1 ms p50<=1.2.3 ms\n\
                [1] [2] BUDGET k n=0BUDGET commit n=4 mean=1.0 ms max=2.0 ms\n\
                [1] BUDGET l n=3 mean=1.0 ms max=2.0 ms bins=0,1,2,0,0,0,0,0,0,0,0,0,0,0,0,0,0x\n";
    let (code, out, err) = run(&[&log("skipped", text)]);
    assert_eq!(code, 0);
    assert_eq!(err, "frame-budget: 6 lines not understood (skipped)\n");
    // n=2.7 is read as Python's int() read it; an n of 0 is not checked.
    assert!(out.contains(
        "| f | 1 | 2 | 1.000 | n/a | n/a | n/a | 3.000 | worst reported window; no whole-run percentile without bins |\n"
    ));
    for name in ["| g |", "| h |", "| i |", "| j |", "| k |", "| l |", "| commit |"] {
        assert!(!out.contains(name), "{name} in {out}");
    }
    let (code, _, err) = run(&[&log("only-skipped", "[1] BUDGET h n=3 mean=abc ms max=1 ms\n")]);
    assert_eq!(code, 1);
    assert_eq!(
        err,
        "frame-budget: 1 line not understood (skipped)\nno FRAME, BUDGET or bench records found\n"
    );
}

#[test]
fn bins_in_every_window_give_whole_run_percentiles_else_the_worst_window() {
    let b = |n: u32, mean: &str, max: &str, bins: &str| {
        format!("[5] BUDGET m n={n} mean={mean} ms p50<=0.750 ms p95<=6.944 ms p99>100.000 ms max={max} ms{bins}\n")
    };
    let all = b(2, "1.0", "2.0", " bins=1,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0,0")
        + &b(2, "3.0", "4.0", " bins=0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,2");
    let (_, out, _) = run(&[&log("binned", &all)]);
    assert!(
        out.contains("| m | 2 | 4 | 2.000 | <=6.944 | >100.000 | >100.000 | 4.000 | whole-run bin upper bounds |\n"),
        "{out}"
    );
    let some = b(2, "1.0", "2.0", " bins=1,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0,0") + &b(2, "3.0", "9.5", "");
    let (_, out, _) = run(&[&log("some-binned", &some)]);
    assert!(out.contains(
        "| m | 2 | 4 | 2.000 | <=0.750 | <=6.944 | >100.000 | 9.500 | worst reported window; no whole-run percentile without bins |\n"
    ));
    let (code, out, err) = run(&[&log("bad-bins", &b(10, "1.0", "2.0", " bins=1,1,1,1,1,1,1,1,1,1"))]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("frame-budget: bad budget bins for m in /"));
}

#[test]
fn binned_percentiles_and_sums_follow_python() {
    let mut bins = vec![0i128; 17];
    bins[0] = 99;
    bins[16] = 1;
    assert_eq!(binned_percentile(&bins, 99, &EDGES_MS), Some(0.05));
    assert_eq!(binned_percentile(&bins, 100, &EDGES_MS), Some(f64::INFINITY));
    assert_eq!(binned_percentile(&[0; 17], 50, &EDGES_MS), None);
    // (total * pct + 99) // 100 floors: -1 * 50 + 99 = 49, // 100 = 0, met by the first bin's -1? no: -1 < 0.
    assert_eq!(binned_percentile(&[-1, 0, 0], 50, &EDGES_MS), None);
    assert_eq!(sum([V::Int(1), V::Int(2)]).unwrap(), V::Int(3));
    assert_eq!(sum([]).unwrap(), V::Int(0));
    assert_eq!(
        sum(vec![V::Float(0.1); 10]).unwrap(),
        V::Float(1.0),
        "compensated, as Python 3.12+"
    );
    assert_eq!(
        sum([V::Float(1e100), V::Float(1.0), V::Float(-1e100)]).unwrap(),
        V::Float(1.0)
    );
    assert_eq!(sum([V::Int(2), V::Float(0.5), V::Int(3)]).unwrap(), V::Float(5.5));
    assert!(sum([V::Int(1), V::Str("x".into())]).is_err());
}

#[test]
fn values_are_read_as_int_base_0_then_float_then_text() {
    assert_eq!(number("0x2").unwrap(), V::Int(2));
    assert_eq!(number("1_000").unwrap(), V::Int(1000));
    assert_eq!(number("012").unwrap(), V::Float(12.0));
    assert_eq!(number("1e9").unwrap(), V::Float(1e9));
    assert_eq!(number("0[1635226]").unwrap(), V::Str("0[1635226]".into()));
    assert!(number(&format!("0x{}", "f".repeat(40))).is_err(), "more than 127 bits");
}

#[test]
fn intervals_sent_and_an_anchor_alone() {
    // Without sent, the interval's sent is shown + unknown; an interval of no time is left out.
    let text = "[1] FRAME ring=1 recv_ns=1000000000 shown=1 unknown=0\n\
                [1] FRAME ring=1 recv_ns=2000000000 shown=50 unknown=10\n\
                [1] FRAME ring=1 recv_ns=2000000000 shown=60 unknown=10\n\
                [1] FRAME ring=7 recv_ns=5\n";
    let dir = temp_dir("intervals");
    let json = dir.join("r.json");
    let (code, out, _) = run(&[&log("intervals", text), "--json", json.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(
        out.contains("| 1 | 3 | 1.000 | 59.000 | 49 | 10 | 0 | 0 | 0 | 0 | 0 | n/a | n/a | n/a |\n"),
        "{out}"
    );
    assert!(out.contains("| 7 | 1 | 0.000 | n/a | 0 | 0 |"));
    let json = fs::read_to_string(json).unwrap();
    // A ring of one anchor has the integer 0 seconds (Python's sum of nothing), not 0.0.
    assert!(
        json.contains("\"ring\": 7,\n      \"anchors\": 1,\n      \"sampled_seconds\": 0,\n"),
        "{json}"
    );
}

#[test]
fn text_where_a_number_is_needed_stops_as_python_did() {
    let (code, out, err) = run(&[&log("text-recv", "[1] FRAME ring=1 recv_ns=abc done_ns=5\n")]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "frame-budget: unsupported operand type(s) for -: 'int' and 'str'\n"
    );
}

#[test]
fn no_records_and_usage() {
    let (code, out, err) = run(&[&log("empty", "hello\n")]);
    assert_eq!(code, 1);
    assert!(out.contains("| n/a | 0 | 0 | n/a | 0 | 0 | 0 | 0 | 0 | 0 | 0 | n/a | n/a | n/a |\n"));
    assert!(!out.contains("bench.c"));
    assert_eq!(err, "no FRAME, BUDGET or bench records found\n");
    let (code, _, err) = run(&["/nonexistent/gpud.log"]);
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "frame-budget: [Errno 2] No such file or directory: '/nonexistent/gpud.log'\n"
        )
    );
    let (code, _, err) = run(&[]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "usage: beringia perf frame-budget [-h] [--csv CSV] [--json JSON]\n                                  logs [logs ...]\n\
         beringia perf frame-budget: error: the following arguments are required: logs\n"
    );
    let (code, _, err) = run(&["a", "--csv"]);
    assert_eq!(
        (code, err.lines().last().unwrap()),
        (
            2,
            "beringia perf frame-budget: error: argument --csv: expected one argument"
        )
    );
    let (code, _, err) = run(&["a", "--json", "j", "b"]);
    assert_eq!(
        (code, err.lines().last().unwrap()),
        (2, "beringia perf frame-budget: error: unrecognized arguments: b")
    );
    let (code, out, _) = run(&["--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("  --csv CSV    write all sampled FRAME clock anchors\n"));
}

#[test]
fn a_process_percentile_is_the_value_at_int_of_n_times_q() {
    // Three anchors: p50 at int(1.5) = 1, p95 at int(2.85) = 2; recv_ns out of order are sorted first.
    let text = "[1] FRAME ring=1 recv_ns=3000000000 done_ns=3003000000\n\
                [1] FRAME ring=1 recv_ns=1000000000 done_ns=1001000000\n\
                [1] FRAME ring=1 recv_ns=2000000000 done_ns=2002000000\n";
    let (_, out, _) = run(&[&log("percentile", text)]);
    assert!(
        out.contains("| 1 | 3 | 2.000 | 0.000 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2.000 | 3.000 | 3.000 |\n"),
        "{out}"
    );
}
