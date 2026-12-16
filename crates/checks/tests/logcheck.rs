// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check logcheck`: the cases of tests/tools/test_logcheck.py (what counts as a service's crash in
//! launchd's log, and what does not), then the branches it left out.
mod common;

use std::fs;
use std::path::PathBuf;

use beringia_checks::logcheck::main;
use common::{dir, gzip, run};

fn entry(subsystem: &str, message: &str) -> String {
    serde_json::json!({"timestamp": "2026-12-08T23:16:12.607000000Z", "process": "/sbin/launchd",
                       "subsystem": subsystem, "message": message})
    .to_string()
}

fn log(lines: &[String]) -> PathBuf {
    let p = dir("logcheck").join("unifiedlog.jsonl.gz");
    fs::write(&p, gzip(format!("{}\n", lines.join("\n")).as_bytes())).unwrap();
    p
}

fn run_tool(lines: &[String], args: &[&str]) -> (i32, String, String) {
    let p = log(lines);
    let mut a = vec![p.to_str().unwrap()];
    a.extend_from_slice(args);
    run(main, &a)
}

const DOCK: &str = "gui/501/com.apple.Dock.agent [356]";

#[test]
fn a_crash_counts() {
    let r = run_tool(
        &[entry(
            DOCK,
            "exited due to SIGSEGV | sent by exc handler[356], ran for 5000ms",
        )],
        &["com.apple.dock"],
    );
    assert_eq!(r.0, 1, "{}", r.1);
    assert!(r.1.contains("watched com.apple.dock crashes 1 throttled 0"));
}

#[test]
fn launchd_ending_a_service_at_shutdown_is_not_a_crash() {
    // run 20261209-080428: the log reached the shutdown, where launchd ended 408 services with SIGKILL, Dock among them
    let lines = [
        entry(DOCK, "Successfully spawned Dock[356] because non-ipc demand"),
        entry(
            DOCK,
            "exited due to SIGKILL | sent by launchd[1] during system shutdown, ran for 672561ms",
        ),
        entry(
            "gui/501/com.apple.Finder [363]",
            "exited due to SIGTERM | sent by launchd[1] during system shutdown, ran for 673000ms",
        ),
    ];
    let r = run_tool(&lines, &["com.apple.dock", "com.apple.finder"]);
    assert_eq!(r.0, 0, "{}", r.1);
    assert!(r.1.contains("watched com.apple.dock crashes 0 throttled 0"));
    assert!(r.1.contains("watched com.apple.finder crashes 0 throttled 0"));
    assert!(!r.1.contains("crashes com.apple.Dock.agent"));
}

#[test]
fn a_crash_before_the_shutdown_still_counts_beside_it() {
    let lines = [
        entry(DOCK, "exited due to SIGABRT | sent by Dock[356], ran for 900ms"),
        entry(
            "gui/501/com.apple.Dock.agent [401]",
            "exited due to SIGKILL | sent by launchd[1] during system shutdown, ran for 672561ms",
        ),
    ];
    let r = run_tool(&lines, &["com.apple.dock"]);
    assert_eq!(r.0, 1);
    assert!(r.1.contains("watched com.apple.dock crashes 1 throttled 0"));
}

#[test]
fn a_kill_by_launchd_outside_a_shutdown_counts() {
    let r = run_tool(
        &[entry(DOCK, "exited due to SIGKILL | sent by launchd[1], ran for 100ms")],
        &["com.apple.dock"],
    );
    assert_eq!(r.0, 1);
}

// ---- the branches the Python test left out ----

#[test]
fn counts_most_first_twelve_at_most_and_the_watched_lines() {
    let mut lines = Vec::new();
    for i in 0..14 {
        for _ in 0..(1 + i % 3) {
            lines.push(entry(
                &format!("system/com.example.s{i:02} [{i}]"),
                "exited due to SIGSEGV",
            ));
        }
    }
    lines.push(entry(
        "gui/501/com.example.t",
        "Service only ran for 0 seconds. Pushing respawn out by 10 seconds.",
    ));
    lines.push(entry("gui/501/com.example.t", "Pushing respawn out"));
    // not launchd's, not JSON, no subsystem
    lines.push(entry("other", "exited due to SIGSEGV").replace("/sbin/launchd", "/usr/bin/other"));
    lines.push("garbage \"exited due to SIG".into());
    lines.push(serde_json::json!({"process": "launchd", "message": "exited due to SIGBUS"}).to_string());
    let r = run_tool(&lines, &["COM.EXAMPLE.S0", "com.example.t", "nothing.here"]);
    assert_eq!(r.0, 1);
    let out: Vec<&str> = r.1.lines().collect();
    assert_eq!(
        out,
        [
            "crashes com.example.s02 3",
            "crashes com.example.s05 3",
            "crashes com.example.s08 3",
            "crashes com.example.s11 3",
            "crashes com.example.s01 2",
            "crashes com.example.s04 2",
            "crashes com.example.s07 2",
            "crashes com.example.s10 2",
            "crashes com.example.s13 2",
            "crashes com.example.s00 1",
            "crashes com.example.s03 1",
            "crashes com.example.s06 1",
            "throttled com.example.t 2",
            "watched com.example.s0 crashes 19 throttled 0",
            "watched com.example.t crashes 0 throttled 2",
            "watched nothing.here not-seen (no launchd entry names it)",
        ]
    );
    // a throttle fails a watched service too; one seen that never crashed passes
    let r = run_tool(&lines, &["com.example.t"]);
    assert_eq!(r.0, 1);
    let quiet = [entry(DOCK, "Successfully spawned Dock[356]")];
    assert_eq!(
        run_tool(&quiet, &["dock"]),
        (0, "watched dock crashes 0 throttled 0\n".into(), String::new())
    );
}

#[test]
fn lookups() {
    let look = |who: &str| {
        entry(
            "x",
            &format!("failed lookup: name = com.apple.server.bluetooth.general.xpc, requestor = {who}"),
        )
    };
    let mut lines = vec![look("ContextStoreAgent[512], error = 3"); 5];
    lines.extend(vec![look("tipsd[600], e"); 3]);
    // the requestor runs to the next comma or bracket: here the JSON string's closing quote
    lines.push(look("nocomma"));
    lines.push(entry("x", "failed lookup: name = other, requestor = z"));
    let r = run_tool(&lines, &[]);
    assert_eq!(r, (0, String::new(), String::new()));
    let p = log(&lines);
    let r = run(
        main,
        &[
            "--lookups",
            "com.apple.server.bluetooth.general.xpc",
            p.to_str().unwrap(),
        ],
    );
    assert_eq!(
        r,
        (
            0,
            "lookups ContextStoreAgent 5\nlookups tipsd 3\nlookups nocomma\" 1\n\
             lookups-total com.apple.server.bluetooth.general.xpc 9\n"
                .into(),
            String::new()
        )
    );
    // an empty service is no --lookups
    assert_eq!(run(main, &["--lookups", "", p.to_str().unwrap()]).1, "");
}

#[test]
fn labels() {
    let lines = [
        entry("trailing [12]\n", "exited due to SIGBUS"),
        entry("sp\u{a0}\u{1c}[12]", "exited due to SIGBUS"),
        entry("x [12] y", "exited due to SIGBUS"),
        entry("a/b/c", "exited due to SIGBUS"),
        entry("", "exited due to SIGBUS"),
    ];
    let r = run_tool(&lines, &[]);
    assert_eq!(
        r.1,
        "crashes trailing\n 1\ncrashes sp 1\ncrashes x [12] y 1\ncrashes c 1\ncrashes  1\n"
    );
}

#[test]
fn the_log_is_read_as_python_read_it() {
    // \r\n and \r end lines; members follow one another, zero padding between them
    let a = gzip(
        format!(
            "{}\r\n{}\r",
            entry(DOCK, "exited due to SIGSEGV"),
            entry(DOCK, "exited due to SIGABRT")
        )
        .as_bytes(),
    );
    let p = dir("logcheck").join("l.gz");
    fs::write(&p, [a.clone(), vec![0, 0], a].concat()).unwrap();
    assert_eq!(
        run(main, &[p.to_str().unwrap(), "dock"]).1,
        "crashes com.apple.Dock.agent 4\nwatched dock crashes 4 throttled 0\n"
    );
    // an empty file is an empty log
    fs::write(&p, b"").unwrap();
    assert_eq!(run(main, &[p.to_str().unwrap()]), (0, String::new(), String::new()));
}

#[test]
fn a_log_that_cannot_be_read() {
    let p = dir("logcheck").join("l.gz");
    fs::write(&p, b"plain text\n").unwrap();
    assert_eq!(
        run(main, &[p.to_str().unwrap()]),
        (1, String::new(), "logcheck: Not a gzipped file (b'pl')\n".into())
    );
    let whole = gzip(format!("{}\n", vec![entry(DOCK, "exited due to SIGSEGV"); 200].join("\n")).as_bytes());
    fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    assert_eq!(
        run(main, &[p.to_str().unwrap()]).2,
        "logcheck: Compressed file ended before the end-of-stream marker was reached\n"
    );
    let gone = p.with_file_name("gone.gz");
    assert_eq!(
        run(main, &[gone.to_str().unwrap()]).2,
        format!("logcheck: [Errno 2] No such file or directory: '{}'\n", gone.display())
    );
    // a line that is JSON but not an object, a subsystem that is not text: the Python's errors
    let r = run_tool(&["[\"\\\"exited due to SIG\"]".into()], &[]);
    assert_eq!(r.2, "logcheck: 'list' object has no attribute 'get'\n");
    let r = run_tool(
        &[serde_json::json!({"process": "launchd", "subsystem": 5, "message": "exited due to SIGSEGV"}).to_string()],
        &[],
    );
    assert_eq!(r.2, "logcheck: expected string or bytes-like object, got 'int'\n");
}

#[test]
fn usage() {
    let u = "usage: beringia check logcheck [--lookups MACH-SERVICE] UNIFIEDLOG.jsonl.gz [SERVICE-SUBSTRING...]\n";
    assert_eq!(run(main, &[]), (1, String::new(), u.into()));
    assert_eq!(run(main, &["--lookups", "x"]), (1, String::new(), u.into()));
}
