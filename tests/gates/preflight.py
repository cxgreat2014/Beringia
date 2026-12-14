#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The gate preflight: refuse to boot a real gate on stale artifacts.

    python3 -I tests/gates/preflight.py --gate display-acceptance --repo REPO \
        --work BERINGIA_WORK --build BERINGIA_BUILD --run-dir RUN \
        --boot-args "..." --golden PATH

Checks the gate's artifacts with tools/build/check_artifacts.py, then the boot
variant (display-acceptance must carry the four GPU tokens and boot system.warm.img,
the golden image scripts/lib/env.sh names: a local.env that names another one
does not pass), then the host: another instance's modules loaded or a previous
run's beringia-gpud still alive refuse the boot, and a load1
above MAX_LOAD1 warns
(fatal when BERINGIA_GATE_STRICT_HOST=1) because the run's fps would not be
trustworthy. On success it writes RUN/preflight.json and RUN/preflight.env,
which experiment.sh appends to meta.txt after boot.sh has written it. The run
directory is created only on success; an unknown gate, a stale artifact or a
busy host leaves nothing behind.
"""
from __future__ import annotations

import argparse
import json
import os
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
from tools.build.golden_digest import digest as golden_digest

GATE_CONFIG = {
    "capture-probe": {"boot_tokens": (), "golden_name": None},
    "display-acceptance": {
        "boot_tokens": ("beringia_pci=1", "beringia_accel=1",
                        "beringia_metal=2", "beringia_present=2"),
        "golden_name": "system.warm.img",
    },
    "capture-agent": {"boot_tokens": (), "golden_name": None},
    "capture-presenter": {"boot_tokens": (), "golden_name": None},
    "capture-soak": {"boot_tokens": (), "golden_name": None},
}

MAX_LOAD1 = 4.0
HOST_MODULE_PREFIXES = ("beringia_host", "beringia_xnu")
# the desktop's window (beringia-windows.exe) is a Windows program that the entries start before the boot, on purpose
HOST_PROCESS_NAMES = frozenset({"beringia-gpud"})


def host_problems(load1: float, modules: list[str],
                  processes: list[tuple[int, str]],
                  strict: bool) -> tuple[list[str], list[str]]:
    """The reasons a gate must not boot on this host, as (errors, warnings).

    A loaded Beringia module or a live beringia-gpud belongs to
    another instance (or a previous run that did not stop), so it is fatal. A
    load1 above MAX_LOAD1 only makes this run's fps suspect: a warning, or an
    error under BERINGIA_GATE_STRICT_HOST=1.
    """
    errors = []
    warnings = []
    for name in modules:
        if name.startswith(HOST_MODULE_PREFIXES):
            errors.append(f"host: {name} is loaded")
    for pid, name in processes:
        if name in HOST_PROCESS_NAMES:
            errors.append(f"host: {name} is running (pid {pid})")
    if load1 > MAX_LOAD1:
        message = (f"host: load1 {load1:.1f} above {MAX_LOAD1:.1f}; "
                   "the fps measurement may be invalid")
        if strict:
            errors.append(message)
        else:
            warnings.append(message)
    return errors, warnings


def host_info() -> dict:
    """This host's load1, loaded module names and (pid, name) processes, from /proc.

    Outside Linux (no /proc) the load is 0.0 and the lists are empty, so the
    check degrades to nothing rather than failing.
    """
    try:
        load1 = float(Path("/proc/loadavg").read_text(encoding="utf-8").split()[0])
    except (OSError, ValueError, IndexError):
        load1 = 0.0
    modules = []
    try:
        for line in Path("/proc/modules").read_text(encoding="utf-8").splitlines():
            fields = line.split()
            if fields:
                modules.append(fields[0])
    except OSError:
        pass
    processes = []
    for entry in Path("/proc").glob("[0-9]*/comm"):
        try:
            processes.append([int(entry.parent.name),
                              entry.read_text(encoding="utf-8").strip()])
        except (OSError, ValueError):  # the process exited between the glob and the read
            continue
    processes.sort()
    return {"load1": load1, "modules": modules, "processes": processes}


def preflight(gate: str, repo: Path, work: Path, build: Path, run_dir: Path,
              boot_args: str = "", golden: str = "",
              host: dict | None = None) -> int:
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

    if host is None:
        host = host_info()
    strict = os.environ.get("BERINGIA_GATE_STRICT_HOST") == "1"
    host_errors, host_warnings = host_problems(
        host["load1"], host["modules"], host["processes"], strict)
    errors.extend(host_errors)

    if errors:
        for error in errors:
            print(f"preflight: {error}", file=sys.stderr)
        return 2
    for warning in host_warnings:
        print(f"preflight: {warning}", file=sys.stderr)

    run_dir = Path(run_dir)
    run_dir.mkdir(parents=True, exist_ok=True)
    git = git_info(repo)
    hashes = {}
    for name in artifacts:
        manifest = manifest_dir_of(ARTIFACTS[name], repo, work, build) / "manifest.json"
        hashes[name] = sha256_file(manifest) if manifest.is_file() else ""   # a release may link none
    # computed once per image (tools/build/golden_digest.py): reading the 40 GiB image was 29 s of every boot
    golden_sha = golden_digest(golden_path) if golden_path is not None else ""
    data = {
        "gate": gate,
        "commit": git["commit"],
        "git": git,
        "artifacts": hashes,
        "golden": str(golden_path) if golden_path is not None else "",
        "golden_sha256": golden_sha,
        "boot_args": boot_args,
        "host": host,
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
        f"host_load1={host['load1']:.2f}",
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
