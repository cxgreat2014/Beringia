#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The artifact registry: names, outputs, sources, dependencies and gate sets."""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from scripts_lib_copy import copy_scripts_lib  # noqa: E402
sys.path.insert(0, str(REPO))

from tools.build.artifacts import ARTIFACTS, GATES, order


CROSS_INPUTS = {
    "remote-client": ("gpu/dxg/src", "tools/macos", "native/include",
                      "native/macos/kexts/BeringiaFramebuffer"),
    "macos": ("tools/macos", "native/include", "native/macos/kexts/BeringiaFramebuffer"),
    "windows": ("crates/windows", "crates/relay", "crates/wire", "crates/shots", "native/include"),
    "gpud": ("crates/gpud", "crates/gpud-loopclient", "crates/shots", "native/include", "native/linux/host/include",
             "tools/macos/capture_ring.c", "tests/gpu/kmod", "gpu/cpu-metal/src/m2v-bridge/include"),
    "m2v-bridge": ("gpu/cpu-metal/src/m2v-bridge",
                   "patches/metal2vulkan"),
}


class ArtifactsTest(unittest.TestCase):
    def test_registry_and_order(self):
        self.assertEqual(set(ARTIFACTS),
                         {"cpu-bundle", "remote-client", "gpud", "macos", "windows",
                          "m2v-bridge"})
        self.assertEqual(order(["remote-client"]), ["cpu-bundle", "remote-client"])
        self.assertEqual(order(["gpud"]), ["m2v-bridge", "gpud"])
        a = ARTIFACTS["remote-client"]
        self.assertEqual(a.manifest_dir, "{work}/gpu/dzn/remote-client")
        self.assertIn("gpu/dxg/scripts/build-remote-client.sh", a.sources)
        self.assertEqual(ARTIFACTS["m2v-bridge"].manifest_dir, "{work}/gpu/dzn/m2v-bridge")
        self.assertEqual(ARTIFACTS["gpud"].deps, ("m2v-bridge",))

    def test_unknown_gate(self):
        with self.assertRaises(ValueError):
            order(["nope"])

    def test_compiled_inputs_are_sources(self):
        for name, roots in CROSS_INPUTS.items():
            for root in roots:
                self.assertIn(root, ARTIFACTS[name].sources,
                              f"{name} misses the compiled input {root}")

    def test_the_display_gates_need_the_windows_side(self):
        for gate in ("display-acceptance", "capture-agent", "capture-presenter", "capture-soak"):
            self.assertIn("windows", GATES[gate])
        self.assertEqual(ARTIFACTS["windows"].builder, ("cargo", "xtask", "windows"))


def gpud_dirs(gpud_out=None):
    """beringia-gpud's directory as each user resolves it, after scripts/lib/env.sh (a copy, without this machine's
    local.env) with BERINGIA_WORK=/w and BERINGIA_GPUD_OUT as given: the entries that show the desktop
    (scripts/lib/display.sh's display_gpud= line: desktop.sh and the display acceptance test), the T12 trial (its
    default), the builder (BERINGIA_GPUD_OUT itself, where `cargo xtask gpud` writes) and the gate (the registry's
    gpud manifest directory, resolved by a Python process started from that shell, as preflight.py and
    check_artifacts.py are)."""
    acceptance = next(l for l in (REPO / "scripts/lib/display.sh").read_text().splitlines()
                      if l.startswith("display_gpud="))
    trial = next(l for l in (REPO / "gpu/dxg/scripts/ws-metal-trial.sh").read_text().splitlines()
                 if l.startswith("gpud="))
    gate = ("import os, sys; from pathlib import Path; sys.path.insert(0, sys.argv[1]); "
            "from tools.build.artifacts import ARTIFACTS, resolve; "
            "print(resolve(ARTIFACTS['gpud'].manifest_dir, Path(sys.argv[1]), Path(os.environ['BERINGIA_WORK']), "
            "Path(os.environ['BERINGIA_BUILD'])))")
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        copy_scripts_lib(root)
        script = "\n".join([
            '. "$BERINGIA_ROOT/scripts/lib/env.sh"',
            acceptance, 'echo "display=${display_gpud%/beringia-gpud}"',
            trial, 'echo "trial=${gpud%/beringia-gpud}"',
            'echo "builder=$BERINGIA_GPUD_OUT"',
            'echo "gate=$(python3 -I -c "$GATE" "$REPO")"'])
        env = ["env", "-i", f"HOME={tmp}", f"PATH={os.environ.get('PATH', '/usr/bin:/bin')}",
               f"BERINGIA_ROOT={root}", "BERINGIA_WORK=/w", "BERINGIA_BUILD=/w/build", f"GATE={gate}",
               f"REPO={REPO}"]
        if gpud_out is not None:
            env.append(f"BERINGIA_GPUD_OUT={gpud_out}")
        r = subprocess.run([*env, shutil.which("bash") or "/bin/bash", "-c", script],
                           capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        raise AssertionError(f"bash rc={r.returncode}: {r.stderr}")
    return dict(line.split("=", 1) for line in r.stdout.splitlines())


class GpudDirectoryTest(unittest.TestCase):
    """One directory for beringia-gpud: the display-acceptance gate must certify the binary the display acceptance test and the trial run, wherever
    BERINGIA_GPUD_OUT puts it (scripts/lib/env.sh defines it; the registry reads it as {gpud_out})."""

    def test_default(self):
        dirs = gpud_dirs()
        self.assertEqual(set(dirs.values()), {"/w/build/gpud"}, dirs)

    def test_overridden(self):
        dirs = gpud_dirs("/elsewhere/gpud")
        self.assertEqual(set(dirs.values()), {"/elsewhere/gpud"}, dirs)


if __name__ == "__main__":
    unittest.main()
