// SPDX-License-Identifier: GPL-2.0-only
//! Display acceptance's verdict (`beringia check display-check --evidence DIR [--json]`; was
//! tests/acceptance/display_check.py, with the same arguments, output and exit status): one run's evidence directory
//! turned into PASS, or PENDING and its reasons.
//!
//! The run has two capture-probe phases: phase A (probe1.log) and phase B (probe2.log, after the TCC daemon's restart
//! and the second agent start). Both phases must meet every rule; phase B's summary.txt must carry tccd_restarted=1
//! (the run restarts tccd by process and records whether the pid changed), falling back to tccd-restart.log when the
//! marker is absent; the window's events must be in redwindow.log (authoritative when present, with the hide/show
//! pair) or, without it, in summary.txt. The window's side must have worked too: the relay started, the window's
//! control channel connected, and the input check's clicks reached gpud. A missing, unreadable or empty file is a
//! PENDING reason naming it. Exit 0 on PASS, 2 on PENDING; 1, with `display-check: <message>`, where the Python
//! stopped with a traceback (a probe log's number that is no number).
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use beringia_perf::rates::{parse_probe, ProbeSummary, Value};
use regex::Regex;

use crate::py::{self, Cli, Json, Opt};

/// Phase label -> capture-probe log. The phase's name begins each of its reasons.
const PHASES: [(&str, &str); 2] = [("A", "probe1.log"), ("B", "probe2.log")];
/// Frames with a surface per second, from the SUMMARY: (frames - idle) / (frames / avg_fps).
pub const MIN_RATE: f64 = 55.0;
// capture-probe: selected id=31 owner='redwindow' title='' 640x400
static SELECTED_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"selected id=\d+ owner='redwindow'").unwrap());
// A verbose frame line's dirty count; the check of the character before keeps SUMMARY's last_dirty= out.
static DIRTY_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"dirty=(\d+)").unwrap());
/// summary.txt's redwindow_events value must show the phase-B window events.
const SUMMARY_EVENTS: [&str; 3] = ["resized", "shown", "closed"];
/// redwindow.log is authoritative when present: the four scheduled events (resize, hide, show, close).
const REDWINDOW_EVENTS: [&str; 4] = ["resized", "hidden", "shown", "closed"];
/// Lines in tccd-restart.log that mean the kickstart did not restart the daemon.
const TCCD_FAILURES: [&str; 3] = ["Could not find service", "Could not kickstart", "No such process"];
// summary.txt's restart signal: display-acceptance.sh writes 1 only when tccd's pid changed.
static TCCD_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^tccd_restarted=(\d+)[ \t]*$").unwrap());
// tccd-restart.log's pid line: before=<pid> after=<pid> ("none" when not running). \S as Python's: not \x1c-\x1f.
static TCCD_PIDS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^before=([^\s\x1c-\x1f]+) after=([^\s\x1c-\x1f]+)[ \t]*$").unwrap());
static INPUTS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^input_inputs=(-?\d+)[ \t]*$").unwrap());

const CLI: Cli = Cli {
    usage: "usage: beringia check display-check [-h] --evidence EVIDENCE [--json]\n",
    help: "usage: beringia check display-check [-h] --evidence EVIDENCE [--json]

Check a display acceptance run's evidence against the acceptance rules.

options:
  -h, --help           show this help message and exit
  --evidence EVIDENCE  run evidence directory
  --json               print {\"verdict\": ..., \"reasons\": [...]}
",
    prog: "beringia check display-check",
    options: &[
        Opt {
            long: "--evidence",
            takes_value: true,
        },
        Opt {
            long: "--json",
            takes_value: false,
        },
    ],
    positional: "",
    many: false,
    required: &["--evidence"],
    floats: &[],
    ints: &[],
};

/// A file's text as `Path.read_text(errors="replace")` gives it, or None when it is missing or unreadable.
pub fn read(path: &Path) -> Option<String> {
    py::read_text(path).ok()
}

/// `pathlib.Path(arg)`: "" is the current directory.
pub fn dir_arg(arg: &str) -> &Path {
    if arg.is_empty() {
        Path::new(".")
    } else {
        Path::new(arg)
    }
}

fn int(s: &ProbeSummary, key: &str) -> i128 {
    match s.get(key) {
        Value::Int(i) => i,
        Value::Float(f) => f as i128,
    }
}

/// Frames that made progress per second, 0.0 when frames or avg_fps cannot define it.
pub fn rate(s: &ProbeSummary) -> Result<f64, String> {
    let (frames, avg) = (int(s, "frames"), s.get("avg_fps").as_f64());
    if frames <= 0 || avg <= 0.0 {
        return Ok(0.0);
    }
    let elapsed = frames as f64 / avg;
    if elapsed == 0.0 {
        return Err("float division by zero".into());
    }
    Ok((frames - int(s, "idle")) as f64 / elapsed)
}

/// One reason per failed rule of one phase's probe log.
fn check_phase(phase: &str, text: &str, reasons: &mut Vec<String>) -> Result<(), String> {
    let probe = parse_probe(text)?;
    if !text.contains("TCC preflight=1") {
        reasons.push(format!("phase {phase}: TCC preflight is not 1"));
    }
    if !SELECTED_RE.is_match(text) {
        reasons.push(format!("phase {phase}: redwindow is not the selected window"));
    }
    let Some(s) = probe.summary else {
        let why = probe.start_error.unwrap_or_else(|| "no SUMMARY".into());
        reasons.push(format!("phase {phase}: {why}"));
        return Ok(());
    };
    let r = rate(&s)?;
    if r < MIN_RATE {
        reasons.push(format!("phase {phase}: rate {} below 55", py::fixed(r, 2)));
    }
    let (no_surface, idle) = (int(&s, "no_surface"), int(&s, "idle"));
    if no_surface > idle {
        reasons.push(format!("phase {phase}: no_surface {no_surface} above idle {idle}"));
    }
    let lock_failed = int(&s, "lock_failed");
    if lock_failed != 0 {
        reasons.push(format!("phase {phase}: lock_failed is {lock_failed}"));
    }
    let stopped = int(&s, "stoppedWithError");
    if stopped != 0 {
        reasons.push(format!("phase {phase}: stoppedWithError is {stopped}"));
    }
    if int(&s, "seed_changes") <= 0 {
        reasons.push(format!("phase {phase}: seed_changes is 0"));
    }
    Ok(())
}

/// Whether a text has a `dirty=N` with N at least 1 that is not the end of a longer name (`last_dirty=`).
fn has_dirty(text: &str) -> bool {
    DIRTY_RE.captures_iter(text).any(|c| {
        let at = c.get(0).unwrap().start();
        let before = text[..at].bytes().next_back();
        let word = before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
        // int(count) >= 1: any digit but zero (Unicode digits included)
        !word && !matches!(py::parse_int(&c[1], false), py::Int::Ok(0))
    })
}

/// redwindow.log records all four events; summary.txt covers only its three, and stands in only without the log.
fn window_events_ok(dir: &Path) -> bool {
    if let Some(log) = read(&dir.join("redwindow.log")) {
        return REDWINDOW_EVENTS.iter().all(|w| log.contains(w));
    }
    if let Some(summary) = read(&dir.join("summary.txt")) {
        for line in py::splitlines(&summary) {
            if let Some(events) = line.strip_prefix("redwindow_events=") {
                return SUMMARY_EVENTS.iter().all(|w| events.contains(w));
            }
        }
    }
    false
}

/// The reason phase B's tccd restart is missing or failed, else None. summary.txt's tccd_restarted marker is
/// authoritative when present; older evidence falls back to tccd-restart.log, where an empty file is a restart that
/// printed nothing (it succeeded) and a before=<pid> after=<pid> line needs two live pids that differ.
fn tccd_restart_reason(dir: &Path) -> Option<String> {
    if let Some(summary) = read(&dir.join("summary.txt")) {
        if let Some(m) = TCCD_MARKER_RE.captures(&summary) {
            return (&m[1] != "1").then(|| "phase B: tccd restart failed (marker)".into());
        }
    }
    let Some(text) = read(&dir.join("tccd-restart.log")) else {
        return Some("phase B: tccd-restart.log missing".into());
    };
    for line in py::splitlines(&text) {
        if TCCD_FAILURES.iter().any(|m| line.contains(m)) {
            return Some(format!("phase B: tccd restart failed: {}", py::strip(line)));
        }
    }
    if let Some(m) = TCCD_PIDS_RE.captures(&text) {
        let (before, after) = (&m[1], &m[2]);
        if before == "none" || after == "none" || before == after {
            return Some(format!("phase B: tccd did not restart (before={before} after={after})"));
        }
    }
    None
}

/// The window's side of the run, which the probes inside macOS do not see: the relay started (its READY line; else
/// its last error), the window's control channel connected (else no input reaches macOS), and the input check's
/// clicks reached gpud (input_inputs > 0, when the run made the check). Display acceptance run 20261214-093724 had
/// none of the three and every probe rule met.
fn display_side_reasons(dir: &Path) -> Vec<String> {
    let mut reasons = Vec::new();
    match read(&dir.join("relay-acceptance.log")) {
        None => reasons.push("relay-acceptance.log missing".into()),
        Some(relay) if !relay.contains("VAIL2_RELAY_READY") => {
            let last = py::splitlines(&relay)
                .into_iter()
                .rfind(|l| l.starts_with("beringia-relay:"))
                .map(|l| format!(": {}", py::strip(l)));
            reasons.push(format!("the relay did not start{}", last.unwrap_or_default()));
        }
        Some(_) => {}
    }
    match read(&dir.join("windows-acceptance.log")) {
        None => reasons.push("windows-acceptance.log missing".into()),
        Some(w) if !w.contains("control connected") => {
            reasons.push("the window's control channel never connected (no input reaches macOS)".into())
        }
        // the last word on it: minimized and not restored (crates/windows/src/fps.rs's lines)
        Some(w)
            if py::splitlines(&w)
                .into_iter()
                .rfind(|l| l.contains("the window is minimized") || l.contains("the window is restored"))
                .is_some_and(|l| l.contains("minimized")) =>
        {
            reasons.push(
                "the window was minimized when the run ended (it shows and acknowledges no frame while it is)".into(),
            )
        }
        Some(_) => {}
    }
    let summary = read(&dir.join("summary.txt")).unwrap_or_default();
    if let Some(m) = INPUTS_RE.captures(&summary) {
        let v = &m[1];
        let none = match py::parse_int(v, false) {
            py::Int::Ok(n) => n <= 0,
            // more than 127 bits: its sign decides
            _ => v.starts_with('-'),
        };
        if none {
            reasons.push(format!("input: no click reached gpud (input_inputs={v})"));
        }
    }
    reasons
}

/// An evidence directory's verdict: ("PASS", []) or ("PENDING", reasons).
pub fn check_evidence(dir: &Path) -> Result<(&'static str, Vec<String>), String> {
    let mut reasons = Vec::new();
    let mut dirty = false;
    for (phase, name) in PHASES {
        let text = read(&dir.join(name)).unwrap_or_default();
        if text.is_empty() {
            reasons.push(format!("phase {phase}: {name} missing"));
            continue;
        }
        dirty |= has_dirty(&text);
        check_phase(phase, &text, &mut reasons)?;
    }
    // --verbose logs a dirty= count per frame; the changing window must show a non-empty one.
    if !dirty {
        reasons.push("phase B: no verbose dirty= line".into());
    }
    reasons.extend(tccd_restart_reason(dir));
    if !window_events_ok(dir) {
        reasons.push("phase B: window events missing".into());
    }
    reasons.extend(display_side_reasons(dir));
    Ok((if reasons.is_empty() { "PASS" } else { "PENDING" }, reasons))
}

/// `beringia check display-check --evidence DIR [--json]`.
pub fn main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(args, out, err) {
        Ok(a) => a,
        Err(status) => return status,
    };
    let (verdict, reasons) = match check_evidence(dir_arg(args.get("--evidence").unwrap())) {
        Ok(v) => v,
        Err(e) => {
            let _ = writeln!(err, "display-check: {e}");
            return 1;
        }
    };
    if args.get("--json").is_some() {
        let v = Json::dict([
            ("verdict", Json::Str(verdict.into())),
            ("reasons", Json::List(reasons.into_iter().map(Json::Str).collect())),
        ]);
        let _ = writeln!(out, "{}", py::dumps_line(&v));
        return if verdict == "PASS" { 0 } else { 2 };
    }
    let _ = writeln!(out, "{verdict}");
    for r in &reasons {
        let _ = writeln!(out, "{r}");
    }
    if verdict == "PASS" {
        0
    } else {
        2
    }
}
