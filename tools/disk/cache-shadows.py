#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Which files of a system tree stand where a dylib of its dyld shared cache is?

    cache-shadows.py [--cache FILE] [--all] ROOT

ROOT is a System volume's tree (a mounted image, or the tree an image is built from). macOS 26's libraries are in the
shared cache (ROOT/System/Library/dyld/dyld_shared_cache_x86_64h), not on disk, and the cache carries, for every
program of the OS, the loaders dyld would otherwise build at each launch (which images, in what order, every bind).
A file on disk at the path of one of the cache's dylibs is to dyld a replacement for it: it loads the file, and
throws away the prebuilt loader of every program that depends on it. With /usr/lib/libSystem.B.dylib on disk (the
bring-up had extracted one from the cache when the tree had no cache yet) that was every program: dyld said "found
'/usr/lib/libSystem.B.dylib' which invalidates PrebuiltLoader" and built some 1100 loaders at each launch, 26 ms of
CPU for /bin/sleep instead of 9 (run 20261212-051851), a fifth of all the CPU time of a boot
(docs/research/2026-12-12-boot-record.md).

Prints each such file, one path a line, and exits 1 if there is any; 0 if none. A symbolic link counts when it leads
to a file inside ROOT (Apple's framework links lead nowhere: the binary is in the cache alone). Four files Apple ships
on disk as well as in the cache are not reported unless --all: dyld itself, which the kernel loads from disk, and
libsystem_kernel, libsystem_platform and libsystem_pthread, with which on disk dyld uses every prebuilt loader (the
same run, after the libSystem file was moved away).

tools/disk/build-container.sh does not copy what this reports and refuses a System volume that has any.
"""
import argparse
import os
import struct
import sys

CACHE = "System/Library/dyld/dyld_shared_cache_x86_64h"
SHIPPED = ("/usr/lib/dyld", "/usr/lib/system/libsystem_kernel.dylib", "/usr/lib/system/libsystem_platform.dylib",
           "/usr/lib/system/libsystem_pthread.dylib")


def cache_paths(path):
    """The install paths of the cache's dylibs: dyld_cache_header's imagesOffset and imagesCount (at 0x1c0, in a header
    that reaches that far; before that format at 0x18), an array of dyld_cache_image_info (address, modTime, inode,
    pathFileOffset, pad: 32 bytes), each path a C string in the file."""
    with open(path, "rb") as f:
        head = f.read(0x1c8)
        if len(head) < 0x20 or not head.startswith(b"dyld_v1"):
            raise ValueError("%s is not a dyld shared cache" % path)
        mapping_offset, = struct.unpack_from("<I", head, 0x10)
        off, count = struct.unpack_from("<II", head, 0x18)
        if mapping_offset >= 0x1c8 and len(head) >= 0x1c8:
            off, count = struct.unpack_from("<II", head, 0x1c0)
        size = os.fstat(f.fileno()).st_size
        if not count or off + 32 * count > size:
            raise ValueError("%s: no image table (offset %#x, %d images)" % (path, off, count))
        f.seek(off)
        table = f.read(32 * count)
        paths = []
        for i in range(count):
            path_offset, = struct.unpack_from("<I", table, 32 * i + 24)
            f.seek(path_offset)
            paths.append(f.read(1024).split(b"\0", 1)[0].decode("utf-8", "surrogateescape"))
    return paths


def file_at(root, path):
    """Is there a file at PATH inside ROOT, as macOS booted from ROOT would find it (links followed inside ROOT)?"""
    todo = [c for c in path.split("/") if c]
    at = []
    for _ in range(64 + len(todo)):
        if not todo:
            return os.path.isfile(os.path.join(root, *at))
        c = todo.pop(0)
        if c == ".":
            continue
        if c == "..":
            at = at[:-1]
            continue
        full = os.path.join(root, *at, c)
        if os.path.islink(full):
            target = os.readlink(full)
            if target.startswith("/"):
                at = []
            todo = [t for t in target.split("/") if t] + todo
        elif os.path.lexists(full):
            at.append(c)
        else:
            return False
    return False        # a loop of links


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("root")
    ap.add_argument("--cache", help="the cache's main file (default: ROOT/" + CACHE + ")")
    ap.add_argument("--all", action="store_true", help="also the four files Apple ships on disk")
    a = ap.parse_args()
    try:
        paths = cache_paths(a.cache or os.path.join(a.root, CACHE))
    except (OSError, ValueError) as e:
        print("cache-shadows: %s" % e, file=sys.stderr)
        return 2
    found = [p for p in paths if (a.all or p not in SHIPPED) and file_at(a.root, p)]
    for p in found:
        print(p)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
