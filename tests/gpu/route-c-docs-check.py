#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Check the Route C V1 acceptance note and READMEs against the repository.

    python -I tests/gpu/route-c-docs-check.py [--repo PATH]
        [--gpud-dir DIR] [--out-dir DIR] [--skip-probes]

What it checks
--------------
* Every document it names exists and is readable: the acceptance note,
  ``tools/winview/README.md``, ``tools/disk/README.md`` and
  ``docs/current-issues.md``.
* Every repository-relative path named by those documents (in fenced command
  blocks and in backticked spans) exists. Absolute guest paths
  (``/usr/local/libexec``...), output paths (``$BERINGIA_WORK``...), URLs and
  placeholders are not repository paths and are skipped; a short, explicit
  allowlist covers paths quoted from another tree (provenance only). A
  backticked path whose first segment is one edit away from a repository root
  (``toolz/...`` for ``tools/...``) is a failure; an unknown first segment is
  warned about rather than silently ignored.
* The acceptance note still marks every real gate capture-probe, capture-agent, capture-presenter and capture-soak as
  PENDING, and every per-task "Real gate" cell is PENDING too. A gate row or
  cell that says PASS/COMPLETE/DONE, or a missing gate/task row, is a failure.
* The tools that can answer without a guest run their help/list modes:
  ``tests/gpu/route-c-e2e.py --help``, ``--list`` and ``--real``, and the two
  Windows-side Python test runners with ``--help``. ``--real`` must still say
  STATUS: PENDING. Nothing here boots macOS, calls runq, starts a VM or runs a
  stage suite.
* With ``--gpud-dir DIR`` (``$BERINGIA_GPUD_OUT``, where ``cargo xtask gpud``
  writes), the capture test binaries must exist; with ``--out-dir DIR`` (a C3 runner ``--out``),
  the ``winview`` binaries must exist. Either or both may be given; without
  them that check is skipped.

Exit status is 0 only when every check passes; a missing document, a missing
path, a misspelled repository root, a gate wrongly marked PASS or a failing
probe exits 1. Run it from WSL (the repository's own shell) or from Windows;
probes use this interpreter and do not depend on the working directory.
"""

import argparse
import os
import pathlib
import re
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve()
REPO = HERE.parent.parent.parent
WINDOWS = os.name == "nt"

DOCS = (
    "docs/research/2026-12-05-route-c-v1-acceptance.md",
    "tools/winview/README.md",
    "tools/disk/README.md",
    "docs/current-issues.md",
    "docs/development/layout.md",
    "docs/development/testing.md",
)

GATE_MARKERS = {
    "capture-probe": ("BERINGIA_GATE=capture-probe", "BERINGIA_GATE=display-acceptance"),
    "capture-agent": ("BERINGIA_GATE=capture-agent",),
    "capture-presenter": ("BERINGIA_GATE=capture-presenter",),
}

GATES = ("capture-probe", "capture-agent", "capture-presenter", "capture-soak")
TASK_IDS = ("A1", "A2", "A3", "A4", "B1", "B2", "B3", "C0", "C1", "C2", "C3", "C4")
TOP_LEVEL = ("gpu", "tools", "tests", "scripts", "native", "patches", "crates", "xtask", "docs")

# Paths quoted from another tree or deliberately untracked; the reason is
# printed. Keep this list short.
EXTERNAL_PATHS = {
    "tools/hosted/gui-user.py": "xnulinux's tree, quoted as provenance (not this repository)",
    "tools/perf/link-fps": "built locally, deliberately untracked; referenced in current-issues",
    "tools/perf/vk-probe": "built locally, deliberately untracked; referenced in current-issues",
}

# First segments that are deliberately not repository roots in these documents:
# guest/host absolute paths, WSL/Windows namespaces, run/build/output trees, and
# relative prose paths. A path starting with one is not checked.
NONREPO_PREFIXES = {
    "home", "mnt", "usr", "var", "private", "system", "library", "applications",
    "volumes", "dev", "proc", "sys", "tmp", "etc", "opt", "bin", "sbin", "root",
    "wsl", "wslg", "sessions", "session", "basenamedobjects",
    "runs", "build", "out", "src", "deps", "vendor", "node_modules", "config",
    "perf", "apps", "gui", "e2e", "research", "run", "chrome", "dock.app",
    "microsoft", "safari", "version", "versions", "build144-b4", "build144-family",
    "user", "powerd.bundle",
}

# The artifacts each build root receives. `cargo xtask gpud` writes into
# $BERINGIA_GPUD_OUT; the C3 runner writes winview binaries under its --out.
GPUD_ARTIFACTS = (
    "capture-ring-test",
    "capture-chain-test",
)
OUT_ARTIFACTS = (
    "winview/vail-relay2",
    "winview/vail-map2.exe",
    "winview/beringia-presenter.exe",
)

FENCE = "```"
INLINE_RE = re.compile(r"`([^`\n]+)`")
# A path-like token: a first segment and at least one more. Braces, wildcards and
# placeholders are kept in the token so the whole pattern can be skipped.
PATH_CANDIDATE_RE = re.compile(
    r"(?<![\w./$-])([A-Za-z][A-Za-z0-9_.-]*(?:/[A-Za-z0-9_.{}<>*?+,-]+)+)")
PATH_TRIM = ".,;:)]}\"'"
PATH_SKIP = set("{}$<>*?[]|\\")

GATE_ROW_RE = re.compile(
    r"^\|\s*\**\s*(capture-probe|capture-agent|capture-presenter|capture-soak)\b[^|]*\|\s*([^|]*?)\s*\|", re.IGNORECASE)
# A prose line that claims a real gate is done. Table rows are handled by the
# gate table; this catches a stray sentence outside it.
GATE_CLAIM_RE = re.compile(
    r"\b(capture-probe|capture-agent|capture-presenter|capture-soak)(?: gate)?\b[^.`|]{0,80}?\b(PASS|PASSED|COMPLETE|COMPLETED|DONE|GREEN)\b",
    re.IGNORECASE)

PROBES = (
    ("route-c-e2e.py --help", ("tests/gpu/route-c-e2e.py", "--help"), ()),
    ("route-c-e2e.py --list", ("tests/gpu/route-c-e2e.py", "--list"),
     ("capture-ring", "capture-surface", "capture-chain", "viewer-link2", "vail-relay2",
      "vail2-present")),
    ("route-c-e2e.py --real", ("tests/gpu/route-c-e2e.py", "--real"),
     ("STATUS: PENDING", "capture-probe", "capture-agent", "capture-presenter", "capture-soak")),
    ("vail_relay2_test.py --help", ("tools/winview/vail_relay2_test.py", "--help"), ()),
    ("vail2_present_test.py --help", ("tools/winview/vail2_present_test.py", "--help"), ()),
)


class Checker(object):
    def __init__(self, repo):
        self.repo = repo
        self.failures = []

    def pass_(self, text):
        print("PASS " + text, flush=True)

    def warn(self, text):
        print("WARN " + text, flush=True)

    def fail(self, text):
        print("FAIL " + text, flush=True)
        self.failures.append(text)


def canon_gate(name):
    return name.lower()


def edit_distance_at_most_one(left, right):
    """0 when equal, 1 for one insertion/deletion/substitution, 2 otherwise."""
    if left == right:
        return 0
    if abs(len(left) - len(right)) > 1:
        return 2
    if len(left) == len(right):
        return 1 if sum(a != b for a, b in zip(left, right)) == 1 else 2
    if len(left) > len(right):
        left, right = right, left
    index = 0
    while index < len(left) and left[index] == right[index]:
        index += 1
    return 1 if left[index:] == right[index + 1:] else 2


def iter_units(text):
    """Yield (kind, text): 'command' lines from fenced blocks, 'span' inline code."""
    in_fence = False
    for line in text.splitlines():
        if line.strip().startswith(FENCE):
            in_fence = not in_fence
            continue
        if in_fence:
            yield "command", line
        else:
            for match in INLINE_RE.finditer(line):
                yield "span", match.group(1)


def classify_paths(unit):
    """Yield (token, kind, suggestion) for path-like tokens in one unit.

    kind is "repo" (a known repository root), "near" (one edit from a root)
    or "unknown" (not a root and not a known non-repository namespace).
    """
    for match in PATH_CANDIDATE_RE.finditer(unit):
        token = match.group(1).rstrip(PATH_TRIM)
        if not token or any(char in token for char in PATH_SKIP):
            continue
        token = token.rstrip("/")
        if not token:
            continue
        first = token.split("/")[0].lower()
        if len(first) < 2:
            continue
        if first in TOP_LEVEL:
            yield token, "repo", None
        elif first in NONREPO_PREFIXES:
            continue
        else:
            suggestions = [root for root in TOP_LEVEL
                           if edit_distance_at_most_one(first, root) == 1]
            if suggestions:
                yield token, "near", sorted(suggestions)[0]
            else:
                yield token, "unknown", None


def check_documents(checker):
    texts = {}
    for rel in DOCS:
        path = checker.repo / rel
        if path.is_file():
            try:
                texts[rel] = path.read_text(encoding="utf-8", errors="replace")
            except OSError as error:
                checker.fail("doc %s unreadable: %s" % (rel, error))
            else:
                checker.pass_("doc %s (%d bytes)" % (rel, len(texts[rel])))
        else:
            checker.fail("doc %s is missing" % path)
    return texts


def check_gate_markers(checker, texts):
    """The acceptance runbooks must name the gate whose preflight guards them."""
    rel = DOCS[0]
    text = texts.get(rel, "")
    for gate, markers in GATE_MARKERS.items():
        for marker in markers:
            if marker in text:
                checker.pass_("%s runbook names %s" % (gate, marker))
            else:
                checker.fail("%s runbook does not name %s (%s)" % (gate, marker, rel))


def check_paths(checker, texts):
    """Every repo path named in a command or a backticked span must exist."""
    for rel, text in texts.items():
        commands = 0
        spans = 0
        repo_tokens = set()
        near_misses = set()
        unknown = set()
        for kind, unit in iter_units(text):
            if kind == "command":
                if unit.strip():
                    commands += 1
            else:
                spans += 1
            for token, token_kind, suggestion in classify_paths(unit):
                if token_kind == "repo":
                    repo_tokens.add(token)
                elif token_kind == "near":
                    near_misses.add((token, suggestion))
                else:
                    unknown.add(token)
        missing = []
        allowlisted = []
        for token in sorted(repo_tokens):
            if token in EXTERNAL_PATHS:
                allowlisted.append(token)
            elif not (checker.repo / token).exists():
                missing.append(token)
        for token, suggestion in sorted(near_misses):
            checker.fail("path %s (named in %s) has an unknown top-level prefix; "
                         "did you mean %s/?" % (token, rel, suggestion))
        for token in sorted(unknown):
            checker.warn("path %s (named in %s) has an unrecognized top-level "
                         "prefix; not checked" % (token, rel))
        if missing:
            for token in missing:
                checker.fail("path %s (named in %s) does not exist"
                             % (token, rel))
        else:
            checker.pass_("paths %s (%d commands, %d spans, %d unique paths)"
                          % (rel, commands, spans, len(repo_tokens)))
        for token in allowlisted:
            checker.pass_("external %s (allowlisted: %s)"
                          % (token, EXTERNAL_PATHS[token]))


def split_table_row(line):
    return [cell.strip() for cell in line.strip().strip("|").split("|")]


def is_separator(cells):
    return bool(cells) and all(re.fullmatch(r":?-{3,}:?", cell.replace(" ", ""))
                               for cell in cells)


def iter_tables(text):
    """Yield (header_cells, data_rows) for each markdown table."""
    lines = text.splitlines()
    index = 0
    while index + 1 < len(lines):
        if lines[index].lstrip().startswith("|") and lines[index + 1].lstrip().startswith("|"):
            header = split_table_row(lines[index])
            if is_separator(split_table_row(lines[index + 1])):
                rows = []
                index += 2
                while index < len(lines) and lines[index].lstrip().startswith("|"):
                    rows.append(split_table_row(lines[index]))
                    index += 1
                yield header, rows
                continue
        index += 1


STATUS_FORBIDDEN = ("PASS", "PASSED", "COMPLETE", "COMPLETED", "DONE", "GREEN", "成功")


def normalize_status(cell):
    return cell.strip().strip("*_` ").upper()


def status_is_pending(cell):
    """True only for PENDING, optionally with a non-PASS parenthetical qualifier."""
    text = normalize_status(cell)
    if text == "PENDING":
        return True
    if not (text.startswith("PENDING (") and text.endswith(")")):
        return False
    return not any(word in text for word in STATUS_FORBIDDEN)


def check_gates(checker, texts):
    rel = DOCS[0]
    text = texts.get(rel)
    if text is None:
        return

    # The capture-probe/capture-agent/capture-presenter/capture-soak status table.
    statuses = {}
    for line in text.splitlines():
        match = GATE_ROW_RE.match(line)
        if not match:
            continue
        gate = canon_gate(match.group(1))
        statuses.setdefault(gate, []).append(normalize_status(match.group(2)))
    for gate in GATES:
        rows = statuses.get(gate)
        if not rows:
            checker.fail("gate %s has no status row in %s" % (gate, rel))
            continue
        wrong = [status for status in rows if not status_is_pending(status)]
        if wrong:
            checker.fail("gate %s is marked %s in %s; every real gate must stay "
                         "PENDING" % (gate, ", ".join(sorted(set(wrong))), rel))
        else:
            checker.pass_("gate %s PENDING (%d row%s)"
                          % (gate, len(rows), "" if len(rows) == 1 else "s"))

    # The per-task table's "Real gate" column.
    task_status = {}
    for header, rows in iter_tables(text):
        lowered = [cell.lower().strip("*_` ") for cell in header]
        if "real gate" not in lowered:
            continue
        column = lowered.index("real gate")
        for row in rows:
            task = row[0].strip("*_` ").upper() if row else ""
            if not re.fullmatch(r"[ABC]\d+", task):
                continue
            if column >= len(row):
                checker.fail("task %s has no Real gate cell in %s" % (task, rel))
                continue
            task_status[task] = normalize_status(row[column])
    for task in TASK_IDS:
        if task not in task_status:
            checker.fail("task %s has no Real gate row in %s" % (task, rel))
        elif not status_is_pending(task_status[task]):
            checker.fail("task %s is marked Real gate %s in %s; every task's real "
                         "gate must stay PENDING" % (task, task_status[task], rel))
        else:
            checker.pass_("task %s Real gate PENDING" % task)

    # A sentence such as "capture-probe PASSED" outside the table is also a wrong claim.
    for number, line in enumerate(text.splitlines(), 1):
        stripped = line.lstrip()
        if stripped.startswith("|"):
            continue
        match = GATE_CLAIM_RE.search(line)
        if match:
            checker.fail("gate %s claimed %s at %s:%d: %s"
                         % (canon_gate(match.group(1)), match.group(2).upper(),
                            rel, number, line.strip()))


def run_probe(checker, label, arguments, expected, timeout=180):
    script = checker.repo / arguments[0]
    if not script.is_file():
        checker.fail("probe %s: %s is missing" % (label, script))
        return
    command = [sys.executable, "-I", str(script)] + list(arguments[1:])
    cwd = None if WINDOWS else str(checker.repo)
    try:
        completed = subprocess.run(
            command, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, encoding="utf-8", errors="replace", timeout=timeout)
    except (OSError, subprocess.SubprocessError) as error:
        checker.fail("probe %s could not run: %s" % (label, error))
        return
    if completed.returncode != 0:
        tail = "\n".join(completed.stdout.splitlines()[-8:])
        checker.fail("probe %s exited %d:\n%s" % (label, completed.returncode, tail))
        return
    missing = [text for text in expected if text not in completed.stdout]
    if missing:
        checker.fail("probe %s output lacks %s" % (label, ", ".join(missing)))
        return
    checker.pass_("probe %s (exit 0%s)"
                  % (label, ", %d expected strings" % len(expected) if expected else ""))


def check_artifacts(checker, root, artifacts, label):
    if root is None:
        return
    if not root.is_dir():
        checker.fail("%s %s is not a directory" % (label, root))
        return
    missing = [rel for rel in artifacts if not (root / rel).exists()]
    if missing:
        checker.fail("%s %s lacks %s" % (label, root, ", ".join(missing)))
    else:
        checker.pass_("%s (%d under %s)" % (label, len(artifacts), root))


def check_build_roots(checker, gpud_dir, out_dir):
    if gpud_dir is None and out_dir is None:
        print("SKIP built artifacts (no --gpud-dir or --out-dir; nothing was "
              "built for this check)", flush=True)
        return
    check_artifacts(checker, gpud_dir, GPUD_ARTIFACTS, "gpud artifacts")
    check_artifacts(checker, out_dir, OUT_ARTIFACTS, "out artifacts")


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Check the Route C V1 acceptance note and READMEs.")
    parser.add_argument("--repo", help="repository root to check (default: derived from this file)")
    parser.add_argument("--gpud-dir", metavar="DIR",
                        help="$BERINGIA_GPUD_OUT (cargo xtask gpud's output); its capture test binaries must exist")
    parser.add_argument("--out-dir", metavar="DIR",
                        help="a C3 runner --out directory; its winview binaries must exist")
    parser.add_argument("--skip-probes", action="store_true",
                        help="do not run the tools' help/list modes")
    args = parser.parse_args(argv)

    repo = pathlib.Path(args.repo).resolve() if args.repo else REPO
    checker = Checker(repo)

    texts = check_documents(checker)
    check_paths(checker, texts)
    check_gates(checker, texts)
    check_gate_markers(checker, texts)

    if args.skip_probes:
        print("SKIP probes (--skip-probes)", flush=True)
    else:
        for label, arguments, expected in PROBES:
            run_probe(checker, label, arguments, expected)

    check_build_roots(checker,
                      pathlib.Path(args.gpud_dir).resolve() if args.gpud_dir else None,
                      pathlib.Path(args.out_dir).resolve() if args.out_dir else None)

    failures = len(checker.failures)
    print("route-c-docs-check: %s (%d failure%s)"
          % ("PASS" if failures == 0 else "FAIL", failures,
             "" if failures == 1 else "s"), flush=True)
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
