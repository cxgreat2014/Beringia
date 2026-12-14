# SPDX-License-Identifier: GPL-2.0-only
"""A copy of scripts/lib for a test's own tree (without this machine's local.env), with the beringia program that
scripts/lib/env.sh asks for the configuration (`beringia env --shell`): this tree's, linked as cargo xtask build
links it."""
import pathlib
import shutil

REPO = pathlib.Path(__file__).resolve().parents[2]


def copy_scripts_lib(root):
    root = pathlib.Path(root)
    shutil.copytree(REPO / "scripts/lib", root / "scripts/lib")
    for p in ("target/beringia", "target/release/beringia", "target/debug/beringia"):
        if (REPO / p).exists():
            (root / "target").mkdir(exist_ok=True)
            (root / "target/beringia").symlink_to((REPO / p).resolve())
            return
    raise RuntimeError(f"no beringia program in {REPO}/target: cargo xtask build --release")
