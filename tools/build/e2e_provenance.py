#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Provenance for route-c-e2e's own winview build.

The e2e runner writes its winview binaries into an arbitrary --out directory,
so they are not a registry artifact. This helper writes and checks the same
manifest schema for that directory, and prints the summary lines the runner
records: the repository commit and dirty state, and the sha256 of the gpud and
winview binaries the stages consume.

    python3 -I tools/build/e2e_provenance.py write OUT
    python3 -I tools/build/e2e_provenance.py check OUT
    python3 -I tools/build/e2e_provenance.py summary OUT
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.build.artifacts import ARTIFACTS, Artifact, paths_from_env, resolve
from tools.build.manifest import check_manifest, git_info, sha256_file, write_manifest

OUTPUTS = (
    "winview.exe",
    "feed-server",
    "shm-server",
    "winfeed",
    "vail-relay2",
    "vail-map2.exe",
    "beringia-presenter.exe",
)


def artifact_for(out: Path) -> Artifact:
    directory = Path(out) / "winview"
    return Artifact(
        name="winview-e2e",
        builder=("bash", "tools/winview/build.sh",
                 *(str(directory / name) for name in OUTPUTS)),
        outputs=OUTPUTS,
        sources=("tools/winview", "tools/winview/build.sh", "native/linux/link"),
        manifest_dir=str(directory),
    )


def summary(out: Path, repo: Path, work: Path, build: Path) -> None:
    git = git_info(repo)
    print(f"commit={git['commit']}")
    print(f"git_dirty={1 if git['dirty'] else 0}")
    gpud = resolve(ARTIFACTS["gpud"].manifest_dir, repo, work, build) / "beringia-gpud"
    if gpud.is_file():
        print(f"artifact={gpud}:{sha256_file(gpud)}")
    for name in OUTPUTS:
        path = Path(out) / "winview" / name
        if path.is_file():
            print(f"artifact={path}:{sha256_file(path)}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="provenance for the e2e winview build")
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("write", "check", "summary"):
        sub = commands.add_parser(command)
        sub.add_argument("out", type=Path)
    args = parser.parse_args(argv)

    repo, work, build = paths_from_env()
    artifact = artifact_for(args.out)
    try:
        if args.command == "write":
            print(write_manifest(repo, work, build, artifact))
            return 0
        if args.command == "summary":
            summary(args.out, repo, work, build)
            return 0
        errors = check_manifest(repo, work, build, artifact)
    except ValueError as error:
        print(f"manifest: {error}", file=sys.stderr)
        return 2

    if errors:
        for error in errors:
            print(f"STALE winview-e2e: {error}", file=sys.stderr)
        print("fix: rerun tests/gpu/route-c-e2e.py without --skip-build", file=sys.stderr)
        return 2
    print("OK winview-e2e")
    return 0


if __name__ == "__main__":
    sys.exit(main())
