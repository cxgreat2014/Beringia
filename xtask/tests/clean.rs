// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask clean` (xtask::clean): old experiment directories and run retention (was tests/tools/test_clean.py),
//! then the branches it left out.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use xtask::clean::{apply, plan, utc_date, Action, Stop};

/// 2026-12-05 12:00 UTC, in microseconds.
const NOW: i128 = 1_796_472_000_000_000;
const DAY_SECS: u64 = 86_400;

struct Tree {
    base: PathBuf,
    work: PathBuf,
    runs: PathBuf,
}

impl Tree {
    fn new(name: &str) -> Tree {
        let base = std::env::temp_dir().join(format!("xtask-clean-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (work, runs) = (base.join("work"), base.join("runs"));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&runs).unwrap();
        Tree { base, work, runs }
    }

    fn archive(&self) -> PathBuf {
        self.work.join("archive/2026-12-05")
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// A directory whose mtime is `age` days before NOW.
fn make(path: &Path, age: u64) {
    fs::create_dir_all(path).unwrap();
    let t = UNIX_EPOCH + Duration::from_secs((NOW / 1_000_000) as u64 - age * DAY_SECS);
    fs::File::open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(t).set_modified(t))
        .unwrap();
}

fn names(actions: &[Action]) -> Vec<String> {
    let mut v: Vec<String> = actions
        .iter()
        .map(|a| a.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn apply_quiet(actions: &[Action], archive: &Path, delete_runs: bool) -> Result<String, Stop> {
    let mut out = Vec::new();
    apply(actions, archive, delete_runs, &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

#[test]
fn plan_moves_only_old_experiment_dirs() {
    let t = Tree::new("experiments");
    make(&t.work.join("build144-old"), 30);
    make(&t.work.join("assets"), 30);
    make(&t.work.join("wt"), 30);
    fs::create_dir_all(t.work.join("secrets")).unwrap();
    std::os::unix::fs::symlink(t.work.join("assets"), t.work.join("build144-link")).unwrap();
    make(&t.work.join("build144-new"), 0);
    let actions = plan(&t.work, Some(&t.runs), 3, 7, NOW).unwrap();
    assert_eq!(names(&actions), ["build144-old"]);
    assert_eq!(
        actions[0].dest.as_deref(),
        Some(t.archive().join("build144-old").as_path())
    );
    apply_quiet(&actions, &t.archive(), false).unwrap();
    assert!(t.archive().join("build144-old").exists());
    assert!(t.work.join("assets").exists());
    assert!(t.work.join("build144-link").is_symlink());
}

#[test]
fn runs_keep_newest() {
    let t = Tree::new("runs");
    for name in [
        "20261201-000000",
        "20261202-000000",
        "20261203-000000",
        "20261204-000000",
    ] {
        make(&t.runs.join(name), 0);
    }
    let actions = plan(&t.work, Some(&t.runs), 3, 7, NOW).unwrap();
    assert_eq!(names(&actions), ["20261201-000000"]);
    let out = apply_quiet(&actions, &t.archive(), false).unwrap();
    assert_eq!(
        out,
        format!(
            "run candidate: {} (use --delete-runs to remove)\n",
            t.runs.join("20261201-000000").display()
        )
    );
    assert!(t.runs.join("20261201-000000").exists());
    apply_quiet(&actions, &t.archive(), true).unwrap();
    assert!(!t.runs.join("20261201-000000").exists());
}

fn xtask_clean(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("clean")
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn cli_dry_run_is_accepted() {
    let t = Tree::new("cli");
    let (code, out, err) = xtask_clean(&[
        "--work",
        t.work.to_str().unwrap(),
        "--runs",
        t.runs.to_str().unwrap(),
        "--dry-run",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("dry-run:"), "{out}");
}

// beyond the Python's cases

#[test]
fn every_prefix_and_the_age_limit() {
    let t = Tree::new("prefixes");
    for name in [
        "build144-a",
        "build-main-b",
        "c0-c",
        "c1-d",
        "c2-e",
        "cleanup-f",
        "e2e-g",
        "other-h",
    ] {
        make(&t.work.join(name), 30);
    }
    make(&t.work.join("e2e-young"), 6);
    make(&t.work.join("e2e-old"), 8);
    fs::write(t.work.join("c0-file"), "a file").unwrap();
    let actions = plan(&t.work, None, 3, 7, NOW).unwrap();
    assert_eq!(
        names(&actions),
        [
            "build-main-b",
            "build144-a",
            "c0-c",
            "c1-d",
            "c2-e",
            "cleanup-f",
            "e2e-g",
            "e2e-old"
        ]
    );
    // in name order, as the dry run prints them
    let order: Vec<String> = actions
        .iter()
        .map(|a| a.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(order[0], "build-main-b");
    assert_eq!(names(&plan(&t.work, None, 3, 0, NOW).unwrap()).len(), 9);
}

#[test]
fn a_symlink_into_the_work_root_is_refused_when_moved() {
    let t = Tree::new("symlink");
    make(&t.work.join("c0-real"), 30);
    std::os::unix::fs::symlink(t.work.join("c0-real"), t.work.join("c1-link")).unwrap();
    let actions = plan(&t.work, None, 3, 7, NOW).unwrap();
    assert_eq!(names(&actions), ["c0-real", "c1-link"]);
    let e = apply_quiet(&actions, &t.archive(), false).unwrap_err();
    assert_eq!(
        e,
        Stop::Refused(format!(
            "refusing to move a symlink: {}",
            t.work.join("c1-link").display()
        ))
    );
}

#[test]
fn an_archived_name_is_not_overwritten() {
    let t = Tree::new("exists");
    make(&t.work.join("c0-x"), 30);
    fs::create_dir_all(t.archive().join("c0-x")).unwrap();
    let actions = plan(&t.work, None, 3, 7, NOW).unwrap();
    let e = apply_quiet(&actions, &t.archive(), false).unwrap_err();
    assert_eq!(
        e,
        Stop::Refused(format!(
            "archive destination already exists: {}",
            t.archive().join("c0-x").display()
        ))
    );
    assert!(t.work.join("c0-x").is_dir());
}

#[test]
fn runs_are_named_by_their_id_and_keep_slices_as_python_does() {
    let t = Tree::new("keep");
    for name in [
        "20261201-000000",
        "20261202-000000-i1",
        "20261203-000000",
        "notarun",
        "2026120-000000",
    ] {
        make(&t.runs.join(name), 0);
    }
    fs::write(t.runs.join("20261204-000000"), "a file").unwrap();
    assert_eq!(
        names(&plan(&t.work, Some(&t.runs), 0, 7, NOW).unwrap()),
        ["20261201-000000", "20261202-000000-i1", "20261203-000000"]
    );
    assert_eq!(
        names(&plan(&t.work, Some(&t.runs), 1, 7, NOW).unwrap()),
        ["20261201-000000", "20261202-000000-i1"]
    );
    // a negative --keep counts from the end of the newest-first list
    assert_eq!(
        names(&plan(&t.work, Some(&t.runs), -1, 7, NOW).unwrap()),
        ["20261201-000000"]
    );
    assert_eq!(
        names(&plan(&t.work, Some(&t.runs), 99, 7, NOW).unwrap()),
        Vec::<String>::new()
    );
}

#[test]
fn the_archive_is_named_by_the_utc_date() {
    assert_eq!(utc_date(NOW), "2026-12-05");
    assert_eq!(utc_date(0), "1970-01-01");
    assert_eq!(utc_date(951_782_400_000_000), "2000-02-29");
    assert_eq!(utc_date(-1), "1969-12-31");
}

#[test]
fn the_command_line_as_argparse_had_it() {
    let (code, _, err) = xtask_clean(&["--work", "/nonexistent", "--delete-runs"]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("cargo xtask clean: error: --delete-runs needs --apply\n"),
        "{err}"
    );
    let (code, _, err) = xtask_clean(&["--work", "/nonexistent", "--apply", "--dry-run"]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: argument --dry-run: not allowed with argument --apply\n"),
        "{err}"
    );
    let (code, _, err) = xtask_clean(&["--work", "/nonexistent", "--keep", "x"]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: argument --keep: invalid int value: 'x'\n"),
        "{err}"
    );
    let (code, _, err) = xtask_clean(&[]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: the following arguments are required: --work\n"),
        "{err}"
    );
    let (code, out, _) = xtask_clean(&["--work", "/nonexistent", "--json"]);
    assert_eq!((code, out.as_str()), (0, "[]\n"));
}

#[test]
fn the_command_moves_and_reports() {
    let t = Tree::new("cli-apply");
    make(&t.work.join("c2-old"), 30);
    make(&t.runs.join("20261201-000000"), 0);
    let (w, r) = (t.work.to_str().unwrap(), t.runs.to_str().unwrap());
    let (code, out, _) = xtask_clean(&["--work", w, "--runs", r, "--keep", "0", "--json"]);
    assert_eq!(code, 0);
    assert!(out.starts_with(&format!(
        "[{{\"kind\": \"archive\", \"path\": \"{w}/c2-old\", \"dest\": \"{w}/archive/"
    )));
    assert!(out.ends_with(&format!(
        "{{\"kind\": \"delete-run\", \"path\": \"{r}/20261201-000000\", \"dest\": null}}]\n"
    )));
    let (code, out, err) = xtask_clean(&["--work", w, "--runs", r, "--keep", "0", "--apply", "--delete-runs"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with(&format!("archive: {w}/c2-old -> {w}/archive/")),
        "{out}"
    );
    assert!(out.ends_with(&format!("delete-run: {r}/20261201-000000\n")), "{out}");
    assert!(!t.work.join("c2-old").exists());
    assert!(!t.runs.join("20261201-000000").exists());
    let archived: Vec<_> = fs::read_dir(t.work.join("archive")).unwrap().collect();
    assert_eq!(archived.len(), 1);
}
