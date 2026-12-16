#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Check the evidence that docs cite: run ids, commits, repository paths and plans.

Kinds of reference, and when each is ok:
  run     20YYMMDD-HHMMSS anywhere in the text, with no digit right before or after it
          (so shot_20261204-051045.png counts) and no hyphen right before it (a name
          that ends in a time stamp, as the evidence directory
          warm-golden-20261212-071417 does, is not a run id); ok if <DIR>/<id> exists for one of the
          --runs dirs, or if the id is listed in docs/runs-archived.txt of the repository
          (one "<run-id> <where it went>" per line; # comments and blank lines allowed)
  commit  a code span that is wholly 7-40 lower-case hex digits; ok if it names a commit
          of the repository
  path    a code span that starts with tools/ scripts/ docs/ native/linux/host/ native/linux/loader/ gpu/ native/macos/kexts/
          tests/ or xnu/: its first word, less a :N or :N-M line suffix, must exist under
          the repository root (a trailing / asks for a directory); words holding any of
          * ? < > { } $ are globs or placeholders and are not checked. A file that was moved:
          docs/paths-moved.txt of the repository lists "<old path> <new path>" per line
          (# comments and blank lines allowed), and a reference to an old path is ok if
          its new path exists
  plan    in docs/superpowers/plans/INDEX.md alone: every .md or .html file under
          docs/superpowers/plans/ that it links to or names in a code span must exist;
          links and code spans without a repository prefix (bare file names) are read
          relative to INDEX.md, code spans starting docs/superpowers/plans/ from the root

Prints one line per dangling reference, "<file>:<line>\\t<kind>\\t<ref>", then
"DANGLING <n>"; exits 0 if n is 0, 1 if not, 2 on a usage or I/O error. A scanned
INDEX.md that yields no plan reference gets a warning on stderr. With
--protect-list it prints instead, one per line, the referenced run ids that exist in a
--runs dir (ids that are only archived are left out), and exits 0.
"""
import argparse
import os
import posixpath
import re
import subprocess
import sys
from urllib.parse import unquote

GIT = ["git", "-c", "safe.directory=*"]

RUN_RE = re.compile(r"(?<![0-9-])20\d{6}-\d{6}(?![0-9])", re.ASCII)
COMMIT_RE = re.compile(r"[0-9a-f]{7,40}")
CODE_SPAN_RE = re.compile(r"(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)")
PATH_PREFIXES = ("tools/", "scripts/", "docs/", "native/linux/host/", "native/linux/loader/", "gpu/", "native/macos/kexts/", "tests/", "xnu/")
PATH_WORD_RE = re.compile(r"[^\s;|&]+")
PLACEHOLDER_CHARS = frozenset("*?<>{}$")
LINE_SUFFIX_RE = re.compile(r":\d+(?:-\d+)?$")
INLINE_LINK_RE = re.compile(r"\]\(\s*<?([^\s)>]+)")
REF_LINK_RE = re.compile(r"^ {0,3}\[[^\]]+\]:\s*<?([^\s>]+)")
URL_SCHEME_RE = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*:")
ARCHIVED_ENTRY_RE = re.compile(r"(20\d{6}-\d{6})\s+\S", re.ASCII)

ARCHIVED_LIST = "docs/runs-archived.txt"
MOVED_LIST = "docs/paths-moved.txt"
PLANS_DIR = "docs/superpowers/plans"
PLAN_INDEX = PLANS_DIR + "/INDEX.md"
PLAN_SUFFIXES = (".md", ".html")


def load_archived(repo):
    """Run ids listed in docs/runs-archived.txt of the repository (empty if the file is absent)."""
    path = os.path.join(repo, ARCHIVED_LIST)
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().split("\n")
    except FileNotFoundError:
        return set()
    ids = set()
    for n, line in enumerate(lines, 1):
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        m = ARCHIVED_ENTRY_RE.match(s)
        if not m:
            raise ValueError(f"{path}:{n}: expected '<run-id> <where it went>', got {s!r}")
        ids.add(m.group(1))
    return ids


def _checked_runs_dirs(runs_dirs):
    runs_dirs = [str(d) for d in runs_dirs]
    for d in runs_dirs:
        if not os.path.isdir(d):
            raise NotADirectoryError(f"runs dir not found: {d}")
    return runs_dirs


def _run_exists(run_id, runs_dirs):
    return any(os.path.exists(os.path.join(d, run_id)) for d in runs_dirs)


def _commits(repo, shas):
    """Map each hex string to whether it names a commit of the repository."""
    shas = sorted(shas)
    if not shas:
        return {}
    r = subprocess.run(GIT + ["-C", repo, "cat-file", "--batch-check"],
                       input="".join(f"{s}^{{commit}}\n" for s in shas),
                       capture_output=True, text=True)
    lines = r.stdout.splitlines()
    if r.returncode != 0 or len(lines) != len(shas):
        raise RuntimeError(f"git cat-file failed in {repo}: {r.stderr.strip()}")
    return {s: line.split()[1:2] == ["commit"] for s, line in zip(shas, lines)}


def _path_word(code):
    """The path a code span names (its first word), or None for globs and placeholders."""
    m = PATH_WORD_RE.match(code)
    word = m.group(0) if m else ""
    if not word.startswith(PATH_PREFIXES) or PLACEHOLDER_CHARS.intersection(word):
        return None
    return word


def load_moved(repo):
    """Old path -> new path, from docs/paths-moved.txt of the repository (empty if the file is absent)."""
    path = os.path.join(repo, MOVED_LIST)
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().split("\n")
    except FileNotFoundError:
        return {}
    moved = {}
    for n, line in enumerate(lines, 1):
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        parts = s.split()
        if len(parts) != 2:
            raise ValueError(f"{path}:{n}: expected '<old path> <new path>', got {s!r}")
        moved[parts[0]] = parts[1]
    return moved


def _path_ok(repo, word, moved):
    target = LINE_SUFFIX_RE.sub("", word)
    target = moved.get(target, target)
    full = os.path.join(repo, target)
    return os.path.isdir(full) if target.endswith("/") else os.path.exists(full)


def _plan_rel(t):
    """Repository path of the plan file that t, relative to INDEX.md's directory, names, or None."""
    if not t or t.startswith("/") or URL_SCHEME_RE.match(t):
        return None
    rel = posixpath.normpath(posixpath.join(PLANS_DIR, t))
    return rel if rel.startswith(PLANS_DIR + "/") and rel.endswith(PLAN_SUFFIXES) else None


def _plan_link(target):
    """Repository path of the plan file a link in INDEX.md points to, or None if it is no plan."""
    return _plan_rel(unquote(target.split("#", 1)[0].split("?", 1)[0]))


def _plan_name(code):
    """Repository path of the plan file a code span in INDEX.md names, or None if it is no plan.

    A span starting docs/superpowers/plans/ is read from the repository root, one with no
    repository prefix (a bare file name) relative to INDEX.md, as a link would be."""
    if any(ch.isspace() for ch in code) or PLACEHOLDER_CHARS.intersection(code):
        return None
    if code.startswith(PLANS_DIR + "/"):
        return _plan_rel(code[len(PLANS_DIR) + 1:])
    return None if code.startswith(PATH_PREFIXES) else _plan_rel(code)


def _plan_index(repo):
    return os.path.realpath(os.path.join(repo, PLAN_INDEX))


def _read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()


def scan(paths, runs_dirs, repo):
    """Every run, commit, path and plan reference in the files, each a dict with
    file, line, kind, ref and ok (whether the evidence it cites exists)."""
    repo = os.path.abspath(str(repo))
    runs_dirs = _checked_runs_dirs(runs_dirs)
    archived = load_archived(repo)
    moved = load_moved(repo)
    index = _plan_index(repo)
    run_ok = {}
    results = []
    for path in paths:
        path = str(path)
        is_index = os.path.realpath(path) == index
        for lineno, line in enumerate(_read(path).split("\n"), 1):
            found = []  # (column, kind, ref, ok); a commit's ok is filled in below
            for m in RUN_RE.finditer(line):
                rid = m.group(0)
                if rid not in run_ok:
                    run_ok[rid] = rid in archived or _run_exists(rid, runs_dirs)
                found.append((m.start(), "run", rid, run_ok[rid]))
            if is_index:
                links = list(INLINE_LINK_RE.finditer(line))
                ref_link = REF_LINK_RE.match(line)
                if ref_link:
                    links.append(ref_link)
                for m in links:
                    rel = _plan_link(m.group(1))
                    if rel:
                        found.append((m.start(1), "plan", m.group(1), os.path.isfile(os.path.join(repo, rel))))
            for m in CODE_SPAN_RE.finditer(line):
                code = m.group(2).strip()
                if COMMIT_RE.fullmatch(code):
                    found.append((m.start(2), "commit", code, None))
                    continue
                rel = _plan_name(code) if is_index else None
                if rel:
                    found.append((m.start(2), "plan", code, os.path.isfile(os.path.join(repo, rel))))
                    continue
                word = _path_word(code)
                if word:
                    found.append((m.start(2), "path", word, _path_ok(repo, word, moved)))
            found.sort(key=lambda f: f[0])
            results += [{"file": path, "line": lineno, "kind": k, "ref": ref, "ok": ok}
                        for _, k, ref, ok in found]
    commits = _commits(repo, {r["ref"] for r in results if r["kind"] == "commit"})
    for r in results:
        if r["kind"] == "commit":
            r["ok"] = commits[r["ref"]]
    return results


def protected_runs(results, runs_dirs):
    """Sorted run ids that the results reference and that exist in one of the runs dirs."""
    runs_dirs = _checked_runs_dirs(runs_dirs)
    ids = {r["ref"] for r in results if r["kind"] == "run"}
    return sorted(i for i in ids if _run_exists(i, runs_dirs))


def repo_root(start):
    r = subprocess.run(GIT + ["-C", str(start), "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"not in a git repository: {start} (give --repo DIR)")
    return r.stdout.strip()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--runs", action="append", default=[], metavar="DIR",
                    help="a directory of run outputs (<DIR>/<run-id>); may be given more than once")
    ap.add_argument("--repo", metavar="DIR",
                    help="the repository the references are resolved in (default: the one holding the cwd)")
    ap.add_argument("--protect-list", action="store_true",
                    help="print the referenced run ids that exist in a --runs dir instead of the dangling references")
    ap.add_argument("files", nargs="+", metavar="FILE")
    args = ap.parse_args(argv)
    if args.protect_list and not args.runs:
        ap.error("--protect-list needs at least one --runs DIR")
    sys.stdout.reconfigure(errors="surrogateescape")
    repo = repo_root(args.repo or os.getcwd())
    results = scan(args.files, args.runs, repo)
    index = _plan_index(repo)
    if (any(os.path.realpath(f) == index for f in args.files)
            and not any(r["kind"] == "plan" for r in results)):
        print(f"warning: {PLAN_INDEX} names no plan file; the plan rule checked nothing", file=sys.stderr)
    if args.protect_list:
        for run_id in protected_runs(results, args.runs):
            print(run_id)
        return 0
    dangling = [r for r in results if not r["ok"]]
    for r in dangling:
        print(f"{r['file']}:{r['line']}\t{r['kind']}\t{r['ref']}")
    print(f"DANGLING {len(dangling)}")
    return 0 if not dangling else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, ValueError) as e:
        print(f"error: {e}", file=sys.stderr)
        sys.exit(2)
