#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/disk/cache-shadows.py: the files of a system tree that stand where a dylib of its dyld shared cache
is, and so replace it for dyld and cost every program that uses it its prebuilt loader."""
import os
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(os.path.dirname(HERE)), "tools", "disk", "cache-shadows.py")

PATHS = ["/usr/lib/libobjc.A.dylib", "/usr/lib/libSystem.B.dylib", "/usr/lib/system/libsystem_kernel.dylib",
         "/usr/lib/dyld", "/System/Library/Frameworks/Foo.framework/Versions/A/Foo",
         "/System/Library/Frameworks/Bar.framework/Versions/A/Bar"]


def cache(paths, old=False):
    """A cache's main file as far as its image table: the header (images at 0x1c0, or at 0x18 in the old format),
    the table of 32-byte entries, the paths."""
    hsize = 0x100 if old else 0x228
    head = bytearray(hsize)
    head[:16] = b"dyld_v1 x86_64h\0"
    struct.pack_into("<I", head, 0x10, hsize)
    struct.pack_into("<II", head, 0x18 if old else 0x1c0, hsize, len(paths))
    table, strings, at = b"", b"", hsize + 32 * len(paths)
    for p in paths:
        table += struct.pack("<QQQII", 0x7ff800000000, 0, 0, at + len(strings), 0)
        strings += p.encode() + b"\0"
    return bytes(head) + table + strings


class CacheShadows(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        self.put("System/Library/dyld/dyld_shared_cache_x86_64h", cache(PATHS))

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, rel, data=b"x"):
        p = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(data)

    def link(self, rel, target):
        p = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        os.symlink(target, p)

    def run_tool(self, *args):
        r = subprocess.run([sys.executable, "-I", TOOL, *args, self.root], capture_output=True, text=True)
        return r.returncode, r.stdout.split(), r.stderr

    def test_a_tree_with_its_libraries_in_the_cache_alone_has_none(self):
        self.put("usr/lib/libgmalloc.dylib")        # on disk, not in the cache
        self.assertEqual(self.run_tool()[:2], (0, []))

    def test_a_file_at_a_cache_dylibs_path_is_reported(self):
        self.put("usr/lib/libSystem.B.dylib")
        self.assertEqual(self.run_tool()[:2], (1, ["/usr/lib/libSystem.B.dylib"]))

    def test_the_files_apple_ships_on_disk_are_reported_only_with_all(self):
        self.put("usr/lib/dyld")
        self.put("usr/lib/system/libsystem_kernel.dylib")
        self.assertEqual(self.run_tool()[:2], (0, []))
        self.assertEqual(self.run_tool("--all")[:2],
                         (1, ["/usr/lib/system/libsystem_kernel.dylib", "/usr/lib/dyld"]))

    def test_a_link_counts_only_when_it_leads_to_a_file_inside_the_tree(self):
        fw = "System/Library/Frameworks/"
        # Apple's: Versions/A through Current, the binary nowhere
        self.link(fw + "Foo.framework/Versions/Current", "A")
        os.makedirs(os.path.join(self.root, fw, "Foo.framework/Versions/A"))
        self.link(fw + "Foo.framework/Foo", "Versions/Current/Foo")
        # a binary reached through a link of a directory, and one through an absolute link
        self.put("opt/Bar.bin")
        self.link(fw + "Bar.framework/Versions/A", "/opt/dir")
        self.link("opt/dir/Bar", "../Bar.bin")
        self.assertEqual(self.run_tool()[:2], (1, ["/System/Library/Frameworks/Bar.framework/Versions/A/Bar"]))

    def test_an_absolute_link_does_not_leave_the_tree_and_a_loop_ends(self):
        with tempfile.NamedTemporaryFile() as outside:
            self.link("usr/lib/libobjc.A.dylib", outside.name)      # a file of this machine, not of the tree
            self.link("usr/lib/libSystem.B.dylib", "libSystem.B.dylib")
            self.assertEqual(self.run_tool()[:2], (0, []))

    def test_the_old_header_and_a_named_cache(self):
        other = os.path.join(self.root, "cache.old")
        with open(other, "wb") as f:
            f.write(cache(["/usr/lib/libz.1.dylib"], old=True))
        self.put("usr/lib/libz.1.dylib")
        self.put("usr/lib/libSystem.B.dylib")
        self.assertEqual(self.run_tool("--cache", other)[:2], (1, ["/usr/lib/libz.1.dylib"]))

    def test_no_cache_is_an_error_not_a_clean_tree(self):
        os.remove(os.path.join(self.root, "System/Library/dyld/dyld_shared_cache_x86_64h"))
        rc, out, err = self.run_tool()
        self.assertEqual((rc, out), (2, []))
        self.assertIn("cache-shadows:", err)
        self.put("System/Library/dyld/dyld_shared_cache_x86_64h", b"not a cache at all" * 40)
        rc, out, err = self.run_tool()
        self.assertEqual(rc, 2)
        self.assertIn("not a dyld shared cache", err)


if __name__ == "__main__":
    unittest.main()
