// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask docs evidence` (beringia_runs::evidence) against a real git repo, a runs dir and Markdown in temporary
//! directories (moved from tests/tools/test_check_evidence.py).
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use beringia_runs::evidence::{self, Kind, Ref};
use common::{git, s, write, TempDir};

const RUN_A: &str = "20261201-000001";
const RUN_B: &str = "20261201-000002";
const RUN_MISSING: &str = "20261201-999999";
const RUN_ARCHIVED: &str = "20261201-777777";

struct Fixture {
    tmp: TempDir,
    repo: PathBuf,
    runs: PathBuf,
    head: String,
}

fn setup() -> Fixture {
    let tmp = TempDir::new("evidence");
    let repo = tmp.0.join("repo");
    write(&repo.join("tools/a.py"), "print('a')\n");
    write(&repo.join("docs/notes.md"), "notes\n");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let runs = tmp.0.join("runs");
    fs::create_dir_all(runs.join(RUN_A)).unwrap();
    fs::create_dir(runs.join(RUN_B)).unwrap();
    Fixture { tmp, repo, runs, head }
}

struct Out {
    rc: i32,
    stdout: String,
    stderr: String,
}

impl Fixture {
    fn doc(&self, text: &str, name: &str) -> PathBuf {
        let p = self.repo.join("docs").join(name);
        write(&p, text);
        p
    }

    fn archive(&self, text: &str) {
        write(&self.repo.join("docs/runs-archived.txt"), text);
    }

    fn moved(&self, text: &str) {
        write(&self.repo.join("docs/paths-moved.txt"), text);
    }

    fn scan_with(&self, paths: &[&Path], runs: &[String]) -> Result<Vec<Ref>, String> {
        let files: Vec<String> = paths.iter().map(|p| s(p)).collect();
        evidence::scan(&self.tmp.0, &files, runs, &self.repo)
    }

    fn scan(&self, paths: &[&Path]) -> Vec<Ref> {
        self.scan_with(paths, &[s(&self.runs)]).unwrap()
    }

    fn cli_in(&self, cwd: &Path, args: &[&str]) -> Out {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let rc = evidence::main(&args, cwd, &mut o, &mut e);
        Out {
            rc,
            stdout: String::from_utf8(o).unwrap(),
            stderr: String::from_utf8(e).unwrap(),
        }
    }

    fn cli(&self, args: &[&str]) -> Out {
        self.cli_in(&self.repo, args)
    }
}

fn refs(results: &[Ref], kind: Kind) -> Vec<(String, bool)> {
    results
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| (r.reference.clone(), r.ok))
        .collect()
}

fn v(items: &[(&str, bool)]) -> Vec<(String, bool)> {
    items.iter().map(|(r, ok)| (r.to_string(), *ok)).collect()
}

#[test]
fn existing_run_ok() {
    let f = setup();
    let p = f.doc(&format!("first line\nrun {RUN_A} and `{RUN_B}`\n"), "doc.md");
    let results = f.scan(&[&p]);
    assert_eq!(refs(&results, Kind::Run), v(&[(RUN_A, true), (RUN_B, true)]));
    assert!(results.iter().all(|r| r.file == s(&p) && r.line == 2));
}

#[test]
fn missing_run_dangling() {
    let f = setup();
    let p = f.doc(&format!("see run {RUN_MISSING}.\n"), "doc.md");
    assert_eq!(
        f.scan(&[&p]),
        vec![Ref {
            file: s(&p),
            line: 1,
            kind: Kind::Run,
            reference: RUN_MISSING.into(),
            ok: false
        }]
    );
}

#[test]
fn archived_run_ok() {
    let f = setup();
    f.archive(&format!(
        "# runs moved off C:\n\n{RUN_ARCHIVED} D:\\beringia-archive\\runs\n"
    ));
    let p = f.doc(&format!("{RUN_ARCHIVED} and 20261201-888888\n"), "doc.md");
    let want = v(&[(RUN_ARCHIVED, true), ("20261201-888888", false)]);
    assert_eq!(refs(&f.scan(&[&p]), Kind::Run), want);
    // archived ids hold without any runs dir as well
    assert_eq!(refs(&f.scan_with(&[&p], &[]).unwrap(), Kind::Run), want);
}

#[test]
fn commit_ok_and_missing() {
    let f = setup();
    let short = &f.head[..7];
    let p = f.doc(
        &format!(
            "`{short}` and `{}` but `deadbee`\nnot commits: `0x6f`, `25A353`, `{short}:foo`, `ABCDEF1`, `abc123`, \
             `{short} x`\n",
            f.head
        ),
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Commit),
        v(&[(short, true), (&f.head, true), ("deadbee", false)])
    );
}

#[test]
fn path_missing_dangling() {
    let f = setup();
    let p = f.doc(
        "`tools/a.py` `tools/missing.py` `docs/` `tools` `docs/gone/` `tools/a.py/`\n",
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/a.py", true),
            ("tools/missing.py", false),
            ("docs/", true),
            ("docs/gone/", false),
            ("tools/a.py/", false)
        ])
    );
}

/// A document from before a move still cites the old path: the list says where the file went.
#[test]
fn moved_path_ok() {
    let f = setup();
    f.moved("# old new\n\ntools/old.py tools/a.py\n");
    let p = f.doc("`tools/old.py:12` and `tools/gone.py` and `tools/a.py`\n", "doc.md");
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/old.py:12", true),
            ("tools/gone.py", false),
            ("tools/a.py", true)
        ])
    );
}

#[test]
fn moved_path_must_lead_to_a_file() {
    let f = setup();
    f.moved("tools/old.py tools/nowhere.py\n");
    let p = f.doc("`tools/old.py`\n", "doc.md");
    assert_eq!(refs(&f.scan(&[&p]), Kind::Path), v(&[("tools/old.py", false)]));
}

/// A path that moved and then moved again or was removed: the lines are followed one after another.
#[test]
fn moved_path_followed_through_later_lines() {
    let f = setup();
    write(&f.repo.join("tools/gone/b.py"), "b\n");
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-q", "-m", "add"]);
    git(&f.repo, &["rm", "-q", "-r", "tools/gone"]);
    git(&f.repo, &["commit", "-q", "-m", "remove"]);
    let rm = git(&f.repo, &["rev-parse", "--short", "HEAD"]);
    f.moved(&format!(
        "tools/first.py tools/second.py\ntools/second.py tools/a.py\n\
         tools/old/b.py tools/gone/b.py\ntools/old/c.py tools/gone/c.py\ntools/gone/ - {rm}\n\
         tools/loop1.py tools/loop2.py\ntools/loop2.py tools/loop1.py\n\
         tools/lost.py tools/second-lost.py\n"
    ));
    let p = f.doc(
        "`tools/first.py` `tools/old/b.py` `tools/old/c.py` `tools/loop1.py` `tools/lost.py`\n",
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/first.py", true),
            ("tools/old/b.py", true),
            ("tools/old/c.py", false),
            ("tools/loop1.py", false),
            ("tools/lost.py", false)
        ])
    );
}

#[test]
fn moved_list_rejects_malformed_lines() {
    let f = setup();
    f.moved("tools/old.py\n");
    let p = f.doc("nothing\n", "doc.md");
    assert!(f
        .scan_with(&[&p], &[s(&f.runs)])
        .unwrap_err()
        .contains("expected '<old path> <new path>'"));
}

/// A directory that moved: every path under it is looked for under the new directory; a file's own line wins.
#[test]
fn moved_directory_by_prefix() {
    let f = setup();
    write(&f.repo.join("tools/new/b.py"), "b\n");
    f.moved("tools/old/ tools/new/\ntools/old/x.py tools/a.py\n");
    let p = f.doc(
        "`tools/old/b.py:3` `tools/old/c.py` `tools/old/x.py` `tools/old` `tools/old/`\n",
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/old/b.py:3", true),
            ("tools/old/c.py", false),
            ("tools/old/x.py", true),
            ("tools/old", true),
            ("tools/old/", true)
        ])
    );
}

/// "<old> - <commit>": ok only if the path is in the commit's parent and not in the commit.
#[test]
fn removed_path_checked_in_git() {
    let f = setup();
    write(&f.repo.join("tools/gone/b.py"), "b\n");
    write(&f.repo.join("tools/c.py"), "c\n");
    write(&f.repo.join("tools/kept.py"), "k\n");
    write(&f.repo.join("tools/gone/prog.c"), "p\n");
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-q", "-m", "add"]);
    git(&f.repo, &["commit", "-q", "--allow-empty", "-m", "between"]);
    let between = git(&f.repo, &["rev-parse", "--short", "HEAD"]);
    git(
        &f.repo,
        &["rm", "-q", "-r", "tools/gone", "tools/c.py", "tools/kept.py"],
    );
    git(&f.repo, &["commit", "-q", "-m", "remove"]);
    let rm = git(&f.repo, &["rev-parse", "--short", "HEAD"]);
    f.moved(&format!(
        "tools/gone/ - {rm}\ntools/c.py - {rm}\ntools/never.py - {rm}\ntools/kept.py - {between}\n"
    ));
    let p = f.doc(
        "`tools/gone/b.py` `tools/gone/` `tools/gone/x.py` `tools/c.py:2` `tools/gone/b.py/` `tools/never.py` \
         `tools/kept.py` `tools/gone/prog` `tools/gone/nope`\n",
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/gone/b.py", true),
            ("tools/gone/", true),
            ("tools/gone/x.py", false),
            ("tools/c.py:2", true),
            ("tools/gone/b.py/", false),
            ("tools/never.py", false),
            ("tools/kept.py", false),
            ("tools/gone/prog", true),
            ("tools/gone/nope", false)
        ])
    );
}

#[test]
fn moved_list_rejects_a_directory_to_a_file_and_a_bad_commit() {
    for text in ["tools/old/ tools/a.py\n", "tools/old.py - nothex\n", "tools/old.py -\n"] {
        let f = setup();
        f.moved(text);
        let p = f.doc("nothing\n", "doc.md");
        assert!(
            f.scan_with(&[&p], &[s(&f.runs)])
                .unwrap_err()
                .contains("expected '<old path> <new path>'"),
            "{text:?}"
        );
    }
}

/// Elisions are not checked.
#[test]
fn elided_path_skipped() {
    let f = setup();
    let p = f.doc("`tools/…` `gpu/x/…/y.c`\n", "doc.md");
    assert_eq!(refs(&f.scan(&[&p]), Kind::Path), v(&[]));
}

/// A commit of another project or of an unpushed branch: docs/commits-elsewhere.txt says where it is.
#[test]
fn commit_listed_elsewhere_ok() {
    let f = setup();
    write(
        &f.repo.join("docs/commits-elsewhere.txt"),
        "# sha where\n\nabcdef1234 metal2vulkan v0.2.0\n1234567 the tag archive/x\n",
    );
    let p = f.doc("`abcdef1` `abcdef1234567` `1234567` `7654321`\n", "doc.md");
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Commit),
        v(&[
            ("abcdef1", true),
            ("abcdef1234567", true),
            ("1234567", true),
            ("7654321", false)
        ])
    );
    write(&f.repo.join("docs/commits-elsewhere.txt"), "abcdef1234\n");
    assert!(f
        .scan_with(&[&p], &[s(&f.runs)])
        .unwrap_err()
        .contains("expected '<sha> <where it is>'"));
}

/// A crate's README cites its own files from its directory; a program is cited by the name it is built as.
#[test]
fn path_from_the_document_and_program_by_its_source() {
    let f = setup();
    write(&f.repo.join("gpu/x/tests/t.rs"), "\n");
    write(&f.repo.join("tools/probe.c"), "\n");
    write(&f.repo.join("tools/lib.h"), "\n");
    let readme = f.repo.join("gpu/x/README.md");
    write(
        &readme,
        "`tests/t.rs` `tests/u.rs` `tools/probe` `tools/lib` `tools/probe.o` `tools/a.py:3,9-12`\n",
    );
    assert_eq!(
        refs(&f.scan(&[&readme]), Kind::Path),
        v(&[
            ("tests/t.rs", true),
            ("tests/u.rs", false),
            ("tools/probe", true),
            ("tools/lib", false),
            ("tools/probe.o", false),
            ("tools/a.py:3,9-12", true)
        ])
    );
    let elsewhere = f.doc("`tests/t.rs`\n", "doc.md");
    assert_eq!(refs(&f.scan(&[&elsewhere]), Kind::Path), v(&[("tests/t.rs", false)]));
}

/// "<path> never": a plan named it and no commit ever had it.
#[test]
fn never_made_path_checked_in_git() {
    let f = setup();
    write(&f.repo.join("tools/once.py"), "\n");
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-q", "-m", "add"]);
    git(&f.repo, &["rm", "-q", "tools/once.py"]);
    git(&f.repo, &["commit", "-q", "-m", "remove"]);
    f.moved("tools/planned.py never\ntools/once.py never\ntools/plan/ never\n");
    let p = f.doc(
        "`tools/planned.py` `tools/once.py` `tools/plan/x.rs` `tools/plan`\n",
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/planned.py", true),
            ("tools/once.py", false),
            ("tools/plan/x.rs", true),
            ("tools/plan", true)
        ])
    );
}

#[test]
fn protect_list_only_existing() {
    let f = setup();
    // RUN_B is both archived and still in the runs dir: it exists, so it is protected
    f.archive(&format!(
        "{RUN_ARCHIVED} D:\\beringia-archive\\runs\n{RUN_B} D:\\beringia-archive\\runs (copy)\n"
    ));
    f.doc(&format!("{RUN_B} {RUN_MISSING}\n{RUN_ARCHIVED} {RUN_A}\n"), "doc.md");
    f.doc(&format!("again {RUN_A}\n"), "other.md");
    let r = f.cli(&["--runs", &s(&f.runs), "--protect-list", "docs/doc.md", "docs/other.md"]);
    assert_eq!(r.rc, 0, "{}", r.stderr);
    assert_eq!(r.stdout, format!("{RUN_A}\n{RUN_B}\n"));
}

#[test]
fn commit_must_name_a_commit() {
    let f = setup();
    let tree = git(&f.repo, &["rev-parse", "HEAD^{tree}"]);
    let p = f.doc(&format!("`{tree}`\n"), "doc.md");
    assert_eq!(refs(&f.scan(&[&p]), Kind::Commit), v(&[(&tree, false)]));
}

#[test]
fn path_line_suffix_and_command_words() {
    let f = setup();
    let p = f.doc(
        "`tools/a.py:12` `tools/a.py:3-9` `tools/a.py --flag x` `tools/a.py; echo rc=$?`\n`tools/missing.py:4` \
         `tools/a.py:x`\n",
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Path),
        v(&[
            ("tools/a.py:12", true),
            ("tools/a.py:3-9", true),
            ("tools/a.py", true),
            ("tools/a.py", true),
            ("tools/missing.py:4", false),
            ("tools/a.py:x", false)
        ])
    );
}

#[test]
fn globs_and_placeholders_skipped() {
    let f = setup();
    let p = f.doc(
        "`tools/*.py` `tools/{a,b}.py` `tools/<name>.py` `tools/$X/a.py` `tools/a?.py`\n`tools/build-*.sh --all` \
         `notes/x.md` `./tools/a.py`\n",
        "doc.md",
    );
    assert_eq!(refs(&f.scan(&[&p]), Kind::Path), vec![]);
}

#[test]
fn run_id_boundaries() {
    let f = setup();
    let p = f.doc(
        &format!(
            "运行{RUN_A}完成 `/mnt/c/runs/{RUN_B}/console.log`\nnext to letters: run{RUN_B} x{RUN_A}y\nnot runs: \
             1{RUN_MISSING} {RUN_MISSING}0 1{RUN_MISSING}0\n"
        ),
        "doc.md",
    );
    assert_eq!(
        refs(&f.scan(&[&p]), Kind::Run),
        v(&[(RUN_A, true), (RUN_B, true), (RUN_B, true), (RUN_A, true)])
    );
}

#[test]
fn run_id_next_to_underscore() {
    let f = setup();
    let p = f.doc(
        &format!("![shot](shots/shot_{RUN_B}.png) and `{RUN_A}_frame.png`\n"),
        "doc.md",
    );
    assert_eq!(refs(&f.scan(&[&p]), Kind::Run), v(&[(RUN_B, true), (RUN_A, true)]));
    let r = f.cli(&["--runs", &s(&f.runs), "--protect-list", "docs/doc.md"]);
    assert_eq!((r.rc, r.stdout), (0, format!("{RUN_A}\n{RUN_B}\n")), "{}", r.stderr);
}

#[test]
fn name_ending_in_a_time_stamp_is_not_a_run() {
    let f = setup();
    let p = f.doc(
        &format!(
            "evidence `/work/evidence/warm-golden-{RUN_MISSING}/` and job-{RUN_MISSING}\na run in a path all the \
             same: `runs/{RUN_A}/console.log`, and {RUN_B}-i1\n"
        ),
        "doc.md",
    );
    assert_eq!(refs(&f.scan(&[&p]), Kind::Run), v(&[(RUN_A, true), (RUN_B, true)]));
}

#[test]
fn archived_list_rejects_malformed_lines() {
    let f = setup();
    f.archive(&format!("{RUN_ARCHIVED}\n"));
    let p = f.doc(&format!("{RUN_ARCHIVED}\n"), "doc.md");
    assert!(f
        .scan_with(&[&p], &[s(&f.runs)])
        .unwrap_err()
        .contains("expected '<run-id> <where it went>'"));
}

#[test]
fn plan_index_rule() {
    let f = setup();
    let plans = f.repo.join("docs/superpowers/plans");
    write(&plans.join("2026-12-06-a.md"), "a\n");
    write(&plans.join("b.html"), "b\n");
    let text = "| [A](2026-12-06-a.md) | `docs/superpowers/plans/b.html` |\n| [gone](2026-12-06-gone.md#step-2) | \
                `docs/superpowers/plans/gone2.md` |\n[ref]: missing-ref.html\n[spec](../specs/s.md) \
                [web](https://example.com/x.md) `2026-12-06-a.md` `2026-12-06-bare-gone.md`\n`docs/research/r.md` \
                `../specs/s.md` `2026-12-*.md` `docs/superpowers/plans/*.md` `see x.md`\n";
    let index = plans.join("INDEX.md");
    write(&index, text);
    let results = f.scan(&[&index]);
    assert_eq!(
        refs(&results, Kind::Plan),
        v(&[
            ("2026-12-06-a.md", true),
            ("docs/superpowers/plans/b.html", true),
            ("2026-12-06-gone.md#step-2", false),
            ("docs/superpowers/plans/gone2.md", false),
            ("missing-ref.html", false),
            ("2026-12-06-a.md", true),
            ("2026-12-06-bare-gone.md", false)
        ])
    );
    // a code span with another repository prefix stays a path; globs are neither
    assert_eq!(refs(&results, Kind::Path), v(&[("docs/research/r.md", false)]));
    // the same text anywhere else is not the plan ledger
    let other = f.doc(text, "doc.md");
    assert_eq!(refs(&f.scan(&[&other]), Kind::Plan), vec![]);
    assert_eq!(
        refs(&f.scan(&[&other]), Kind::Path),
        v(&[
            ("docs/superpowers/plans/b.html", true),
            ("docs/superpowers/plans/gone2.md", false),
            ("docs/research/r.md", false)
        ])
    );
}

#[test]
fn index_without_plans_warns() {
    let f = setup();
    let index = f.repo.join("docs/superpowers/plans/INDEX.md");
    write(&index, "# Plans\n\nnone named here\n");
    let r = f.cli(&["--runs", &s(&f.runs), "docs/superpowers/plans/INDEX.md"]);
    assert_eq!((r.rc, r.stdout.as_str()), (0, "DANGLING 0\n"));
    assert!(r.stderr.contains("warning:"), "{}", r.stderr);
    write(&index, "| `a.md` | in progress |\n");
    let r = f.cli(&["--runs", &s(&f.runs), "docs/superpowers/plans/INDEX.md"]);
    assert_eq!(
        (r.rc, r.stdout.as_str(), r.stderr.as_str()),
        (1, "docs/superpowers/plans/INDEX.md:1\tplan\ta.md\nDANGLING 1\n", "")
    );
}

#[test]
fn cli_output_and_exit_code() {
    let f = setup();
    f.doc(
        &format!("ok {RUN_A} `tools/a.py`\nbad {RUN_MISSING}\n`tools/missing.py` `deadbee`\n"),
        "doc.md",
    );
    let r = f.cli(&["--runs", &s(&f.runs), "docs/doc.md"]);
    assert_eq!(r.rc, 1, "{}", r.stderr);
    assert_eq!(
        r.stdout.lines().collect::<Vec<_>>(),
        [
            format!("docs/doc.md:2\trun\t{RUN_MISSING}").as_str(),
            "docs/doc.md:3\tpath\ttools/missing.py",
            "docs/doc.md:3\tcommit\tdeadbee",
            "DANGLING 3",
        ]
    );
    let clean = f.doc(&format!("{RUN_A}\n"), "clean.md");
    let r = f.cli_in(&f.tmp.0, &["--runs", &s(&f.runs), "--repo", &s(&f.repo), &s(&clean)]);
    assert_eq!((r.rc, r.stdout.as_str()), (0, "DANGLING 0\n"), "{}", r.stderr);
}

#[test]
fn cli_errors_exit_2() {
    let f = setup();
    f.doc(&format!("{RUN_A}\n"), "doc.md");
    let runs = s(&f.runs);
    let typo = format!("{runs}-typo");
    let cases: [&[&str]; 5] = [
        &["--runs", &runs, "docs/no-such.md"],
        &["--runs", &typo, "docs/doc.md"],
        &["--runs", &typo, "--protect-list", "docs/doc.md"],
        &["--protect-list", "docs/doc.md"],
        &["--runs", &runs],
    ];
    for args in cases {
        let r = f.cli(args);
        assert_eq!(r.rc, 2, "{args:?}: {}{}", r.stdout, r.stderr);
        assert_eq!(r.stdout, "", "{args:?}");
    }
    let r = f.cli_in(&f.tmp.0, &["--runs", &runs, &s(&f.repo.join("docs/doc.md"))]);
    assert_eq!(r.rc, 2, "outside a git repository without --repo");
}
