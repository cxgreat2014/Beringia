// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask route-c-e2e` (xtask::route_c_e2e) and `cargo xtask docs route-c` (xtask::route_c_docs), which were
//! tests/gpu/route-c-e2e.py and route-c-docs-check.py: the runner on fake stages, a fake repository and a fake cargo,
//! and the docs check on synthetic documents.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use xtask::route_c_docs::{
    self, classify_paths, edit_distance_at_most_one, iter_tables, iter_units, status_is_pending, Kind,
};
use xtask::route_c_e2e::{self, run_local, run_logged, self_test, summary, Ctx, Outcome, Stage, Stop, STAGES};

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("xtask-route-c-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    fn path(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
    }

    fn exe(&self, rel: &str, text: &str) {
        self.write(rel, text);
        fs::set_permissions(self.0.join(rel), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// A runner over the repository whose commands run in `bash -c` with `bin` first on PATH (no login shell, so the
/// machine's profile does not matter).
fn ctx_with(bin: &str) -> Ctx {
    let mut ctx = Ctx::new(&repo_root());
    ctx.shell = vec![
        "env".into(),
        format!("PATH={bin}:/usr/bin:/bin"),
        "bash".into(),
        "-c".into(),
    ];
    ctx
}

/// A fake repository: scripts/lib/env.sh giving BERINGIA_GPUD_OUT, and a `cargo` that prints the provenance.
fn fake_repo(t: &Tmp) -> (String, String) {
    let gpud = t.path("gpud");
    t.write("repo/scripts/lib/env.sh", &format!("export BERINGIA_GPUD_OUT={gpud}\n"));
    t.exe(
        "bin/cargo",
        "#!/bin/sh\n[ \"$*\" = 'xtask artifacts provenance' ] && { echo 'commit=abc1234 dirty=0'; echo 'gpud sha256=00'; exit 0; }\n\
         case \"$*\" in 'xtask artifacts check --need windows') echo 'STALE windows' >&2; echo 'fix: build' ; exit 1;; esac\nexit 0\n",
    );
    (t.path("repo"), t.path("bin"))
}

fn text(v: &[u8]) -> String {
    String::from_utf8_lossy(v).into_owned()
}

fn main_e2e(ctx: &Ctx, args: &[&str]) -> (i32, String, String) {
    let argv: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = route_c_e2e::main(&argv, ctx, false, &mut out, &mut err);
    (code, text(&out), text(&err))
}

#[test]
fn logged_command_passes_fails_and_times_out() {
    let t = Tmp::new("logged");
    let log = t.path("sub/one.log");
    let argv = |s: &str| vec!["sh".to_string(), "-c".to_string(), s.to_string()];

    let r = run_logged(&argv("echo out; echo err >&2"), &log, 30).unwrap();
    assert!(r.ok && r.detail == "ok", "{r:?}");
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "$ sh -c 'echo out; echo err >&2'\nout\nerr\n"
    );

    let r = run_logged(&argv("exit 3"), &log, 30).unwrap();
    assert_eq!((r.ok, r.detail.as_str()), (false, "exit 3"));
    let r = run_logged(&argv("kill -TERM $$"), &log, 30).unwrap();
    assert_eq!(r.detail, "exit -15");

    let r = run_logged(&["route-c-no-such-program".to_string()], &log, 30).unwrap();
    assert_eq!(
        r.detail,
        "[Errno 2] No such file or directory: 'route-c-no-such-program'"
    );

    // The timeout kills the stage's whole session: what it started in the background too.
    let pidfile = t.path("bg.pid");
    let started = Instant::now();
    let r = run_logged(&argv(&format!("sleep 30 & echo $! > {pidfile}; sleep 30")), &log, 1).unwrap();
    assert_eq!((r.ok, r.detail.as_str()), (false, "timeout after 1s"));
    assert!(r.seconds >= 1.0 && started.elapsed().as_secs() < 10, "{r:?}");
    let bg = format!("/proc/{}", fs::read_to_string(&pidfile).unwrap().trim());
    let gone = (0..200).any(|_| {
        let state = fs::read_to_string(format!("{bg}/stat")).unwrap_or_default();
        let dead = state.is_empty() || state.split(") ").nth(1).is_some_and(|s| s.starts_with('Z'));
        if !dead {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        dead
    });
    assert!(gone, "{bg} still runs");
}

#[test]
fn summary_names_every_stage_and_the_pending_gates() {
    let o = |ok: bool, detail: &str, seconds: f64| Outcome {
        ok,
        seconds,
        detail: detail.into(),
    };
    let stages = vec![
        ("capture-ring".to_string(), o(true, "ok", 1.25)),
        ("relay".to_string(), o(false, "exit 101", 0.04)),
    ];
    let lines = summary("/r", "Ubuntu-24.04", true, &["commit=abc".into()], &stages, 2);
    assert_eq!(
        lines,
        [
            "route-c-e2e local stages (no guest, no macOS boot, no runq, no VM)",
            "repo: /r",
            "distro: Ubuntu-24.04",
            "build: PASS",
            "commit=abc",
            "capture-ring: PASS (ok, 1.2s)",
            "relay: FAIL (exit 101, 0.0s)",
            "capture-probe: PENDING (real runq gate; run --real)",
            "capture-agent (agent + gpud): PENDING (real runq gate; run --real)",
            "capture-presenter (relay + window surfaces): PENDING (real runq gate; run --real)",
            "capture-soak: PENDING (real runq gate; run --soak SECONDS)",
            "result: FAIL (1/2 local stages)",
        ]
    );
    let all = vec![("a".to_string(), o(true, "ok", 0.0))];
    assert_eq!(
        summary("/r", "d", true, &[], &all, 1).last().unwrap(),
        "result: PASS (1/1 local stages)"
    );
    assert_eq!(
        summary("/r", "d", false, &[], &all, 1).last().unwrap(),
        "result: FAIL (1/1 local stages)"
    );
}

#[test]
fn local_run_reports_each_stage_and_writes_the_summary() {
    let t = Tmp::new("local");
    let (repo, bin) = fake_repo(&t);
    let mut ctx = ctx_with(&bin);
    ctx.distro = "Distro".into();
    let stages = [
        Stage {
            name: "one",
            kind: "linux",
            timeout: 30,
            command: ". scripts/lib/env.sh && echo \"gpud at $BERINGIA_GPUD_OUT\"",
        },
        Stage {
            name: "two",
            kind: "linux",
            timeout: 30,
            command: "echo first; echo broke >&2; exit 5",
        },
    ];
    let out = t.path("out");
    let mut w = Vec::new();
    let code = run_local(&ctx, &out, true, &stages, Some(&repo), true, &mut w).unwrap();
    assert_eq!(code, 1);
    let printed = text(&w);
    assert!(printed.starts_with("SKIP build (--skip-build)\nPASS one "), "{printed}");
    assert!(printed.contains(&format!("s (log {out}/two.log)\n$ env")), "{printed}");
    assert!(
        printed.contains("first\nbroke\nresult: FAIL (1/2 local stages)\n"),
        "{printed}"
    );
    let summary = fs::read_to_string(t.path("out/summary.txt")).unwrap();
    assert!(
        summary.contains("distro: Distro\nbuild: PASS\ncommit=abc1234 dirty=0\ngpud sha256=00\none: PASS (ok, "),
        "{summary}"
    );
    assert!(summary.contains("two: FAIL (exit 5, "), "{summary}");
    assert!(fs::read_to_string(t.path("out/one.log"))
        .unwrap()
        .ends_with(&format!("gpud at {}\n", t.path("gpud"))));
}

#[test]
fn a_failed_build_runs_no_stage() {
    let t = Tmp::new("build");
    let (repo, bin) = fake_repo(&t);
    // the first build step runs gpu/dxg/scripts/build-m2v-bridge.sh, which the fake repository lacks
    let mut w = Vec::new();
    let code = run_local(
        &ctx_with(&bin),
        &t.path("out"),
        false,
        &STAGES[..2],
        Some(&repo),
        false,
        &mut w,
    )
    .unwrap();
    assert_eq!(code, 1);
    let printed = text(&w);
    assert!(printed.starts_with("FAIL build/gpud "), "{printed}");
    assert!(
        printed.contains("build-m2v-bridge.sh: No such file or directory"),
        "{printed}"
    );
    assert!(printed.contains(
        "FAIL build (a build step failed; the stages are not run)\nFAIL capture-ring (not run: build failed)\n\
         FAIL capture-surface (not run: build failed)\nresult: FAIL (0/2 local stages)\n"
    ));
    assert!(!Path::new(&t.path("out/build-agent-check.log")).exists());
    let summary = fs::read_to_string(t.path("out/summary.txt")).unwrap();
    assert!(summary.contains("build: FAIL\n") && summary.contains("capture-ring: FAIL (not run: build failed, 0.0s)"));
}

#[test]
fn skip_build_refuses_a_stale_artifact() {
    let t = Tmp::new("stale");
    let (repo, bin) = fake_repo(&t);
    let mut w = Vec::new();
    let code = run_local(
        &ctx_with(&bin),
        &t.path("out"),
        true,
        &STAGES,
        Some(&repo),
        false,
        &mut w,
    )
    .unwrap();
    assert_eq!(code, 2);
    assert_eq!(
        text(&w),
        "FAIL artifact check: windows is stale or has no manifest\n  STALE windows\n\
         FAIL preflight: --skip-build refuses stale artifacts\n"
    );
}

#[test]
fn out_may_not_be_in_the_repository() {
    let ctx = Ctx::new(&repo_root());
    let inside = repo_root().join("target/route-c-out").to_string_lossy().into_owned();
    let _ = fs::remove_dir_all(&inside);
    let mut w = Vec::new();
    assert_eq!(run_local(&ctx, &inside, true, &STAGES, None, true, &mut w).unwrap(), 2);
    assert!(text(&w).starts_with(&format!("FAIL setup: --out {inside} is inside the repository (")));
    assert!(!Path::new(&inside).exists());
    let (code, out, _) = main_e2e(&ctx, &["--real", "--out", &inside]);
    assert_eq!(code, 0);
    assert!(
        out.contains("\nnot writing real-run-checklist.txt inside the repository ("),
        "{out}"
    );
}

#[test]
fn self_test_drives_the_failure_path() {
    let t = Tmp::new("self");
    let (repo, bin) = fake_repo(&t);
    let ctx = ctx_with(&bin);
    let mut w = Vec::new();
    assert_eq!(self_test(&ctx, Some(&t.path("o")), Some(&repo), &mut w).unwrap(), 0);
    let printed = text(&w);
    assert!(
        printed.contains("PASS self-test: log shows the missing binary\n"),
        "{printed}"
    );
    assert!(
        printed.contains("PASS self-test: provenance summary names the commit\n"),
        "{printed}"
    );
    assert!(printed.ends_with(&format!(
        "route-c-e2e --self-test: PASS (logs under {})\n",
        t.path("o/self-test")
    )));
    // a binary that is there after all: the run still fails, but not for the reason the self-test drives
    t.exe(
        "gpud/route-c-e2e-self-test-missing",
        "#!/bin/sh\necho present\nexit 1\n",
    );
    let mut w = Vec::new();
    assert_eq!(self_test(&ctx, Some(&t.path("q")), Some(&repo), &mut w).unwrap(), 1);
    let printed = text(&w);
    assert!(printed.starts_with("PASS self-test: exit code 1\nPASS self-test: 'FAIL capture-ring' printed\n"));
    assert!(printed.contains("FAIL self-test: log shows the missing binary\nFAIL self-test: failure tail printed\n"));
    fs::remove_file(t.path("gpud/route-c-e2e-self-test-missing")).unwrap();
    // without a provenance the last check fails
    let mut w = Vec::new();
    assert_eq!(
        self_test(&ctx_with("/nonexistent"), Some(&t.path("p")), Some(&repo), &mut w).unwrap(),
        1
    );
    assert!(text(&w).contains("FAIL self-test: provenance summary names the commit\n"));
}

#[test]
fn modes_that_run_nothing() {
    let t = Tmp::new("modes");
    let ctx = Ctx::new(&repo_root());
    let (code, out, _) = main_e2e(&ctx, &["--list"]);
    assert_eq!(
        (code, out.as_str()),
        (
            0,
            "capture-ring\ncapture-surface\ncapture-chain\nviewer-link2\nrelay\nwindows\n"
        )
    );

    let (code, out, _) = main_e2e(&ctx, &["--real", "--out", &t.path("r")]);
    assert_eq!(code, 0);
    assert!(out.starts_with("Route C V1 real-run gate checklist\n") && out.contains("STATUS: PENDING."));
    assert!(out.ends_with(&format!(
        "\n\nchecklist: {}\nroute-c-e2e --real: checklist printed; no boot, no runq, no VM was started.\n",
        t.path("r/real-run-checklist.txt")
    )));
    assert_eq!(
        fs::read_to_string(t.path("r/real-run-checklist.txt")).unwrap(),
        route_c_e2e::REAL_CHECKLIST
    );

    let (code, out, _) = main_e2e(&ctx, &["--soak", "1_800", "--out", &t.path("s")]);
    assert_eq!(code, 2);
    let written = fs::read_to_string(t.path("s/soak-checklist.txt")).unwrap();
    assert!(
        written.contains("Keep every process up for 1800 s without a restart."),
        "{written}"
    );
    assert!(out.ends_with(
        "route-c-e2e --soak 1800: REFUSED locally (real-gate-only mode); no boot, no runq, no VM was started.\n"
    ));

    for bad in ["0", "86401", "-3"] {
        let (code, out, err) = main_e2e(&ctx, &["--soak", bad]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(err.ends_with("cargo xtask route-c-e2e: error: --soak wants a positive number of seconds (<= 86400)\n"));
    }
    let (code, _, err) = main_e2e(&ctx, &["--soak", "x"]);
    assert_eq!(code, 2);
    assert!(
        err.ends_with("error: argument --soak: invalid int value: 'x'\n"),
        "{err}"
    );
    let (code, _, err) = main_e2e(&ctx, &[]);
    assert_eq!(code, 2);
    assert!(err.ends_with("error: --out is required for a run (or use --list / --real / --soak / --self-test)\n"));

    // a directory that cannot be made: the script's traceback, now one line and status 1
    t.write("file", "x");
    let (code, _, err) = main_e2e(&ctx, &["--real", "--out", &t.path("file/sub")]);
    assert_eq!(code, 1);
    assert_eq!(
        err,
        format!("route-c-e2e: [Errno 20] Not a directory: '{}'\n", t.path("file/sub"))
    );
}

#[test]
fn output_that_is_not_utf8_stops_the_run() {
    let t = Tmp::new("utf8");
    let (repo, bin) = fake_repo(&t);
    t.exe("bin/cargo", "#!/bin/sh\nprintf 'commit=\\377\\n'\n");
    let stages = [Stage {
        name: "one",
        kind: "linux",
        timeout: 30,
        command: "true",
    }];
    let mut w = Vec::new();
    let r = run_local(
        &ctx_with(&bin),
        &t.path("out"),
        true,
        &stages,
        Some(&repo),
        true,
        &mut w,
    );
    assert_eq!(
        r,
        Err(Stop::Error(
            "'utf-8' codec can't decode byte 0xff in position 7: invalid start byte".into()
        ))
    );
}

// The docs check.

#[test]
fn one_edit_from_a_root() {
    for (a, b, d) in [
        ("tools", "tools", 0),
        ("toolz", "tools", 1),
        ("tool", "tools", 1),
        ("ttools", "tools", 1),
        ("doc", "docs", 1),
        ("xtaks", "xtask", 2),
        ("t", "tools", 2),
        ("", "a", 1),
    ] {
        assert_eq!(edit_distance_at_most_one(a, b), d, "{a} {b}");
    }
}

#[test]
fn path_tokens_and_their_kinds() {
    let kinds = |unit: &str| classify_paths(unit);
    assert_eq!(
        kinds("cd tools/disk && cat toolz/x.sh, xtaks/q"),
        vec![
            ("tools/disk".to_string(), Kind::Repo),
            ("toolz/x.sh".to_string(), Kind::Near("tools")),
            ("xtaks/q".to_string(), Kind::Unknown),
        ]
    );
    // after a word character, '.', '/', '$' or '-' no token starts (the lookbehind)
    assert!(kinds("$BERINGIA_WORK/tools/x /usr/tools/x é/tools/x x.tools/q")
        .iter()
        .all(|(t, _)| t == "x.tools/q"));
    // placeholders, wildcards and namespaces are not checked; trailing punctuation and slashes go
    assert!(kinds("tools/{a,b}.sh tests/*.sh home/x/y a/b Mnt/c").is_empty());
    assert_eq!(kinds("(see tools/x.sh).")[0].0, "tools/x.sh");
    assert_eq!(kinds("crates/windows/ docs")[0].0, "crates/windows");
}

#[test]
fn units_and_tables() {
    let units = iter_units("`tools/a` and `b`\n```\nrun tools/c\n```\n`tools/d`\n");
    assert_eq!(
        units,
        vec![
            ("span", "tools/a"),
            ("span", "b"),
            ("command", "run tools/c"),
            ("span", "tools/d")
        ]
    );
    let tables = iter_tables("| a | b |\n|---|:---:|\n| 1 | 2 |\n|3|\ntext\n| x |\n| y |\n");
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].0, ["a", "b"]);
    assert_eq!(tables[0].1, [vec!["1", "2"], vec!["3"]]);
}

#[test]
fn only_pending_is_pending() {
    for (cell, pending) in [
        ("PENDING", true),
        (" **pending** ", true),
        ("`PENDING (needs a boot)`", true),
        ("PENDING (PASSED once)", false),
        ("PENDING (成功)", false),
        ("PENDING (done", false),
        ("PASS", false),
        ("", false),
    ] {
        assert_eq!(status_is_pending(cell), pending, "{cell}");
    }
}

const NOTE: &str = "# note

| gate | status |
|---|---|
| capture-probe | PENDING |
| **capture-agent** | PENDING (needs a boot) |
| capture-presenter (two windows) | `PENDING` |
| capture-soak | PENDING |

| Task | What | Real gate |
|---|---|---|
| A1 | x | PENDING |
| A2 | x | PENDING |
| A3 | x | PENDING |
| A4 | x | PENDING |
| B1 | x | PENDING |
| B2 | x | PENDING |
| B3 | x | PENDING |
| C0 | x | PENDING |
| C1 | x | PENDING |
| C2 | x | PENDING |
| C3 | x | PENDING |
| C4 | x | PENDING |

BERINGIA_GATE=capture-probe BERINGIA_GATE=display-acceptance BERINGIA_GATE=capture-agent BERINGIA_GATE=capture-presenter

```
bash tools/disk/x.sh
```
";

fn docs_repo(t: &Tmp, note: &str) -> String {
    for rel in route_c_docs::DOCS {
        t.write(&format!("repo/{rel}"), "# doc\n`tools/disk/x.sh`\n");
    }
    t.write("repo/tools/disk/x.sh", "");
    t.write(&format!("repo/{}", route_c_docs::DOCS[0]), note);
    t.path("repo")
}

fn docs_check(args: &[&str]) -> (i32, String) {
    let argv: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = route_c_docs::main(&argv, &repo_root(), &mut out, &mut err);
    (code, text(&out) + &text(&err))
}

#[test]
fn docs_that_hold() {
    let t = Tmp::new("docs-ok");
    let repo = docs_repo(&t, NOTE);
    let (code, out) = docs_check(&["--repo", &repo]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with(&format!("PASS doc {} ({} bytes)\n", route_c_docs::DOCS[0], NOTE.len())));
    assert!(out.contains(
        "PASS paths docs/research/2026-12-05-route-c-v1-acceptance.md (1 commands, 1 spans, 1 unique paths)\n"
    ));
    assert!(
        out.contains("PASS gate capture-agent PENDING (1 row)\n") && out.contains("PASS task C4 Real gate PENDING\n")
    );
    // the runner answers in this process
    assert!(out.contains("PASS probe route-c-e2e --help (exit 0)\n"), "{out}");
    assert!(out.contains("PASS probe route-c-e2e --real (exit 0, 5 expected strings)\n"));
    assert!(out.ends_with(
        "SKIP built artifacts (no --gpud-dir or --windows-dir; nothing was built for this check)\n\
         route-c-docs-check: PASS (0 failures)\n"
    ));
}

#[test]
fn docs_that_do_not() {
    let t = Tmp::new("docs-bad");
    let note = NOTE
        .replace("| capture-probe | PENDING |", "| capture-probe | PASS |")
        .replace("| B2 | x | PENDING |\n", "")
        .replace("| C1 | x | PENDING |", "| C1 | x | Complete |")
        + "\nThe capture-soak gate is DONE.\n`toolz/a` `tools/missing` `ab/c`\n";
    let repo = docs_repo(&t, &note);
    fs::remove_file(t.path("repo/crates/relay/README.md")).unwrap();
    t.write("gpud/capture-ring-test", "");
    let (code, out) = docs_check(&[
        "--repo",
        &repo,
        "--skip-probes",
        "--gpud-dir",
        &t.path("gpud"),
        "--windows-dir",
        &t.path("none"),
    ]);
    assert_eq!(code, 1);
    for line in [
        format!("FAIL doc {}/crates/relay/README.md is missing", t.path("repo")),
        "FAIL path toolz/a (named in docs/research/2026-12-05-route-c-v1-acceptance.md) has an unknown top-level prefix; did you mean tools/?".into(),
        "WARN path ab/c (named in docs/research/2026-12-05-route-c-v1-acceptance.md) has an unrecognized top-level prefix; not checked".into(),
        "FAIL path tools/missing (named in docs/research/2026-12-05-route-c-v1-acceptance.md) does not exist".into(),
        "FAIL gate capture-probe is marked PASS in docs/research/2026-12-05-route-c-v1-acceptance.md; every real gate must stay PENDING".into(),
        "FAIL task B2 has no Real gate row in docs/research/2026-12-05-route-c-v1-acceptance.md".into(),
        "FAIL task C1 is marked Real gate COMPLETE in docs/research/2026-12-05-route-c-v1-acceptance.md; every task's real gate must stay PENDING".into(),
        "FAIL gate capture-soak claimed DONE at docs/research/2026-12-05-route-c-v1-acceptance.md:30: The capture-soak gate is DONE.".into(),
        "SKIP probes (--skip-probes)".into(),
        format!("FAIL gpud artifacts {} lacks capture-chain-test", t.path("gpud")),
        format!("FAIL Windows side artifacts {} is not a directory", t.path("none")),
        "route-c-docs-check: FAIL (9 failures)".into(),
    ] {
        assert!(out.contains(&format!("{line}\n")), "{line}\n---\n{out}");
    }
}
