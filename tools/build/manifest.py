#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Write and check artifact manifests.

A manifest records what a build consumed and produced: the repository commit
and dirty state, each source file's sha256, each output file's sha256, and the
manifest hash of every artifact this one depends on. It lives next to the
artifact, so the artifact and its provenance travel together.

    python3 -I tools/build/manifest.py write gpud
    python3 -I tools/build/manifest.py check gpud

The check fails when a source changed or was added, when a dependency was
rebuilt, when the builder changed, or when an output is missing or changed:
an artifact is stale when what it is built from changed, never because the
repository moved. The commit and the dirty state are recorded for provenance
and not compared, so a commit that changes none of an artifact's sources (a
documentation change, a `git pull` of one) leaves it current. That makes the
registry's source lists the whole truth: tests/tools/test_manifest.py holds
every file a builder sources to them.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.build.artifacts import ARTIFACTS, Artifact, load_registry, paths_from_env, resolve

SCHEMA = 1
CHUNK = 1 << 20


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(CHUNK), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _skipped(path: Path) -> bool:
    return path.name == "__pycache__" or path.suffix == ".pyc" or ".git" in path.parts


def manifest_dir_of(artifact: Artifact, repo: Path, work: Path, build: Path) -> Path:
    return resolve(artifact.manifest_dir, repo, work, build)


def builder_argv(artifact: Artifact, repo: Path, work: Path, build: Path) -> list[str]:
    directory = manifest_dir_of(artifact, repo, work, build)
    return [str(resolve(token, repo, work, build, directory)) if "{" in token else token
            for token in artifact.builder]


def source_set(repo: Path, artifact: Artifact) -> dict[str, str | None]:
    """Every source file, repo-relative, with its sha256; a missing root is None."""
    files: dict[str, str | None] = {}
    for source in artifact.sources:
        root = repo / source
        if root.is_file():
            files[source] = sha256_file(root)
        elif root.is_dir():
            for path in sorted(root.rglob("*")):
                if path.is_file() and not _skipped(path):
                    files[path.relative_to(repo).as_posix()] = sha256_file(path)
        else:
            files[source] = None
    return files


def expand_outputs(artifact: Artifact, repo: Path, work: Path, build: Path) -> list[Path]:
    """Each registered output as an absolute path; anything outside manifest_dir fails."""
    directory = manifest_dir_of(artifact, repo, work, build)
    paths = []
    for output in artifact.outputs:
        if output == ".":
            path = directory
        elif os.path.isabs(output) or "{" in output:
            path = resolve(output, repo, work, build, directory)
        else:
            path = directory / output
        try:
            path.resolve().relative_to(directory.resolve())
        except ValueError:
            raise ValueError(f"output outside the manifest directory: {path}") from None
        paths.append(path)
    return paths


def _output_files(path: Path) -> list[Path]:
    if path.is_dir():
        return sorted((p for p in path.rglob("*") if p.is_file() and p.name != "manifest.json"),
                      key=lambda p: p.as_posix())
    return [path]


def dep_hashes(repo: Path, work: Path, build: Path, artifact: Artifact,
               registry: dict[str, Artifact] | None = None) -> dict[str, str]:
    artifacts = ARTIFACTS if registry is None else registry
    result = {}
    for name in artifact.deps:
        if name not in artifacts:
            raise ValueError(f"unknown dependency: {name}")
        manifest = manifest_dir_of(artifacts[name], repo, work, build) / "manifest.json"
        if not manifest.is_file():
            raise ValueError(f"dependency has no manifest: {name} ({manifest})")
        result[name] = sha256_file(manifest)
    return result


def _git(repo: Path, *args: str) -> str:
    completed = subprocess.run(["git", "-c", f"safe.directory={repo}",
                                "-C", str(repo), *args],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if completed.returncode != 0:
        raise ValueError(f"git {' '.join(args)} failed: {completed.stderr.strip()}")
    return completed.stdout.strip()


def release_tree(root: Path) -> bool:
    """A release's runtime (/opt/beringia): `xtask release` wrote RELEASE into a `git archive` of its commit, and its
    artifacts are prebuilt from that commit (linked from prebuilt/ into BERINGIA_WORK and BERINGIA_BUILD)."""
    return (root / "RELEASE").is_file() and not (root / ".git").exists()


def release_commit(root: Path) -> str:
    """The commit a release tree was made from (its RELEASE's commit=)."""
    for line in (root / "RELEASE").read_text(encoding="utf-8").splitlines():
        if line.startswith("commit="):
            return line.split("=", 1)[1]
    return ""


def git_info(repo: Path) -> dict:
    if release_tree(repo):
        return {"commit": release_commit(repo), "dirty": False, "branch": "release"}
    return {
        "commit": _git(repo, "rev-parse", "HEAD"),
        "dirty": bool(_git(repo, "status", "--porcelain", "--untracked-files=no")),
        "branch": _git(repo, "rev-parse", "--abbrev-ref", "HEAD"),
    }


def _manifest_outputs(artifact: Artifact, repo: Path, work: Path, build: Path) -> list[dict]:
    directory = manifest_dir_of(artifact, repo, work, build)
    outputs = []
    seen = set()
    for registered in expand_outputs(artifact, repo, work, build):
        for path in _output_files(registered):
            if not path.is_file():
                raise ValueError(f"missing output: {path}")
            relative = path.resolve().relative_to(directory.resolve()).as_posix()
            if relative in seen:
                continue
            seen.add(relative)
            outputs.append({"path": relative, "sha256": sha256_file(path),
                            "size": path.stat().st_size})
    if not outputs:
        raise ValueError(f"no output files for {artifact.name} in {directory}")
    return sorted(outputs, key=lambda entry: entry["path"])


def write_manifest(repo: Path, work: Path, build: Path, artifact: Artifact,
                   registry: dict[str, Artifact] | None = None) -> Path:
    directory = manifest_dir_of(artifact, repo, work, build)
    outputs = _manifest_outputs(artifact, repo, work, build)
    sources = source_set(repo, artifact)
    missing = sorted(path for path, digest in sources.items() if digest is None)
    if missing:
        raise ValueError(f"source missing: {missing[0]}")
    deps = dep_hashes(repo, work, build, artifact, registry)
    manifest = {
        "artifact": artifact.name,
        "schema": SCHEMA,
        "built_at": datetime.now(timezone.utc).replace(microsecond=0).isoformat(),
        "builder": builder_argv(artifact, repo, work, build),
        "git": git_info(repo),
        "sources": [{"path": path, "sha256": digest,
                     "size": (repo / path).stat().st_size}
                    for path, digest in sorted(sources.items())],
        "outputs": outputs,
        "deps": deps,
    }
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / "manifest.json"
    path.write_text(json.dumps(manifest, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    return path


def check_manifest(repo: Path, work: Path, build: Path, artifact: Artifact,
                   registry: dict[str, Artifact] | None = None) -> list[str]:
    artifacts = ARTIFACTS if registry is None else registry
    directory = manifest_dir_of(artifact, repo, work, build)
    path = directory / "manifest.json"
    if not path.is_file():
        return [f"manifest: no manifest at {path}"]
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        return [f"manifest: unreadable ({error})"]
    if data.get("schema") != SCHEMA:
        return [f"manifest: schema {data.get('schema')} is not {SCHEMA}"]

    errors = []
    if data.get("artifact") != artifact.name:
        errors.append(f"manifest: artifact is {data.get('artifact')}, "
                      f"expected {artifact.name}")
    try:
        expected_builder = builder_argv(artifact, repo, work, build)
    except ValueError as error:
        errors.append(f"manifest: {error}")
    else:
        if data.get("builder") != expected_builder:
            errors.append("builder changed: the registry's builder differs from the recorded one")
    try:
        current_outputs = {
            path.resolve().relative_to(directory.resolve()).as_posix()
            for registered in expand_outputs(artifact, repo, work, build)
            for path in _output_files(registered)
        }
    except ValueError as error:
        errors.append(f"manifest: {error}")
        current_outputs = set()
    recorded_outputs = {entry.get("path", "") for entry in data.get("outputs", [])}
    for relative in sorted(current_outputs - recorded_outputs):
        errors.append(f"new output: {relative}")
    for relative in sorted(recorded_outputs - current_outputs):
        errors.append(f"removed output: {relative}")

    current = source_set(repo, artifact)
    recorded = {entry["path"]: entry["sha256"] for entry in data.get("sources", [])}
    for source, digest in sorted(recorded.items()):
        if source not in current:
            errors.append(f"source missing: {source}")
        elif current[source] != digest:
            errors.append(f"source changed: {source}")
    for source in sorted(current):
        if source not in recorded:
            errors.append(f"new source: {source}")

    recorded_deps = data.get("deps", {})
    for name in artifact.deps:
        dep = artifacts.get(name)
        dep_manifest = (manifest_dir_of(dep, repo, work, build) / "manifest.json"
                        if dep is not None else None)
        if dep_manifest is None or not dep_manifest.is_file():
            errors.append(f"dependency changed: {name} (no manifest)")
            continue
        digest = sha256_file(dep_manifest)
        if recorded_deps.get(name) != digest:
            errors.append(f"dependency changed: {name}")
    for name in sorted(set(recorded_deps) - set(artifact.deps)):
        errors.append(f"dependency changed: {name} (no longer a dependency)")

    for entry in data.get("outputs", []):
        relative = entry.get("path", "")
        try:
            output = (directory / relative).resolve()
            output.relative_to(directory.resolve())
        except (ValueError, OSError):
            errors.append(f"manifest: output outside the manifest directory: {relative}")
            continue
        if not output.is_file():
            errors.append(f"missing output: {relative}")
        elif sha256_file(output) != entry.get("sha256"):
            errors.append(f"output changed: {relative}")
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="write or check an artifact manifest")
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("write", "check"):
        sub = commands.add_parser(command)
        sub.add_argument("artifact")
        sub.add_argument("--registry", metavar="PATH", help="a JSON registry override (tests)")
    args = parser.parse_args(argv)

    try:
        repo, work, build = paths_from_env()
        registry = load_registry(args.registry)
        if args.artifact not in registry:
            raise ValueError(f"unknown artifact: {args.artifact}")
        artifact = registry[args.artifact]
        if args.command == "write":
            print(write_manifest(repo, work, build, artifact, registry))
            return 0
        errors = check_manifest(repo, work, build, artifact, registry)
    except ValueError as error:
        print(f"manifest: {error}", file=sys.stderr)
        return 2

    if errors:
        for error in errors:
            print(f"STALE {args.artifact}: {error}", file=sys.stderr)
        print(f"fix: scripts/build/artifacts.sh {args.artifact}", file=sys.stderr)
        return 2
    print(f"OK {args.artifact}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
