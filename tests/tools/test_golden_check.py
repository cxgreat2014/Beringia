#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""A golden image without a Preboot volume is refused before any disk is made from it.

    python3 tests/tools/test_golden_check.py -v

tools/disk/apfs-volumes.py --require preboot decides it from the container's volume list; scripts/run/disk-copy.sh
calls it on the golden image, for experiment.sh and for boot.sh's copy of it (a disk given to boot.sh directly, such as
a recovery ramdisk image, is not checked). Here the decision runs on fake volume listings, and disk-copy.sh on an image
that is no APFS container at all.
"""
import importlib.util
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
TOOL = REPO / "tools/disk/apfs-volumes.py"


def load_tool():
    spec = importlib.util.spec_from_file_location("apfs_volumes", TOOL)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def vol(index, name, role_name):
    return {"index": index, "name": name, "role_name": role_name}


# as tools/disk/apfs-volumes.py lists them: the single-volume image (one volume, no role) and the container that
# tools/disk/build-container.sh builds (docs/research/2026-12-07-system-image-root-fix.md, 4.4)
SINGLE = [vol(0, "BeringiaSystem", "none")]
CONTAINER = [vol(0, "BeringiaSystem", "system"), vol(1, "BeringiaSystem - Data", "data"),
             vol(2, "Preboot", "preboot"), vol(3, "VM", "vm")]


class RequireTest(unittest.TestCase):
    def setUp(self):
        self.mod = load_tool()
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.img = pathlib.Path(self.tmp.name, "disk.img")
        self.img.write_bytes(bytes(4096))

    def require(self, listing):
        """main(--require preboot IMG) with a container whose volumes are LISTING: (exit code, stderr text)."""
        class Fake:
            def __init__(self, f):
                self.xid, self.bs = 1, 4096

            def volumes(self):
                return listing
        self.mod.Container = Fake
        try:
            self.mod.main(["--require", "preboot", str(self.img)])
        except SystemExit as e:
            return 1, str(e.code)
        return 0, ""

    def test_missing_roles(self):
        self.assertEqual(self.mod.missing_roles(SINGLE, ["preboot"]), ["preboot"])
        self.assertEqual(self.mod.missing_roles(CONTAINER, ["preboot"]), [])
        self.assertEqual(self.mod.missing_roles(CONTAINER, ["system", "data", "preboot"]), [])
        self.assertEqual(self.mod.missing_roles([], ["preboot"]), ["preboot"])

    def test_the_container_passes(self):
        self.assertEqual(self.require(CONTAINER), (0, ""))

    def test_the_single_volume_image_is_refused(self):
        rc, err = self.require(SINGLE)
        self.assertEqual(rc, 1)
        self.assertIn(f"{self.img}: no preboot volume (its volumes: 'BeringiaSystem' none)", err)

    def test_no_apfs_container_is_refused(self):
        r = subprocess.run(["python3", "-I", str(TOOL), "--require", "preboot", str(self.img)],
                           capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 1)
        self.assertIn("not an APFS container", r.stderr)


class DiskCopyTest(unittest.TestCase):
    def test_disk_copy_refuses_before_making_a_disk(self):
        """disk-copy.sh, as experiment.sh and boot.sh call it, on a golden image without a Preboot volume."""
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp, "repo")
            copy_scripts_lib(root)
            for f in ("scripts/run/disk-copy.sh", "tools/disk/apfs-volumes.py"):
                (root / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(REPO / f, root / f)
            golden = pathlib.Path(tmp, "single-volume.img")       # any image that is not the container
            golden.write_bytes(bytes(1 << 16))
            pathlib.Path(str(golden) + ".provenance").write_text("warm_runs=20261209-073412 20261209-074512\n")
            work = pathlib.Path(tmp, "work")
            env = {"PATH": os.environ["PATH"], "HOME": tmp, "BERINGIA_ROOT": str(root),
                   "BERINGIA_WORK": str(work), "BERINGIA_GOLDEN": str(golden)}
            r = subprocess.run(["bash", str(root / "scripts/run/disk-copy.sh"), "20261207-000000"],
                               env=env, capture_output=True, text=True, timeout=60)
            self.assertEqual(r.returncode, 1, r.stderr)
            self.assertIn(f"error: {golden} is no golden image: it has no Preboot volume", r.stderr)
            self.assertIn("tools/disk/build-container.sh", r.stderr)
            self.assertEqual(r.stdout, "")                       # no disk path printed
            self.assertFalse((work / "runs").exists())           # and nothing made

    def test_disk_copy_refuses_a_golden_image_that_was_never_booted(self):
        """A container straight from build-container.sh has no provenance file: tools/disk/warm-golden.sh writes it
        beside the image it seals. A run of such an image would be a first boot and a first login."""
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp, "repo")
            copy_scripts_lib(root)
            for f in ("scripts/run/disk-copy.sh", "tools/disk/apfs-volumes.py"):
                (root / f).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(REPO / f, root / f)
            golden = pathlib.Path(tmp, "system.container.img")
            golden.write_bytes(bytes(1 << 16))
            work = pathlib.Path(tmp, "work")
            env = {"PATH": os.environ["PATH"], "HOME": tmp, "BERINGIA_ROOT": str(root),
                   "BERINGIA_WORK": str(work), "BERINGIA_GOLDEN": str(golden)}
            r = subprocess.run(["bash", str(root / "scripts/run/disk-copy.sh"), "20261209-000000"],
                               env=env, capture_output=True, text=True, timeout=60)
            self.assertEqual(r.returncode, 1, r.stderr)
            self.assertIn(f"error: {golden} is not a warm golden image: no {golden}.provenance", r.stderr)
            self.assertIn("tools/disk/warm-golden.sh", r.stderr)
            self.assertEqual(r.stdout, "")
            self.assertFalse((work / "runs").exists())


if __name__ == "__main__":
    unittest.main()
