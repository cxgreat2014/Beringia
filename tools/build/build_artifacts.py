#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Build one or more artifacts in dependency order, with provenance.

    python3 -I tools/build/build_artifacts.py --gate display-acceptance
    python3 -I tools/build/build_artifacts.py --names gpud,windows
    python3 -I tools/build/build_artifacts.py gpud --dry-run

Each artifact's old manifest is removed before its builder runs; a new one is
written only when the builder exits 0 and every registered output exists. A
failed or partial build therefore leaves no manifest and no gate can consume
it. --dry-run prints the order and argv without touching anything.
"""
from __future__ import annotations

import argparse
import shlex
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.build.artifacts import ARTIFACTS, GATES, load_registry, order, paths_from_env
from tools.build.manifest import builder_argv, manifest_dir_of, write_manifest


def build(names, repo: Path, work: Path, build_dir: Path,
          registry: dict | None = None, dry_run: bool = False) -> int:
    artifacts = ARTIFACTS if registry is None else registry
    ordered = order(list(names), artifacts)
    for name in ordered:
        artifact = artifacts[name]
        directory = manifest_dir_of(artifact, repo, work, build_dir)
        manifest = directory / "manifest.json"
        argv = builder_argv(artifact, repo, work, build_dir)
        print(f"==> build {name}")
        print("    " + " ".join(shlex.quote(token) for token in argv))
        if dry_run:
            continue
        manifest.unlink(missing_ok=True)
        completed = subprocess.run(argv, cwd=repo)
        if completed.returncode != 0:
            print(f"build: {name} failed (exit {completed.returncode}); no manifest written",
                  file=sys.stderr)
            return 2
        try:
            path = write_manifest(repo, work, build_dir, artifact, registry)
        except ValueError as error:
            print(f"build: {name}: {error}", file=sys.stderr)
            return 2
        print(f"    manifest: {path}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="build artifacts with provenance")
    parser.add_argument("names", nargs="*", metavar="NAME", help="artifact names")
    choice = parser.add_mutually_exclusive_group()
    choice.add_argument("--gate", metavar="NAME")
    choice.add_argument("--names", dest="names_option", metavar="a,b")
    parser.add_argument("--list", action="store_true", help="print the artifact names")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--registry", metavar="PATH", help="a JSON registry override (tests)")
    parser.add_argument("--repo", metavar="PATH", help="the tree to build from (tests; default: this file's tree)")
    args = parser.parse_args(argv)

    registry = load_registry(args.registry)
    if args.list:
        print("\n".join(registry))
        return 0
    try:
        if args.gate is not None:
            if args.gate not in GATES:
                raise ValueError(f"unknown gate: {args.gate} "
                                 f"(known: {', '.join(sorted(GATES))})")
            names = list(GATES[args.gate])
        else:
            names = list(args.names)
            if args.names_option:
                names += [name.strip() for name in args.names_option.split(",") if name.strip()]
            if not names:
                parser.error("one of --gate/--names or a NAME is required")
        repo, work, build_dir = paths_from_env()
        if args.repo:
            repo = Path(args.repo)
        return build(names, repo, work, build_dir, registry, args.dry_run)
    except ValueError as error:
        print(f"build: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
