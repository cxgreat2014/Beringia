#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Check the Route C V1 acceptance note and READMEs against the repository.

    python -I tests/gpu/route-c-docs-check.py [--repo PATH] [--build-dir DIR] [--skip-probes]

What it checks
--------------
* Every document it names exists and is readable: the acceptance note,
  ``tools/winview/README.md`` and ``tools/disk/README.md``.
* Every repository-relative path named by those documents (in fenced command
  blocks and in backticked spans) exists. Absolute guest paths
  (``/usr/local/libexec``...), output paths (``$BERINGIA_WORK``...), URLs and
  placeholders are not repository paths and are skipped; a short, explicit
  allowlist covers paths quoted from another tree (provenance only).
* The acceptance note still marks every real gate P1, P2, P3 and Soak as
  PENDING. A gate row that says PASS/COMPLETE/DONE, or a missing gate, is a
  failure.
* The tools that can answer without a guest run their help/list modes:
  ``tests/gpu/route-c-e2e.py --help``, ``--list`` and ``--real``, and the two
  Windows-side Python test runners with ``--help``. ``--real`` must still say
  STATUS: PENDING. Nothing here boots macOS, calls runq, starts a VM or runs a
  stage suite.
* With ``--build-dir DIR`` (the directory the C3 runner built into), the
  expected built artifacts must exist. Without it, that check is skipped.

Exit status is 0 only when every check passes; a missing document, a missing
path, a gate wrongly marked PASS or a failing probe exits 1. Run it from WSL
(the repository's own shell) or from Windows; probes use this interpreter and
do not depend on the working directory.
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
)

GATES = ("P1", "P2", "P3", "Soak")

# Paths quoted from another tree; the reason is printed. Keep this list short.
EXTERNAL_PATHS = {
    "tools/hosted/gui-user.py": "xnulinux's tree, quoted as provenance (not this repository)",
}

# The artifacts the C3 runner builds. Only checked when --build-dir is given.
BUILT_ARTIFACTS = (
    "gpu/remote/capture-ring-test",
    "gpu/remote/capture-surface-test",
    "winview/vail-relay2",
    "winview/vail-map2.exe",
    "winview/beringia-presenter.exe",
)

FENCE = "```"
INLINE_RE = re.compile(r"`([^`\n]+)`")
# A repository-relative path: a known top-level directory and at least one
# more segment. The lookbehind keeps absolute paths and embedded fragments out.
PATH_RE = re.compile(
    r"(?<![\w./$-])((?:gpu|tools|tests|scripts|host|kexts|xnu|docs)/"
    r"[A-Za-z0-9_./+-]*[A-Za-z0-9_+-])")
PATH_TRIM = ".,;:)]}\"'"
PATH_SKIP = set("{}$<>*?[]|\\")

GATE_ROW_RE = re.compile(
    r"^\|\s*\**\s*(P1|P2|P3|Soak)\b[^|]*\|\s*([^|]*?)\s*\|", re.IGNORECASE)
# A prose line that claims a real gate is done. Table rows are handled by the
# gate table; this catches a stray sentence outside it.
GATE_CLAIM_RE = re.compile(
    r"\b(P1|P2|P3|Soak)\b.{0,80}?\b(PASS|PASSED|COMPLETE|COMPLETED|DONE|GREEN)\b",
    re.IGNORECASE)

PROBES = (
    ("route-c-e2e.py --help", ("tests/gpu/route-c-e2e.py", "--help"), ()),
    ("route-c-e2e.py --list", ("tests/gpu/route-c-e2e.py", "--list"),
     ("capture-ring", "capture-surface", "viewer-link2", "vail-relay2",
      "vail2-present")),
    ("route-c-e2e.py --real", ("tests/gpu/route-c-e2e.py", "--real"),
     ("STATUS: PENDING", "P1", "P2", "P3", "Soak")),
    ("vail_relay2_test.py --help", ("tools/winview/vail_relay2_test.py", "--help"), ()),
    ("vail2_present_test.py --help", ("tools/winview/vail2_present_test.py", "--help"), ()),
)


class Checker(object):
    def __init__(self, repo):
        self.repo = repo
        self.failures = []

    def pass_(self, text):
        print("PASS " + text, flush=True)

    def fail(self, text):
        print("FAIL " + text, flush=True)
        self.failures.append(text)


def canon_gate(name):
    return "Soak" if name.lower() == "soak" else name.upper()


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


def paths_in(unit):
    """Repository-relative path tokens in one command line or code span."""
    for match in PATH_RE.finditer(unit):
        token = match.group(1).rstrip(PATH_TRIM)
        if not token or any(char in token for char in PATH_SKIP):
            continue
        token = token.rstrip("/")
        if token:
            yield token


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


def check_paths(checker, texts):
    """Every repo path named in a command or a backticked span must exist."""
    for rel, text in texts.items():
        commands = 0
        spans = 0
        seen = set()
        for kind, unit in iter_units(text):
            if kind == "command":
                if unit.strip():
                    commands += 1
            else:
                spans += 1
            for token in paths_in(unit):
                seen.add(token)
        missing = []
        allowlisted = []
        for token in sorted(seen):
            if token in EXTERNAL_PATHS:
                allowlisted.append(token)
            elif not (checker.repo / token).exists():
                missing.append(token)
        if missing:
            for token in missing:
                checker.fail("path %s (named in %s) does not exist"
                             % (token, rel))
        else:
            checker.pass_("paths %s (%d commands, %d spans, %d unique paths)"
                          % (rel, commands, spans, len(seen)))
        for token in allowlisted:
            checker.pass_("external %s (allowlisted: %s)"
                          % (token, EXTERNAL_PATHS[token]))


def check_gates(checker, texts):
    rel = DOCS[0]
    text = texts.get(rel)
    if text is None:
        return
    statuses = {}
    for line in text.splitlines():
        match = GATE_ROW_RE.match(line)
        if not match:
            continue
        gate = canon_gate(match.group(1))
        status = match.group(2).strip().strip("*_` ").upper()
        statuses.setdefault(gate, []).append(status)

    for gate in GATES:
        rows = statuses.get(gate)
        if not rows:
            checker.fail("gate %s has no status row in %s" % (gate, rel))
            continue
        wrong = [status for status in rows if status != "PENDING"]
        if wrong:
            checker.fail("gate %s is marked %s in %s; every real gate must stay "
                         "PENDING" % (gate, ", ".join(sorted(set(wrong))), rel))
        else:
            checker.pass_("gate %s PENDING (%d row%s)"
                          % (gate, len(rows), "" if len(rows) == 1 else "s"))

    # A sentence such as "P1 PASSED" outside the table is also a wrong claim.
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


def check_build_dir(checker, build_dir):
    if build_dir is None:
        print("SKIP built artifacts (no --build-dir; nothing was built for this check)",
              flush=True)
        return
    if not build_dir.is_dir():
        checker.fail("build dir %s is not a directory" % build_dir)
        return
    missing = [rel for rel in BUILT_ARTIFACTS if not (build_dir / rel).exists()]
    if missing:
        checker.fail("build dir %s lacks %s" % (build_dir, ", ".join(missing)))
    else:
        checker.pass_("built artifacts (%d under %s)" % (len(BUILT_ARTIFACTS), build_dir))


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Check the Route C V1 acceptance note and READMEs.")
    parser.add_argument("--repo", help="repository root to check (default: derived from this file)")
    parser.add_argument("--build-dir", metavar="DIR",
                        help="the C3 runner's build directory; its artifacts must exist")
    parser.add_argument("--skip-probes", action="store_true",
                        help="do not run the tools' help/list modes")
    args = parser.parse_args(argv)

    repo = pathlib.Path(args.repo).resolve() if args.repo else REPO
    checker = Checker(repo)

    texts = check_documents(checker)
    check_paths(checker, texts)
    check_gates(checker, texts)

    if args.skip_probes:
        print("SKIP probes (--skip-probes)", flush=True)
    else:
        for label, arguments, expected in PROBES:
            run_probe(checker, label, arguments, expected)

    check_build_dir(checker,
                    pathlib.Path(args.build_dir).resolve() if args.build_dir else None)

    failures = len(checker.failures)
    print("route-c-docs-check: %s (%d failure%s)"
          % ("PASS" if failures == 0 else "FAIL", failures,
             "" if failures == 1 else "s"), flush=True)
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
