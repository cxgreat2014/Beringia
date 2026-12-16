#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/docs/check_evidence.py, run against a real git repo, a fake runs dir and markdown in temp dirs."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parents[2] / "tools" / "docs" / "check_evidence.py"
sys.path.insert(0, str(TOOL.parent))
from check_evidence import scan  # noqa: E402

RUN_A = "20261201-000001"
RUN_B = "20261201-000002"
RUN_MISSING = "20261201-999999"
RUN_ARCHIVED = "20261201-777777"


def git(cwd, *args):
    return subprocess.run(
        ["git", "-c", "safe.directory=*", "-c", "user.name=t", "-c", "user.email=t@t",
         "-c", "commit.gpgsign=false", "-C", str(cwd), *args],
        check=True, capture_output=True, text=True).stdout.strip()


class CheckEvidenceTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        root = Path(self._tmp.name)
        self.repo = root / "repo"
        (self.repo / "tools").mkdir(parents=True)
        (self.repo / "docs").mkdir()
        (self.repo / "tools" / "a.py").write_text("print('a')\n")
        (self.repo / "docs" / "notes.md").write_text("notes\n")
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "base")
        self.head = git(self.repo, "rev-parse", "HEAD")
        self.runs = root / "runs"
        (self.runs / RUN_A).mkdir(parents=True)
        (self.runs / RUN_B).mkdir()

    # --- helpers ---

    def doc(self, text, name="doc.md"):
        p = self.repo / "docs" / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8")
        return p

    def archive(self, text):
        (self.repo / "docs" / "runs-archived.txt").write_text(text)

    def moved(self, text):
        (self.repo / "docs" / "paths-moved.txt").write_text(text)

    def scan(self, *paths, runs=None):
        runs_dirs = [str(self.runs)] if runs is None else runs
        return scan([str(p) for p in paths], runs_dirs, str(self.repo))

    def refs(self, results, kind):
        return [(r["ref"], r["ok"]) for r in results if r["kind"] == kind]

    def cli(self, *args, cwd=None):
        return subprocess.run([sys.executable, "-I", str(TOOL), *args], cwd=cwd or self.repo,
                              capture_output=True, text=True)

    # --- the six named tests ---

    def test_existing_run_ok(self):
        p = self.doc(f"first line\nrun {RUN_A} and `{RUN_B}`\n")
        results = self.scan(p)
        self.assertEqual(self.refs(results, "run"), [(RUN_A, True), (RUN_B, True)])
        self.assertEqual({(r["file"], r["line"]) for r in results}, {(str(p), 2)})

    def test_missing_run_dangling(self):
        p = self.doc(f"see run {RUN_MISSING}.\n")
        results = self.scan(p)
        self.assertEqual(results, [{"file": str(p), "line": 1, "kind": "run", "ref": RUN_MISSING, "ok": False}])

    def test_archived_run_ok(self):
        self.archive(f"# runs moved off C:\n\n{RUN_ARCHIVED} D:\\beringia-archive\\runs\n")
        p = self.doc(f"{RUN_ARCHIVED} and 20261201-888888\n")
        self.assertEqual(self.refs(self.scan(p), "run"), [(RUN_ARCHIVED, True), ("20261201-888888", False)])
        # archived ids hold without any runs dir as well
        self.assertEqual(self.refs(self.scan(p, runs=[]), "run"), [(RUN_ARCHIVED, True), ("20261201-888888", False)])

    def test_commit_ok_and_missing(self):
        short = self.head[:7]
        p = self.doc(f"`{short}` and `{self.head}` but `deadbee`\n"
                     f"not commits: `0x6f`, `25A353`, `{short}:foo`, `ABCDEF1`, `abc123`, `{short} x`\n")
        self.assertEqual(self.refs(self.scan(p), "commit"), [(short, True), (self.head, True), ("deadbee", False)])

    def test_path_missing_dangling(self):
        p = self.doc("`tools/a.py` `tools/missing.py` `docs/` `tools` `docs/gone/` `tools/a.py/`\n")
        self.assertEqual(self.refs(self.scan(p), "path"),
                         [("tools/a.py", True), ("tools/missing.py", False), ("docs/", True),
                          ("docs/gone/", False), ("tools/a.py/", False)])

    def test_moved_path_ok(self):
        """A document from before a move still cites the old path: the list says where the file went."""
        self.moved("# old new\n\ntools/old.py tools/a.py\n")
        r = self.scan(self.doc("`tools/old.py:12` and `tools/gone.py` and `tools/a.py`\n"))
        self.assertEqual(self.refs(r, "path"),
                         [("tools/old.py:12", True), ("tools/gone.py", False), ("tools/a.py", True)])

    def test_moved_path_must_lead_to_a_file(self):
        self.moved("tools/old.py tools/nowhere.py\n")
        r = self.scan(self.doc("`tools/old.py`\n"))
        self.assertEqual(self.refs(r, "path"), [("tools/old.py", False)])

    def test_moved_list_rejects_malformed_lines(self):
        self.moved("tools/old.py\n")
        with self.assertRaises(ValueError):
            self.scan(self.doc("nothing\n"))

    def test_protect_list_only_existing(self):
        # RUN_B is both archived and still in the runs dir: it exists, so it is protected
        self.archive(f"{RUN_ARCHIVED} D:\\beringia-archive\\runs\n{RUN_B} D:\\beringia-archive\\runs (copy)\n")
        self.doc(f"{RUN_B} {RUN_MISSING}\n{RUN_ARCHIVED} {RUN_A}\n")
        self.doc(f"again {RUN_A}\n", name="other.md")
        r = self.cli("--runs", str(self.runs), "--protect-list", "docs/doc.md", "docs/other.md")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, f"{RUN_A}\n{RUN_B}\n")

    # --- the rules the brief leaves to the controller (R26) ---

    def test_commit_must_name_a_commit(self):
        tree = git(self.repo, "rev-parse", "HEAD^{tree}")
        p = self.doc(f"`{tree}`\n")
        self.assertEqual(self.refs(self.scan(p), "commit"), [(tree, False)])

    def test_path_line_suffix_and_command_words(self):
        p = self.doc("`tools/a.py:12` `tools/a.py:3-9` `tools/a.py --flag x` `tools/a.py; echo rc=$?`\n"
                     "`tools/missing.py:4` `tools/a.py:x`\n")
        self.assertEqual(self.refs(self.scan(p), "path"),
                         [("tools/a.py:12", True), ("tools/a.py:3-9", True), ("tools/a.py", True),
                          ("tools/a.py", True), ("tools/missing.py:4", False), ("tools/a.py:x", False)])

    def test_globs_and_placeholders_skipped(self):
        p = self.doc("`tools/*.py` `tools/{a,b}.py` `tools/<name>.py` `tools/$X/a.py` `tools/a?.py`\n"
                     "`tools/build-*.sh --all` `notes/x.md` `./tools/a.py`\n")
        self.assertEqual(self.refs(self.scan(p), "path"), [])

    def test_run_id_boundaries(self):
        p = self.doc(f"运行{RUN_A}完成 `/mnt/c/runs/{RUN_B}/console.log`\n"
                     f"next to letters: run{RUN_B} x{RUN_A}y\n"
                     f"not runs: 1{RUN_MISSING} {RUN_MISSING}0 1{RUN_MISSING}0\n")
        self.assertEqual(self.refs(self.scan(p), "run"), [(RUN_A, True), (RUN_B, True), (RUN_B, True), (RUN_A, True)])

    def test_run_id_next_to_underscore(self):
        p = self.doc(f"![shot](shots/shot_{RUN_B}.png) and `{RUN_A}_frame.png`\n")
        self.assertEqual(self.refs(self.scan(p), "run"), [(RUN_B, True), (RUN_A, True)])
        r = self.cli("--runs", str(self.runs), "--protect-list", "docs/doc.md")
        self.assertEqual((r.returncode, r.stdout), (0, f"{RUN_A}\n{RUN_B}\n"), r.stderr)

    def test_name_ending_in_a_time_stamp_is_not_a_run(self):
        p = self.doc(f"evidence `/work/evidence/warm-golden-{RUN_MISSING}/` and job-{RUN_MISSING}\n"
                     f"a run in a path all the same: `runs/{RUN_A}/console.log`, and {RUN_B}-i1\n")
        self.assertEqual(self.refs(self.scan(p), "run"), [(RUN_A, True), (RUN_B, True)])

    def test_archived_list_rejects_malformed_lines(self):
        self.archive(f"{RUN_ARCHIVED}\n")
        p = self.doc(f"{RUN_ARCHIVED}\n")
        with self.assertRaises(ValueError):
            self.scan(p)

    def test_plan_index_rule(self):
        plans = self.repo / "docs" / "superpowers" / "plans"
        plans.mkdir(parents=True)
        (plans / "2026-12-06-a.md").write_text("a\n")
        (plans / "b.html").write_text("b\n")
        text = ("| [A](2026-12-06-a.md) | `docs/superpowers/plans/b.html` |\n"
                "| [gone](2026-12-06-gone.md#step-2) | `docs/superpowers/plans/gone2.md` |\n"
                "[ref]: missing-ref.html\n"
                "[spec](../specs/s.md) [web](https://example.com/x.md) `2026-12-06-a.md` `2026-12-06-bare-gone.md`\n"
                "`docs/research/r.md` `../specs/s.md` `2026-12-*.md` `docs/superpowers/plans/*.md` `see x.md`\n")
        index = plans / "INDEX.md"
        index.write_text(text)
        results = self.scan(index)
        self.assertEqual(self.refs(results, "plan"),
                         [("2026-12-06-a.md", True), ("docs/superpowers/plans/b.html", True),
                          ("2026-12-06-gone.md#step-2", False), ("docs/superpowers/plans/gone2.md", False),
                          ("missing-ref.html", False),
                          ("2026-12-06-a.md", True), ("2026-12-06-bare-gone.md", False)])
        # a code span with another repository prefix stays a path; globs are neither
        self.assertEqual(self.refs(results, "path"), [("docs/research/r.md", False)])
        # the same text anywhere else is not the plan ledger
        other = self.doc(text)
        self.assertEqual(self.refs(self.scan(other), "plan"), [])
        self.assertEqual(self.refs(self.scan(other), "path"),
                         [("docs/superpowers/plans/b.html", True), ("docs/superpowers/plans/gone2.md", False),
                          ("docs/research/r.md", False)])

    def test_index_without_plans_warns(self):
        plans = self.repo / "docs" / "superpowers" / "plans"
        plans.mkdir(parents=True)
        index = plans / "INDEX.md"
        index.write_text("# Plans\n\nnone named here\n")
        r = self.cli("--runs", str(self.runs), "docs/superpowers/plans/INDEX.md")
        self.assertEqual((r.returncode, r.stdout), (0, "DANGLING 0\n"))
        self.assertIn("warning:", r.stderr)
        index.write_text("| `a.md` | in progress |\n")
        r = self.cli("--runs", str(self.runs), "docs/superpowers/plans/INDEX.md")
        self.assertEqual((r.returncode, r.stdout, r.stderr),
                         (1, "docs/superpowers/plans/INDEX.md:1\tplan\ta.md\nDANGLING 1\n", ""))

    def test_cli_output_and_exit_code(self):
        self.doc(f"ok {RUN_A} `tools/a.py`\nbad {RUN_MISSING}\n`tools/missing.py` `deadbee`\n")
        r = self.cli("--runs", str(self.runs), "docs/doc.md")
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(r.stdout.splitlines(), [
            f"docs/doc.md:2\trun\t{RUN_MISSING}",
            "docs/doc.md:3\tpath\ttools/missing.py",
            "docs/doc.md:3\tcommit\tdeadbee",
            "DANGLING 3",
        ])
        clean = self.doc(f"{RUN_A}\n", name="clean.md")
        r = self.cli("--runs", str(self.runs), "--repo", str(self.repo), str(clean), cwd=self._tmp.name)
        self.assertEqual((r.returncode, r.stdout), (0, "DANGLING 0\n"), r.stderr)

    def test_cli_errors_exit_2(self):
        self.doc(f"{RUN_A}\n")
        cases = [
            ("--runs", str(self.runs), "docs/no-such.md"),
            ("--runs", str(self.runs) + "-typo", "docs/doc.md"),
            ("--runs", str(self.runs) + "-typo", "--protect-list", "docs/doc.md"),
            ("--protect-list", "docs/doc.md"),
            ("--runs", str(self.runs)),
        ]
        for args in cases:
            with self.subTest(args=args):
                r = self.cli(*args)
                self.assertEqual(r.returncode, 2, r.stdout + r.stderr)
                self.assertEqual(r.stdout, "")
        r = self.cli("--runs", str(self.runs), str(self.repo / "docs" / "doc.md"), cwd=self._tmp.name)
        self.assertEqual(r.returncode, 2, "outside a git repository without --repo")


if __name__ == "__main__":
    unittest.main()
