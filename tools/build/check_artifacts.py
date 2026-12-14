#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Check that the artifacts a gate will consume are fresh.

    python3 -I tools/build/check_artifacts.py --gate display-acceptance
    python3 -I tools/build/check_artifacts.py --need gpud,windows
    python3 -I tools/build/check_artifacts.py --all

Every artifact is checked by tools/build/manifest.py (manifest present, commit,
sources, dependencies, outputs), plus one rule the manifest cannot see: an
output inside the repository is an error. A dependency that is itself stale
makes its dependents stale too, so the first failure names every rebuild the
gate needs. Exit status is 2 when anything is stale.
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.build.artifacts import ARTIFACTS, GATES, load_registry, order, paths_from_env
from tools.build.manifest import check_manifest, expand_outputs


def check(names, repo: Path, work: Path, build: Path,
          registry: dict | None = None) -> list[tuple[str, str]]:
    """(artifact, error) pairs for every stale artifact, sorted by artifact."""
    artifacts = ARTIFACTS if registry is None else registry
    ordered = order(list(names), artifacts)
    errors: list[tuple[str, str]] = []
    for name in ordered:
        artifact = artifacts[name]
        try:
            outputs = expand_outputs(artifact, repo, work, build)
        except ValueError as error:
            errors.append((name, str(error)))
            continue
        inside = None
        for path in outputs:
            try:
                path.resolve().relative_to(repo.resolve())
            except ValueError:
                continue
            inside = path
            break
        if inside is not None:
            errors.append((name, f"output inside the repository: {inside}"))
            continue
        for error in check_manifest(repo, work, build, artifact, registry):
            errors.append((name, error))

    by_name: dict[str, list[str]] = {}
    for name, error in errors:
        by_name.setdefault(name, []).append(error)
    for name in ordered:
        for dep in artifacts[name].deps:
            if by_name.get(dep):
                message = f"dependency stale: {dep}"
                if message not in by_name.setdefault(name, []):
                    by_name[name].append(message)
    return sorted((name, error) for name, entries in by_name.items() for error in entries)


def release_tree(root: Path) -> bool:
    """A release's runtime (/opt/beringia): `xtask release` wrote RELEASE into a `git archive` of its commit."""
    return (root / "RELEASE").is_file() and not (root / ".git").exists()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="check artifact freshness")
    choice = parser.add_mutually_exclusive_group(required=True)
    choice.add_argument("--gate", metavar="NAME")
    choice.add_argument("--need", metavar="a,b")
    choice.add_argument("--all", action="store_true")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--registry", metavar="PATH", help="a JSON registry override (tests)")
    args = parser.parse_args(argv)

    if release_tree(REPO_ROOT):
        # its prebuilt artifacts are the release's own commit's: xtask release built them and --check checked them;
        # there is no tree to compare them with
        commit = next((l.split("=", 1)[1] for l in (REPO_ROOT / "RELEASE").read_text().splitlines()
                       if l.startswith("commit=")), "?")
        print(f"artifacts: a release's runtime (commit {commit}): its prebuilt artifacts are that commit's")
        return 0

    try:
        repo, work, build = paths_from_env()
        registry = load_registry(args.registry)
        if args.gate is not None:
            if args.gate not in GATES:
                raise ValueError(f"unknown gate: {args.gate} "
                                 f"(known: {', '.join(sorted(GATES))})")
            names = list(GATES[args.gate])
        elif args.need:
            names = [name.strip() for name in args.need.split(",") if name.strip()]
        else:
            names = list(registry)
        errors = check(names, repo, work, build, registry)
    except ValueError as error:
        print(f"check: {error}", file=sys.stderr)
        return 2

    if args.json:
        print(json.dumps({
            "ok": not errors,
            "errors": [{"artifact": artifact, "error": error,
                        "fix": f"scripts/build/artifacts.sh {artifact}"}
                       for artifact, error in errors],
        }))
    elif errors:
        for artifact, error in errors:
            print(f"STALE {artifact}: {error}", file=sys.stderr)
            print(f"fix: scripts/build/artifacts.sh {artifact}", file=sys.stderr)
    else:
        print(f"OK {len(names)} artifacts")
    return 2 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
