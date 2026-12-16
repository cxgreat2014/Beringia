#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/docs/archive_runs.py: a git repo with docs, a runs dir, a runq dir and an archive dir, all in temp dirs."""
import hashlib
import io
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

TOOL = Path(__file__).resolve().parents[2] / "tools" / "docs" / "archive_runs.py"
sys.path.insert(0, str(TOOL.parent))
import archive_runs  # noqa: E402

RUNS = [f"20261201-00000{i}" for i in range(1, 9)]  # oldest first
R1, R2, R3, R4, R5, R6, R7, R8 = RUNS
HEADER = "# Run ids cited in the docs whose directory is not in the runs directory.\n"
OLD_LINE = "20261129-000838 已不存在（未找到副本，检查于 2026-12-07）\n"
BASE = "20261130-000001"  # the baseline of setUp's docs/baseline.md: not in the runs dir, so it changes no plan
PLAN_RE = re.compile(r"^(keep|move) +(\S+) +(.*)$", re.M)


def git(cwd, *args):
    return subprocess.run(
        ["git", "-c", "safe.directory=*", "-c", "user.name=t", "-c", "user.email=t@t",
         "-c", "commit.gpgsign=false", "-C", str(cwd), *args],
        check=True, capture_output=True, text=True).stdout.strip()


class ArchiveRunsTest(unittest.TestCase):
    def setUp(self):
        env = mock.patch.dict(os.environ)
        env.start()
        self.addCleanup(env.stop)
        os.environ.pop("BERINGIA_ARCHIVE", None)  # the lines name --dest as it is, unless a test sets it
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name)
        self.repo = self.root / "repo"
        (self.repo / "docs").mkdir(parents=True)
        (self.repo / "docs" / "notes.md").write_text("notes, no run here\n")
        self.baseline_doc(BASE, commit=False)
        self.archived = self.repo / "docs" / "runs-archived.txt"
        self.archived.write_text(HEADER + OLD_LINE, encoding="utf-8")
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "base")
        self.runs = self.root / "runs"
        for i, rid in enumerate(RUNS):
            d = self.runs / rid
            (d / "sub" / "deeper").mkdir(parents=True)
            (d / "console.log").write_bytes(f"console of {rid}\n".encode() * (i + 1))
            (d / "sub" / "deeper" / "data.bin").write_bytes(bytes(range(256)) * (i + 3))
            (d / "sub" / "empty").mkdir()
            (d / "armed.stopped").write_text("stopped\n")
            os.symlink("console.log", d / "latest.log")
        (self.runs / "notes-not-a-run").mkdir()
        self.dest = self.root / "archive" / "runs"
        self.dest.parent.mkdir()  # the archive root: it must exist (the tool makes only --dest itself)
        self.runq = self.root / "runq"
        (self.runq / "running").mkdir(parents=True)
        (self.runq / "pending").mkdir()
        self.today = time.strftime("%Y-%m-%d")

    # --- helpers ---

    def doc(self, text, name="docs/doc.md", commit=True):
        p = self.repo / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8")
        if commit:
            git(self.repo, "add", name)
            git(self.repo, "commit", "-q", "-m", name)
        return p

    def baseline_doc(self, rid, commit=True):
        return self.doc(f"# The pinned baseline\n\n**Run `{rid}` is the current milestone.** Its directory is ...\n",
                        name="docs/baseline.md", commit=commit)

    def job(self, name, cwd="/home/u/wt/gpu-main", cmd="true", state="running"):
        (self.runq / state / name).write_text(f"prio=5\nname=x\ncwd={cwd}\nslot=whole\ncmd={cmd}\n")

    def cli(self, *args, keep=2):
        out, err = io.StringIO(), io.StringIO()
        argv = ["--runs", str(self.runs), "--dest", str(self.dest), "--runq", str(self.runq),
                "--repo", str(self.repo), "--keep", str(keep), *args]
        with redirect_stdout(out), redirect_stderr(err):
            rc = archive_runs.main(argv)
        return rc, out.getvalue(), err.getvalue()

    def plan(self, out):
        return {rid: (action, why) for action, rid, why in PLAN_RE.findall(out)}

    def moves(self, out):
        return sorted(rid for rid, (action, _) in self.plan(out).items() if action == "move")

    def snapshot(self):
        """Every path under the temp root: type, and content hash or link target."""
        snap = {}
        for dirpath, dirnames, filenames in os.walk(self.root):
            for n in dirnames + filenames:
                p = os.path.join(dirpath, n)
                rel = os.path.relpath(p, self.root)
                if os.path.islink(p):
                    snap[rel] = ("l", os.readlink(p))
                elif os.path.isdir(p):
                    snap[rel] = ("d",)
                else:
                    with open(p, "rb") as f:
                        snap[rel] = ("f", hashlib.sha256(f.read()).hexdigest())
        return snap

    def tree(self, top):
        snap = {}
        for dirpath, dirnames, filenames in os.walk(top):
            for n in dirnames + filenames:
                p = os.path.join(dirpath, n)
                rel = os.path.relpath(p, top)
                if os.path.islink(p):
                    snap[rel] = ("l", os.readlink(p))
                elif os.path.isdir(p):
                    snap[rel] = ("d",)
                else:
                    snap[rel] = ("f", Path(p).read_bytes())
        return snap

    def line(self, rid, note="Task 10"):
        return f"{rid} {self.dest}/{rid}（移动于 {self.today}，{note}）"

    # --- the plan ---

    def test_keeps_newest_n(self):
        rc, out, err = self.cli()
        self.assertEqual(rc, 0, err)
        plan = self.plan(out)
        self.assertEqual(sorted(plan), RUNS, "every run, and nothing else, is in the plan")
        self.assertEqual(self.moves(out), RUNS[:6])
        for rid in (R7, R8):
            self.assertEqual(plan[rid][0], "keep")
            self.assertIn("newest", plan[rid][1])
        self.assertIn("notes-not-a-run", out, "a directory that is no run is named and left alone")
        rc, out, _ = self.cli(keep=5)
        self.assertEqual(self.moves(out), RUNS[:3])

    def test_keeps_protected_and_baseline(self):
        self.doc(f"evidence: run {R1}\n")
        self.doc(f"<p>see {R2}</p>\n", name="docs/superpowers/plans/x.html")
        self.doc(f"untracked but in the tree: {R3}\n", name="docs/research/new.md", commit=False)
        self.doc(f"`{R4}` in a tool readme\n", name="tools/x/README.md")
        self.doc(f"# a code comment citing {R5}\n", name="tools/x/y.py")  # not a doc
        rc, out, err = self.cli("--protect", R6)
        self.assertEqual(rc, 0, err)
        plan = self.plan(out)
        for rid in (R1, R2, R3, R4):
            self.assertEqual(plan[rid], ("keep", "protected"), rid)
        self.assertEqual(plan[R6], ("keep", "extra"))
        self.assertEqual(self.moves(out), [R5])
        self.assertIn(f"protect list: 4 ids: {R1} {R2} {R3} {R4}", out)

    def test_refuses_explicit_protected_id(self):
        self.doc(f"evidence: run {R1}\n")
        (self.runs / R3 / "armed").write_text("live\n")
        before = self.snapshot()
        for args, rid in [((R2, R1), R1), ((R1,), R1), ((R8,), R8), ((R2, R3), R3), (("--protect", R2, R2), R2)]:
            for apply in ((), ("--apply",)):
                with self.subTest(args=args, apply=apply):
                    rc, out, err = self.cli(*apply, *args, "--note", "Task 10")
                    self.assertEqual(rc, 1, out + err)
                    self.assertIn("refusing", err)
                    self.assertIn(rid, err)
                    self.assertEqual(self.snapshot(), before)
        # an explicit id that the rule does not keep is moved, and nothing else
        rc, out, err = self.cli("--apply", "--note", "Task 10", R2)
        self.assertEqual(rc, 0, err)
        self.assertFalse((self.runs / R2).exists())
        self.assertTrue((self.dest / R2 / "console.log").is_file())
        self.assertEqual([p.name for p in self.dest.iterdir()], [R2])
        # an id that is no run in the runs dir is a usage error
        rc, out, err = self.cli("20261201-999999")
        self.assertEqual(rc, 2, out + err)

    def test_include_cited_moves_cited_runs_and_keeps_their_citations_valid(self):
        import check_evidence
        doc = self.doc(f"evidence: runs {R1} {R2} {R3} {R4} {R8}\n")
        (self.runs / R4 / "armed").write_text("live\n")
        # without the option the cited runs stay, and naming one is refused
        rc, out, err = self.cli()
        self.assertEqual((rc, self.moves(out)), (0, [R5, R6]), err)
        rc, out, err = self.cli("--apply", R1)
        self.assertEqual(rc, 1, out + err)
        # with it they move, except the newest, an extra and one in use
        rc, out, err = self.cli("--include-cited", "--protect", R3)
        self.assertEqual(rc, 0, err)
        plan = self.plan(out)
        self.assertEqual(self.moves(out), [R1, R2, R5, R6])
        self.assertTrue(plan[R1][1].endswith("bytes, cited"), plan[R1])
        self.assertFalse(plan[R5][1].endswith("cited"), plan[R5])
        self.assertEqual(plan[R3], ("keep", "extra"))
        self.assertEqual(plan[R4], ("keep", "in use (armed)"))
        self.assertEqual(plan[R8], ("keep", "newest"))
        self.assertIn("--include-cited", out)
        # naming a kept run is still refused, with or without --apply
        before = self.snapshot()
        for ids in ((R1, R3), (R4,), (R8,)):
            rc, out, err = self.cli("--include-cited", "--protect", R3, "--apply", *ids)
            self.assertEqual(rc, 1, out + err)
            self.assertEqual(self.snapshot(), before)
        # moving them: verified, recorded, and the doc that cites them has no dangling run
        rc, out, err = self.cli("--include-cited", "--protect", R3, "--apply", "--note", "disk relief", R1, R2)
        self.assertEqual(rc, 0, err)
        for rid in (R1, R2):
            self.assertFalse((self.runs / rid).exists(), rid)
            self.assertTrue((self.dest / rid / "console.log").is_file(), rid)
        self.assertEqual(self.archived.read_text(encoding="utf-8"),
                         HEADER + OLD_LINE + self.line(R1, "disk relief") + "\n" + self.line(R2, "disk relief") + "\n")
        results = check_evidence.scan([str(doc)], [str(self.runs)], str(self.repo))
        self.assertTrue(results and all(r["ok"] for r in results), results)
        self.assertEqual(check_evidence.protected_runs(results, [str(self.runs)]), [R3, R4, R8])

    def test_baseline_is_always_kept(self):
        # the baseline R2 is cited (docs/baseline.md names it) and outside the newest 2; R1 is cited as well
        self.baseline_doc(R2)
        self.doc(f"evidence: run {R1}\n")
        rc, out, err = self.cli()
        self.assertEqual(rc, 0, err)
        self.assertIn(f"baseline: {R2} (docs/baseline.md; always kept)", out)
        self.assertEqual(self.plan(out)[R2], ("keep", "baseline, protected"))
        self.assertEqual(self.moves(out), RUNS[2:6])
        rc, out, err = self.cli("--include-cited")
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.plan(out)[R2], ("keep", "baseline"))
        self.assertEqual(self.moves(out), [R1] + RUNS[2:6])
        # naming it is refused, with or without --include-cited, and changes nothing
        before = self.snapshot()
        for extra in ((), ("--include-cited",)):
            with self.subTest(extra=extra):
                rc, out, err = self.cli(*extra, "--apply", R2)
                self.assertEqual(rc, 1, out + err)
                self.assertIn(f"{R2} (baseline", err)
                self.assertEqual(self.snapshot(), before)
        # moving all that the rule moves leaves it where it is, and unrecorded
        rc, out, err = self.cli("--include-cited", "--apply", "--note", "disk relief")
        self.assertEqual(rc, 0, err)
        self.assertTrue((self.runs / R2).is_dir())
        self.assertFalse((self.dest / R2).exists())
        self.assertFalse((self.runs / R1).exists())
        self.assertNotIn(f"\n{R2} ", self.archived.read_text(encoding="utf-8"))

    def test_no_baseline_fails_closed(self):
        path = self.repo / "docs" / "baseline.md"
        cases = [("no milestone line", f"# The pinned baseline\n\nRun {R2} is cited, but not as the milestone.\n"),
                 ("two milestones",
                  f"**Run `{R1}` is the current milestone.**\n**Run `{R2}` is the current milestone.**\n"),
                 ("no file", None)]
        for what, text in cases:
            with self.subTest(what):
                if text is None:
                    path.unlink()
                else:
                    path.write_text(text, encoding="utf-8")
                before = self.snapshot()
                for extra in ((), ("--apply",), ("--include-cited", "--apply"), ("--apply", R1)):
                    rc, out, err = self.cli(*extra)
                    self.assertEqual(rc, 2, out + err)
                    self.assertIn("docs/baseline.md", err)
                    self.assertIn("baseline", err.split("docs/baseline.md", 1)[1])
                    self.assertEqual(out, "", "nothing is planned")
                    self.assertEqual(self.snapshot(), before)
                    self.assertFalse(self.dest.exists())

    def test_skips_runs_in_use(self):
        (self.runs / R1 / "armed").write_text("live\n")  # armed.* alone (every run has armed.stopped) is no use
        self.job("20261207-010101-p1-1", cmd=f"bash tools/x.sh /mnt/c/runs/{R2}/console.log")
        self.job("20261207-010102-ana-2", cwd=str(self.runs / R3))
        self.job("20261207-010103-later-3", cmd=f"python3 a.py {R4}", state="pending")
        self.job("20261207-010104-other-4", cmd="bash display-acceptance.sh")
        rc, out, err = self.cli()
        self.assertEqual(rc, 0, err)
        plan = self.plan(out)
        self.assertEqual(plan[R1], ("keep", "in use (armed)"))
        self.assertEqual(plan[R2], ("keep", "in use (runq job 20261207-010101-p1-1)"))
        self.assertEqual(plan[R3], ("keep", "in use (runq job 20261207-010102-ana-2)"))
        self.assertEqual(plan[R4], ("keep", "in use (runq job 20261207-010103-later-3)"))
        self.assertEqual(self.moves(out), [R5, R6])
        rc, out, err = self.cli("--apply")
        self.assertEqual(rc, 0, err)
        for rid in (R1, R2, R3, R4, R7, R8):
            self.assertTrue((self.runs / rid).is_dir(), rid)

    def test_keeps_runs_made_since_a_running_job_started(self):
        def at(rid):  # the epoch second a run id stands for (run ids are local time)
            return int(time.mktime(time.strptime(rid, "%Y%m%d-%H%M%S")))

        # a live run that made its own directory, not armed and not named by the job: R5 and later stay, even
        # outside the newest N
        (self.runq / "running" / "20261201-000005-live-1").write_text(
            f"name=live\ncwd=/home/u/wt/gpu-main\ncmd=bash live.sh\nsubmitted={at(R3)}\nstarted={at(R5)}\n")
        why = "in use (made since runq job 20261201-000005-live-1 started at 20261201-000005)"
        for keep in (2, 0):
            rc, out, err = self.cli(keep=keep)
            self.assertEqual(rc, 0, err)
            plan = self.plan(out)
            self.assertEqual(self.moves(out), RUNS[:4], keep)
            self.assertEqual(plan[R5], ("keep", why))
            self.assertEqual(plan[R6], ("keep", why))
        # explicitly naming such a run is refused
        rc, out, err = self.cli("--apply", R6)
        self.assertEqual((rc, R6 in err), (1, True), out + err)
        # without started=, submitted= (earlier, so safer) bounds it; a pending job's times do not count
        (self.runq / "running" / "20261201-000005-live-1").write_text(f"name=live\ncmd=x\nsubmitted={at(R3)}\n")
        (self.runq / "pending" / "20261201-000001-next-2").write_text(f"name=next\ncmd=x\nsubmitted={at(R1)}\n")
        rc, out, err = self.cli(keep=0)
        self.assertEqual(self.moves(out), [R1, R2])
        # with neither, the job file's mtime does
        job = self.runq / "running" / "20261201-000005-live-1"
        job.write_text("name=live\ncmd=x\n")
        os.utime(job, (at(R7), at(R7)))
        rc, out, err = self.cli(keep=0)
        self.assertEqual(self.moves(out), RUNS[:6])

    def test_unwritable_archive_list_after_a_move_exits_3(self):
        with mock.patch.object(archive_runs, "record", side_effect=OSError(13, "Permission denied")):
            rc, out, err = self.cli("--apply", "--note", "Task 10")
        self.assertEqual(rc, 3, out + err)
        # the run that went is named with where it went and the line to add; nothing after it moved
        self.assertIn(f"{R1} is moved to {self.dest / R1}", err)
        self.assertIn(self.line(R1), err)
        self.assertFalse((self.runs / R1).exists())
        self.assertTrue((self.dest / R1 / "console.log").is_file())
        for rid in RUNS[1:]:
            self.assertTrue((self.runs / rid).is_dir(), rid)
        self.assertEqual(self.archived.read_text(encoding="utf-8"), HEADER + OLD_LINE)

    def test_unreadable_runq_after_a_move_exits_3(self):
        real_jobs, calls = archive_runs._jobs, []

        def jobs(runq_dir):
            calls.append(runq_dir)
            if len(calls) == 3:  # the plan, before R1, then before R2
                raise OSError(5, "Input/output error")
            return real_jobs(runq_dir)

        with mock.patch.object(archive_runs, "_jobs", jobs):
            rc, out, err = self.cli("--apply", "--note", "Task 10")
        self.assertEqual(rc, 3, out + err)
        self.assertIn(R2, err)
        self.assertFalse((self.runs / R1).exists())
        self.assertTrue((self.runs / R2).is_dir())
        self.assertEqual(self.archived.read_text(encoding="utf-8"), HEADER + OLD_LINE + self.line(R1) + "\n")

    def test_dry_run_changes_nothing(self):
        before = self.snapshot()
        rc, out, err = self.cli("--note", "Task 10")
        self.assertEqual(rc, 0, err)
        self.assertIn("dry run", out)
        self.assertEqual(len(self.moves(out)), 6)
        self.assertEqual(self.snapshot(), before)
        self.assertFalse(self.dest.exists())

    # --- the move ---

    def test_apply_moves_verified_and_records(self):
        # R1 is listed already (e.g. archived once by hand): its line is rewritten, not repeated
        self.archived.write_text(HEADER + OLD_LINE + f"{R1} D:\\old-place\n" + f"{R1} again\n", encoding="utf-8")
        trees = {rid: self.tree(self.runs / rid) for rid in RUNS}
        rc, out, err = self.cli("--apply", "--note", "Task 10")
        self.assertEqual(rc, 0, err)
        moved = RUNS[:6]
        for rid in moved:
            self.assertFalse((self.runs / rid).exists(), rid)
            self.assertEqual(self.tree(self.dest / rid), trees[rid], rid)
            self.assertIn(f"moved {rid}", out)
        self.assertTrue(os.path.islink(self.dest / R1 / "latest.log"))
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), moved, "no temporary copy is left")
        for rid in (R7, R8):
            self.assertEqual(self.tree(self.runs / rid), trees[rid])
        expected = HEADER + OLD_LINE + "".join(self.line(rid) + "\n" for rid in moved)
        self.assertEqual(self.archived.read_text(encoding="utf-8"), expected)
        total = sum(len(c[1]) for rid in moved for c in trees[rid].values() if c[0] == "f")
        self.assertIn(f"moved 6 runs, {total} bytes", out)
        # the checker reads the list: every moved id is archived, so a doc citing one is not dangling
        import check_evidence
        self.assertTrue(set(moved) <= check_evidence.load_archived(str(self.repo)))
        # a second run finds nothing to move and repeats no line
        rc, out, err = self.cli("--apply", "--note", "Task 10")
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.moves(out), [])
        self.assertEqual(self.archived.read_text(encoding="utf-8"), expected)
        # an id moved again (back in the runs dir, then out) keeps one line
        os.rename(self.dest / R1, self.runs / R1)
        rc, out, err = self.cli("--apply", "--note", "Task 11", R1)
        self.assertEqual(rc, 0, err)
        text = self.archived.read_text(encoding="utf-8")
        self.assertEqual(text.count(f"\n{R1} "), 1)
        self.assertIn(self.line(R1, "Task 11"), text)

    def test_apply_writes_the_archive_variable(self):
        os.environ["BERINGIA_ARCHIVE"] = str(self.dest.parent)
        rc, out, err = self.cli("--apply", "--note", "Task 10", R1)
        self.assertEqual(rc, 0, err)
        self.assertEqual(self.archived.read_text(encoding="utf-8"),
                         HEADER + OLD_LINE + f"{R1} $BERINGIA_ARCHIVE/runs/{R1}（移动于 {self.today}，Task 10）\n")
        import check_evidence
        self.assertIn(R1, check_evidence.load_archived(str(self.repo)))

    def test_a_dest_outside_the_archive_is_written_as_it_is(self):
        os.environ["BERINGIA_ARCHIVE"] = str(self.root / "elsewhere")
        rc, out, err = self.cli("--apply", "--note", "Task 10", R1)
        self.assertEqual(rc, 0, err)
        self.assertIn(self.line(R1), self.archived.read_text(encoding="utf-8"))

    def failed_copy_stops_and_keeps_source(self, corrupt):
        """R2's copy is corrupted (corrupt(path of the copied data.bin)) after its data.bin is written."""
        real_copy = archive_runs._copy_file

        def bad_copy(src, dst):
            digest = real_copy(src, dst)
            if f"{os.sep}{R2}{os.sep}" in src and src.endswith("data.bin"):
                corrupt(dst)
            return digest

        tree2 = self.tree(self.runs / R2)
        with mock.patch.object(archive_runs, "_copy_file", bad_copy):
            rc, out, err = self.cli("--apply", "--note", "Task 10")
        self.assertEqual(rc, 3, out + err)
        self.assertIn(R2, err)
        # R1 went before the failure and is recorded; R2 and later stay where they were
        self.assertFalse((self.runs / R1).exists())
        self.assertEqual(self.tree(self.runs / R2), tree2)
        for rid in RUNS[2:]:
            self.assertTrue((self.runs / rid).is_dir(), rid)
        self.assertEqual(sorted(p.name for p in self.dest.iterdir()), [R1], "the failed copy is removed")
        self.assertEqual(self.archived.read_text(encoding="utf-8"), HEADER + OLD_LINE + self.line(R1) + "\n")

    def test_truncated_copy_stops(self):
        def truncate(path):
            with open(path, "r+b") as f:
                f.truncate(10)
        self.failed_copy_stops_and_keeps_source(truncate)

    def test_same_size_corruption_stops(self):  # only the sha256 sees it
        def flip(path):
            with open(path, "r+b") as f:
                f.seek(5)
                b = f.read(1)
                f.seek(5)
                f.write(bytes([b[0] ^ 0xFF]))
        self.failed_copy_stops_and_keeps_source(flip)

    def test_missing_entry_stops(self):  # only the comparison of the trees sees it
        def drop_link(path):  # <tmp>/sub/deeper/data.bin -> <tmp>/latest.log
            os.unlink(os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(path))), "latest.log"))
        self.failed_copy_stops_and_keeps_source(drop_link)

    def test_stops_when_the_dest_lacks_space(self):
        before = self.snapshot()
        with mock.patch.object(archive_runs, "_free_bytes", return_value=10):
            rc, out, err = self.cli("--apply")
        self.assertEqual(rc, 3, out + err)
        self.assertIn("space", err)
        after = self.snapshot()
        after.pop(os.path.relpath(self.dest, self.root), None)
        self.assertEqual(after, before)

    # --- where the runs go ---

    def test_refuses_a_dest_whose_archive_root_is_missing(self):
        # E: not plugged in, or a typo: the tool must not make the archive root itself
        self.dest = self.root / "no-such-archive" / "runs"
        before = self.snapshot()
        for args in ((), ("--apply",)):
            rc, out, err = self.cli(*args)
            self.assertEqual(rc, 2, out + err)
            self.assertIn("does not exist", err)
            self.assertIn(str(self.root / "no-such-archive"), err)
            self.assertNotIn("move ", out)
        self.assertEqual(self.snapshot(), before)

    def test_refuses_a_dest_on_a_drive_that_is_not_mounted(self):
        # /mnt/e without E: is a plain directory of WSL's own disk: "archiving" there would fill the vhdx
        mnt = self.root / "mnt"
        self.dest = mnt / "e" / "beringia-archive" / "runs"
        self.dest.parent.mkdir(parents=True)
        before = self.snapshot()
        with mock.patch.object(archive_runs, "MOUNT_ROOT", str(mnt)):
            for args in ((), ("--apply",)):
                rc, out, err = self.cli(*args)
                self.assertEqual(rc, 2, out + err)
                self.assertIn(f"{mnt / 'e'} is not a mount point", err)
        self.assertEqual(self.snapshot(), before)

    def test_a_dest_on_a_mounted_drive_is_used(self):
        mnt = self.root / "mnt"
        self.dest = mnt / "e" / "beringia-archive" / "runs"
        self.dest.parent.mkdir(parents=True)
        real_ismount = os.path.ismount
        with mock.patch.object(archive_runs, "MOUNT_ROOT", str(mnt)), \
                mock.patch.object(archive_runs.os.path, "ismount",
                                  side_effect=lambda p: os.path.realpath(p) == os.path.realpath(mnt / "e") or real_ismount(p)):
            rc, out, err = self.cli("--apply", R1)
        self.assertEqual(rc, 0, out + err)
        self.assertTrue((self.dest / R1 / "console.log").is_file())

    def add_refs(self, run_id, data):
        logarchive = self.runs / run_id / "macos-logs" / "logarchive"
        logarchive.mkdir(parents=True, exist_ok=True)
        sha = hashlib.sha256(data).hexdigest()
        store = self.root / "shared" / "uuidtext"
        store.mkdir(parents=True, exist_ok=True)
        (store / sha).write_bytes(data)
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % sha)
        return sha

    def test_move_run_mirrors_refs_to_dest_store(self):
        sha = self.add_refs(R1, b"dsc")
        self.dest.mkdir(parents=True)
        archive_runs.move_run(str(self.runs), str(self.dest), R1)
        self.assertEqual((self.dest.parent / "shared" / "uuidtext" / sha).read_bytes(), b"dsc")
        self.assertFalse((self.runs / R1).exists())

    def test_move_run_refuses_when_ref_missing(self):
        logarchive = self.runs / R1 / "macos-logs" / "logarchive"
        logarchive.mkdir(parents=True)
        (logarchive / "refs.tsv").write_text("path\tsha256\ndsc/a\t%s\n" % hashlib.sha256(b"missing").hexdigest())
        self.dest.mkdir(parents=True)
        with self.assertRaises(archive_runs.MoveError):
            archive_runs.move_run(str(self.runs), str(self.dest), R1)
        self.assertTrue((self.runs / R1).exists())
        self.assertFalse((self.dest / R1).exists())

    def test_move_run_without_refs_is_unchanged(self):
        self.dest.mkdir(parents=True)
        archive_runs.move_run(str(self.runs), str(self.dest), R1)
        self.assertTrue((self.dest / R1 / "console.log").is_file())
        self.assertFalse((self.dest.parent / "shared").exists())

    def test_move_run_counts_mirrored_bytes(self):
        data = b"x" * 1024
        self.add_refs(R1, data)
        self.dest.mkdir(parents=True)
        _files, size = archive_runs._totals(archive_runs.manifest(self.runs / R1))
        with mock.patch.object(archive_runs, "_free_bytes", return_value=size + len(data) + archive_runs.RESERVE - 1):
            with self.assertRaises(archive_runs.MoveError):
                archive_runs.move_run(str(self.runs), str(self.dest), R1)
        self.assertTrue((self.runs / R1).exists())
        self.assertFalse((self.dest / R1).exists())

    def test_cli(self):
        self.doc(f"{R1}\n")
        r = subprocess.run([sys.executable, "-I", str(TOOL), "--runs", str(self.runs), "--dest", str(self.dest),
                            "--runq", str(self.runq), "--keep", "2"], cwd=self.repo, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.moves(r.stdout), RUNS[1:6])
        r = subprocess.run([sys.executable, "-I", str(TOOL), "--runs", str(self.runs), "--dest", str(self.dest),
                            "--runq", str(self.root / "no-runq")], cwd=self.repo, capture_output=True, text=True)
        self.assertEqual(r.returncode, 2, "a runq dir without running/ is an error, not an idle queue")


if __name__ == "__main__":
    unittest.main()
