# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/apfs-volumes.py --at: which volume sits in which slot of the container (linux-apfs-rw's vol=N is the slot
nx_fs_oid[N]), so that tools/disk/build-native.sh --update never empties a user's Data volume taken for System."""
import importlib.util
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = REPO / "tools" / "disk" / "apfs-volumes.py"
spec = importlib.util.spec_from_file_location("apfs_volumes", SCRIPT)
av = importlib.util.module_from_spec(spec)
spec.loader.exec_module(av)

MKAPFS = os.environ.get("BERINGIA_APFSPROGS", "/home/solar/beringia-work/deps/apfsprogs") + "/mkapfs/mkapfs"


class RolesAt(unittest.TestCase):
    def vols(self, *roles):
        return [{"slot": i, "name": r.title(), "role_name": r} for i, r in enumerate(roles)]

    def test_the_layout_build_native_makes(self):
        self.assertIsNone(av.roles_at(self.vols("system", "data", "preboot", "vm"), ["system", "data", "preboot"]))

    def test_a_data_volume_in_the_system_slot_is_refused(self):
        why = av.roles_at(self.vols("data", "system", "preboot"), ["system", "data", "preboot"])
        self.assertIn("slot 0", why)
        self.assertIn("data", why)

    def test_too_few_volumes(self):
        self.assertIn("slot 2", av.roles_at(self.vols("system", "data"), ["system", "data", "preboot"]))


@unittest.skipUnless(os.access(MKAPFS, os.X_OK), "mkapfs (tools/disk/build-apfsprogs.sh)")
class RolesAtOnAContainer(unittest.TestCase):
    def check(self, volumes):
        with tempfile.TemporaryDirectory() as d:
            img = pathlib.Path(d) / "c.img"
            with open(img, "wb") as f:
                f.truncate(512 << 20)
            args = [MKAPFS]
            for v in volumes:
                args += ["-V", v]
            subprocess.run(args + [str(img)], check=True, capture_output=True)
            return subprocess.run([sys.executable, "-I", str(SCRIPT), "--at", "system,data,preboot", str(img)],
                                  capture_output=True, text=True)

    def test_native_order_passes(self):
        r = self.check(["Sys:system:group", "Sys - Data:data:group", "Preboot:preboot", "VM:vm"])
        self.assertEqual((r.returncode, r.stdout, r.stderr), (0, "", ""))

    def test_another_order_fails(self):
        r = self.check(["Sys - Data:data:group", "Sys:system:group", "Preboot:preboot"])
        self.assertEqual(r.returncode, 1)
        self.assertIn("slot 0", r.stderr)


if __name__ == "__main__":
    unittest.main()
