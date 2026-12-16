// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask clean --work DIR [--runs DIR] [--keep N] [--older-than DAYS] [--apply [--delete-runs]] [--json]`
//! (was tools/worktree/clean.py, with the same arguments, output and exit status): the one-time cleanup of the work
//! directory, planned and printed (a dry run, the default) or done.
//!
//! Experiment directories directly under the work root whose names start with a known prefix and whose mtime is older
//! than --older-than days are moved to archive/<date>/ (today, UTC); nothing is deleted. Protected names (golden
//! assets, deps, toolchains, worktrees, the shared GPU outputs, the current build root, runq, the display acceptance
//! evidence and the secrets) are never touched, and a symlink is refused even if it is named like an experiment. Run
//! directories are reported as delete candidates (the newest --keep are kept); only --apply --delete-runs removes
//! them. A refused action ends with `clean: MESSAGE` and status 2; where the Python stopped with a traceback (a file
//! system error, a date out of range) this ends with `clean: MESSAGE` and status 1.
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use beringia_perf::py::{self, Cli, Int, Json, Opt};
use regex::Regex;

const EXPERIMENT_PREFIXES: [&str; 7] = ["build144-", "build-main-", "c0-", "c1-", "c2-", "cleanup-", "e2e-"];

const PROTECTED: [&str; 12] = [
    "secrets",
    "assets",
    "deps",
    "toolchain",
    "kdk",
    "src",
    "wt",
    "gpu",
    "build",
    "runq",
    "p1",
    "acceptance",
];

/// A run id at the start of a name (Python's `\d`: any decimal digit).
static RUN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{8}-\d{6}").unwrap());

const MICROS_PER_DAY: i128 = 86_400_000_000;

const USAGE: &str = "usage: cargo xtask clean [-h] --work WORK [--runs RUNS] [--keep KEEP]
                         [--older-than DAYS] [--apply | --dry-run]
                         [--delete-runs] [--json]
";

const CLI: Cli = Cli {
    usage: USAGE,
    help: "usage: cargo xtask clean [-h] --work WORK [--runs RUNS] [--keep KEEP]
                         [--older-than DAYS] [--apply | --dry-run]
                         [--delete-runs] [--json]

archive old experiment directories

options:
  -h, --help         show this help message and exit
  --work WORK        $BERINGIA_WORK
  --runs RUNS        $BERINGIA_RUNS_DIR
  --keep KEEP        run directories to keep (newest)
  --older-than DAYS  age in days before an experiment directory is archived
  --apply            perform the actions
  --dry-run          print the actions (the default; accepted for runbooks)
  --delete-runs      with --apply, delete the run candidates instead of
                     reporting them
  --json
",
    prog: "cargo xtask clean",
    options: &[
        Opt {
            long: "--work",
            takes_value: true,
        },
        Opt {
            long: "--runs",
            takes_value: true,
        },
        Opt {
            long: "--keep",
            takes_value: true,
        },
        Opt {
            long: "--older-than",
            takes_value: true,
        },
        Opt {
            long: "--apply",
            takes_value: false,
        },
        Opt {
            long: "--dry-run",
            takes_value: false,
        },
        Opt {
            long: "--delete-runs",
            takes_value: false,
        },
        Opt {
            long: "--json",
            takes_value: false,
        },
    ],
    positional: "",
    many: false,
    required: &["--work"],
    floats: &[],
    ints: &[],
};

/// What the cleanup does to one directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    /// "archive" or "delete-run".
    pub kind: &'static str,
    pub path: PathBuf,
    /// Where an archived directory goes.
    pub dest: Option<PathBuf>,
}

/// Why the cleanup stopped: refused (`clean: MESSAGE`, status 2) or failed (status 1, where the Python had a
/// traceback).
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    Refused(String),
    Failed(String),
}

/// A path as pathlib keeps it (`Path(text)`): no empty or "." parts, no trailing slash.
fn pathlib(p: &Path) -> PathBuf {
    PathBuf::from(py::pathlib(&p.to_string_lossy()))
}

/// The UTC date of a time in microseconds since the epoch, as `%Y-%m-%d` (days to the civil calendar, Howard
/// Hinnant's algorithm).
pub fn utc_date(micros: i128) -> String {
    let days = micros.div_euclid(MICROS_PER_DAY) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Now in microseconds since the epoch (`datetime.now(timezone.utc)`).
pub fn now_micros() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i128)
        .unwrap_or(0)
}

/// `datetime.fromtimestamp(st_mtime, timezone.utc)` in microseconds: the float of seconds, its fraction rounded to
/// the microsecond, half to even.
fn mtime_micros(m: &fs::Metadata) -> i128 {
    let t = m.mtime() as f64 + m.mtime_nsec() as f64 * 1e-9;
    let secs = t.floor();
    let mut us = ((t - secs) * 1e6).round_ties_even() as i128;
    let mut s = secs as i128;
    if us >= 1_000_000 {
        s += 1;
        us -= 1_000_000;
    }
    s * 1_000_000 + us
}

/// `datetime` keeps years 1 to 9999: a cutoff outside them was Python's OverflowError.
fn in_range(micros: i128) -> bool {
    const YEAR_1: i128 = -62_135_596_800_000_000;
    const YEAR_10000: i128 = 253_402_300_800_000_000;
    (YEAR_1..YEAR_10000).contains(&micros)
}

/// True when the path resolves outside the work root or into a protected name at its top.
fn protected(path: &Path, work: &Path) -> bool {
    let (Ok(p), Ok(w)) = (fs::canonicalize(path), fs::canonicalize(work)) else {
        return true;
    };
    match p.strip_prefix(&w) {
        Err(_) => true,
        Ok(rel) => rel
            .components()
            .next()
            .is_some_and(|c| PROTECTED.contains(&c.as_os_str().to_string_lossy().as_ref())),
    }
}

fn names(dir: &Path) -> Result<Vec<(String, PathBuf)>, Stop> {
    let shown = dir.to_string_lossy().into_owned();
    let mut v = Vec::new();
    for e in fs::read_dir(dir).map_err(|e| Stop::Failed(py::os_error(&e, &shown)))? {
        let e = e.map_err(|e| Stop::Failed(py::os_error(&e, &shown)))?;
        let name = e.file_name().to_string_lossy().into_owned();
        v.push((name.clone(), dir.join(&name)));
    }
    v.sort();
    Ok(v)
}

/// The actions, experiment directories first (by name), then the run candidates (newest first).
pub fn plan(work: &Path, runs: Option<&Path>, keep: i128, days: i128, now: i128) -> Result<Vec<Action>, Stop> {
    let work = pathlib(work);
    let mut actions = Vec::new();
    if work.is_dir() {
        if days.abs() > 999_999_999 {
            return Err(Stop::Failed(format!("days={days}; must have magnitude <= 999999999")));
        }
        let cutoff = now - days * MICROS_PER_DAY;
        if !in_range(cutoff) {
            return Err(Stop::Failed("date value out of range".into()));
        }
        for (name, entry) in names(&work)? {
            if !EXPERIMENT_PREFIXES.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            if !entry.is_dir() || protected(&entry, &work) {
                continue;
            }
            let Ok(meta) = fs::metadata(&entry) else {
                continue;
            };
            if mtime_micros(&meta) >= cutoff {
                continue;
            }
            let dest = work.join("archive").join(utc_date(now)).join(&name);
            actions.push(Action {
                kind: "archive",
                path: entry,
                dest: Some(dest),
            });
        }
    }
    if let Some(runs) = runs {
        let runs = pathlib(runs);
        if runs.is_dir() {
            let mut candidates: Vec<(String, PathBuf)> = names(&runs)?
                .into_iter()
                .filter(|(n, p)| p.is_dir() && RUN_RE.is_match(n))
                .collect();
            candidates.reverse();
            // candidates[keep:], as Python slices
            let len = candidates.len() as i128;
            let start = if keep < 0 { (len + keep).max(0) } else { keep.min(len) } as usize;
            for (_, path) in candidates.drain(start..) {
                actions.push(Action {
                    kind: "delete-run",
                    path,
                    dest: None,
                });
            }
        }
    }
    Ok(actions)
}

fn shown(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Move a directory (`shutil.move`): a rename, or across file systems a copy and the original removed.
fn move_dir(src: &Path, dst: &Path) -> Result<(), Stop> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            let ok = Command::new("cp")
                .arg("-a")
                .arg("--")
                .arg(src)
                .arg(dst)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return Err(Stop::Failed(format!("cp -a {} {} failed", shown(src), shown(dst))));
            }
            fs::remove_dir_all(src).map_err(|e| Stop::Failed(py::os_error(&e, &shown(src))))
        }
        Err(e) => Err(Stop::Failed(py::os_error(&e, &shown(src)))),
    }
}

/// Do the actions: archive into `archive_root`, and delete the run candidates only with `delete_runs` (else report
/// them).
pub fn apply(actions: &[Action], archive_root: &Path, delete_runs: bool, out: &mut dyn Write) -> Result<(), Stop> {
    let archive_root = pathlib(archive_root);
    for action in actions {
        match action.kind {
            "archive" => {
                if action.path.is_symlink() {
                    return Err(Stop::Refused(format!(
                        "refusing to move a symlink: {}",
                        shown(&action.path)
                    )));
                }
                let name = action.path.file_name().unwrap_or_default();
                let destination = archive_root.join(name);
                if destination.exists() {
                    return Err(Stop::Refused(format!(
                        "archive destination already exists: {}",
                        shown(&destination)
                    )));
                }
                let _ = writeln!(out, "archive: {} -> {}", shown(&action.path), shown(&destination));
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent).map_err(|e| Stop::Failed(py::os_error(&e, &shown(parent))))?;
                }
                move_dir(&action.path, &destination)?;
            }
            "delete-run" => {
                if delete_runs {
                    let _ = writeln!(out, "delete-run: {}", shown(&action.path));
                    if action.path.is_symlink() {
                        return Err(Stop::Failed("Cannot call rmtree on a symbolic link".into()));
                    }
                    fs::remove_dir_all(&action.path)
                        .map_err(|e| Stop::Failed(py::os_error(&e, &shown(&action.path))))?;
                } else {
                    let _ = writeln!(
                        out,
                        "run candidate: {} (use --delete-runs to remove)",
                        shown(&action.path)
                    );
                }
            }
            other => return Err(Stop::Refused(format!("unknown action: {other}"))),
        }
    }
    Ok(())
}

/// An integer option's value (`type=int`): Python's int() of the text; beyond 127 bits, as far as it goes.
fn int_value(v: &str) -> Option<i128> {
    match py::parse_int(v, false) {
        Int::Ok(n) => Some(n),
        Int::TooBig if py::strip(v).starts_with('-') => Some(i128::MIN / 2),
        Int::TooBig => Some(i128::MAX / 2),
        Int::Invalid => None,
    }
}

fn usage_error(err: &mut dyn Write, msg: &str) -> i32 {
    let _ = writeln!(err, "{USAGE}cargo xtask clean: error: {msg}");
    2
}

/// The command.
pub fn main(argv: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let args = match CLI.parse(argv, out, err) {
        Ok(a) => a,
        Err(code) => return code,
    };
    // argparse took the options in order: an integer that is none, or the second of --apply and --dry-run, stopped it
    let mut mode: Option<&str> = None;
    for (opt, value) in &args.options {
        match *opt {
            "--keep" | "--older-than" if int_value(value).is_none() => {
                return usage_error(
                    err,
                    &format!("argument {opt}: invalid int value: {}", py::repr_str(value)),
                );
            }
            "--apply" | "--dry-run" => match mode {
                Some(m) if m != *opt => {
                    return usage_error(err, &format!("argument {opt}: not allowed with argument {m}"));
                }
                _ => mode = Some(opt),
            },
            _ => {}
        }
    }
    let flag = |name: &str| args.get(name).is_some();
    let (apply_mode, delete_runs) = (flag("--apply"), flag("--delete-runs"));
    if delete_runs && !apply_mode {
        return usage_error(err, "--delete-runs needs --apply");
    }
    let work = pathlib(Path::new(args.get("--work").unwrap_or_default()));
    let runs = args.get("--runs").map(PathBuf::from);
    let keep = args.get("--keep").and_then(int_value).unwrap_or(3);
    let days = args.get("--older-than").and_then(int_value).unwrap_or(7);

    let now = now_micros();
    let done = plan(&work, runs.as_deref(), keep, days, now).and_then(|actions| {
        if flag("--json") {
            let list = actions
                .iter()
                .map(|a| {
                    Json::dict([
                        ("kind", Json::Str(a.kind.into())),
                        ("path", Json::Str(shown(&a.path))),
                        ("dest", Json::opt(a.dest.as_ref(), |d| Json::Str(shown(d)))),
                    ])
                })
                .collect();
            let _ = writeln!(out, "{}", py::dumps_line(&Json::List(list)));
            return Ok(());
        }
        if !apply_mode {
            for a in &actions {
                let mut line = format!("{}: {}", a.kind, shown(&a.path));
                if let Some(d) = &a.dest {
                    line += &format!(" -> {}", shown(d));
                }
                let _ = writeln!(out, "{line}");
            }
            let _ = writeln!(out, "dry-run: {} action(s); --apply to perform", actions.len());
            return Ok(());
        }
        let archive = work.join("archive").join(utc_date(now));
        apply(&actions, &archive, delete_runs, out)
    });
    match done {
        Ok(()) => 0,
        Err(Stop::Refused(m)) => {
            let _ = writeln!(err, "clean: {m}");
            2
        }
        Err(Stop::Failed(m)) => {
            let _ = writeln!(err, "clean: {m}");
            1
        }
    }
}
