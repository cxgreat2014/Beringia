// SPDX-License-Identifier: GPL-2.0-only
//! `beringia perf ktsum`: a boot second by second from a kernel trace file.
//!
//! The file is the chunked format `ktrace dump` writes: a header chunk (tag 0x55aa0300, the timebase first), then
//! chunks; the events are in the ones with tag 0x1e00, 64-byte records after an 8-byte time. The trace built here has
//! two CPUs: CPU 0 idles, runs one thread of a process that execs half way, and idles again; CPU 1 idles throughout.
//! The expected outputs in tests/fixtures/ktsum/ are what tools/perf/ktsum.py printed for the same traces (mixed.ktrace is
//! a random one, timebase 125/3, whose CPU stretches cross seconds).
use std::fs;

use beringia_perf::ktsum;
use regex::Regex;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ktsum");

const SCHED: u32 = 0x01400000;
const HANDOFF: u32 = 0x01400008;
const IDLE: u32 = 0x01400024;
const NEWTHREAD: u32 = 0x07000004;
const EXEC: u32 = 0x07000008;
const S_NEWTHREAD: u32 = 0x07010004;
const S_EXEC: u32 = 0x07010008;
const DK_WRITE: u32 = 0x03020000;
const DK_WRITE_DONE: u32 = 0x03020000 | (1 << 2);
const DK_READ: u32 = 0x03020000 | (2 << 2);
const DK_READ_DONE: u32 = 0x03020000 | (3 << 2);

fn chunk(tag: u32, data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(tag.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(0u16.to_le_bytes());
    v.extend((data.len() as u64).to_le_bytes());
    v.extend(data);
    v.resize(v.len() + (8 - data.len() % 8) % 8, 0);
    v
}

/// A kd_buf record at `ticks` of the trace's timebase (1/1: nanoseconds, unless a test scales it).
fn ev(ticks: u64, did: u32, cpu: u32, tid: u64, a: [u64; 4]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(ticks.to_le_bytes());
    for x in a {
        v.extend(x.to_le_bytes());
    }
    v.extend(tid.to_le_bytes());
    v.extend(did.to_le_bytes());
    v.extend(cpu.to_le_bytes());
    v.extend(0u64.to_le_bytes());
    v
}

fn ns(seconds: f64) -> u64 {
    (seconds * 1e9) as u64
}

fn name(s: &str) -> [u64; 4] {
    let mut b = s.as_bytes().to_vec();
    b.resize(32, 0);
    std::array::from_fn(|i| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap()))
}

fn trace(events: &[Vec<u8>], extra: &[u8], timebase: (u32, u32)) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(0x55aa0300u32.to_le_bytes());
    v.extend([1, 0, 0, 0]);
    v.extend(40u64.to_le_bytes());
    v.extend(timebase.0.to_le_bytes());
    v.extend(timebase.1.to_le_bytes());
    v.extend([0; 32]);
    v.extend(extra);
    let mut body = 0u64.to_le_bytes().to_vec();
    body.extend(events.concat());
    v.extend(chunk(0x1e00, &body));
    v
}

fn events() -> Vec<Vec<u8>> {
    vec![
        ev(ns(0.5), IDLE | 1, 0, 10, [0; 4]),
        ev(ns(0.5), IDLE | 1, 1, 11, [0; 4]),
        ev(ns(0.9), NEWTHREAD, 1, 1, [100, 5, 0, 0]),
        ev(ns(0.9), S_NEWTHREAD, 1, 1, name("launchd")),
        ev(ns(1.0), SCHED, 0, 10, [0, 100, 0, 0]),
        ev(ns(1.2), DK_READ, 0, 100, [0xabc, 0, 0, 4096]),
        ev(ns(1.201), DK_READ_DONE, 1, 11, [0xabc, 0, 0, 0]),
        ev(ns(1.25), EXEC, 0, 100, [5, 0, 0, 0]),
        ev(ns(1.25), S_EXEC, 0, 100, name("sleep")),
        ev(ns(1.5), SCHED, 0, 100, [0, 10, 0, 0]),
        ev(ns(2.0), SCHED, 1, 11, [0, 11, 0, 0]),
    ]
}

fn report(data: &[u8], marks: &str, top: i128) -> String {
    let (out, error) = ktsum::report(data, marks, top);
    assert_eq!(error, None);
    out
}

fn has(out: &str, pattern: &str) -> bool {
    Regex::new(pattern).unwrap().is_match(out)
}

fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = ktsum::main(&args, &mut out, &mut err);
    (rc, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn tmp(name: &str, data: &[u8]) -> String {
    let d = std::env::temp_dir().join(format!("beringia-perf-ktsum-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    let p = d.join(name);
    fs::write(&p, data).unwrap();
    p.to_string_lossy().into_owned()
}

fn golden(name: &str) -> String {
    fs::read_to_string(format!("{DATA}/{name}")).unwrap()
}

#[test]
fn cpu_time_goes_to_the_program_that_ran_and_the_idle_threads_are_idle() {
    let out = report(&trace(&events(), &[], (1, 1)), "", 40);
    assert!(out.contains("11 events, 0.500 s to 2.000 s"));
    assert!(out.contains("2 CPUs; 1 threads made, 1 execs, 1 process names"));
    assert!(out.contains("0.5 s busy, 2.5 s idle"));
    // the quarter second before the exec is the old program's, the one after it the new one's
    assert!(has(&out, r"250 ms +50\.0% +execs +0 +launchd"));
    assert!(has(&out, r"250 ms +50\.0% +execs +1 +sleep"));
}

#[test]
fn a_second_of_the_boot() {
    let out = report(&trace(&events(), &[], (1, 1)), "", 40);
    let line = out.lines().find(|l| l.starts_with("  1 s")).unwrap();
    assert!(line.contains("busy  25.0%"));
    assert!(line.contains("exec   1"));
    assert!(line.contains("rd    0.0 MB (   1)"));
    assert!(line.contains("launchd 250, sleep 250"));
}

#[test]
fn the_disk_request_is_its_issuers_and_has_a_latency() {
    let out = report(&trace(&events(), &[], (1, 1)), "", 40);
    assert!(has(&out, r"0\.0 MB \( +1\) +0\.0 MB \( +0\) +launchd"));
    assert!(out.contains("1 requests, mean 1.00"));
}

#[test]
fn marks_cut_the_boot_into_stretches() {
    let out = report(&trace(&events(), &[], (1, 1)), "exec=1.25", 40);
    assert!(has(&out, r"start -> exec: 0\.75 s, busy 16\.7%, 0 execs"));
    assert!(has(&out, r"exec -> end: 0\.75 s, busy 16\.7%, 1 execs"));
    assert_eq!(out, golden("test-marks.out"));
}

#[test]
fn other_chunks_are_skipped_and_another_file_is_refused() {
    let out = report(&trace(&events(), &chunk(0x8002, &[b'x'; 13]), (1, 1)), "", 40);
    assert!(out.contains("11 events"));
    let (rc, out, err) = run(&[&tmp("zeros.ktrace", &[0; 64])]);
    assert_eq!(
        (rc, out.as_str(), err.as_str()),
        (1, "", "not a chunked trace file (tag 0x0)\n")
    );
}

#[test]
fn out_of_order_events_handoffs_and_writes() {
    let mut evs = events();
    let more = vec![
        ev(ns(0.95), SCHED, 2, 12, [0, 100, 0, 0]),
        ev(ns(0.7), HANDOFF, 2, 100, [0, 12, 0, 0]),
        ev(ns(1.3), DK_WRITE, 2, 12, [1, 0, 0, 1 << 20]),
        ev(ns(1.6), DK_WRITE_DONE, 2, 12, [1, 0, 0, 0]),
        ev(ns(1.7), DK_WRITE_DONE, 2, 12, [99, 0, 0, 0]),
        ev(ns(1.1), 0x04010000, 0, 1, [0; 4]),
    ];
    evs.splice(4..4, more);
    let out = report(&trace(&evs, &[], (1, 1)), "", 40);
    assert_eq!(out, golden("disorder.out"));
    assert!(out.starts_with("17 events, 0.500 s to 2.000 s (11 events/s); 8 out of time order\n"));
}

#[test]
fn a_timebase_that_splits_the_stretches_into_fractions() {
    // ticks of 125/3 ns: the stretch boundaries fall between ticks, so the seconds' shares are floats
    let evs: Vec<Vec<u8>> = events()
        .into_iter()
        .map(|mut e| {
            let t = u64::from_le_bytes(e[..8].try_into().unwrap()) * 3 / 125;
            e[..8].copy_from_slice(&t.to_le_bytes());
            e
        })
        .collect();
    let out = report(&trace(&evs, &[], (125, 3)), "a=1.1", 40);
    assert_eq!(out, golden("scale.out"));
    // a share of a few ticks rounds to 0 ms; equal shares order as Python compares an int with a float
    assert!(out.contains("| launchd 0\n"));
    assert!(out.contains("| sleep 250, launchd 250\n"));
    let data = fs::read(format!("{DATA}/mixed.ktrace")).unwrap();
    assert_eq!(report(&data, "a=1.00", 40), golden("mixed.out"));
}

#[test]
fn top_and_marks() {
    let data = trace(&events(), &[], (1, 1));
    // --top N lists the N + 1 longest, less the idle threads
    let out = report(&data, "", 1);
    assert!(
        out.contains("idle\n     250 ms   50.0%  execs    0  launchd\n\n== programs"),
        "{out}"
    );
    for top in [0, -1, -5] {
        let out = report(&data, "", top);
        assert!(out.contains("2.5 s idle\n\n== programs"));
    }
    let out = report(&data, ",b=1.8,,a=0.7,", 40);
    assert!(
        out.contains("start -> b: 1.30 s, busy 19.2%, 1 execs, 0 MB read | launchd 250, sleep 250\n"),
        "{out}"
    );
    // a stretch that runs backwards: the idle time in it is negative, and so is the zero of its busy share
    assert!(
        out.contains("b -> a: -1.10 s, busy -0.0%, 0 execs, 0 MB read | \n"),
        "{out}"
    );
    let out = report(&data, "x= 1_2e-1 ", 40);
    assert!(
        out.contains("start -> x: 0.70 s, busy 14.3%, 0 execs, 0 MB read | launchd 200\n"),
        "{out}"
    );
}

#[test]
fn bad_marks_stop_after_the_first_lines() {
    let path = tmp("marks.ktrace", &trace(&events(), &[], (1, 1)));
    for mark in ["x", "x=y", "x=nan", "x=inf"] {
        let (rc, out, err) = run(&[&path, "--marks", mark]);
        assert_eq!(rc, 1, "{mark}");
        assert!(
            out.starts_with("11 events, ") && out.ends_with("(1/s)\n"),
            "{mark}: {out}"
        );
        assert!(err.starts_with("ktsum: "), "{mark}: {err}");
    }
}

#[test]
fn traces_it_cannot_read() {
    let events = events();
    let good = trace(&events, &[], (1, 1));
    let mut short = 0x55aa0300u32.to_le_bytes().to_vec();
    short.extend([0; 16]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("short", vec![0; 12]),
        ("no timebase", short),
        ("no events", trace(&[], &[], (1, 1))),
        ("one time", trace(&events[..1], &[], (1, 1))),
        ("denominator 0", trace(&events, &[], (1, 0))),
        ("numerator 0", trace(&events, &[], (0, 1))),
        ("cut", good[..good.len() - 30].to_vec()),
    ];
    for (what, data) in cases {
        let (rc, out, err) = run(&[&tmp("bad.ktrace", &data), "--top", "3"]);
        assert_eq!((rc, out.as_str()), (1, ""), "{what}");
        assert!(err.starts_with("ktsum: "), "{what}: {err}");
    }
    // a chunk cut at a record's end is read as far as it goes
    let (rc, out, _) = run(&[&tmp("cut64.ktrace", &good[..good.len() - 64 * 3])]);
    assert_eq!(rc, 0);
    assert!(out.starts_with("8 events, 0.500 s to 1.250 s"), "{out}");
    let (rc, _, err) = run(&["/nonexistent.ktrace"]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("ktsum: /nonexistent.ktrace: "), "{err}");
}

#[test]
fn arguments() {
    let path = tmp("args.ktrace", &trace(&events(), &[], (1, 1)));
    let (rc, out, _) = run(&[&path, "--top=1", "--mark", "exec=1.25"]);
    assert_eq!(rc, 0);
    assert!(out.contains("start -> exec: 0.75 s"));
    assert!(out.contains("2.5 s idle\n     250 ms   50.0%  execs    0  launchd\n\n"));
    let (rc, out, _) = run(&[&path, "--top", " +1 "]);
    assert_eq!(rc, 0);
    assert!(out.contains("2.5 s idle\n     250 ms   50.0%  execs    0  launchd\n\n"));
    for bad in [vec!["--top", "x"], vec!["--bogus"], vec![]] {
        let mut a = vec![path.as_str()];
        if bad.is_empty() {
            a.clear();
        }
        a.extend(bad);
        let (rc, out, err) = run(&a);
        assert_eq!((rc, out.as_str()), (2, ""), "{a:?}");
        assert!(err.starts_with("error: "), "{err}");
    }
}
