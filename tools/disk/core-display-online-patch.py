#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Force CoreDisplay's CGX display-online byte in a mounted macOS image (diagnostic only).

    core-display-online-patch.py MOUNT

T13 diagnosis: CoreDisplay's UpdateCGXDisplayDevice copies `CGXMonitor.flags bit0` into `ROInfo+0x128`, and
`CGXOnlineEnabledHardwareDisplayDevices` counts a display only when that byte is 1.  Our runs compute 0 even with
an IODisplay attached, and the value lives in WindowServer's heap, so the kernel cannot read or set it.  This patch
changes two instructions inside the image's dyld shared cache so the byte is forced to 1:

    0x7ff805087902  AND R12D,0x1   (41 83 e4 01)  ->  OR R12D,0x1  (41 83 cc 01)
    0x7ff805087908  JNZ  0x791b    (75 11)        ->  JMP 0x791b   (eb 11)

It is a behaviour experiment for the test image only: nothing here is distributed and the image is a per-run copy.
The tool verifies the original bytes before writing; if they do not match (different cache build), it leaves the
image alone and exits non-zero with a message.
"""
import bisect
import mmap
import os
import re
import struct
import sys

MAGIC = b"dyld"

PATCHES = [
    # (vmaddr, original bytes, patched bytes, note)
    (0x7FF805087902, bytes.fromhex("4183e401"), bytes.fromhex("4183cc01"), "AND R12D,1 -> OR R12D,1"),
    (0x7FF805087908, bytes.fromhex("7511"), bytes.fromhex("eb11"), "JNZ -> JMP (always take the store path)"),
]


class Cache:
    def __init__(self, path):
        d = os.path.dirname(os.path.abspath(path))
        base = os.path.basename(path)
        subs = []
        for n in os.listdir(d):
            m = re.fullmatch(re.escape(base) + r"\.(\d+)", n)
            if m:
                subs.append((int(m.group(1)), os.path.join(d, n)))
        names = [path] + [p for _, p in sorted(subs)]
        self.files = []
        self.mappings = []                       # (addr, size, file_index, file_offset)
        for fi, p in enumerate(names):
            with open(p, "rb") as f:
                if f.read(4) != MAGIC:
                    continue
            f = open(p, "rb")
            mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            mapping_off, mapping_count = struct.unpack_from("<II", mm, 0x10)
            for j in range(mapping_count):
                addr, size, foff, _maxp, _initp = struct.unpack_from("<QQQII", mm, mapping_off + 32 * j)
                self.mappings.append((addr, size, fi, foff))
            self.files.append((p, mm))
        self.mappings.sort()
        self.starts = [m[0] for m in self.mappings]

    def locate(self, addr, n):
        i = bisect.bisect_right(self.starts, addr) - 1
        if i < 0:
            return None
        a, size, fi, foff = self.mappings[i]
        if addr < a or addr + n > a + size:
            return None
        return self.files[fi][0], foff + (addr - a)


def main():
    if len(sys.argv) < 2:
        sys.exit("usage: core-display-online-patch.py MOUNT [1]")
    if len(sys.argv) > 2 and sys.argv[2] != "1":
        print("core-display-online-patch: skipped (not 1)")
        return
    mnt = sys.argv[1]
    cache_path = os.path.join(mnt, "System/Library/dyld/dyld_shared_cache_x86_64h")
    if not os.path.exists(cache_path):
        sys.exit("no %s" % cache_path)
    cache = Cache(cache_path)
    ok = True
    for va, old, new, note in PATCHES:
        loc = cache.locate(va, len(old))
        if not loc:
            print("core-display-online-patch: %#x not mapped" % va)
            ok = False
            continue
        path, off = loc
        with open(path, "r+b") as f:
            f.seek(off)
            cur = f.read(len(old))
            if cur != old:
                print("core-display-online-patch: %#x bytes %s != %s, skip" % (va, cur.hex(), old.hex()))
                ok = False
                continue
            f.seek(off)
            f.write(new)
        print("core-display-online-patch: %#x %s (%s)" % (va, note, os.path.basename(path)))
    for _p, mm in cache.files:
        mm.close()
    if not ok:
        sys.exit("core-display-online-patch: not applied")
    print("core-display-online-patch: CGX online byte forced for this image")


if __name__ == "__main__":
    main()
