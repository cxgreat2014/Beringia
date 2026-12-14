#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Gate preflight: artifacts, boot variant, golden, and the run metadata files."""
import contextlib
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "gates"))

from preflight import preflight
from tools.build.artifacts import ARTIFACTS, GATES, order
from tools.build.manifest import manifest_dir_of, write_manifest

# beringia-gpud's directory follows the test's BERINGIA_WORK, never a shell's real one (tools/build/artifacts.py)
os.environ.pop("BERINGIA_GPUD_OUT", None)


class PreflightTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = pathlib.Path(self.tmp.name)
        self.repo = base / "repo"
        self.work = base / "work"
        self.build = base / "build"
        self.run = base / "run"
        for directory in (self.repo, self.work, self.build):
            directory.mkdir()
        (self.repo / "tools/macos").mkdir(parents=True)
        (self.repo / "tools/macos/build.sh").write_text("#!/bin/sh\n")
        for relative in ("crates/gpud", "crates/gpud-loopclient", "crates/wire", "crates/abi", "crates/core",
                         "crates/shots", "xtask", "tools/macos/test"):
            (self.repo / relative).mkdir(parents=True, exist_ok=True)
            (self.repo / relative / "placeholder").write_text("placeholder\n")
        for relative in ("Cargo.toml", "Cargo.lock", "tools/macos/capture_ring.c", "tools/macos/capture_ring.h"):
            (self.repo / relative).write_text("placeholder\n")
        for relative in ("native/include", "native/macos/kexts/BeringiaFramebuffer", "native/linux/host/include",
                         "tests/gpu/kmod", "gpu/cpu-metal/src/m2v-bridge/include",
                         "gpu/cpu-metal/src/m2v-bridge",
                         "patches/metal2vulkan"):
            (self.repo / relative).mkdir(parents=True, exist_ok=True)
        for relative in ("gpu/dxg/scripts/build-m2v-bridge.sh", "gpu/dxg/scripts/test-m2v.sh",
                         "gpu/dxg/scripts/test-m2v-remote.sh",
                         "gpu/dxg/m2v-bridge.Cargo.lock", "gpu/dxg/metal2vulkan.Cargo.lock",
                         "scripts/lib/env.sh", "gpu/dxg/scripts/xnulinux.sh",
                         "patches/xnulinux/0001-placeholder.patch"):
            path = self.repo / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("placeholder\n")
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.com")
        self.git("config", "user.name", "Test")
        self.git("add", "-A")
        self.git("commit", "-qm", "one")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *args):
        subprocess.run(["git", "-C", str(self.repo), *args], check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def write_artifact(self, name):
        artifact = ARTIFACTS[name]
        directory = manifest_dir_of(artifact, self.repo, self.work, self.build)
        for output in artifact.outputs:
            path = directory / ("payload" if output == "." else output)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("output\n")
        write_manifest(self.repo, self.work, self.build, artifact)

    def run_preflight(self, **kwargs):
        # A clean host by default: the unit suite must not depend on this machine's /proc state (a developer may run
        # it while a boot is active). Tests that exercise the host check pass their own snapshot.
        kwargs.setdefault("host", {"load1": 0.0, "modules": [], "processes": []})
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            rc = preflight(repo=self.repo, work=self.work, build=self.build,
                           run_dir=self.run, **kwargs)
        return rc, stderr.getvalue()

    def test_display_acceptance_requires_boot_tokens(self):
        rc, stderr = self.run_preflight(gate="display-acceptance",
                                        boot_args="-v debug=0x8 beringia_pci=1")
        self.assertEqual(rc, 2)
        self.assertIn("beringia_metal=2", stderr)

    def display_acceptance(self, golden_name):
        """display-acceptance with fresh artifacts and its four boot tokens, booting a golden image named GOLDEN_NAME."""
        names = order(GATES["display-acceptance"], ARTIFACTS)     # with their dependencies (m2v-bridge)
        for source in sorted({s for name in names for s in ARTIFACTS[name].sources}):
            path = self.repo / source
            if path.suffix:     # a script or a lock file
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            else:               # a directory, with a file for git to track
                path.mkdir(parents=True, exist_ok=True)
                (path / "placeholder").touch()
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", "display-acceptance sources")
        for name in names:
            self.write_artifact(name)
        golden = pathlib.Path(self.tmp.name) / golden_name
        golden.write_bytes(b"image\n")
        return self.run_preflight(gate="display-acceptance", golden=str(golden),
                                  boot_args="-v beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2")

    def test_display_acceptance_boots_the_warm_golden(self):
        rc, stderr = self.display_acceptance("system.warm.img")
        self.assertEqual(rc, 0, stderr)
        self.assertIn("golden_sha256=", (self.run / "preflight.env").read_text())

    def test_a_release_tree_boots_on_its_own_artifacts(self):
        # a user's machine (/opt/beringia: RELEASE, no git): its artifacts are the release's, linked from prebuilt/,
        # which a development tree's freshness rules call "inside the repository" (job g5c3-newmachine-9)
        repo = pathlib.Path(self.tmp.name) / "opt"
        repo.mkdir()
        (repo / "RELEASE").write_text("version=0.1.0\ncommit=abc123\nkernel=k\n")
        golden = pathlib.Path(self.tmp.name) / "system.warm.img"
        golden.write_bytes(b"image\n")
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            rc = preflight(gate="display-acceptance", repo=repo, work=self.work, build=self.build, run_dir=self.run,
                           golden=str(golden), host={"load1": 0.0, "modules": [], "processes": []},
                           boot_args="-v beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2")
        self.assertEqual(rc, 0, stderr.getvalue())
        self.assertIn("commit=abc123", (self.run / "preflight.env").read_text())

    def test_display_acceptance_refuses_another_golden(self):
        # any other name, e.g. a local.env that still names the single-volume image
        rc, stderr = self.display_acceptance("other.img")
        self.assertEqual(rc, 2)
        self.assertIn("golden is other.img, expected system.warm.img", stderr)
        self.assertFalse(self.run.exists())

    def test_preflight_env_records_manifest_hash(self):
        self.write_artifact("macos")
        self.write_artifact("m2v-bridge")
        self.write_artifact("gpud")
        rc, stderr = self.run_preflight(gate="capture-probe", boot_args="", golden="")
        self.assertEqual(rc, 0, stderr)
        env = (self.run / "preflight.env").read_text()
        self.assertIn("artifacts=macos:", env)
        self.assertIn("golden_sha256=", env)
        self.assertIn("commit=", env)
        data = json.loads((self.run / "preflight.json").read_text())
        self.assertEqual(set(data["artifacts"]), {"macos", "gpud", "m2v-bridge"})
        self.assertEqual(data["gate"], "capture-probe")

    def test_unknown_gate_writes_nothing(self):
        rc, stderr = self.run_preflight(gate="__bogus__")
        self.assertEqual(rc, 2)
        self.assertIn("unknown gate", stderr)
        self.assertFalse(self.run.exists())

    def test_stray_gpud_and_loaded_module_refuse(self):
        self.write_artifact("macos")
        self.write_artifact("m2v-bridge")
        self.write_artifact("gpud")
        rc, stderr = self.run_preflight(
            gate="capture-probe", boot_args="", golden="",
            host={"load1": 0.5, "modules": ["beringia_xnu"],
                  "processes": [[123, "beringia-gpud"]]})
        self.assertEqual(rc, 2)
        self.assertIn("host: beringia_xnu is loaded", stderr)
        self.assertIn("host: beringia-gpud is running (pid 123)", stderr)
        self.assertFalse(self.run.exists())

    def test_high_load_warns_and_records_load1(self):
        self.write_artifact("macos")
        self.write_artifact("m2v-bridge")
        self.write_artifact("gpud")
        rc, stderr = self.run_preflight(
            gate="capture-probe", boot_args="", golden="",
            host={"load1": 7.5, "modules": [], "processes": []})
        self.assertEqual(rc, 0, stderr)
        self.assertIn("host: load1 7.5 above 4.0", stderr)
        self.assertIn("host_load1=7.50", (self.run / "preflight.env").read_text())
        data = json.loads((self.run / "preflight.json").read_text())
        self.assertEqual(data["host"]["load1"], 7.5)

    def test_strict_host_makes_high_load_fatal(self):
        self.write_artifact("macos")
        self.write_artifact("m2v-bridge")
        self.write_artifact("gpud")
        with mock.patch.dict(os.environ, {"BERINGIA_GATE_STRICT_HOST": "1"}):
            rc, stderr = self.run_preflight(
                gate="capture-probe", boot_args="", golden="",
                host={"load1": 7.5, "modules": [], "processes": []})
        self.assertEqual(rc, 2)
        self.assertIn("host: load1 7.5 above 4.0", stderr)
        self.assertFalse(self.run.exists())


if __name__ == "__main__":
    unittest.main()
