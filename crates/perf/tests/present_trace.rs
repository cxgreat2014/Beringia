// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf present-trace`: the cases of tests/tools/test_present_trace.py, then the command's output.
use std::fs;
use std::path::PathBuf;

use beringia_perf::present_trace::{self, parse_frames, parse_kext};

const KEXT: &str = "[67419.175610] beringia: xnu1: BeringiaDisplayPipe: 10252 ms: 27 presents (2.6/s), 0 copied, 27 sent, 27 surface changes; 971 in all; display ring open: 972 sent, 0 not sent (full), 971 answers: 971 shown, 0 unknown surfaces, 0 dropped
[67429.238299] beringia: xnu2: BeringiaDisplayPipe: 10062 ms: 114 presents (11.3/s), 0 copied, 114 sent, 114 surface changes; 1085 in all; display ring open: 1086 sent, 0 not sent (full), 1085 answers: 1085 shown, 0 unknown surfaces, 0 dropped
";

const FRAMES: &str = "[683467] FRAME ring=1 seq=1 sid=8 seed=0x2 guest_ns=1000000000 recv_ns=2000000000 done_ns=2001000000 sent=1 answers=1 shown=1 unknown=0 dropped=0
[683467] FRAME ring=1 seq=2 sid=8 seed=0x2 guest_ns=1180000000 recv_ns=2180000000 done_ns=2181000000 sent=2 answers=2 shown=2 unknown=0 dropped=0
";

const FRAMES_SIDS: &str = "[683467] FRAME ring=1 seq=1 sid=2 seed=0x2 guest_ns=14754285852 recv_ns=6350072538248 done_ns=6350073921886 sent=1 answers=1 shown=1 unknown=0 dropped=0
[683467] FRAME ring=1 seq=9 sid=3 seed=0x4 guest_ns=16532699405 recv_ns=6351785643436 done_ns=6351786269918 sent=9 answers=9 shown=9 unknown=0 dropped=0
[683467] FRAME ring=1 seq=10 sid=5 seed=0x6 guest_ns=18734159834 recv_ns=6353907496312 done_ns=6353908275267 sent=10 answers=10 shown=10 unknown=0 dropped=0
";

fn close(a: f64, b: f64, places: i32) -> bool {
    ((a - b) * 10f64.powi(places)).round() == 0.0
}

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = present_trace::main(&args, &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn temp(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("perf-present-trace-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join("console.log");
    fs::write(&p, text).unwrap();
    p
}

#[test]
fn kext_windows_and_rates() {
    let p = parse_kext(KEXT).unwrap();
    assert_eq!(p.windows.len(), 2);
    assert!(close(p.windows[1].rate, 11.3, 7));
    assert_eq!(p.windows[1].shown, 1085);
    assert!(close(p.median_rate.unwrap(), 6.95, 2));
    assert!(close(p.max_rate.unwrap(), 11.3, 7));
}

#[test]
fn frame_intervals_and_host_latency() {
    let p = parse_frames(FRAMES).unwrap();
    assert_eq!(p.frames.len(), 2);
    assert!(close(p.guest_interval_ms.max.unwrap(), 180.0, 1));
    assert!(close(p.host_latency_ms.max.unwrap(), 1.0, 1));
}

#[test]
fn no_lines_is_none_not_error() {
    let p = parse_kext("nothing here\n").unwrap();
    assert!(p.windows.is_empty());
    assert_eq!(p.median_rate, None);
}

#[test]
fn frames_carry_the_surface_and_the_transition_timeline() {
    let p = parse_frames(FRAMES_SIDS).unwrap();
    assert_eq!(p.frames.iter().map(|f| f.sid).collect::<Vec<_>>(), [2, 3, 5]);
    let surface = |k: &str| &p.surfaces.iter().find(|(s, _)| s == k).unwrap().1;
    assert_eq!(surface("2").n, 1);
    assert_eq!(surface("5").first_guest_ns, 18734159834);
    assert_eq!(p.transitions.iter().map(|t| t.sid).collect::<Vec<_>>(), [2, 3, 5]);
    assert_eq!(p.transitions[2].recv_ns, 6353907496312);
}

#[test]
fn the_summary_line_surfaces_and_transitions() {
    // Two intervals: p50 is the first, round(0.5) being 0.
    let (code, out, err) = run(&[temp("text", &format!("{KEXT}{FRAMES_SIDS}")).to_str().unwrap()]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "kext presents: median 7.0/s max 11.3/s (2 windows); frames: guest interval p50 1778.4 ms, host latency p50 0.8 ms\n\
         surfaces: sid 2 n=1, sid 3 n=1, sid 5 n=1\n\
         transition sid 2 at guest 14.8 s (recv 6350.1 s)\n\
         transition sid 3 at guest 16.5 s (recv 6351.8 s)\n\
         transition sid 5 at guest 18.7 s (recv 6353.9 s)\n"
    );
}

#[test]
fn surfaces_are_listed_by_sid_and_transitions_only_on_a_change() {
    let mut text = String::new();
    for (i, sid) in [10, 10, 9, 9, 10].iter().enumerate() {
        text += &format!(
            "[1] FRAME ring=1 seq={i} sid={sid} seed=0x1 guest_ns={} recv_ns={} done_ns={}\n",
            i * 1_000_000_000,
            i * 1_000_000_000 + 5,
            i * 1_000_000_000 + 2_000_005
        );
    }
    let (_, out, _) = run(&[temp("sids", &text).to_str().unwrap()]);
    assert_eq!(
        out,
        "kext presents: median n/a/s max n/a/s (0 windows); frames: guest interval p50 1000.0 ms, host latency p50 2.0 ms\n\
         surfaces: sid 9 n=2, sid 10 n=3\n\
         transition sid 10 at guest 0.0 s (recv 0.0 s)\n\
         transition sid 9 at guest 2.0 s (recv 2.0 s)\n\
         transition sid 10 at guest 4.0 s (recv 4.0 s)\n"
    );
}

#[test]
fn the_median_of_an_odd_count_and_percentiles_round_half_to_even() {
    let line = |rate: &str| {
        format!(
            "BeringiaDisplayPipe: 1 ms: 1 presents ({rate}/s), 0 copied, 0 sent, 0 surface changes; 0 in all; display ring \
             open: 0 sent, 0 not sent (full), 0 answers: 0 shown, 0 unknown surfaces, 0 dropped\n"
        )
    };
    let k = parse_kext(&(line("3.0") + &line("1.0") + &line("2.0"))).unwrap();
    assert_eq!((k.median_rate, k.max_rate), (Some(2.0), Some(3.0)));
    // Five intervals (n - 1 = 4): p50 at round(2.0) = 2, p95 at round(3.8) = 4; six (n - 1 = 5): round(2.5) = 2.
    let frames = |n: usize| -> String {
        (0..n)
            .map(|i| {
                format!(
                    "[1] FRAME ring=1 seq=1 sid=1 seed=0 guest_ns={} recv_ns=0 done_ns={}\n",
                    i * i * 1_000_000,
                    i * 1_000_000
                )
            })
            .collect()
    };
    let f = parse_frames(&frames(6)).unwrap();
    assert_eq!(f.guest_interval_ms.p50, Some(5.0));
    assert_eq!(f.guest_interval_ms.p95, Some(9.0));
    let f = parse_frames(&frames(7)).unwrap();
    assert_eq!(f.guest_interval_ms.p50, Some(5.0), "round(2.5) is 2");
    assert_eq!(f.host_latency_ms.p50, Some(3.0));
}

#[test]
fn a_kext_line_is_not_also_a_frame_and_cr_ends_a_line() {
    let one_line = format!("{} {}", KEXT.lines().next().unwrap(), FRAMES.lines().next().unwrap());
    let s = present_trace::summary(temp("both", &(one_line + "\r" + FRAMES)).to_str().unwrap()).unwrap();
    assert_eq!((s.kext.windows.len(), s.frames.frames.len()), (1, 2));
}

#[test]
fn json_sorts_keys_with_one_space_indent() {
    let (code, out, _) = run(&[temp("json", FRAMES).to_str().unwrap(), "--json"]);
    assert_eq!(code, 0);
    assert!(
        out.starts_with("{\n \"frames\": {\n  \"frames\": [\n   {\n    \"done_ns\": 2001000000,\n"),
        "{out}"
    );
    assert!(out.contains("\"guest_interval_ms\": {\n   \"max\": 180.0,\n   \"p50\": 180.0,\n   \"p95\": 180.0\n  },"));
    assert!(out.ends_with(
        " \"kext\": {\n  \"max_rate\": null,\n  \"median_rate\": null,\n  \"rates\": [],\n  \"windows\": []\n }\n}\n"
    ));
}

#[test]
fn errors_and_usage() {
    let (code, out, err) = run(&["/nonexistent/console.log"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(
        err,
        "present-trace: [Errno 2] No such file or directory: '/nonexistent/console.log'\n"
    );
    let bad =
        "BeringiaDisplayPipe: 1 ms: 1 presents (1.2.3/s), 0 copied, 0 sent, 0 surface changes; 0 in all; display ring \
               open: 0 sent, 0 not sent (full), 0 answers: 0 shown, 0 unknown surfaces, 0 dropped\n";
    let (code, _, err) = run(&[temp("bad", bad).to_str().unwrap()]);
    assert_eq!(
        (code, err.as_str()),
        (1, "present-trace: could not convert string to float: '1.2.3'\n")
    );
    let (code, _, err) = run(&[]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "usage: beringia perf present-trace [-h] [--json] file\n\
         beringia perf present-trace: error: the following arguments are required: file\n"
    );
    let (code, _, err) = run(&["a", "b"]);
    assert_eq!(
        (code, err.lines().last().unwrap()),
        (2, "beringia perf present-trace: error: unrecognized arguments: b")
    );
    let (code, _, err) = run(&["--json=1", "a"]);
    assert_eq!(
        (code, err.lines().last().unwrap()),
        (
            2,
            "beringia perf present-trace: error: argument --json: ignored explicit argument '1'"
        )
    );
    let (code, out, _) = run(&["-h"]);
    assert_eq!(code, 0);
    assert!(out
        .starts_with("usage: beringia perf present-trace [-h] [--json] file\n\ntrace the guest pipe's present rate\n"));
}
