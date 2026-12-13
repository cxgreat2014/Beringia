#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Provenance lines for tests/gpu/route-c-e2e.py's summary: the repository's commit and dirty state, and the sha256 of
the binaries its stages consume, all registry artifacts (tools/build/artifacts.py): beringia-gpud (cargo xtask gpud)
and the Windows side (cargo xtask windows: beringia-windows.exe, poke.exe, beringia-relay).

    python3 -I tools/build/e2e_provenance.py summary
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.build.artifacts import ARTIFACTS, paths_from_env, resolve
from tools.build.manifest import git_info, sha256_file

CONSUMED = ("gpud", "windows")


def summary(repo: Path, work: Path, build: Path) -> None:
    git = git_info(repo)
    print(f"commit={git['commit']}")
    print(f"git_dirty={1 if git['dirty'] else 0}")
    for name in CONSUMED:
        artifact = ARTIFACTS[name]
        directory = resolve(artifact.manifest_dir, repo, work, build)
        outputs = ("beringia-gpud",) if name == "gpud" else artifact.outputs
        for output in outputs:
            path = directory / output
            if path.is_file():
                print(f"artifact={path}:{sha256_file(path)}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="provenance of the binaries route-c-e2e's stages consume")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("summary")
    parser.parse_args(argv)
    repo, work, build = paths_from_env()
    summary(repo, work, build)
    return 0


if __name__ == "__main__":
    sys.exit(main())
