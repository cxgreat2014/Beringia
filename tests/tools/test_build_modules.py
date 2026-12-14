# SPDX-License-Identifier: GPL-2.0-only
"""scripts/lib/env.sh beringia_build_modules: the host and loader modules built (make rebuilds what changed) as the
tree's owner, by everything that boots — beringia boot, beringia experiment (crates/cli/src/run/common.rs
build_modules) and the warm-up (then beringia image warm), which had only looked for them
and refused on a machine whose runtime update had just replaced the tree (job g5c3-newmachine-4: "no
native/linux/host/beringia_host.ko: build the modules first")."""
import os
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
ENV_SH = REPO / "scripts" / "lib" / "env.sh"


def build(root, fail_in=None):
    fn = subprocess.run(["sed", "-n", "/^beringia_build_modules()/,/^}/p", str(ENV_SH)], capture_output=True,
                        text=True, check=True).stdout
    bin_dir = pathlib.Path(root) / "bin"
    bin_dir.mkdir()
    log = pathlib.Path(root) / "make.log"
    (bin_dir / "make").write_text(f'#!/bin/sh\necho "$*" >> {log}\ncase "$*" in *{fail_in or "@@"}*) exit 2;; esac\n')
    (bin_dir / "make").chmod(0o755)
    env = {"PATH": f"{bin_dir}:{os.environ['PATH']}", "BERINGIA_ROOT": str(root), "LINUX_KDIR": "/k"}
    r = subprocess.run(["bash", "-c", "die() { echo \"error: $*\" >&2; exit 1; }\n" + fn + "\nberingia_build_modules"],
                       env=env, capture_output=True, text=True)
    return r, log.read_text() if log.exists() else ""


class BuildModules(unittest.TestCase):
    def test_both_modules_are_built_against_the_kernel_tree(self):
        with tempfile.TemporaryDirectory() as d:
            r, log = build(d)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn(f"-C {d}/native/linux/host KDIR=/k", log)
            self.assertIn(f"-C {d}/native/linux/loader KDIR=/k", log)

    def test_a_failed_build_stops_the_caller(self):
        with tempfile.TemporaryDirectory() as d:
            r, _ = build(d, fail_in="loader")
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("native/linux/loader", r.stderr)

    def test_every_booting_script_builds_them(self):
        for rel in ("crates/cli/src/run/boot.rs", "crates/cli/src/run/experiment.rs", "crates/cli/src/install/warm.rs"):
            s = (REPO / rel).read_text(encoding="utf-8")
            self.assertIn("build_modules(" if rel.endswith(".rs") else "beringia_build_modules", s, rel)
            self.assertNotIn("build the modules first", s, rel)


if __name__ == "__main__":
    unittest.main()
