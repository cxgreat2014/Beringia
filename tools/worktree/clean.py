#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Plan and perform the one-time directory cleanup.

    python3 -I tools/worktree/clean.py --work $BERINGIA_WORK \
        --runs "$BERINGIA_RUNS_DIR" --dry-run
    python3 -I tools/worktree/clean.py --work $BERINGIA_WORK \
        --runs "$BERINGIA_RUNS_DIR" --apply

Experiment directories directly under the work root whose names start with a
known prefix and whose mtime is older than --older-than days are moved to
archive/<date>/; nothing is deleted. Protected names (golden assets, deps,
toolchains, worktrees, the shared GPU outputs, the current build root, runq,
the display acceptance evidence and the secrets) are never touched, and a symlink is refused
even if it is named like an experiment. Run directories are reported as
delete candidates (newest --keep are retained); only --apply --delete-runs
removes them.
"""
from __future__ import annotations

import argparse
import json
import re
import shutil
import sys
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from pathlib import Path

EXPERIMENT_PREFIXES = (
    "build144-",
    "build-main-",
    "c0-",
    "c1-",
    "c2-",
    "cleanup-",
    "e2e-",
)

PROTECTED = frozenset({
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
})

RUN_RE = re.compile(r"^\d{8}-\d{6}")


@dataclass(frozen=True)
class Action:
    kind: str
    path: Path
    dest: Path | None = None


def _protected(path: Path, work: Path) -> bool:
    """True when path resolves outside work or into a protected top-level name."""
    try:
        relative = path.resolve().relative_to(work.resolve())
    except ValueError:
        return True
    return bool(relative.parts) and relative.parts[0] in PROTECTED


def plan(work: Path, runs: Path | None, keep: int = 3, days: int = 7,
         now: datetime | None = None) -> list[Action]:
    now = now or datetime.now(timezone.utc)
    work = Path(work)
    actions: list[Action] = []
    if work.is_dir():
        cutoff = now - timedelta(days=days)
        for entry in sorted(work.iterdir(), key=lambda path: path.name):
            if not entry.name.startswith(EXPERIMENT_PREFIXES):
                continue
            if not entry.is_dir() or _protected(entry, work):
                continue
            try:
                modified = datetime.fromtimestamp(entry.stat().st_mtime, timezone.utc)
            except OSError:
                continue
            if modified >= cutoff:
                continue
            actions.append(Action("archive", entry,
                                  work / "archive" / now.strftime("%Y-%m-%d") / entry.name))
    if runs is not None:
        runs = Path(runs)
        if runs.is_dir():
            candidates = sorted(
                (path for path in runs.iterdir() if path.is_dir() and RUN_RE.match(path.name)),
                key=lambda path: path.name, reverse=True)
            for entry in candidates[keep:]:
                actions.append(Action("delete-run", entry))
    return actions


def apply(actions: list[Action], archive_root: Path, delete_runs: bool = False) -> None:
    archive_root = Path(archive_root)
    for action in actions:
        if action.kind == "archive":
            if action.path.is_symlink():
                raise ValueError(f"refusing to move a symlink: {action.path}")
            destination = archive_root / action.path.name
            if destination.exists():
                raise ValueError(f"archive destination already exists: {destination}")
            print(f"archive: {action.path} -> {destination}")
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(action.path), str(destination))
        elif action.kind == "delete-run":
            if delete_runs:
                print(f"delete-run: {action.path}")
                shutil.rmtree(action.path)
            else:
                print(f"run candidate: {action.path} (use --delete-runs to remove)")
        else:
            raise ValueError(f"unknown action: {action.kind}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="archive old experiment directories")
    parser.add_argument("--work", required=True, type=Path, help="$BERINGIA_WORK")
    parser.add_argument("--runs", type=Path, help="$BERINGIA_RUNS_DIR")
    parser.add_argument("--keep", type=int, default=3, help="run directories to keep (newest)")
    parser.add_argument("--older-than", type=int, default=7, dest="days",
                        help="age in days before an experiment directory is archived")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--apply", action="store_true", help="perform the actions")
    mode.add_argument("--dry-run", action="store_true",
                      help="print the actions (the default; accepted for runbooks)")
    parser.add_argument("--delete-runs", action="store_true",
                        help="with --apply, delete the run candidates instead of reporting them")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    if args.delete_runs and not args.apply:
        parser.error("--delete-runs needs --apply")

    now = datetime.now(timezone.utc)
    actions = plan(args.work, args.runs, args.keep, args.days, now)
    if args.json:
        print(json.dumps([
            {"kind": action.kind, "path": str(action.path),
             "dest": str(action.dest) if action.dest is not None else None}
            for action in actions
        ]))
        return 0
    if not args.apply:
        for action in actions:
            line = f"{action.kind}: {action.path}"
            if action.dest is not None:
                line += f" -> {action.dest}"
            print(line)
        print(f"dry-run: {len(actions)} action(s); --apply to perform")
        return 0
    archive = args.work / "archive" / now.strftime("%Y-%m-%d")
    try:
        apply(actions, archive, args.delete_runs)
    except ValueError as error:
        print(f"clean: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
