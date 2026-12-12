#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The boot volume group that scripts/run/boot.sh hands to the loader comes from the disk itself.

    python3 tests/tools/test_boot_group.py -v

tools/disk/apfs-volumes.py --boot-group prints the volume group of the container's one system volume: what the booter
of a Mac puts in /chosen as boot-uuid (native/linux/loader/boot.c). A disk that has none makes it fail with the reason, and boot.sh
then leaves the root device to rd=. The decision runs here on fake volume listings.
"""
import contextlib
import importlib.util
import io
import pathlib
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
TOOL = REPO / "tools/disk/apfs-volumes.py"
GROUP = "7299f3a4-0ad5-40ee-acc2-aa47cb3affeb"


def load_tool():
    spec = importlib.util.spec_from_file_location("apfs_volumes", TOOL)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def vol(index, name, role_name, group=None):
    return {"index": index, "name": name, "role_name": role_name, "group": group}


CONTAINER = [vol(0, "BeringiaSystem", "system", GROUP), vol(1, "BeringiaSystem - Data", "data", GROUP),
             vol(2, "Preboot", "preboot"), vol(3, "VM", "vm")]


class BootGroupTest(unittest.TestCase):
    def setUp(self):
        self.mod = load_tool()

    def test_the_group_of_the_system_volume(self):
        self.assertEqual(self.mod.boot_group(CONTAINER), (GROUP, None))

    def test_a_single_volume_image_has_none(self):
        group, why = self.mod.boot_group([vol(0, "BeringiaSystem", "none")])
        self.assertIsNone(group)
        self.assertIn("no system volume", why)

    def test_a_system_volume_outside_a_group_has_none(self):
        group, why = self.mod.boot_group([vol(0, "Macintosh HD", "system"), vol(1, "Data", "data")])
        self.assertIsNone(group)
        self.assertIn("'Macintosh HD'", why)
        self.assertIn("no volume group", why)

    def test_two_system_volumes_are_ambiguous(self):
        group, why = self.mod.boot_group(CONTAINER + [vol(4, "Other", "system", "11111111-2222-3333-4444-555555555555")])
        self.assertIsNone(group)
        self.assertIn("2 system volumes", why)

    def main(self, listing):
        """main(--boot-group IMG) with a container whose volumes are LISTING: (exit code, stdout, stderr text)."""
        class Fake:
            def __init__(self, f):
                self.xid, self.bs = 1, 4096

            def volumes(self):
                return listing
        self.mod.Container = Fake
        with tempfile.TemporaryDirectory() as tmp:
            img = pathlib.Path(tmp, "disk.img")
            img.write_bytes(bytes(4096))
            out = io.StringIO()
            try:
                with contextlib.redirect_stdout(out):
                    self.mod.main(["--boot-group", str(img)])
            except SystemExit as e:
                return (e.code if isinstance(e.code, int) else 1), out.getvalue(), str(e.code)
            return 0, out.getvalue(), ""

    def test_main_prints_only_the_uuid(self):
        self.assertEqual(self.main(CONTAINER), (0, GROUP + "\n", ""))

    def test_main_fails_with_the_reason(self):
        code, out, err = self.main([vol(0, "BeringiaSystem", "none")])
        self.assertEqual((code, out), (1, ""))
        self.assertIn("no system volume", err)


class BootScriptTest(unittest.TestCase):
    """boot.sh takes the UUID from the disk and from nowhere else: no variable names it."""

    def test_boot_sh_reads_the_disk(self):
        text = (REPO / "scripts/run/boot.sh").read_text()
        self.assertIn('apfs-volumes.py" --boot-group "$BERINGIA_DISK"', text)
        self.assertNotIn("BERINGIA_BOOT_UUID", text)


if __name__ == "__main__":
    unittest.main()
