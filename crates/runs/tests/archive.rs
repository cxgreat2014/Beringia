// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask runs archive` (beringia_runs::archive): a git repo with docs, a runs dir, a runq dir and an archive
//! dir, all in a temporary directory (moved from tests/tools/test_archive_runs.py).
mod common;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use beringia_runs::archive::{self, Ctx, Hooks, RESERVE};
use beringia_runs::evidence;
use common::{git, s, write, TempDir};
use sha2::{Digest, Sha256};

const RUNS: [&str; 8] = [
    "20261201-000001",
    "20261201-000002",
    "20261201-000003",
    "20261201-000004",
    "20261201-000005",
    "20261201-000006",
    "20261201-000007",
    "20261201-000008",
]; // oldest first
const R1: &str = RUNS[0];
const R2: &str = RUNS[1];
const R3: &str = RUNS[2];
const R4: &str = RUNS[3];
const R5: &str = RUNS[4];
const R6: &str = RUNS[5];
const R7: &str = RUNS[6];
const R8: &str = RUNS[7];
const HEADER: &str = "# Run ids cited in the docs whose directory is not in the runs directory.\n";
const OLD_LINE: &str = "20261129-000838 已不存在（未找到副本，检查于 2026-12-07）\n";
/// The baseline of the fixture's docs/baseline.md: not in the runs dir, so it changes no plan.
const BASE: &str = "20261130-000001";

struct Fixture {
    tmp: TempDir,
    repo: PathBuf,
    archived: PathBuf,
    runs: PathBuf,
    dest: PathBuf,
    runq: PathBuf,
    today: String,
    archive_var: Option<String>,
}

struct Out {
    rc: i32,
    out: String,
    err: String,
}

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn today() -> String {
    // SAFETY: time and localtime_r write only what they are given.
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
}

/// The epoch second a run id stands for (run ids are local time).
fn at(rid: &str) -> i64 {
    let n = |a: usize, b: usize| rid[a..b].parse::<i32>().unwrap();
    // SAFETY: mktime reads and normalizes the struct it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = n(0, 4) - 1900;
    tm.tm_mon = n(4, 6) - 1;
    tm.tm_mday = n(6, 8);
    tm.tm_hour = n(9, 11);
    tm.tm_min = n(11, 13);
    tm.tm_sec = n(13, 15);
    tm.tm_isdst = -1;
    unsafe { libc::mktime(&mut tm) as i64 }
}

fn setup() -> Fixture {
    let tmp = TempDir::new("archive");
    let root = tmp.0.clone();
    let repo = root.join("repo");
    write(&repo.join("docs/notes.md"), "notes, no run here\n");
    let archived = repo.join("docs/runs-archived.txt");
    write(&archived, format!("{HEADER}{OLD_LINE}"));
    let runs = root.join("runs");
    for (i, rid) in RUNS.iter().enumerate() {
        let d = runs.join(rid);
        write(&d.join("console.log"), format!("console of {rid}\n").repeat(i + 1));
        let data: Vec<u8> = (0..=255u8).collect::<Vec<_>>().repeat(i + 3);
        write(&d.join("sub/deeper/data.bin"), data);
        fs::create_dir(d.join("sub/empty")).unwrap();
        write(&d.join("armed.stopped"), "stopped\n");
        symlink("console.log", d.join("latest.log")).unwrap();
    }
    fs::create_dir(runs.join("notes-not-a-run")).unwrap();
    let dest = root.join("archive/runs");
    fs::create_dir(root.join("archive")).unwrap(); // the archive root: it must exist (the tool makes only --dest)
    let runq = root.join("runq");
    fs::create_dir_all(runq.join("running")).unwrap();
    fs::create_dir(runq.join("pending")).unwrap();
    let f = Fixture {
        tmp,
        repo,
        archived,
        runs,
        dest,
        runq,
        today: today(),
        archive_var: None,
    };
    f.baseline_doc(BASE, false);
    git(&f.repo, &["init", "-q", "-b", "main"]);
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-q", "-m", "base"]);
    f
}

impl Fixture {
    fn root(&self) -> &Path {
        &self.tmp.0
    }

    fn doc(&self, text: &str, name: &str, commit: bool) -> PathBuf {
        let p = self.repo.join(name);
        write(&p, text);
        if commit {
            git(&self.repo, &["add", name]);
            git(&self.repo, &["commit", "-q", "-m", name]);
        }
        p
    }

    fn baseline_doc(&self, rid: &str, commit: bool) -> PathBuf {
        self.doc(
            &format!("# The pinned baseline\n\n**Run `{rid}` is the current milestone.** Its directory is ...\n"),
            "docs/baseline.md",
            commit,
        )
    }

    fn job(&self, name: &str, cwd: &str, cmd: &str, state: &str) {
        write(
            &self.runq.join(state).join(name),
            format!("prio=5\nname=x\ncwd={cwd}\nslot=whole\ncmd={cmd}\n"),
        );
    }

    fn ctx(&self, hooks: Hooks) -> Ctx {
        Ctx {
            cwd: self.repo.clone(),
            archive_var: self.archive_var.clone(),
            default_runq: s(&self.runq),
            mount_root: PathBuf::from("/mnt"),
            hooks,
        }
    }

    fn cli_ctx(&self, ctx: &Ctx, args: &[&str], keep: usize) -> Out {
        let keep = keep.to_string();
        let mut argv: Vec<String> = [
            "--runs",
            &s(&self.runs),
            "--dest",
            &s(&self.dest),
            "--runq",
            &s(&self.runq),
        ]
        .iter()
        .map(|a| a.to_string())
        .collect();
        argv.extend(["--repo".into(), s(&self.repo), "--keep".into(), keep]);
        argv.extend(args.iter().map(|a| a.to_string()));
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let rc = archive::main(&argv, ctx, &mut o, &mut e);
        Out {
            rc,
            out: String::from_utf8(o).unwrap(),
            err: String::from_utf8(e).unwrap(),
        }
    }

    fn cli_with(&self, hooks: Hooks, args: &[&str]) -> Out {
        self.cli_ctx(&self.ctx(hooks), args, 2)
    }

    fn cli(&self, args: &[&str]) -> Out {
        self.cli_with(Hooks::default(), args)
    }

    fn cli_keep(&self, args: &[&str], keep: usize) -> Out {
        self.cli_ctx(&self.ctx(Hooks::default()), args, keep)
    }

    /// Every path under the temporary root: its type, and its content's hash or its link's target.
    fn snapshot(&self) -> BTreeMap<PathBuf, String> {
        tree(self.root(), true)
    }

    fn line(&self, rid: &str, note: &str) -> String {
        format!("{rid} {}/{rid}（移动于 {}，{note}）", s(&self.dest), self.today)
    }

    fn archived_text(&self) -> String {
        fs::read_to_string(&self.archived).unwrap()
    }

    fn dest_names(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(&self.dest)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

/// Everything under top: "d", "l <target>", or "f <sha256>" (with `hashed`) / "f <the bytes>".
fn tree(top: &Path, hashed: bool) -> BTreeMap<PathBuf, String> {
    fn walk(top: &Path, dir: &Path, hashed: bool, out: &mut BTreeMap<PathBuf, String>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(top).unwrap().to_path_buf();
            let m = fs::symlink_metadata(&p).unwrap();
            if m.file_type().is_symlink() {
                out.insert(rel, format!("l {}", fs::read_link(&p).unwrap().display()));
            } else if m.is_dir() {
                out.insert(rel, "d".into());
                walk(top, &p, hashed, out);
            } else {
                let data = fs::read(&p).unwrap();
                let v = if hashed { sha(&data) } else { format!("{data:?}") };
                out.insert(rel, format!("f {v}"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(top, top, hashed, &mut out);
    out
}

/// (action, reasons) of each run in a printed plan.
fn plan(out: &str) -> BTreeMap<String, (String, String)> {
    out.lines()
        .filter_map(|l| {
            let (action, rest) = l.split_once(' ')?;
            if action != "keep" && action != "move" {
                return None;
            }
            let rest = rest.trim_start_matches(' ');
            let (rid, why) = rest.split_once(' ').unwrap_or((rest, ""));
            Some((
                rid.to_string(),
                (action.to_string(), why.trim_start_matches(' ').to_string()),
            ))
        })
        .collect()
}

fn moves(out: &str) -> Vec<String> {
    plan(out)
        .into_iter()
        .filter(|(_, (a, _))| a == "move")
        .map(|(r, _)| r)
        .collect()
}

fn kv(action: &str, why: &str) -> (String, String) {
    (action.to_string(), why.to_string())
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

// --- the plan ---

#[test]
fn keeps_newest_n() {
    let f = setup();
    let r = f.cli(&[]);
    assert_eq!(r.rc, 0, "{}", r.err);
    let p = plan(&r.out);
    assert_eq!(
        p.keys().cloned().collect::<Vec<_>>(),
        ids(&RUNS),
        "every run, and nothing else, is in the plan"
    );
    assert_eq!(moves(&r.out), ids(&RUNS[..6]));
    for rid in [R7, R8] {
        assert_eq!(p[rid].0, "keep");
        assert!(p[rid].1.contains("newest"));
    }
    assert!(
        r.out.contains("notes-not-a-run"),
        "a directory that is no run is named and left alone"
    );
    let r = f.cli_keep(&[], 5);
    assert_eq!(moves(&r.out), ids(&RUNS[..3]));
}

#[test]
fn keeps_protected_and_baseline() {
    let f = setup();
    f.doc(&format!("evidence: run {R1}\n"), "docs/doc.md", true);
    f.doc(&format!("<p>see {R2}</p>\n"), "docs/superpowers/plans/x.html", true);
    f.doc(
        &format!("untracked but in the tree: {R3}\n"),
        "docs/research/new.md",
        false,
    );
    f.doc(&format!("`{R4}` in a tool readme\n"), "tools/x/README.md", true);
    f.doc(&format!("# a code comment citing {R5}\n"), "tools/x/y.py", true); // not a doc
    let r = f.cli(&["--protect", R6]);
    assert_eq!(r.rc, 0, "{}", r.err);
    let p = plan(&r.out);
    for rid in [R1, R2, R3, R4] {
        assert_eq!(p[rid], kv("keep", "protected"), "{rid}");
    }
    assert_eq!(p[R6], kv("keep", "extra"));
    assert_eq!(moves(&r.out), ids(&[R5]));
    assert!(r.out.contains(&format!("protect list: 4 ids: {R1} {R2} {R3} {R4}")));
}

#[test]
fn refuses_explicit_protected_id() {
    let f = setup();
    f.doc(&format!("evidence: run {R1}\n"), "docs/doc.md", true);
    write(&f.runs.join(R3).join("armed"), "live\n");
    let before = f.snapshot();
    let cases: [(&[&str], &str); 5] = [
        (&[R2, R1], R1),
        (&[R1], R1),
        (&[R8], R8),
        (&[R2, R3], R3),
        (&["--protect", R2, R2], R2),
    ];
    for (args, rid) in cases {
        for apply in [&[][..], &["--apply"][..]] {
            let mut a: Vec<&str> = apply.to_vec();
            a.extend(args);
            a.extend(["--note", "Task 10"]);
            let r = f.cli(&a);
            assert_eq!(r.rc, 1, "{a:?}: {}{}", r.out, r.err);
            assert!(r.err.contains("refusing") && r.err.contains(rid), "{}", r.err);
            assert_eq!(f.snapshot(), before);
        }
    }
    // an explicit id that the rule does not keep is moved, and nothing else
    let r = f.cli(&["--apply", "--note", "Task 10", R2]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert!(!f.runs.join(R2).exists());
    assert!(f.dest.join(R2).join("console.log").is_file());
    assert_eq!(f.dest_names(), ids(&[R2]));
    // an id that is no run in the runs dir is a usage error
    let r = f.cli(&["20261201-999999"]);
    assert_eq!(r.rc, 2, "{}{}", r.out, r.err);
}

#[test]
fn include_cited_moves_cited_runs_and_keeps_their_citations_valid() {
    let f = setup();
    let doc = f.doc(
        &format!("evidence: runs {R1} {R2} {R3} {R4} {R8}\n"),
        "docs/doc.md",
        true,
    );
    write(&f.runs.join(R4).join("armed"), "live\n");
    // without the option the cited runs stay, and naming one is refused
    let r = f.cli(&[]);
    assert_eq!((r.rc, moves(&r.out)), (0, ids(&[R5, R6])), "{}", r.err);
    let r = f.cli(&["--apply", R1]);
    assert_eq!(r.rc, 1, "{}{}", r.out, r.err);
    // with it they move, except the newest, an extra and one in use
    let r = f.cli(&["--include-cited", "--protect", R3]);
    assert_eq!(r.rc, 0, "{}", r.err);
    let p = plan(&r.out);
    assert_eq!(moves(&r.out), ids(&[R1, R2, R5, R6]));
    assert!(p[R1].1.ends_with("bytes, cited"), "{:?}", p[R1]);
    assert!(!p[R5].1.ends_with("cited"), "{:?}", p[R5]);
    assert_eq!(p[R3], kv("keep", "extra"));
    assert_eq!(p[R4], kv("keep", "in use (armed)"));
    assert_eq!(p[R8], kv("keep", "newest"));
    assert!(r.out.contains("--include-cited"));
    // naming a kept run is still refused, with or without --apply
    let before = f.snapshot();
    for named in [&[R1, R3][..], &[R4][..], &[R8][..]] {
        let mut a = vec!["--include-cited", "--protect", R3, "--apply"];
        a.extend(named);
        let r = f.cli(&a);
        assert_eq!(r.rc, 1, "{}{}", r.out, r.err);
        assert_eq!(f.snapshot(), before);
    }
    // moving them: verified, recorded, and the doc that cites them has no dangling run
    let r = f.cli(&[
        "--include-cited",
        "--protect",
        R3,
        "--apply",
        "--note",
        "disk relief",
        R1,
        R2,
    ]);
    assert_eq!(r.rc, 0, "{}", r.err);
    for rid in [R1, R2] {
        assert!(!f.runs.join(rid).exists(), "{rid}");
        assert!(f.dest.join(rid).join("console.log").is_file(), "{rid}");
    }
    assert_eq!(
        f.archived_text(),
        format!(
            "{HEADER}{OLD_LINE}{}\n{}\n",
            f.line(R1, "disk relief"),
            f.line(R2, "disk relief")
        )
    );
    let runs = [s(&f.runs)];
    let results = evidence::scan(f.root(), &[s(&doc)], &runs, &f.repo).unwrap();
    assert!(!results.is_empty() && results.iter().all(|r| r.ok), "{results:?}");
    assert_eq!(
        evidence::protected_runs(f.root(), &results, &runs).unwrap(),
        ids(&[R3, R4, R8])
    );
}

#[test]
fn baseline_is_always_kept() {
    let f = setup();
    // the baseline R2 is cited (docs/baseline.md names it) and outside the newest 2; R1 is cited as well
    f.baseline_doc(R2, true);
    f.doc(&format!("evidence: run {R1}\n"), "docs/doc.md", true);
    let r = f.cli(&[]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert!(r
        .out
        .contains(&format!("baseline: {R2} (docs/baseline.md; always kept)")));
    assert_eq!(plan(&r.out)[R2], kv("keep", "baseline, protected"));
    assert_eq!(moves(&r.out), ids(&RUNS[2..6]));
    let r = f.cli(&["--include-cited"]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert_eq!(plan(&r.out)[R2], kv("keep", "baseline"));
    assert_eq!(moves(&r.out), ids(&[R1, R3, R4, R5, R6]));
    // naming it is refused, with or without --include-cited, and changes nothing
    let before = f.snapshot();
    for extra in [&[][..], &["--include-cited"][..]] {
        let mut a = extra.to_vec();
        a.extend(["--apply", R2]);
        let r = f.cli(&a);
        assert_eq!(r.rc, 1, "{}{}", r.out, r.err);
        assert!(r.err.contains(&format!("{R2} (baseline")), "{}", r.err);
        assert_eq!(f.snapshot(), before);
    }
    // moving all that the rule moves leaves it where it is, and unrecorded
    let r = f.cli(&["--include-cited", "--apply", "--note", "disk relief"]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert!(f.runs.join(R2).is_dir());
    assert!(!f.dest.join(R2).exists());
    assert!(!f.runs.join(R1).exists());
    assert!(!f.archived_text().contains(&format!("\n{R2} ")));
}

#[test]
fn no_baseline_fails_closed() {
    let f = setup();
    let path = f.repo.join("docs/baseline.md");
    let cases = [
        (
            "no milestone line",
            Some(format!(
                "# The pinned baseline\n\nRun {R2} is cited, but not as the milestone.\n"
            )),
        ),
        (
            "two milestones",
            Some(format!(
                "**Run `{R1}` is the current milestone.**\n**Run `{R2}` is the current milestone.**\n"
            )),
        ),
        ("no file", None),
    ];
    for (what, text) in cases {
        match text {
            Some(t) => fs::write(&path, t).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        let before = f.snapshot();
        for extra in [
            &[][..],
            &["--apply"][..],
            &["--include-cited", "--apply"][..],
            &["--apply", R1][..],
        ] {
            let r = f.cli(extra);
            assert_eq!(r.rc, 2, "{what}: {}{}", r.out, r.err);
            let (_, after) = r.err.split_once("docs/baseline.md").expect("names docs/baseline.md");
            assert!(after.contains("baseline"), "{what}: {}", r.err);
            assert_eq!(r.out, "", "{what}: nothing is planned");
            assert_eq!(f.snapshot(), before);
            assert!(!f.dest.exists());
        }
    }
}

#[test]
fn skips_runs_in_use() {
    let f = setup();
    write(&f.runs.join(R1).join("armed"), "live\n"); // armed.* alone (every run has armed.stopped) is no use
    f.job(
        "20261207-010101-p1-1",
        "/home/u/wt/gpu-main",
        &format!("bash tools/x.sh /mnt/c/runs/{R2}/console.log"),
        "running",
    );
    f.job("20261207-010102-ana-2", &s(&f.runs.join(R3)), "true", "running");
    f.job(
        "20261207-010103-later-3",
        "/home/u/wt/gpu-main",
        &format!("python3 a.py {R4}"),
        "pending",
    );
    f.job(
        "20261207-010104-other-4",
        "/home/u/wt/gpu-main",
        "bash display-acceptance.sh",
        "running",
    );
    let r = f.cli(&[]);
    assert_eq!(r.rc, 0, "{}", r.err);
    let p = plan(&r.out);
    assert_eq!(p[R1], kv("keep", "in use (armed)"));
    assert_eq!(p[R2], kv("keep", "in use (runq job 20261207-010101-p1-1)"));
    assert_eq!(p[R3], kv("keep", "in use (runq job 20261207-010102-ana-2)"));
    assert_eq!(p[R4], kv("keep", "in use (runq job 20261207-010103-later-3)"));
    assert_eq!(moves(&r.out), ids(&[R5, R6]));
    let r = f.cli(&["--apply"]);
    assert_eq!(r.rc, 0, "{}", r.err);
    for rid in [R1, R2, R3, R4, R7, R8] {
        assert!(f.runs.join(rid).is_dir(), "{rid}");
    }
}

fn set_mtime(p: &Path, secs: i64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_times(fs::FileTimes::new().set_accessed(t).set_modified(t))
        .unwrap();
}

#[test]
fn keeps_runs_made_since_a_running_job_started() {
    let f = setup();
    // a live run that made its own directory, not armed and not named by the job: R5 and later stay, even outside
    // the newest N
    let job = f.runq.join("running/20261201-000005-live-1");
    write(
        &job,
        format!(
            "name=live\ncwd=/home/u/wt/gpu-main\ncmd=bash live.sh\nsubmitted={}\nstarted={}\n",
            at(R3),
            at(R5)
        ),
    );
    let why = "in use (made since runq job 20261201-000005-live-1 started at 20261201-000005)";
    for keep in [2, 0] {
        let r = f.cli_keep(&[], keep);
        assert_eq!(r.rc, 0, "{}", r.err);
        let p = plan(&r.out);
        assert_eq!(moves(&r.out), ids(&RUNS[..4]), "{keep}");
        assert_eq!(p[R5], kv("keep", why));
        assert_eq!(p[R6], kv("keep", why));
    }
    // explicitly naming such a run is refused
    let r = f.cli(&["--apply", R6]);
    assert_eq!((r.rc, r.err.contains(R6)), (1, true), "{}{}", r.out, r.err);
    // without started=, submitted= (earlier, so safer) bounds it; a pending job's times do not count
    write(&job, format!("name=live\ncmd=x\nsubmitted={}\n", at(R3)));
    write(
        &f.runq.join("pending/20261201-000001-next-2"),
        format!("name=next\ncmd=x\nsubmitted={}\n", at(R1)),
    );
    let r = f.cli_keep(&[], 0);
    assert_eq!(moves(&r.out), ids(&[R1, R2]));
    // with neither, the job file's mtime does
    write(&job, "name=live\ncmd=x\n");
    set_mtime(&job, at(R7));
    let r = f.cli_keep(&[], 0);
    assert_eq!(moves(&r.out), ids(&RUNS[..6]));
}

#[test]
fn unwritable_archive_list_after_a_move_exits_3() {
    let f = setup();
    let hooks = Hooks {
        record: Box::new(|_, _, _| Err(std::io::Error::from_raw_os_error(libc::EACCES))),
        ..Hooks::default()
    };
    let r = f.cli_with(hooks, &["--apply", "--note", "Task 10"]);
    assert_eq!(r.rc, 3, "{}{}", r.out, r.err);
    // the run that went is named with where it went and the line to add; nothing after it moved
    assert!(
        r.err.contains(&format!("{R1} is moved to {}", s(&f.dest.join(R1)))),
        "{}",
        r.err
    );
    assert!(r.err.contains(&f.line(R1, "Task 10")), "{}", r.err);
    assert!(!f.runs.join(R1).exists());
    assert!(f.dest.join(R1).join("console.log").is_file());
    for rid in &RUNS[1..] {
        assert!(f.runs.join(rid).is_dir(), "{rid}");
    }
    assert_eq!(f.archived_text(), format!("{HEADER}{OLD_LINE}"));
}

#[test]
fn unreadable_runq_after_a_move_exits_3() {
    let f = setup();
    let calls = Cell::new(0);
    let hooks = Hooks {
        jobs: Box::new(move |runq| {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                // the plan, before R1, then before R2
                return Err("Input/output error".into());
            }
            archive::read_jobs(runq)
        }),
        ..Hooks::default()
    };
    let r = f.cli_with(hooks, &["--apply", "--note", "Task 10"]);
    assert_eq!(r.rc, 3, "{}{}", r.out, r.err);
    assert!(r.err.contains(R2), "{}", r.err);
    assert!(!f.runs.join(R1).exists());
    assert!(f.runs.join(R2).is_dir());
    assert_eq!(
        f.archived_text(),
        format!("{HEADER}{OLD_LINE}{}\n", f.line(R1, "Task 10"))
    );
}

#[test]
fn dry_run_changes_nothing() {
    let f = setup();
    let before = f.snapshot();
    let r = f.cli(&["--note", "Task 10"]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert!(r.out.contains("dry run"));
    assert_eq!(moves(&r.out).len(), 6);
    assert_eq!(f.snapshot(), before);
    assert!(!f.dest.exists());
}

// --- the move ---

#[test]
fn apply_moves_verified_and_records() {
    let f = setup();
    // R1 is listed already (e.g. archived once by hand): its line is rewritten, not repeated
    fs::write(
        &f.archived,
        format!("{HEADER}{OLD_LINE}{R1} D:\\old-place\n{R1} again\n"),
    )
    .unwrap();
    let trees: BTreeMap<&str, _> = RUNS.iter().map(|r| (*r, tree(&f.runs.join(r), false))).collect();
    let r = f.cli(&["--apply", "--note", "Task 10"]);
    assert_eq!(r.rc, 0, "{}", r.err);
    let moved = &RUNS[..6];
    for rid in moved {
        assert!(!f.runs.join(rid).exists(), "{rid}");
        assert_eq!(tree(&f.dest.join(rid), false), trees[rid], "{rid}");
        assert!(r.out.contains(&format!("moved {rid}")));
    }
    assert!(fs::symlink_metadata(f.dest.join(R1).join("latest.log"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(f.dest_names(), ids(moved), "no temporary copy is left");
    for rid in [R7, R8] {
        assert_eq!(tree(&f.runs.join(rid), false), trees[rid]);
    }
    let expected = format!(
        "{HEADER}{OLD_LINE}{}",
        moved.iter().map(|r| f.line(r, "Task 10") + "\n").collect::<String>()
    );
    assert_eq!(f.archived_text(), expected);
    let total: u64 = moved
        .iter()
        .map(|r| archive::run_size(&f.dest.join(r)).unwrap().1)
        .sum();
    assert!(r.out.contains(&format!("moved 6 runs, {total} bytes")), "{}", r.out);
    // the checker reads the list: every moved id is archived, so a doc citing one is not dangling
    let listed = evidence::load_archived(&f.repo).unwrap();
    assert!(moved.iter().all(|r| listed.contains(*r)));
    // a second run finds nothing to move and repeats no line
    let r = f.cli(&["--apply", "--note", "Task 10"]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert_eq!(moves(&r.out), Vec::<String>::new());
    assert_eq!(f.archived_text(), expected);
    // an id moved again (back in the runs dir, then out) keeps one line
    fs::rename(f.dest.join(R1), f.runs.join(R1)).unwrap();
    let r = f.cli(&["--apply", "--note", "Task 11", R1]);
    assert_eq!(r.rc, 0, "{}", r.err);
    let text = f.archived_text();
    assert_eq!(text.matches(&format!("\n{R1} ")).count(), 1);
    assert!(text.contains(&f.line(R1, "Task 11")));
}

#[test]
fn apply_writes_the_archive_variable() {
    let mut f = setup();
    f.archive_var = Some(s(f.dest.parent().unwrap()));
    let r = f.cli(&["--apply", "--note", "Task 10", R1]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert_eq!(
        f.archived_text(),
        format!(
            "{HEADER}{OLD_LINE}{R1} $BERINGIA_ARCHIVE/runs/{R1}（移动于 {}，Task 10）\n",
            f.today
        )
    );
    assert!(evidence::load_archived(&f.repo).unwrap().contains(R1));
}

#[test]
fn a_dest_outside_the_archive_is_written_as_it_is() {
    let mut f = setup();
    f.archive_var = Some(s(&f.root().join("elsewhere")));
    let r = f.cli(&["--apply", "--note", "Task 10", R1]);
    assert_eq!(r.rc, 0, "{}", r.err);
    assert!(f.archived_text().contains(&f.line(R1, "Task 10")));
}

/// R2's copy is corrupted (`corrupt(path of the copied data.bin)`) after its data.bin is written.
fn failed_copy_stops_and_keeps_source(corrupt: fn(&Path)) {
    let f = setup();
    let marker = format!("/{R2}/");
    let hooks = Hooks {
        copied: Box::new(move |src, dst| {
            let src = s(src);
            if src.contains(&marker) && src.ends_with("data.bin") {
                corrupt(dst);
            }
        }),
        ..Hooks::default()
    };
    let tree2 = tree(&f.runs.join(R2), false);
    let r = f.cli_with(hooks, &["--apply", "--note", "Task 10"]);
    assert_eq!(r.rc, 3, "{}{}", r.out, r.err);
    assert!(r.err.contains(R2), "{}", r.err);
    // R1 went before the failure and is recorded; R2 and later stay where they were
    assert!(!f.runs.join(R1).exists());
    assert_eq!(tree(&f.runs.join(R2), false), tree2);
    for rid in &RUNS[2..] {
        assert!(f.runs.join(rid).is_dir(), "{rid}");
    }
    assert_eq!(f.dest_names(), ids(&[R1]), "the failed copy is removed");
    assert_eq!(
        f.archived_text(),
        format!("{HEADER}{OLD_LINE}{}\n", f.line(R1, "Task 10"))
    );
}

#[test]
fn truncated_copy_stops() {
    failed_copy_stops_and_keeps_source(|p| fs::File::options().write(true).open(p).unwrap().set_len(10).unwrap());
}

#[test]
fn same_size_corruption_stops() {
    // only the sha256 sees it
    failed_copy_stops_and_keeps_source(|p| {
        let mut data = fs::read(p).unwrap();
        data[5] ^= 0xff;
        fs::write(p, data).unwrap();
    });
}

#[test]
fn missing_entry_stops() {
    // only the comparison of the trees sees it: <tmp>/sub/deeper/data.bin -> <tmp>/latest.log
    failed_copy_stops_and_keeps_source(|p| {
        fs::remove_file(
            p.parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("latest.log"),
        )
        .unwrap()
    });
}

#[test]
fn stops_when_the_dest_lacks_space() {
    let f = setup();
    let before = f.snapshot();
    let hooks = Hooks {
        free_bytes: Box::new(|_| Ok(10)),
        ..Hooks::default()
    };
    let r = f.cli_with(hooks, &["--apply"]);
    assert_eq!(r.rc, 3, "{}{}", r.out, r.err);
    assert!(r.err.contains("space"), "{}", r.err);
    let mut after = f.snapshot();
    after.remove(Path::new("archive/runs"));
    assert_eq!(after, before);
}

// --- where the runs go ---

#[test]
fn refuses_a_dest_whose_archive_root_is_missing() {
    // E: not plugged in, or a typo: the tool must not make the archive root itself
    let mut f = setup();
    f.dest = f.root().join("no-such-archive/runs");
    let before = f.snapshot();
    for args in [&[][..], &["--apply"][..]] {
        let r = f.cli(args);
        assert_eq!(r.rc, 2, "{}{}", r.out, r.err);
        assert!(r.err.contains("does not exist"), "{}", r.err);
        assert!(r.err.contains(&s(&f.root().join("no-such-archive"))), "{}", r.err);
        assert!(!r.out.contains("move "));
    }
    assert_eq!(f.snapshot(), before);
}

fn mounted(f: &Fixture, mnt: &Path, mounted: bool) -> Ctx {
    let drive = fs::canonicalize(mnt.join("e")).unwrap();
    let mut ctx = f.ctx(Hooks {
        is_mount: Box::new(move |p| mounted && fs::canonicalize(p).is_ok_and(|p| p == drive)),
        ..Hooks::default()
    });
    ctx.mount_root = mnt.to_path_buf();
    ctx
}

#[test]
fn refuses_a_dest_on_a_drive_that_is_not_mounted() {
    // /mnt/e without E: is a plain directory of WSL's own disk: "archiving" there would fill the vhdx
    let mut f = setup();
    let mnt = f.root().join("mnt");
    f.dest = mnt.join("e/beringia-archive/runs");
    fs::create_dir_all(f.dest.parent().unwrap()).unwrap();
    let before = f.snapshot();
    let ctx = mounted(&f, &mnt, false);
    for args in [&[][..], &["--apply"][..]] {
        let r = f.cli_ctx(&ctx, args, 2);
        assert_eq!(r.rc, 2, "{}{}", r.out, r.err);
        assert!(
            r.err.contains(&format!("{} is not a mount point", s(&mnt.join("e")))),
            "{}",
            r.err
        );
    }
    assert_eq!(f.snapshot(), before);
    // the real check: a plain directory is no mount point
    assert!(!beringia_runs_ismount(&mnt.join("e")));
}

fn beringia_runs_ismount(p: &Path) -> bool {
    (Hooks::default().is_mount)(p)
}

#[test]
fn a_dest_on_a_mounted_drive_is_used() {
    let mut f = setup();
    let mnt = f.root().join("mnt");
    f.dest = mnt.join("e/beringia-archive/runs");
    fs::create_dir_all(f.dest.parent().unwrap()).unwrap();
    let ctx = mounted(&f, &mnt, true);
    let r = f.cli_ctx(&ctx, &["--apply", R1], 2);
    assert_eq!(r.rc, 0, "{}{}", r.out, r.err);
    assert!(f.dest.join(R1).join("console.log").is_file());
}

fn add_refs(f: &Fixture, run_id: &str, data: &[u8]) -> String {
    let logarchive = f.runs.join(run_id).join("macos-logs/logarchive");
    let h = sha(data);
    write(&f.root().join("shared/uuidtext").join(&h), data);
    write(&logarchive.join("refs.tsv"), format!("path\tsha256\ndsc/a\t{h}\n"));
    h
}

fn move_run(f: &Fixture, hooks: &Hooks) -> Result<(u64, u64), archive::MoveError> {
    archive::move_run(&f.runs, &f.dest, R1, hooks, &mut Vec::new())
}

#[test]
fn move_run_mirrors_refs_to_dest_store() {
    let f = setup();
    let h = add_refs(&f, R1, b"dsc");
    fs::create_dir_all(&f.dest).unwrap();
    move_run(&f, &Hooks::default()).unwrap();
    assert_eq!(
        fs::read(f.dest.parent().unwrap().join("shared/uuidtext").join(h)).unwrap(),
        b"dsc"
    );
    assert!(!f.runs.join(R1).exists());
}

#[test]
fn move_run_refuses_when_ref_missing() {
    let f = setup();
    write(
        &f.runs.join(R1).join("macos-logs/logarchive/refs.tsv"),
        format!("path\tsha256\ndsc/a\t{}\n", sha(b"missing")),
    );
    fs::create_dir_all(&f.dest).unwrap();
    assert!(move_run(&f, &Hooks::default()).is_err());
    assert!(f.runs.join(R1).exists());
    assert!(!f.dest.join(R1).exists());
}

#[test]
fn move_run_without_refs_is_unchanged() {
    let f = setup();
    fs::create_dir_all(&f.dest).unwrap();
    move_run(&f, &Hooks::default()).unwrap();
    assert!(f.dest.join(R1).join("console.log").is_file());
    assert!(!f.dest.parent().unwrap().join("shared").exists());
}

#[test]
fn move_run_counts_mirrored_bytes() {
    let f = setup();
    let data = vec![b'x'; 1024];
    add_refs(&f, R1, &data);
    fs::create_dir_all(&f.dest).unwrap();
    let (_, size) = archive::run_size(&f.runs.join(R1)).unwrap();
    let free = size + data.len() as u64 + RESERVE - 1;
    let hooks = Hooks {
        free_bytes: Box::new(move |_| Ok(free)),
        ..Hooks::default()
    };
    assert!(move_run(&f, &hooks).is_err());
    assert!(f.runs.join(R1).exists());
    assert!(!f.dest.join(R1).exists());
}

#[test]
fn cli() {
    let f = setup();
    f.doc(&format!("{R1}\n"), "docs/doc.md", true);
    // from the repository's directory, without --repo
    let ctx = f.ctx(Hooks::default());
    let run = |args: &[String]| {
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let rc = archive::main(args, &ctx, &mut o, &mut e);
        (rc, String::from_utf8(o).unwrap(), String::from_utf8(e).unwrap())
    };
    let base = |runq: &Path| -> Vec<String> {
        vec![
            "--runs".into(),
            s(&f.runs),
            "--dest".into(),
            s(&f.dest),
            "--runq".into(),
            s(runq),
        ]
    };
    let mut args = base(&f.runq);
    args.extend(["--keep".into(), "2".into()]);
    let (rc, out, err) = run(&args);
    assert_eq!(rc, 0, "{err}");
    assert_eq!(moves(&out), ids(&RUNS[1..6]));
    let (rc, _, _) = run(&base(&f.root().join("no-runq")));
    assert_eq!(rc, 2, "a runq dir without running/ is an error, not an idle queue");
    let (rc, _, err) = run(&[base(&f.runq), vec!["--keep".into(), "-1".into()]].concat());
    assert_eq!((rc, err.contains("--keep must be 0 or more")), (2, true), "{err}");
    let (rc, out, _) = run(&["--help".to_string()]);
    assert_eq!((rc, out.contains("--include-cited")), (0, true));
}
