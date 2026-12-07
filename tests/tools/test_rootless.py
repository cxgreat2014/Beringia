#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""SIP's file protection in the system image: tools/disk/rootless.py, the build's use of it, and the loader.

    python3 tests/tools/test_rootless.py -v

- The rule, on a made-up rootless.conf in the format of macOS's (no Apple file is used).
- The attributes it names, on a scratch tree.
- flags and check on a container that tools/disk/build-apfsprogs.sh's mkapfs makes (skipped without that build):
  SF_RESTRICTED is written into the catalog and the container stays valid.
- tools/disk/build-container.sh applies the System volume's own rootless.conf, and loader/boot.c leaves SIP's file
  system protection on (no CSR_ALLOW_UNRESTRICTED_FS), which needs that.
"""
import contextlib
import importlib.util
import io
import os
import pathlib
import re
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
TOOL = REPO / "tools/disk/rootless.py"
BUILD = REPO / "tools/disk/build-container.sh"
BOOT = REPO / "loader/boot.c"
WORK = pathlib.Path(os.environ.get("BERINGIA_WORK", pathlib.Path.home() / "beringia-work"))
APFSPROGS = pathlib.Path(os.environ.get("BERINGIA_APFSPROGS", WORK / "deps/apfsprogs"))

CONF = """\t\t\t\t/System
*\t\t\t\t/System/Library/Caches
KernelExtensionManagement\t/System/Library/Caches/com.apple.kext.caches
*\t\t\t\t/System/Library/Extensions
\t\t\t\t/System/Library/Extensions/*
apfs_boot_mount\t\t\t/System/Volumes/Data
# a comment
\t\t\t\t/usr
*\t\t\t\t/usr/share/man

\t\t\t\t/etc
*\t\t\t\t/Users
"""


def tool():
    spec = importlib.util.spec_from_file_location("rootless", TOOL)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


class RuleTest(unittest.TestCase):
    def setUp(self):
        self.conf = tool().Conf(CONF)

    def test_protected(self):
        for p in ("/System", "/System/Library/dyld/dyld_shared_cache_x86_64h", "/System/Volumes/Data",
                  "/System/Library/Caches/com.apple.kext.caches/Startup", "/System/Library/Extensions/A.kext",
                  "/System/Library/Extensions/A.kext/Contents/Info.plist", "/usr/bin/ls", "/usr/share/zsh", "/etc"):
            self.assertTrue(self.conf.protects(p), p)

    def test_not_protected(self):
        for p in ("/", "/System/Library/Caches", "/System/Library/Caches/com.apple.dyld", "/System/Library/Extensions",
                  "/usr/share/man", "/usr/share/man/man1/ls.1", "/Users/beringia", "/Library/Apple", "/Systemx",
                  "/usrx/bin"):
            self.assertFalse(self.conf.protects(p), p)

    def test_the_most_specific_entry_gives_the_class(self):
        self.assertEqual(self.conf.covering("/System/Volumes/Data/x"), "apfs_boot_mount")
        self.assertEqual(self.conf.covering("/System/Library/Caches/com.apple.kext.caches"),
                         "KernelExtensionManagement")
        self.assertEqual(self.conf.covering("/System/Library/Extensions/A.kext"), "")
        self.assertEqual(self.conf.covering("/System/Library/Extensions"), "*")
        self.assertIsNone(self.conf.covering("/Library"))

    def test_a_line_without_a_path_is_refused(self):
        with self.assertRaises(ValueError):
            tool().Conf("\tSystem\n")


class AttributesTest(unittest.TestCase):
    def test_entries_that_exist_and_each_entry_of_a_contents_line(self):
        with tempfile.TemporaryDirectory() as d:
            r = pathlib.Path(d)
            for p in ("System/Library/Extensions/A.kext", "System/Library/Extensions/B.bundle", "System/Volumes/Data",
                      "System/Library/Caches", "usr/bin", "Users"):
                (r / p).mkdir(parents=True)
            os.symlink("private/etc", r / "etc")
            real = lambda p: r / p.lstrip("/")
            got = tool().Conf(CONF).attributes(lambda p: os.path.lexists(real(p)), lambda p: os.listdir(real(p)))
        self.assertEqual(got, {"/System": "", "/System/Volumes/Data": "apfs_boot_mount",
                               "/System/Library/Extensions/A.kext": "", "/System/Library/Extensions/B.bundle": "",
                               "/usr": "", "/etc": ""})


@unittest.skipUnless((APFSPROGS / "mkapfs/mkapfs").is_file(), "no mkapfs (tools/disk/build-apfsprogs.sh)")
class ImageTest(unittest.TestCase):
    """An empty volume has one reachable inode, its root: a configuration that protects / covers it."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        d = pathlib.Path(self.tmp.name)
        self.img, self.conf = d / "c.img", d / "rootless.conf"
        with open(self.img, "wb") as f:
            f.truncate(64 << 20)
        subprocess.run([str(APFSPROGS / "mkapfs/mkapfs"), str(self.img)], check=True, capture_output=True)
        self.conf.write_text("\t/\n")

    def check(self):
        m, out = tool(), io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = m.main(["check", str(self.conf), str(self.img), "0", "/"])
        return rc, out.getvalue()

    def test_flags_writes_the_flag_and_check_sees_it(self):
        rc, out = self.check()
        self.assertEqual(rc, 1)
        self.assertIn("protected without SF_RESTRICTED: / (inode 0x2", out)
        self.assertIn("/: inode 0x2 bsd_flags 0x00000000 SF_RESTRICTED no", out)
        with contextlib.redirect_stdout(io.StringIO()):
            tool().main(["flags", str(self.conf), str(self.img), "0"])
        rc, out = self.check()
        self.assertIn("/: inode 0x2 bsd_flags 0x00080000 SF_RESTRICTED yes", out)
        self.assertNotIn("protected without SF_RESTRICTED", out)
        # what is left is the attribute, which only a mount writes (rootless.py xattrs)
        self.assertIn("differences: {'attribute': 1}", out)
        apfsck = APFSPROGS / "apfsck/apfsck"
        if apfsck.is_file():
            r = subprocess.run([str(apfsck), str(self.img)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_flags_twice_changes_nothing(self):
        with contextlib.redirect_stdout(io.StringIO()):
            tool().main(["flags", str(self.conf), str(self.img), "0"])
        before = self.img.read_bytes()
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            tool().main(["flags", str(self.conf), str(self.img), "0"])
        self.assertIn("SF_RESTRICTED set on 0 of the 1 protected inodes", out.getvalue())
        self.assertEqual(self.img.read_bytes(), before)


class BuildTest(unittest.TestCase):
    """build-container.sh applies the System volume's own rootless.conf, and refuses an image that differs from it."""

    def setUp(self):
        self.text = BUILD.read_text()
        system = re.search(r'^echo "== System:.*?^\s*lim umount "\$t"$', self.text, re.M | re.S)
        self.assertIsNotNone(system, "no System pass in build-container.sh")
        self.system = system.group(0)
        self.after = self.text[self.text.index("\nEOF\n"):]

    def test_the_conf_is_the_volumes_own(self):
        self.assertRegex(self.system, r'cp "\$t/System/Library/Sandbox/rootless.conf" "\$rl"')

    def test_attributes_while_the_system_volume_is_mounted(self):
        self.assertRegex(self.system, r'tools/disk/rootless.py" xattrs "\$rl" "\$t"')

    def test_flags_and_check_on_the_system_volume_after_the_copy(self):
        flags = re.search(r'tools/disk/rootless.py" flags "\$rl" "\$out.tmp" 0\n', self.after)
        check = re.search(r'tools/disk/rootless.py" check "\$rl" "\$out.tmp" 0 .*\|\|\n\s*die ', self.after)
        self.assertIsNotNone(flags)
        self.assertIsNotNone(check)
        self.assertLess(flags.start(), check.start())
        self.assertLess(check.start(), self.after.index('mv "$out.tmp" "$out"'))


class LoaderTest(unittest.TestCase):
    def test_sips_file_system_protection_stays_on(self):
        m = re.findall(r"ba->csrActiveConfig = (0x[0-9a-f]+);", BOOT.read_text())
        self.assertEqual(len(m), 1, m)
        config = int(m[0], 16)
        self.assertEqual(config & 0x2, 0, "CSR_ALLOW_UNRESTRICTED_FS is set")
        self.assertEqual(config & 0x10, 0, "CSR_ALLOW_APPLE_INTERNAL is set")


if __name__ == "__main__":
    unittest.main()
