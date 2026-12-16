// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf topsum`: the busiest processes in macOS's top log. The expected outputs in tests/fixtures/topsum/ are
//! what tools/perf/topsum.py printed for the same logs.
use std::fs;
use std::path::PathBuf;

use beringia_perf::topsum;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/topsum");

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = topsum::main(&args, &mut out, &mut err);
    (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn tmp(name: &str, text: &[u8]) -> String {
    let d = std::env::temp_dir().join(format!("beringia-perf-topsum-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    let p: PathBuf = d.join(name);
    fs::write(&p, text).unwrap();
    p.to_string_lossy().into_owned()
}

fn log() -> String {
    format!("{DATA}/top.log")
}

#[test]
fn each_sample_after_the_first_and_the_means() {
    let (rc, out, err) = run(&[&log()]);
    assert_eq!((rc, err.as_str()), (0, ""));
    assert_eq!(out, fs::read_to_string(format!("{DATA}/top.out")).unwrap());
    // a command with spaces is one name; two rows of one command add up; a row whose %CPU is no number is left out
    assert!(out.contains("iconservicesagent 151, Google Chrome He 60,"));
    assert!(!out.contains("mds"));
    // a sample without the CPU usage line
    assert!(out.contains(" 2  user ?% sys ?% idle ?%: kernel_task 2, WindowServer 2, Google Chrome He 0\n"));
}

#[test]
fn n_names_the_busiest() {
    let (rc, out, _) = run(&[&log(), "2"]);
    assert_eq!(rc, 0);
    assert_eq!(out, fs::read_to_string(format!("{DATA}/top-2.out")).unwrap());
    for n in ["0", "-1"] {
        let (rc, out, _) = run(&[&log(), n]);
        assert_eq!(rc, 0);
        assert!(
            out.starts_with(" 1  user 12.50% sys 8.33% idle 79.16%: \n"),
            "{n}: {out}"
        );
        assert!(out.ends_with("mean %CPU: iconservicesagent 76, Google Chrome He 30, WindowServer 14, kernel_task 6\n"));
    }
    let (rc, out, _) = run(&[&log(), " +1_0 ", "ignored"]);
    assert_eq!(rc, 0);
    assert_eq!(out, fs::read_to_string(format!("{DATA}/top.out")).unwrap());
}

#[test]
fn equal_shares_keep_their_order_and_round_half_to_even() {
    let mut text = String::new();
    for (i, rows) in [
        vec![("1", "first", "1.0")],
        vec![("1", "zz", "2.5"), ("2", "aa", "2.5"), ("3", "bb", "3.5")],
    ]
    .into_iter()
    .enumerate()
    {
        text.push_str(&format!(
            "Processes: {i}\nCPU usage: 1.0% user, 2.0% sys, 97.0% idle\nPID COMMAND %CPU TIME #TH STATE\n"
        ));
        for (pid, cmd, cpu) in rows {
            text.push_str(&format!("{pid} {cmd} {cpu} 00:00.01 1 running\n"));
        }
    }
    let (rc, out, _) = run(&[&tmp("ties.log", text.as_bytes())]);
    assert_eq!(rc, 0);
    assert_eq!(
        out,
        " 1  user 1.0% sys 2.0% idle 97.0%: bb 4, zz 2, aa 2\nmean %CPU: bb 4, zz 2, aa 2\n"
    );
}

#[test]
fn python_lines_words_and_floats() {
    let text = "Processes: 1\nPID COMMAND\nProcesses: 2\r\nCPU usage: 1.5% user, 2.5% sys, 96.0% idle\r\n\
                PID\tCOMMAND\r\n7 a\x0bb\x0cc 3.0 0 1 r\r\n8 under 1_5 0 1 r\n9 bad 1__5 0 1 r\n10 inf inf 0 1 r\n\
                11 x\u{a0}y 0.5 0 1 r\n\u{661} arabic 1.0 0 1 r\n";
    let (rc, out, _) = run(&[&tmp("ws.log", text.as_bytes())]);
    assert_eq!(rc, 0);
    // \v and \f end lines, U+00A0 parts words, 1_5 is 15, 1__5 no number; digits are ASCII digits
    assert_eq!(
        out,
        " 1  user 1.5% sys 2.5% idle 96.0%: inf inf, under 15, x y 0\nmean %CPU: inf inf, under 15, x y 0\n"
    );
    let (_, out, _) = run(&[&tmp(
        "bad.log",
        b"Processes: 1\nProcesses: 2\nPID COMMAND\n1 a\xff 3 0 1 r\n",
    )]);
    assert_eq!(out, " 1  user ?% sys ?% idle ?%: a\u{fffd} 3\nmean %CPU: a\u{fffd} 3\n");
}

#[test]
fn nothing_to_say() {
    for text in ["", "no samples\n", "Processes: 1\nPID COMMAND\n1 a 3 0 1 r\n"] {
        let (rc, out, err) = run(&[&tmp("few.log", text.as_bytes())]);
        assert_eq!((rc, out.as_str(), err.as_str()), (0, "", ""));
    }
}

#[test]
fn use_and_errors() {
    let (rc, out, _) = run(&[]);
    assert_eq!(rc, 2);
    assert!(out.starts_with("beringia perf topsum: the processes that kept the hosted CPUs busy"));
    assert!(out.ends_with("over the samples (100% is one CPU).\n"));
    let (rc, out, err) = run(&[&log(), "x"]);
    assert_eq!((rc, out.as_str()), (1, ""));
    assert_eq!(err, "topsum: invalid literal for int() with base 10: 'x'\n");
    let (rc, _, err) = run(&["/nonexistent/top.log"]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("topsum: /nonexistent/top.log: "), "{err}");
}
