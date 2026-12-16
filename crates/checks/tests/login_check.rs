// SPDX-License-Identifier: GPL-2.0-only
//! `beringia check login-check` on made-up unified logs shaped like the cold and warm runs of the record
//! (docs/research/2026-12-08-first-login-black-screen.md): the cases of tests/tools/test_login_check.py, then the
//! branches it left out.
mod common;

use std::fs;
use std::path::PathBuf;

use beringia_checks::login_check::{fromisoformat, main};
use common::{dir, gzip, run};

/// A line of boot `boot` at t seconds after 2026-12-08T10:00:00 UTC.
fn line(boot: &str, t: f64, process: &str, message: &str) -> String {
    let us = (t * 1e6).round() as u64;
    let (s, us) = (us / 1_000_000, us % 1_000_000);
    let ts = format!("2026-12-08T10:{:02}:{:02}.{us:06}000Z", s / 60, s % 60);
    serde_json::json!({"timestamp": ts, "boot_uuid": boot, "process": process, "message": message}).to_string()
}

const LOGINWINDOW: &str = "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow";

fn boot_lines(boot: &str, session: Option<f64>, dock: Option<f64>, new_user: bool, filler: usize) -> Vec<String> {
    let mut out = vec![line(boot, 0.0, "/sbin/launchd", "hello, launchd")];
    out.extend((0..filler).map(|i| {
        line(
            boot,
            1.0 + i as f64 * 0.001,
            "/usr/libexec/trustd",
            "SecKeyVerifySignature",
        )
    }));
    if let Some(s) = session {
        out.push(line(boot, s, LOGINWINDOW, "SASetSessionState: enter"));
        // the second one of a login (signalSessionReady) is not the start
        out.push(line(boot, s + 30.0, LOGINWINDOW, "SASetSessionState: enter"));
    }
    if new_user {
        out.push(line(
            boot,
            session.unwrap_or(0.0) + 1.3,
            "/System/Library/CoreServices/UserAccountUpdater",
            "Previous OS Build: nil, was newUser: true",
        ));
    }
    if let Some(d) = dock {
        out.push(line(
            boot,
            d,
            "/sbin/launchd",
            "Successfully spawned Dock[359] because non-ipc demand",
        ));
    }
    out
}

fn boot(id: &str, session: Option<f64>, dock: Option<f64>) -> Vec<String> {
    boot_lines(id, session, dock, false, 1200)
}

/// (run directory, its log) holding these lines.
fn run_dir(lines: &[String]) -> (PathBuf, PathBuf) {
    let d = dir("login");
    fs::create_dir_all(d.join("macos-logs")).unwrap();
    let p = d.join("macos-logs").join("unifiedlog.jsonl.gz");
    fs::write(&p, gzip(format!("{}\n", lines.join("\n")).as_bytes())).unwrap();
    (d, p)
}

fn run_tool(lines: &[String], args: &[&str], as_run_dir: bool) -> (i32, String, String) {
    let (d, p) = run_dir(lines);
    let target = if as_run_dir { d } else { p };
    let mut a: Vec<&str> = args.to_vec();
    a.push(target.to_str().unwrap());
    run(main, &a)
}

fn has_line(out: &str, start: &str) -> bool {
    out.lines().any(|l| l.starts_with(start))
}

#[test]
fn a_run_on_the_warm_image_passes() {
    // run 20261209-074641: session 18.32, Dock 22.08
    let r = run_tool(&boot("WARM", Some(18.32), Some(22.08)), &[], true);
    assert_eq!(r.0, 0, "{r:?}");
    assert!(has_line(&r.1, "one-boot  ok: 1 boot"));
    assert!(has_line(&r.1, "not-new   ok"));
    assert!(has_line(&r.1, "dock      ok: Dock 3.76 s after the session began"));
}

#[test]
fn a_first_login_fails_twice() {
    // run 20261208-032948: session 28.30, UserAccountUpdater for a new user, Dock 57.11
    let r = run_tool(&boot_lines("COLD", Some(28.30), Some(57.11), true, 1200), &[], false);
    assert_eq!(r.0, 1);
    assert!(has_line(&r.1, "not-new   FAIL: UserAccountUpdater says"));
    assert!(has_line(
        &r.1,
        "dock      FAIL: Dock 28.81 s after the session began (limit 10 s)"
    ));
    assert!(has_line(&r.1, "one-boot  ok"));
}

#[test]
fn the_golden_images_own_boot_left_in_the_log_fails() {
    let mut lines = boot_lines("WARMUP", Some(28.0), Some(57.0), true, 1200);
    lines.extend(boot("RUN", Some(18.0), Some(19.0)));
    let r = run_tool(&lines, &[], false);
    assert_eq!(r.0, 1);
    assert!(has_line(&r.1, "one-boot  FAIL: 2 boot(s) in the log"));
    // judged on the last boot, the run's own
    assert!(has_line(&r.1, "not-new   ok"));
    assert!(has_line(&r.1, "dock      ok: Dock 1.00 s"));
}

#[test]
fn a_few_stray_lines_of_another_boot_are_not_a_boot() {
    let mut lines = vec![line("STRAY", 0.0, "/sbin/launchd", "x"); 5];
    lines.extend(boot("RUN", Some(18.0), Some(19.0)));
    assert_eq!(run_tool(&lines, &[], false).0, 0);
}

#[test]
fn dock_never_spawned() {
    let r = run_tool(&boot("RUN", Some(18.0), None), &[], false);
    assert_eq!(r.0, 1);
    assert!(has_line(&r.1, "dock      FAIL: launchd never spawned Dock"));
}

#[test]
fn the_limit_is_an_option() {
    let lines = boot("RUN", Some(18.0), Some(24.0));
    assert_eq!(run_tool(&lines, &[], false).0, 0);
    let r = run_tool(&lines, &["--max-dock", "5"], false);
    assert_eq!(r.0, 1);
    assert!(r.1.contains("(limit 5 s)"));
}

#[test]
fn no_login_at_all_is_not_a_verdict() {
    let (_, p) = run_dir(&boot("RUN", None, None));
    let r = run(main, &[p.to_str().unwrap()]);
    assert_eq!(r.0, 2);
    assert_eq!(r.2, format!("login_check: no login in {} (1 boot(s))\n", p.display()));
}

#[test]
fn a_missing_log() {
    let p = dir("login").join("nowhere");
    let r = run(main, &[p.to_str().unwrap()]);
    assert_eq!(
        r,
        (
            2,
            String::new(),
            format!("login_check: [Errno 2] No such file or directory: '{}'\n", p.display())
        )
    );
}

// ---- the branches the Python test left out ----

#[test]
fn the_whole_output() {
    let r = run_tool(&boot("RUN", Some(18.0), Some(19.5)), &["--max-dock=2.5"], false);
    assert_eq!(
        r,
        (
            0,
            "one-boot  ok: 1 boot(s) in the log\nnot-new   ok: no first-login line of UserAccountUpdater\n\
             dock      ok: Dock 1.50 s after the session began (limit 2.5 s)\n"
                .into(),
            String::new()
        )
    );
    // Dock before the session, a limit of 1e7 in %g
    let r = run_tool(&boot("RUN", Some(18.0), Some(17.0)), &["--max-dock", "12345678"], false);
    assert!(
        has_line(
            &r.1,
            "dock      FAIL: Dock -1.00 s after the session began (limit 1.23457e+07 s)"
        ),
        "{}",
        r.1
    );
}

#[test]
fn a_boot_needs_1000_lines() {
    let r = run_tool(&boot_lines("RUN", Some(18.0), Some(19.0), false, 995), &[], false);
    assert_eq!(r.0, 2);
    assert!(r.2.ends_with("(1 boot(s))\n"));
}

#[test]
fn logs_that_cannot_be_read() {
    let (_, p) = run_dir(&[]);
    fs::write(&p, b"text\n").unwrap();
    assert_eq!(
        run(main, &[p.to_str().unwrap()]).2,
        "login_check: Not a gzipped file (b'te')\n"
    );
    // a file cut short is the Python's EOFError, not an OSError: a traceback, exit 1
    let whole = gzip(format!("{}\n", boot("RUN", Some(18.0), Some(19.0)).join("\n")).as_bytes());
    fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    assert_eq!(
        run(main, &[p.to_str().unwrap()]),
        (
            1,
            String::new(),
            "login-check: Compressed file ended before the end-of-stream marker was reached\n".into()
        )
    );
    // a line that is not an object, a timestamp that is not one
    let r = run_tool(&["[1, 2]".into()], &[], false);
    assert_eq!(
        (r.0, r.2.as_str()),
        (1, "login-check: 'list' object has no attribute 'get'\n")
    );
    let mut lines = boot("RUN", None, None);
    lines.push(
        serde_json::json!({"timestamp": "yesterday", "boot_uuid": "RUN", "process": "loginwindow",
                           "message": "SASetSessionState: enter"})
        .to_string(),
    );
    let r = run_tool(&lines, &[], false);
    assert_eq!(
        (r.0, r.2.as_str()),
        (1, "login-check: Invalid isoformat string: 'yesterday'\n")
    );
}

#[test]
fn timestamps() {
    assert_eq!(
        fromisoformat("2026-12-08T23:16:12.607000"),
        Ok((2026, 12, 8, 23, 16, 12, 607000, None))
    );
    assert_eq!(fromisoformat("2026-12-08 23:16"), Ok((2026, 12, 8, 23, 16, 0, 0, None)));
    assert_eq!(fromisoformat("20261208T231612"), Ok((2026, 12, 8, 23, 16, 12, 0, None)));
    assert_eq!(
        fromisoformat("2026-12-08T23:16:12.6+01"),
        Ok((2026, 12, 8, 23, 16, 12, 600000, Some(3600)))
    );
    assert_eq!(fromisoformat("2026-12-08"), Ok((2026, 12, 8, 0, 0, 0, 0, None)));
    assert!(fromisoformat("2026-02-30").is_err());
    assert!(fromisoformat("x").is_err());
    // an offset is the time it names, wherever the checker runs (within the 26 characters read)
    let mut lines = boot("RUN", None, None);
    for (t, process, msg) in [
        ("2026-12-08T10:00:00+01:00", "loginwindow", "SASetSessionState: enter"),
        ("2026-12-08T09:00:02.25+00", "launchd", "Successfully spawned Dock[1]"),
    ] {
        lines.push(
            serde_json::json!({"timestamp": t, "boot_uuid": "RUN", "process": process, "message": msg}).to_string(),
        );
    }
    assert!(has_line(&run_tool(&lines, &[], false).1, "dock      ok: Dock 2.25 s"));
}
