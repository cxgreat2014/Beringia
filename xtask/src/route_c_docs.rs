// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask docs route-c [--repo PATH] [--gpud-dir DIR] [--windows-dir DIR] [--skip-probes]` (was
//! tests/gpu/route-c-docs-check.py, with the same arguments, output and exit status): Route C V1's acceptance note and
//! READMEs checked against the repository.
//!
//! - Every document it names exists and is readable: the acceptance note, `crates/windows/README.md`,
//!   `crates/relay/README.md`, `tools/disk/README.md`, `docs/current-issues.md` and two of docs/development.
//! - Every repository-relative path named by those documents (in fenced command blocks and in backticked spans) exists.
//!   Absolute guest paths (`/usr/local/libexec`...), output paths (`$BERINGIA_WORK`...), URLs and placeholders are not
//!   repository paths and are skipped; a short, explicit allowlist covers paths quoted from another tree. A backticked
//!   path whose first segment is one edit away from a repository root (`toolz/...` for `tools/...`) is a failure; an
//!   unknown first segment is warned about rather than silently ignored.
//! - The acceptance note still marks every real gate (capture-probe, capture-agent, capture-presenter, capture-soak)
//!   PENDING, and every per-task "Real gate" cell is PENDING too. A gate row or cell that says PASS/COMPLETE/DONE, or a
//!   missing gate or task row, is a failure.
//! - `cargo xtask route-c-e2e --help`, `--list` and `--real` answer without a guest (run in this process); `--real`
//!   must still say STATUS: PENDING. Nothing here boots macOS, calls runq, starts a VM or runs a stage suite.
//! - With `--gpud-dir DIR` (`$BERINGIA_GPUD_OUT`, where `cargo xtask gpud` writes) the capture test binaries must exist;
//!   with `--windows-dir DIR` (`$BERINGIA_BUILD/windows`, where `cargo xtask windows` writes) the Windows side's must.
//!
//! The status is 0 only when every check passes; a missing document, a missing path, a misspelled repository root, a
//! gate wrongly marked PASS or a failing probe gives 1.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use beringia_artifacts::py::resolve;
use beringia_perf::py::{self, Cli, Opt};
use regex::Regex;

use crate::route_c_e2e;

/// The documents checked; the first is the acceptance note.
pub const DOCS: [&str; 7] = [
    "docs/research/2026-12-05-route-c-v1-acceptance.md",
    "crates/windows/README.md",
    "crates/relay/README.md",
    "tools/disk/README.md",
    "docs/current-issues.md",
    "docs/development/layout.md",
    "docs/development/testing.md",
];

const GATE_MARKERS: [(&str, &[&str]); 3] = [
    (
        "capture-probe",
        &["BERINGIA_GATE=capture-probe", "BERINGIA_GATE=display-acceptance"],
    ),
    ("capture-agent", &["BERINGIA_GATE=capture-agent"]),
    ("capture-presenter", &["BERINGIA_GATE=capture-presenter"]),
];

const GATES: [&str; 4] = ["capture-probe", "capture-agent", "capture-presenter", "capture-soak"];
const TASK_IDS: [&str; 12] = ["A1", "A2", "A3", "A4", "B1", "B2", "B3", "C0", "C1", "C2", "C3", "C4"];
const TOP_LEVEL: [&str; 9] = [
    "gpu", "tools", "tests", "scripts", "native", "patches", "crates", "xtask", "docs",
];

/// Paths quoted from another tree or deliberately untracked; the reason is printed. Keep this list short.
const EXTERNAL_PATHS: [(&str, &str); 2] = [
    (
        "tools/hosted/gui-user.py",
        "xnulinux's tree, quoted as provenance (not this repository)",
    ),
    (
        "tools/perf/vk-probe",
        "built locally, deliberately untracked; referenced in current-issues",
    ),
];

/// First segments that are deliberately not repository roots in these documents: guest/host absolute paths, WSL and
/// Windows namespaces, run/build/output trees, and relative prose paths. A path starting with one is not checked.
const NONREPO_PREFIXES: &[&str] = &[
    "home",
    "mnt",
    "usr",
    "var",
    "private",
    "system",
    "library",
    "applications",
    "volumes",
    "dev",
    "proc",
    "sys",
    "tmp",
    "etc",
    "opt",
    "bin",
    "sbin",
    "root",
    "wsl",
    "wslg",
    "sessions",
    "session",
    "basenamedobjects",
    "runs",
    "build",
    "out",
    "src",
    "deps",
    "vendor",
    "node_modules",
    "config",
    "perf",
    "apps",
    "gui",
    "e2e",
    "research",
    "run",
    "chrome",
    "dock.app",
    "microsoft",
    "safari",
    "version",
    "versions",
    "build144-b4",
    "build144-family",
    "user",
    "powerd.bundle",
];

/// The artifacts each build root receives: `cargo xtask gpud` writes into $BERINGIA_GPUD_OUT, `cargo xtask windows`
/// into $BERINGIA_BUILD/windows.
const GPUD_ARTIFACTS: [&str; 2] = ["capture-ring-test", "capture-chain-test"];
const WINDOWS_ARTIFACTS: [&str; 6] = [
    "beringia-ui.exe",
    "beringia.exe",
    "beringiad.exe",
    "beringia-windows.exe",
    "poke.exe",
    "beringia-relay",
];

const FENCE: &str = "```";
const PATH_TRIM: &[char] = &['.', ',', ';', ':', ')', ']', '}', '"', '\''];
const PATH_SKIP: &[char] = &['{', '}', '$', '<', '>', '*', '?', '[', ']', '|', '\\'];

static INLINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`\n]+)`").unwrap());
/// A path-like token: a first segment and at least one more, matched where the character before is not
/// `[\w./$-]` (the Python pattern's lookbehind, which `regex` has not; `path_candidates` checks it). Braces,
/// wildcards and placeholders are kept in the token so the whole pattern can be skipped.
static PATH_CANDIDATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9_.-]*(?:/[A-Za-z0-9_.{}<>*?+,-]+)+").unwrap());
/// Python's `\s` in a str pattern: Unicode's White_Space and the separators \x1c-\x1f.
const WS: &str = r"[\s\x1c-\x1f]";
static GATE_ROW_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^\|{WS}*\**{WS}*(capture-probe|capture-agent|capture-presenter|capture-soak)\b[^|]*\|{WS}*([^|]*?){WS}*\|"
    ))
    .unwrap()
});
/// A prose line that claims a real gate is done. Table rows are handled by the gate table; this catches a stray
/// sentence outside it.
static GATE_CLAIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(capture-probe|capture-agent|capture-presenter|capture-soak)(?: gate)?\b[^.`|]{0,80}?\b(PASS|PASSED|COMPLETE|COMPLETED|DONE|GREEN)\b",
    )
    .unwrap()
});
static SEPARATOR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:?-{3,}:?$").unwrap());
static TASK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[ABC]\d+$").unwrap());

/// The probes: label, the runner's arguments, the strings its output must hold.
const PROBES: [(&str, &[&str], &[&str]); 3] = [
    ("route-c-e2e --help", &["--help"], &[]),
    (
        "route-c-e2e --list",
        &["--list"],
        &[
            "capture-ring",
            "capture-surface",
            "capture-chain",
            "viewer-link2",
            "relay",
            "windows",
        ],
    ),
    (
        "route-c-e2e --real",
        &["--real"],
        &[
            "STATUS: PENDING",
            "capture-probe",
            "capture-agent",
            "capture-presenter",
            "capture-soak",
        ],
    ),
];

const STATUS_FORBIDDEN: [&str; 7] = ["PASS", "PASSED", "COMPLETE", "COMPLETED", "DONE", "GREEN", "成功"];

/// The checks' verdicts as they are printed: PASS, WARN and FAIL lines, the failures counted.
pub struct Checker<'a> {
    pub repo: PathBuf,
    pub failures: Vec<String>,
    out: &'a mut dyn Write,
}

impl<'a> Checker<'a> {
    pub fn new(repo: PathBuf, out: &'a mut dyn Write) -> Self {
        Checker {
            repo,
            failures: Vec::new(),
            out,
        }
    }

    fn line(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }

    fn pass(&mut self, text: &str) {
        self.line(&format!("PASS {text}"));
    }

    fn warn(&mut self, text: &str) {
        self.line(&format!("WARN {text}"));
    }

    fn fail(&mut self, text: &str) {
        self.line(&format!("FAIL {text}"));
        self.failures.push(text.to_string());
    }
}

/// 0 when equal, 1 for one insertion, deletion or substitution, 2 otherwise.
pub fn edit_distance_at_most_one(left: &str, right: &str) -> u8 {
    let (mut l, mut r): (Vec<char>, Vec<char>) = (left.chars().collect(), right.chars().collect());
    if l == r {
        return 0;
    }
    if l.len().abs_diff(r.len()) > 1 {
        return 2;
    }
    if l.len() == r.len() {
        return if l.iter().zip(&r).filter(|(a, b)| a != b).count() == 1 {
            1
        } else {
            2
        };
    }
    if l.len() > r.len() {
        std::mem::swap(&mut l, &mut r);
    }
    let mut i = 0;
    while i < l.len() && l[i] == r[i] {
        i += 1;
    }
    if l[i..] == r[i + 1..] {
        1
    } else {
        2
    }
}

/// The units of a document: ("command", line) for a line of a fenced block, ("span", text) for inline code.
pub fn iter_units(text: &str) -> Vec<(&'static str, &str)> {
    let mut units = Vec::new();
    let mut in_fence = false;
    for line in py::splitlines(text) {
        if py::strip(line).starts_with(FENCE) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            units.push(("command", line));
        } else {
            for c in INLINE_RE.captures_iter(line) {
                units.push(("span", c.get(1).unwrap().as_str()));
            }
        }
    }
    units
}

/// Python's `\w` of a str pattern: a letter or a number, or `_`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The path candidates of one unit, as `finditer` of the Python pattern found them.
fn path_candidates(unit: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut prev: Option<char> = None;
    let mut i = 0;
    while i < unit.len() {
        let c = unit[i..].chars().next().unwrap();
        let blocked = prev.is_some_and(|p| is_word(p) || "./$-".contains(p));
        if !blocked {
            if let Some(m) = PATH_CANDIDATE_RE.find(&unit[i..]) {
                found.push(m.as_str());
                let end = i + m.end();
                prev = unit[..end].chars().next_back();
                i = end;
                continue;
            }
        }
        prev = Some(c);
        i += c.len_utf8();
    }
    found
}

/// What a path-like token is: a repository path, one edit from a repository root (with the root), or unknown.
#[derive(Debug, PartialEq)]
pub enum Kind {
    Repo,
    Near(&'static str),
    Unknown,
}

/// The path-like tokens of one unit and what each is; tokens under a known non-repository namespace are left out.
pub fn classify_paths(unit: &str) -> Vec<(String, Kind)> {
    let mut v = Vec::new();
    for m in path_candidates(unit) {
        let token = m.trim_end_matches(PATH_TRIM);
        if token.is_empty() || token.contains(PATH_SKIP) {
            continue;
        }
        let token = token.trim_end_matches('/');
        if token.is_empty() {
            continue;
        }
        let first = token.split('/').next().unwrap_or("").to_lowercase();
        if first.chars().count() < 2 {
            continue;
        }
        if TOP_LEVEL.contains(&first.as_str()) {
            v.push((token.to_string(), Kind::Repo));
        } else if NONREPO_PREFIXES.contains(&first.as_str()) {
            continue;
        } else {
            let mut suggestions: Vec<&'static str> = TOP_LEVEL
                .iter()
                .copied()
                .filter(|root| edit_distance_at_most_one(&first, root) == 1)
                .collect();
            suggestions.sort();
            match suggestions.first() {
                Some(s) => v.push((token.to_string(), Kind::Near(s))),
                None => v.push((token.to_string(), Kind::Unknown)),
            }
        }
    }
    v
}

/// The documents read, in order; a missing or unreadable one is a failure.
fn check_documents(checker: &mut Checker) -> Vec<(&'static str, String)> {
    let mut texts = Vec::new();
    for rel in DOCS {
        let path = checker.repo.join(rel);
        if path.is_file() {
            match py::read_text(&path) {
                Ok(text) => {
                    checker.pass(&format!("doc {rel} ({} bytes)", text.chars().count()));
                    texts.push((rel, text));
                }
                Err(e) => checker.fail(&format!(
                    "doc {rel} unreadable: {}",
                    py::os_error(&e, &path.to_string_lossy())
                )),
            }
        } else {
            checker.fail(&format!("doc {} is missing", path.display()));
        }
    }
    texts
}

fn text_of<'t>(texts: &'t [(&str, String)], rel: &str) -> Option<&'t str> {
    texts.iter().find(|(r, _)| *r == rel).map(|(_, t)| t.as_str())
}

/// The acceptance runbooks must name the gate whose preflight guards them.
fn check_gate_markers(checker: &mut Checker, texts: &[(&str, String)]) {
    let rel = DOCS[0];
    let text = text_of(texts, rel).unwrap_or("");
    for (gate, markers) in GATE_MARKERS {
        for marker in markers {
            if text.contains(marker) {
                checker.pass(&format!("{gate} runbook names {marker}"));
            } else {
                checker.fail(&format!("{gate} runbook does not name {marker} ({rel})"));
            }
        }
    }
}

/// Every repository path named in a command or a backticked span must exist.
fn check_paths(checker: &mut Checker, texts: &[(&str, String)]) {
    for (rel, text) in texts {
        let (mut commands, mut spans) = (0, 0);
        let mut repo_tokens = BTreeSet::new();
        let mut near_misses = BTreeSet::new();
        let mut unknown = BTreeSet::new();
        for (kind, unit) in iter_units(text) {
            if kind == "command" {
                if !py::strip(unit).is_empty() {
                    commands += 1;
                }
            } else {
                spans += 1;
            }
            for (token, kind) in classify_paths(unit) {
                match kind {
                    Kind::Repo => {
                        repo_tokens.insert(token);
                    }
                    Kind::Near(s) => {
                        near_misses.insert((token, s));
                    }
                    Kind::Unknown => {
                        unknown.insert(token);
                    }
                }
            }
        }
        let externals: BTreeMap<&str, &str> = EXTERNAL_PATHS.into_iter().collect();
        let mut missing = Vec::new();
        let mut allowlisted = Vec::new();
        for token in &repo_tokens {
            if externals.contains_key(token.as_str()) {
                allowlisted.push(token.as_str());
            } else if !checker.repo.join(token).exists() {
                missing.push(token.as_str());
            }
        }
        for (token, suggestion) in &near_misses {
            checker.fail(&format!(
                "path {token} (named in {rel}) has an unknown top-level prefix; did you mean {suggestion}/?"
            ));
        }
        for token in &unknown {
            checker.warn(&format!(
                "path {token} (named in {rel}) has an unrecognized top-level prefix; not checked"
            ));
        }
        if missing.is_empty() {
            checker.pass(&format!(
                "paths {rel} ({commands} commands, {spans} spans, {} unique paths)",
                repo_tokens.len()
            ));
        } else {
            for token in missing {
                checker.fail(&format!("path {token} (named in {rel}) does not exist"));
            }
        }
        for token in allowlisted {
            checker.pass(&format!("external {token} (allowlisted: {})", externals[token]));
        }
    }
}

fn split_table_row(line: &str) -> Vec<String> {
    py::strip(line)
        .trim_matches('|')
        .split('|')
        .map(|c| py::strip(c).to_string())
        .collect()
}

fn is_separator(cells: &[String]) -> bool {
    !cells.is_empty() && cells.iter().all(|c| SEPARATOR_RE.is_match(&c.replace(' ', "")))
}

/// Python's `str.lstrip()`.
fn lstrip(s: &str) -> &str {
    s.trim_start_matches(py::is_space)
}

/// Each Markdown table: its header cells and data rows.
pub fn iter_tables(text: &str) -> Vec<(Vec<String>, Vec<Vec<String>>)> {
    let lines = py::splitlines(text);
    let mut tables = Vec::new();
    let mut i = 0;
    while i + 1 < lines.len() {
        if lstrip(lines[i]).starts_with('|') && lstrip(lines[i + 1]).starts_with('|') {
            let header = split_table_row(lines[i]);
            if is_separator(&split_table_row(lines[i + 1])) {
                let mut rows = Vec::new();
                i += 2;
                while i < lines.len() && lstrip(lines[i]).starts_with('|') {
                    rows.push(split_table_row(lines[i]));
                    i += 1;
                }
                tables.push((header, rows));
                continue;
            }
        }
        i += 1;
    }
    tables
}

const DECOR: &[char] = &['*', '_', '`', ' '];

/// A status cell as compared: blanks and Markdown emphasis off, upper case.
pub fn normalize_status(cell: &str) -> String {
    py::strip(cell).trim_matches(DECOR).to_uppercase()
}

/// True only for PENDING, optionally with a parenthetical qualifier that says nothing of a pass.
pub fn status_is_pending(cell: &str) -> bool {
    let text = normalize_status(cell);
    if text == "PENDING" {
        return true;
    }
    if !(text.starts_with("PENDING (") && text.ends_with(')')) {
        return false;
    }
    !STATUS_FORBIDDEN.iter().any(|w| text.contains(w))
}

fn check_gates(checker: &mut Checker, texts: &[(&str, String)]) {
    let rel = DOCS[0];
    let Some(text) = text_of(texts, rel) else { return };

    // The capture-probe/capture-agent/capture-presenter/capture-soak status table.
    let mut statuses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in py::splitlines(text) {
        if let Some(c) = GATE_ROW_RE.captures(line) {
            statuses
                .entry(c[1].to_lowercase())
                .or_default()
                .push(normalize_status(&c[2]));
        }
    }
    for gate in GATES {
        let Some(rows) = statuses.get(gate) else {
            checker.fail(&format!("gate {gate} has no status row in {rel}"));
            continue;
        };
        let wrong: BTreeSet<&str> = rows
            .iter()
            .filter(|s| !status_is_pending(s))
            .map(String::as_str)
            .collect();
        if wrong.is_empty() {
            let n = rows.len();
            checker.pass(&format!(
                "gate {gate} PENDING ({n} row{})",
                if n == 1 { "" } else { "s" }
            ));
        } else {
            let wrong: Vec<&str> = wrong.into_iter().collect();
            checker.fail(&format!(
                "gate {gate} is marked {} in {rel}; every real gate must stay PENDING",
                wrong.join(", ")
            ));
        }
    }

    // The per-task table's "Real gate" column.
    let mut task_status: BTreeMap<String, String> = BTreeMap::new();
    for (header, rows) in iter_tables(text) {
        let lowered: Vec<String> = header
            .iter()
            .map(|c| c.to_lowercase().trim_matches(DECOR).to_string())
            .collect();
        let Some(column) = lowered.iter().position(|c| c == "real gate") else {
            continue;
        };
        for row in rows {
            let task = row
                .first()
                .map(|c| c.trim_matches(DECOR).to_uppercase())
                .unwrap_or_default();
            if !TASK_RE.is_match(&task) {
                continue;
            }
            if column >= row.len() {
                checker.fail(&format!("task {task} has no Real gate cell in {rel}"));
                continue;
            }
            task_status.insert(task, normalize_status(&row[column]));
        }
    }
    for task in TASK_IDS {
        match task_status.get(task) {
            None => checker.fail(&format!("task {task} has no Real gate row in {rel}")),
            Some(status) if !status_is_pending(status) => checker.fail(&format!(
                "task {task} is marked Real gate {status} in {rel}; every task's real gate must stay PENDING"
            )),
            Some(_) => checker.pass(&format!("task {task} Real gate PENDING")),
        }
    }

    // A sentence such as "capture-probe PASSED" outside the table is also a wrong claim.
    for (number, line) in py::splitlines(text).into_iter().enumerate() {
        if lstrip(line).starts_with('|') {
            continue;
        }
        if let Some(c) = GATE_CLAIM_RE.captures(line) {
            checker.fail(&format!(
                "gate {} claimed {} at {rel}:{}: {}",
                c[1].to_lowercase(),
                c[2].to_uppercase(),
                number + 1,
                py::strip(line)
            ));
        }
    }
}

/// One probe: `cargo xtask route-c-e2e ARGS`, run in this process; status 0 and the expected strings in its output.
fn run_probe(checker: &mut Checker, label: &str, arguments: &[&str], expected: &[&str]) {
    let argv: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
    let ctx = route_c_e2e::Ctx::new(&checker.repo);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = route_c_e2e::main(&argv, &ctx, false, &mut out, &mut err);
    out.extend_from_slice(&err);
    let text = String::from_utf8_lossy(&out).into_owned();
    if code != 0 {
        let lines = py::splitlines(&text);
        let tail = lines[lines.len().saturating_sub(8)..].join("\n");
        checker.fail(&format!("probe {label} exited {code}:\n{tail}"));
        return;
    }
    let missing: Vec<&str> = expected.iter().copied().filter(|e| !text.contains(e)).collect();
    if !missing.is_empty() {
        checker.fail(&format!("probe {label} output lacks {}", missing.join(", ")));
        return;
    }
    let n = if expected.is_empty() {
        String::new()
    } else {
        format!(", {} expected strings", expected.len())
    };
    checker.pass(&format!("probe {label} (exit 0{n})"));
}

fn check_artifacts(checker: &mut Checker, root: Option<&Path>, artifacts: &[&str], label: &str) {
    let Some(root) = root else { return };
    if !root.is_dir() {
        checker.fail(&format!("{label} {} is not a directory", root.display()));
        return;
    }
    let missing: Vec<&str> = artifacts
        .iter()
        .copied()
        .filter(|rel| !root.join(rel).exists())
        .collect();
    if missing.is_empty() {
        checker.pass(&format!("{label} ({} under {})", artifacts.len(), root.display()));
    } else {
        checker.fail(&format!("{label} {} lacks {}", root.display(), missing.join(", ")));
    }
}

fn check_build_roots(checker: &mut Checker, gpud_dir: Option<&Path>, windows_dir: Option<&Path>) {
    if gpud_dir.is_none() && windows_dir.is_none() {
        checker.line("SKIP built artifacts (no --gpud-dir or --windows-dir; nothing was built for this check)");
        return;
    }
    check_artifacts(checker, gpud_dir, &GPUD_ARTIFACTS, "gpud artifacts");
    check_artifacts(checker, windows_dir, &WINDOWS_ARTIFACTS, "Windows side artifacts");
}

const USAGE: &str = "usage: cargo xtask docs route-c [-h] [--repo REPO] [--gpud-dir DIR]
                                [--windows-dir DIR] [--skip-probes]
";

const CLI: Cli = Cli {
    usage: USAGE,
    help: "usage: cargo xtask docs route-c [-h] [--repo REPO] [--gpud-dir DIR]
                                [--windows-dir DIR] [--skip-probes]

Check the Route C V1 acceptance note and READMEs.

options:
  -h, --help         show this help message and exit
  --repo REPO        repository root to check (default: derived from this
                     file)
  --gpud-dir DIR     $BERINGIA_GPUD_OUT (cargo xtask gpud's output); its
                     capture test binaries must exist
  --windows-dir DIR  $BERINGIA_BUILD/windows (cargo xtask windows's output);
                     its programs must exist
  --skip-probes      do not run the tools' help/list modes
",
    prog: "cargo xtask docs route-c",
    options: &[
        Opt {
            long: "--repo",
            takes_value: true,
        },
        Opt {
            long: "--gpud-dir",
            takes_value: true,
        },
        Opt {
            long: "--windows-dir",
            takes_value: true,
        },
        Opt {
            long: "--skip-probes",
            takes_value: false,
        },
    ],
    positional: "",
    many: false,
    required: &[],
    floats: &[],
    ints: &[],
};

/// The command: `argv` without the program; `root` the repository checked unless --repo names another.
pub fn main(argv: &[String], root: &Path, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(argv, out, err) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let dir = |name: &str| args.get(name).filter(|d| !d.is_empty()).map(|d| resolve(Path::new(d)));
    let repo = dir("--repo").unwrap_or_else(|| resolve(root));
    let (gpud_dir, windows_dir) = (dir("--gpud-dir"), dir("--windows-dir"));
    let mut checker = Checker::new(repo, out);

    let texts = check_documents(&mut checker);
    check_paths(&mut checker, &texts);
    check_gates(&mut checker, &texts);
    check_gate_markers(&mut checker, &texts);

    if args.get("--skip-probes").is_some() {
        checker.line("SKIP probes (--skip-probes)");
    } else {
        for (label, arguments, expected) in PROBES {
            run_probe(&mut checker, label, arguments, expected);
        }
    }

    check_build_roots(&mut checker, gpud_dir.as_deref(), windows_dir.as_deref());

    let failures = checker.failures.len();
    checker.line(&format!(
        "route-c-docs-check: {} ({failures} failure{})",
        if failures == 0 { "PASS" } else { "FAIL" },
        if failures == 1 { "" } else { "s" }
    ));
    if failures == 0 {
        0
    } else {
        1
    }
}
