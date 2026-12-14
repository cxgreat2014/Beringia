#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The artifact registry: the single source of truth for what is built, from
what, into which manifest directory, and which artifacts each real gate
needs.

Every path is a template over {repo}, {work} (BERINGIA_WORK), {build}
(BERINGIA_BUILD) and {gpud_out} (BERINGIA_GPUD_OUT, beringia-gpud's directory,
which scripts/lib/env.sh defines for the builder, the display acceptance test and the trial); a
builder may also use {manifest_dir}, which resolves to the artifact's own manifest directory.
Outputs are relative to that directory; sources are relative to the repository.

    python3 -I tools/build/artifacts.py --list
    python3 -I tools/build/artifacts.py --gate display-acceptance
    python3 -I tools/build/artifacts.py --order remote-client
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Artifact:
    name: str
    builder: tuple[str, ...]
    outputs: tuple[str, ...]
    sources: tuple[str, ...]
    manifest_dir: str
    deps: tuple[str, ...] = ()


ARTIFACTS = {
    "cpu-bundle": Artifact(
        name="cpu-bundle",
        builder=("bash", "gpu/cpu-metal/scripts/build-bundle.sh"),
        outputs=(".",),
        sources=(
            "gpu/cpu-metal/src",
            "gpu/cpu-metal/scripts",
            "gpu/cpu-metal/scripts/build-bundle.sh",
            "scripts/lib/env.sh",
        ),
        manifest_dir="{work}/gpu/dist/XnuCpuMetal.bundle",
    ),
    "remote-client": Artifact(
        name="remote-client",
        builder=("bash", "gpu/dxg/scripts/build-remote-client.sh"),
        outputs=("XnuCpuMetal.bundle", "libxnu_m2v.dylib", "macos/metaltest"),
        sources=(
            "gpu/dxg/scripts",
            "gpu/dxg/scripts/build-remote-client.sh",
            "patches/xnulinux",
            "gpu/dxg/src",
            "gpu/cpu-metal/src/m2v-bridge",
            "tools/macos",
            "native/include",
            "native/macos/kexts/BeringiaFramebuffer",
            "scripts/lib/env.sh",
        ),
        manifest_dir="{work}/gpu/dzn/remote-client",
        deps=("cpu-bundle",),
    ),
    "m2v-bridge": Artifact(
        name="m2v-bridge",
        builder=("bash", "gpu/dxg/scripts/build-m2v-bridge.sh"),
        outputs=("target/release/libxnu_m2v.so",),
        sources=(
            "gpu/cpu-metal/src/m2v-bridge",
            "patches/metal2vulkan",
            "gpu/dxg/scripts/build-m2v-bridge.sh",
            "gpu/dxg/scripts/test-m2v.sh",
            "gpu/dxg/scripts/test-m2v-remote.sh",
            "gpu/dxg/m2v-bridge.Cargo.lock",
            "gpu/dxg/metal2vulkan.Cargo.lock",
            "scripts/lib/env.sh",
        ),
        manifest_dir="{work}/gpu/dzn/m2v-bridge",
    ),
    "gpud": Artifact(
        name="gpud",
        builder=("cargo", "xtask", "gpud"),
        outputs=(
            "beringia-gpud",
            "capture-ring-test",
            "capture-chain-test",
        ),
        # crates/gpud compiles xnulinux's server with patches/xnulinux applied (xnulinux.sh); the C programs that drive
        # it link the loopback client (crates/gpud-loopclient) or the bridge (xtask/src/gpud.rs)
        sources=("crates/gpud", "crates/gpud-loopclient", "crates/wire", "crates/abi", "crates/core", "crates/shots",
                 "xtask", "Cargo.toml", "Cargo.lock", "native/include", "native/linux/host/include",
                 "tools/macos/capture_ring.c", "tools/macos/capture_ring.h", "tools/macos/test", "tests/gpu/kmod",
                 "gpu/cpu-metal/src/m2v-bridge/include", "gpu/dxg/scripts/xnulinux.sh", "patches/xnulinux",
                 "scripts/lib/env.sh"),
        manifest_dir="{gpud_out}",
        deps=("m2v-bridge",),
    ),
    "macos": Artifact(
        name="macos",
        # every program the display acceptance test writes into the run's disk (tests/acceptance/display-acceptance.sh:
        # windowlist, redwindow, capture-probe), and beringia-capture
        builder=("bash", "tools/macos/build.sh", "capture-probe", "redwindow", "beringia-capture", "windowlist",
                 "rawimgpatch"),
        outputs=("capture-probe", "redwindow", "beringia-capture", "windowlist", "rawimgpatch"),
        sources=("tools/macos", "tools/macos/build.sh", "native/include",
                 "native/macos/kexts/BeringiaFramebuffer", "scripts/lib/env.sh"),
        manifest_dir="{build}/tools/macos",
    ),
    "windows": Artifact(
        name="windows",
        builder=("cargo", "xtask", "windows"),
        outputs=("beringia-windows.exe", "poke.exe", "beringia-relay"),
        # the desktop's window and the window surfaces (crates/windows), the relay (crates/relay), the formats they
        # read (crates/wire, crates/abi from native/include), the frame dump's format (crates/shots)
        sources=("crates/windows", "crates/relay", "crates/wire", "crates/abi", "crates/shots", "xtask", "Cargo.toml",
                 "Cargo.lock", "native/include"),
        manifest_dir="{build}/windows",
    ),
}

GATES = {
    "capture-probe": ("macos", "gpud"),
    "display-acceptance": ("macos", "cpu-bundle", "remote-client", "gpud", "windows"),
    "capture-agent": ("macos", "gpud", "windows"),
    "capture-presenter": ("macos", "gpud", "remote-client", "windows"),
    "capture-soak": ("macos", "gpud", "remote-client", "windows"),
}


def gpud_out(build: Path) -> Path:
    """beringia-gpud's directory: BERINGIA_GPUD_OUT, which scripts/lib/env.sh sets
    and exports and `cargo xtask gpud` writes into, so that the gate
    certifies the binary the display acceptance test and the trial run. Without it (a caller that did not
    source env.sh, such as the unit tests) env.sh's default under the worktree's BERINGIA_BUILD."""
    value = os.environ.get("BERINGIA_GPUD_OUT")
    return Path(value) if value else Path(build) / "gpud"


def resolve(template: str, repo: Path, work: Path, build: Path,
            manifest_dir: Path | None = None) -> Path:
    """Expand a registry template into a path."""
    values = {"repo": str(repo), "work": str(work), "build": str(build),
              "gpud_out": str(gpud_out(build))}
    if manifest_dir is not None:
        values["manifest_dir"] = str(manifest_dir)
    return Path(template.format(**values))


def paths_from_env() -> tuple[Path, Path, Path]:
    """The repository, BERINGIA_WORK and BERINGIA_BUILD for this invocation."""
    completed = subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    if completed.returncode != 0:
        print("artifacts: not in a git repository", file=sys.stderr)
        raise SystemExit(2)
    repo = Path(completed.stdout.strip())
    work = os.environ.get("BERINGIA_WORK")
    build = os.environ.get("BERINGIA_BUILD")
    if not work or not build:
        print("artifacts: source scripts/lib/env.sh first "
              "(BERINGIA_WORK/BERINGIA_BUILD are unset)", file=sys.stderr)
        raise SystemExit(2)
    return repo, Path(work), Path(build)


def load_registry(path: str | None) -> dict[str, Artifact]:
    """The built-in registry, or a JSON override used by the tests."""
    if not path:
        return ARTIFACTS
    raw = json.loads(Path(path).read_text(encoding="utf-8"))
    registry = {}
    for name, spec in raw.items():
        registry[name] = Artifact(
            name=name,
            builder=tuple(spec["builder"]),
            outputs=tuple(spec["outputs"]),
            sources=tuple(spec["sources"]),
            manifest_dir=spec["manifest_dir"],
            deps=tuple(spec.get("deps", ())),
        )
    return registry


def order(names: list[str] | tuple[str, ...], registry: dict[str, Artifact] | None = None) -> list[str]:
    """The names in dependency order; unknown names and cycles raise ValueError."""
    artifacts = ARTIFACTS if registry is None else registry
    seen: set[str] = set()
    visiting: set[str] = set()
    ordered: list[str] = []

    def visit(name: str) -> None:
        if name in seen:
            return
        if name not in artifacts:
            raise ValueError(f"unknown artifact: {name}")
        if name in visiting:
            raise ValueError(f"dependency cycle at: {name}")
        visiting.add(name)
        for dep in artifacts[name].deps:
            visit(dep)
        visiting.remove(name)
        seen.add(name)
        ordered.append(name)

    for name in names:
        visit(name)
    return ordered


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="the Beringia artifact registry")
    parser.add_argument("--list", action="store_true", help="the artifact names (the default)")
    parser.add_argument("--gate", help="the artifacts one gate needs, in dependency order")
    parser.add_argument("--order", nargs="+", metavar="NAME", help="names in dependency order")
    parser.add_argument("--json", action="store_true", help="print a JSON array")
    parser.add_argument("--registry", metavar="PATH", help="a JSON registry override (tests)")
    args = parser.parse_args(argv)

    registry = load_registry(args.registry)
    try:
        if args.gate is not None:
            if args.gate not in GATES:
                raise ValueError(f"unknown gate: {args.gate} "
                                 f"(known: {', '.join(sorted(GATES))})")
            names = order(GATES[args.gate], registry)
        elif args.order:
            names = order(args.order, registry)
        else:
            names = list(registry)
    except ValueError as error:
        print(f"artifacts: {error}", file=sys.stderr)
        return 2

    if args.json:
        print(json.dumps(names))
    else:
        print("\n".join(names))
    return 0


if __name__ == "__main__":
    sys.exit(main())
