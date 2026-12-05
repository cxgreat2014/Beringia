#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The gate preflight: refuse to boot a real gate on stale artifacts.

    python3 -I tests/gates/preflight.py --gate p1-gpu --repo REPO \
        --work BERINGIA_WORK --build BERINGIA_BUILD --run-dir RUN \
        --boot-args "..." --golden PATH

Checks the gate's artifacts with tools/build/check_artifacts.py, then the boot
variant (p1-gpu must carry the four GPU tokens and system.cryptex.img). On
success it writes RUN/preflight.json and RUN/preflight.env, which experiment.sh
appends to meta.txt after boot.sh has written it. The run directory is created
only on success; an unknown gate or a stale artifact leaves nothing behind.
"""
from __future__ import annotations

import argparse
import json
import sys
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.build.artifacts import ARTIFACTS, GATES, order
from tools.build.check_artifacts import check
from tools.build.manifest import git_info, manifest_dir_of, sha256_file

GATE_CONFIG = {
    "p1": {"boot_tokens": (), "golden_name": None},
    "p1-gpu": {
        "boot_tokens": ("beringia_pci=1", "beringia_accel=1",
                        "beringia_metal=2", "beringia_present=2"),
        "golden_name": "system.cryptex.img",
    },
    "p2": {"boot_tokens": (), "golden_name": None},
    "p3": {"boot_tokens": (), "golden_name": None},
    "soak": {"boot_tokens": (), "golden_name": None},
}


def preflight(gate: str, repo: Path, work: Path, build: Path, run_dir: Path,
              boot_args: str = "", golden: str = "") -> int:
    if gate not in GATE_CONFIG:
        print(f"preflight: unknown gate: {gate} "
              f"(known: {', '.join(sorted(GATE_CONFIG))})", file=sys.stderr)
        return 2
    config = GATE_CONFIG[gate]
    artifacts = order(list(GATES[gate]), ARTIFACTS)
    errors = [f"STALE {name}: {error}"
              for name, error in check(artifacts, repo, work, build)]

    tokens = set(boot_args.split())
    for token in config["boot_tokens"]:
        if token not in tokens:
            errors.append(f"boot args missing: {token}")

    golden_path = Path(golden) if golden else None
    if config["golden_name"]:
        if golden_path is None:
            errors.append(f"golden missing: {config['golden_name']}")
        elif golden_path.name != config["golden_name"]:
            errors.append(f"golden is {golden_path.name}, expected {config['golden_name']}")
    if golden_path is not None and not golden_path.is_file():
        errors.append(f"golden not found: {golden_path}")

    if errors:
        for error in errors:
            print(f"preflight: {error}", file=sys.stderr)
        return 2

    run_dir = Path(run_dir)
    run_dir.mkdir(parents=True, exist_ok=True)
    git = git_info(repo)
    hashes = {}
    for name in artifacts:
        manifest = manifest_dir_of(ARTIFACTS[name], repo, work, build) / "manifest.json"
        hashes[name] = sha256_file(manifest)
    golden_sha = sha256_file(golden_path) if golden_path is not None else ""
    data = {
        "gate": gate,
        "commit": git["commit"],
        "git": git,
        "artifacts": hashes,
        "golden": str(golden_path) if golden_path is not None else "",
        "golden_sha256": golden_sha,
        "boot_args": boot_args,
        "created_at": datetime.now(timezone.utc).replace(microsecond=0).isoformat(),
    }
    (run_dir / "preflight.json").write_text(
        json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    lines = [
        f"gate={gate}",
        f"commit={git['commit']}",
        f"git_dirty={1 if git['dirty'] else 0}",
        "artifacts=" + ",".join(f"{name}:{digest}" for name, digest in hashes.items()),
        f"golden={golden_path if golden_path is not None else ''}",
        f"golden_sha256={golden_sha}",
        f"boot_args={boot_args}",
    ]
    (run_dir / "preflight.env").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="check a gate before booting it")
    parser.add_argument("--gate", required=True)
    parser.add_argument("--repo", required=True, type=Path)
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--build", required=True, type=Path)
    parser.add_argument("--run-dir", required=True, type=Path)
    parser.add_argument("--boot-args", default="")
    parser.add_argument("--golden", default="")
    args = parser.parse_args(argv)
    return preflight(args.gate, args.repo, args.work, args.build, args.run_dir,
                     args.boot_args, args.golden)


if __name__ == "__main__":
    sys.exit(main())
