#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""OR flags into the on-disk value of every xattr record named NAME in one volume of an unmounted APFS image.

    apfs-xattr-flags.py IMAGE VOLUME NAME FLAGS          e.g. apfs-xattr-flags.py system.container.img 0 com.apple.fs.firmlink 0x4

An APFS extended attribute's value (`apfs_xattr_val`) begins with a flags word: DATA_EMBEDDED (0x2) for a value stored
in the record, DATA_STREAM (0x1) for one in a dstream, FILE_SYSTEM_OWNED (0x4) for an attribute of the filesystem
itself. linux-apfs-rw writes an inline xattr with DATA_EMBEDDED only, which is right for a user attribute (a
quarantine flag, say) but not for the ones the OS owns: it writes a symlink's own `com.apple.fs.symlink` with 0x6, and
the firmlink attribute must be the same. On the container built for run `20261203-152123`, every
`com.apple.fs.firmlink` had 0x2 while `com.apple.fs.symlink` had 0x6 on the same volume; Finder's `GetFirmlinks`
failed with APFSContainerVolumeGroupGetFirmlinks resolving all 18 entries to ENOENT and error 49154, a shape that an
attribute the filesystem does not own explains.

Works like tools/disk/apfs-inode-flags.py: it walks the catalog B-tree of one volume, changes only the flags word of
the named records, and recomputes each changed node's Fletcher-64 checksum. Unmount the container first.
"""
import importlib.util
import os
import struct
import sys

here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('apfs_flags', os.path.join(here, 'apfs-inode-flags.py'))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
av = m.av

TYPE_XATTR = 4


def main(argv):
    if len(argv) != 4:
        sys.exit('usage: apfs-xattr-flags.py IMAGE VOLUME NAME FLAGS')
    path, vol, name, flags = argv[0], int(argv[1]), argv[2], int(argv[3], 0)
    with open(path, 'r+b') as f:
        c = av.Container(f)
        vols = c.volumes()
        v = c.block(vols[vol]['block'])
        omap = c.block(struct.unpack_from('<Q', v, 128)[0])          # apfs_omap_oid (physical)
        vol_tree = struct.unpack_from('<Q', omap, 48)[0]
        root = c.lookup(vol_tree, struct.unpack_from('<Q', v, 136)[0])   # apfs_root_tree_oid (virtual)
        if root is None:
            sys.exit('no catalog root for volume %d' % vol)
        seen = changed = 0
        for addr in list(m.leaves(c, vol_tree, root)):
            n = bytearray(c.block(addr))
            if not av.valid(bytes(n)):
                sys.exit('bad checksum in catalog node %d' % addr)
            dirty = False
            for koff, klen, voff, vlen in m.node_records(c, n):
                if struct.unpack_from('<Q', n, koff)[0] >> 60 != TYPE_XATTR:
                    continue
                nl = struct.unpack_from('<H', n, koff + 8)[0]
                rec = n[koff + 10:koff + 10 + nl].rstrip(b'\0').decode('utf-8', 'replace')
                if rec != name:
                    continue
                seen += 1
                old = struct.unpack_from('<H', n, voff)[0]
                if old & flags != flags:
                    struct.pack_into('<H', n, voff, old | flags)
                    changed += 1
                    dirty = True
            if dirty:
                m.write_node(c, f, addr, n)
        print('volume %d: %s flags %#x set on %d of %d records' % (vol, name, flags, changed, seen))
        f.flush()
        os.fsync(f.fileno())


if __name__ == '__main__':
    main(sys.argv[1:])
