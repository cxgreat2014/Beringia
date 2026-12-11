#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/build-container.sh's bring-up overrides, run on scratch trees (no image, no root).

    python3 tests/tools/test_build_container.py -v

The script's own bringup_system and bringup_data (taken from it as they are) run on a directory that stands in for
the System or the Data volume; and the build calls each in its volume's pass.
"""
import os
import pathlib
import plistlib
import re
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = REPO / "tools/disk/build-container.sh"
HAL = "System/Library/Audio/Plug-Ins/HAL"
OFF = "System/Library/Audio/Plug-Ins/HAL.beringia-disabled"
DISABLED = "private/var/db/com.apple.xpc.launchd/disabled.plist"


def functions():
    """bringup_system (from its first line to the next line that is a lone }) and the one-line bringup_data."""
    text = SCRIPT.read_text()
    system = re.search(r"^bringup_system\(\) \{\n.*?^\}\n", text, re.M | re.S)
    data = re.search(r"^bringup_data\(\) \{.*\}\n", text, re.M)
    assert system and data, "no bringup_system or bringup_data in build-container.sh"
    return system.group(0) + data.group(0)


def run(call, root):
    r = subprocess.run(["bash", "-c", f"set -euo pipefail\nroot=$1\n{functions()}{call} \"$2\"", "_", str(REPO),
                        str(root)], capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        raise AssertionError(f"{call}: rc={r.returncode}: {r.stderr}")
    return r.stdout


def tree(root):
    """Every path under ROOT, relative, with a file's content."""
    out = {}
    for d, dirs, files in os.walk(root):
        for name in dirs + files:
            p = pathlib.Path(d, name)
            out[str(p.relative_to(root))] = p.read_bytes() if p.is_file() else None
    return out


class BringupTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = pathlib.Path(self.tmp.name)

    def plugin(self, where, name="BTAudioHALPlugin.driver"):
        p = self.root / where / name / "Contents"
        p.mkdir(parents=True)
        (p / "Info.plist").write_bytes(b"plist of " + name.encode())

    def test_system_moves_the_bluetooth_plugin_out_once(self):
        self.plugin(HAL)
        self.plugin(HAL, "AudioDPA.driver")
        out = run("bringup_system", self.root)
        self.assertIn("HAL plug-ins disabled: BTAudioHALPlugin.driver", out)
        self.assertEqual(sorted(os.listdir(self.root / HAL)), ["AudioDPA.driver"])
        self.assertEqual((self.root / OFF / "BTAudioHALPlugin.driver/Contents/Info.plist").read_bytes(),
                         b"plist of BTAudioHALPlugin.driver")
        before = tree(self.root)
        run("bringup_system", self.root)
        self.assertEqual(tree(self.root), before)

    def test_system_keeps_a_source_that_has_it_moved(self):
        self.plugin(OFF)
        self.plugin(HAL, "AudioDPA.driver")
        before = tree(self.root)
        run("bringup_system", self.root)
        self.assertEqual(tree(self.root), before)

    def test_data_disables_bluetoothd(self):
        # a container's Data volume: private/var/db, and the disabled.plist the source brought (binary, as launchd's)
        path = self.root / DISABLED
        path.parent.mkdir(parents=True)
        path.write_bytes(plistlib.dumps({"com.apple.cloudd": True}, fmt=plistlib.FMT_BINARY))
        out = run("bringup_data", self.root)
        self.assertIn("com.apple.bluetoothd", out)
        self.assertEqual(plistlib.loads(path.read_bytes()), {"com.apple.cloudd": True, "com.apple.bluetoothd": True})
        self.assertTrue(path.read_bytes().startswith(b"bplist"))
        before = path.read_bytes()
        run("bringup_data", self.root)
        self.assertEqual(path.read_bytes(), before)

    def test_each_runs_in_its_volumes_pass(self):
        lines = [l.strip() for l in SCRIPT.read_text().splitlines()]
        at = {k: lines.index(k) for k in ("vol 0", "vol 1", "vol 2", 'bringup_system "$t"', 'bringup_data "$t"')}
        self.assertLess(at["vol 0"], at['bringup_system "$t"'])
        self.assertLess(at['bringup_system "$t"'], at["vol 1"])
        self.assertLess(at["vol 1"], at['bringup_data "$t"'])
        self.assertLess(at['bringup_data "$t"'], at["vol 2"])


class CacheShadowsTest(unittest.TestCase):
    """Nothing on the System volume where a dylib of the shared cache is (tools/disk/cache-shadows.py)."""

    def test_the_sources_shadows_are_excluded_before_the_copy_and_the_volume_is_checked_after_it(self):
        text = SCRIPT.read_text()
        listed = text.index('shadows=$(python3 -I "$root/tools/disk/cache-shadows.py" "$src") || [ $? = 1 ]')
        excluded = text.index("printf '%s\\n' \"$shadows\" >> \"$ex\"")
        copied = text.index('cp_tree --exclude-from="$ex" "$src/" "$t/"')
        overrides = text.index('\nbringup_system "$t"\n')
        checked = text.index('python3 -I "$root/tools/disk/cache-shadows.py" "$t" ||')
        unmounted = text.index('lim umount "$t"')
        self.assertLess(listed, excluded)
        self.assertLess(excluded, copied)
        self.assertLess(copied, overrides)
        self.assertLess(overrides, checked)
        self.assertLess(checked, unmounted)


if __name__ == "__main__":
    unittest.main()
