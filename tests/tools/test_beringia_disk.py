#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/beringia/disk.py: the user's system disk (a VHDX beringia.exe attaches with wsl --mount --vhd --bare) found by
the UUID of the APFS container it holds (the golden image is a bare container: no partition table), and the checks before the golden image is written onto a newly attached one."""
import json
import pathlib
import sys
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import disk  # noqa: E402

GIB = 1 << 30
UUID = "67601f5d-ef84-430b-b2e4-2e3c1ac334e5"
# lsblk -J -b -d -o NAME,TYPE,SIZE,MODEL,FSTYPE,UUID on WSL with one VHDX attached (sde) and a run's snapshot (dm-0)
LSBLK = json.dumps({"blockdevices": [
    {"name": "sda", "type": "disk", "size": 389 * (1 << 20), "model": "Virtual Disk", "fstype": "ext4", "uuid": "1b0c5e9e-1111-4b1d-9c1e-2a3b4c5d6e7f"},
    {"name": "sdb", "type": "disk", "size": 8 * GIB, "model": "Virtual Disk", "fstype": "swap", "uuid": None},
    {"name": "sdc", "type": "disk", "size": 1024 * GIB, "model": "Virtual Disk", "fstype": "ext4", "uuid": None},
    {"name": "sde", "type": "disk", "size": 128 * GIB, "model": "Virtual Disk", "fstype": "apfs", "uuid": UUID.upper()},
    {"name": "loop0", "type": "loop", "size": 40 * GIB, "model": None, "fstype": "apfs", "uuid": UUID},
    {"name": "dm-0", "type": "dm", "size": 40 * GIB, "model": None, "fstype": "apfs", "uuid": UUID},
]})


class Find(unittest.TestCase):
    def test_the_attached_disk_by_its_container(self):
        self.assertEqual(disk.find(UUID, disk.parse_lsblk(LSBLK)), "/dev/sde", "a disk, not the golden's loop or a snapshot")

    def test_not_attached(self):
        self.assertIsNone(disk.find("00000000-0000-0000-0000-000000000000", disk.parse_lsblk(LSBLK)))

    def test_two_with_one_guid_is_no_answer(self):
        d = disk.parse_lsblk(LSBLK)
        d.append(dict(d[3], name="sdf"))
        with self.assertRaises(disk.DiskError):
            disk.find(UUID, d)


    def test_only_an_apfs_container(self):
        d = disk.parse_lsblk(LSBLK)
        d[0]["uuid"] = UUID   # another kind of file system with that UUID is not the system disk
        self.assertEqual(disk.find(UUID, d), "/dev/sde")


class InitTarget(unittest.TestCase):
    """Writing the golden image onto a device destroys what is on it: only the disk just attached, of the size asked."""
    def setUp(self):
        self.disks = disk.parse_lsblk(LSBLK)

    def check(self, dev, size, mounts="", swaps="", golden=40 * GIB):
        return disk.init_refusal(dev, size, self.disks, mounts, swaps, golden)

    def test_a_fresh_disk_of_the_size_asked(self):
        self.assertIsNone(self.check("/dev/sde", 128 * GIB))

    def test_another_size_is_another_disk(self):
        self.assertIn("size", self.check("/dev/sde", 64 * GIB))

    def test_wsls_own_disks_are_refused(self):
        self.assertIn("mounted", self.check("/dev/sdc", 1024 * GIB, mounts="/dev/sdc / ext4 rw 0 0\n"))
        self.assertIn("swap", self.check("/dev/sdb", 8 * GIB, swaps="/dev/sdb partition 8388604 0 -2\n"))

    def test_a_partition_mounted_counts(self):
        self.assertIn("mounted", self.check("/dev/sde", 128 * GIB, mounts="/dev/sde2 /mnt/x apfs ro 0 0\n"))

    def test_smaller_than_the_golden_image(self):
        self.assertIn("smaller", self.check("/dev/sde", 128 * GIB, golden=200 * GIB))

    def test_not_a_disk(self):
        self.assertIsNotNone(self.check("/dev/dm-0", 40 * GIB))
        self.assertIsNotNone(self.check("/dev/nope", 40 * GIB))



class InitConfig(unittest.TestCase):
    """What disk init records: the container's UUID, and that macOS takes a disk larger than the image at its first
    start (the golden image's container is the image's size; G5 acceptance run 20261214-101435: a 64 GiB VHDX, a
    40 GiB container)."""
    def test_a_disk_larger_than_the_image_grows_at_its_first_start(self):
        self.assertEqual(disk.init_config("abc", 64 * GIB, 40 * GIB),
                         [("disk.uuid", "abc"), ("disk.grow_pending", True)])

    def test_a_disk_of_the_images_size_has_nothing_to_grow(self):
        self.assertEqual(disk.init_config("abc", 40 * GIB, 40 * GIB),
                         [("disk.uuid", "abc"), ("disk.grow_pending", False)])

    def test_the_keys_are_ones_the_config_takes(self):
        import tempfile
        import config as bconfig
        with tempfile.TemporaryDirectory() as d:
            path = str(pathlib.Path(d) / "config.toml")
            for key, value in disk.init_config("03c24244-fcb6-4a31-8ad6-c028226167c4", 64 * GIB, 40 * GIB):
                bconfig.set_value(key, value, path)
            cfg = bconfig.load_config(path)
            self.assertEqual((cfg["disk"]["uuid"], cfg["disk"]["grow_pending"]),
                             ("03c24244-fcb6-4a31-8ad6-c028226167c4", True))



class Grow(unittest.TestCase):
    """disk grow, at the start after the disk grew (or a new disk larger than the image): macOS's container takes the
    space (diskutil apfs resizeContainer over the console channel), and the flag goes only when that worked."""
    def setUp(self):
        import tempfile
        import config as bconfig
        self.bconfig = bconfig
        self.d = tempfile.TemporaryDirectory()
        self.path = str(pathlib.Path(self.d.name) / "config.toml")
        self.calls = []

    def tearDown(self):
        self.d.cleanup()

    def run_grow(self, pending, answers):
        self.bconfig.set_value("disk.grow_pending", pending, self.path)
        it = iter(answers)

        def run_exec(script):
            self.calls.append(script)
            return next(it)
        out = disk.grow(run_exec, self.path, tries=3, wait=0, sleep=lambda s: None)
        return out, self.bconfig.load_config(self.path)["disk"]["grow_pending"]

    def test_nothing_pending_runs_nothing(self):
        out, pending = self.run_grow(False, [])
        self.assertEqual((out["grown"], pending, self.calls), (False, False, []))

    def test_the_container_takes_the_space_and_the_flag_goes(self):
        out, pending = self.run_grow(True, [(0, "Finished APFS operation")])
        self.assertEqual((out["grown"], pending), (True, False))
        self.assertIn("resizeContainer", self.calls[0])

    def test_a_channel_not_answering_yet_is_tried_again(self):
        out, pending = self.run_grow(True, [(1, "did not answer"), (0, "Finished APFS operation")])
        self.assertEqual((out["grown"], pending, len(self.calls)), (True, False, 2))

    def test_failing_every_time_keeps_the_flag_for_the_next_start(self):
        out, pending = self.run_grow(True, [(1, "no")] * 3)
        self.assertEqual((out["grown"], pending, len(self.calls)), (False, True, 3))
        self.assertIn("no", out["error"])


if __name__ == "__main__":
    unittest.main()
