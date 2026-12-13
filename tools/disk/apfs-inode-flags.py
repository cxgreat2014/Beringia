#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Add flags to inodes of one volume of an unmounted APFS container image (as root; never the golden image).

    apfs-inode-flags.py IMAGE VOLUME FLAGS INODE...       e.g. apfs-inode-flags.py system.container.img 0 0x00800000 1234
    apfs-inode-flags.py --dirs IMAGE VOLUME FLAGS          e.g. apfs-inode-flags.py --dirs system.container.img 0 0x8000
    apfs-inode-flags.py --from LIST IMAGE VOLUME           LIST: "INODE FLAGS" lines (beringia image extract --flags)

The first form sets FLAGS (OR) in the bsd_flags of each inode record (j_inode_val_t, offset 68) in volume VOLUME's
catalog; the second sets them in the internal_flags (offset 48) of every directory's inode record. Either recomputes
the changed nodes' checksums and touches nothing else. Unmount the container before running this.

linux-apfs-rw maps only the immutable, append and nodump BSD flags to Linux, so the build of the container uses the
first form for SF_FIRMLINK (0x00800000), which the System volume's firmlinked directories carry on a Mac (the OTA's
firmlinks_payload: FLG 0x00900000 and 0x00880000) together with the com.apple.fs.firmlink attribute that
linux-apfs-rw does write. Inode numbers come from stat on a mount of the same volume.

The --from form ORs each listed inode's own FLAGS into its bsd_flags in one pass over the catalog's leaves, each node
written at most once: the native system volume has hundreds of thousands of inodes with BSD flags (SF_RESTRICTED and
others, as the update's payload gives them). Every listed inode must be in the volume; if one is not, nothing is
written.

The second is for INODE_NO_RSRC_FORK (0x8000): Apple's fsck_apfs wants it on every directory ("need to set
internal_flags 0x8000", and the volume "found to be corrupt"; run 20261202-151343). mkapfs leaves it off the root and
private directories, and linux-apfs-rw, which sets it on what it creates, had it off 187 of the first build's 166 630
directories on the System volume.
"""
import importlib.util
import os
import struct
import sys

here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('apfs_volumes', os.path.join(here, 'apfs-volumes.py'))
av = importlib.util.module_from_spec(spec)
spec.loader.exec_module(av)

TYPE_INODE = 3
S_IFMT, S_IFDIR = 0o170000, 0o040000


def node_records(c, n):
    """(key offset, key length, value offset, value length) of every record of B-tree node block N."""
    flags, level, nkeys = struct.unpack_from('<HHI', n, 32)
    kstart = 56 + struct.unpack_from('<H', n, 42)[0]
    vend = c.bs - (40 if flags & 1 else 0)
    for i in range(nkeys):
        k_off, k_len, v_off, v_len = struct.unpack_from('<HHHH', n, 56 + 8 * i)
        yield kstart + k_off, k_len, vend - v_off, v_len
    return


def find_inode(c, vol_omap_tree, addr, ino):
    """Block number of the catalog leaf that holds inode INO's record, and the record's value offset."""
    n = c.block(addr)
    level = struct.unpack_from('<H', n, 34)[0]
    want = (ino, TYPE_INODE)
    child = None
    for koff, klen, voff, vlen in node_records(c, n):
        oid_type = struct.unpack_from('<Q', n, koff)[0]
        key = (oid_type & 0x0fffffffffffffff, oid_type >> 60)
        if level == 0:
            if key == want:
                return addr, voff
        elif key <= want:
            child = struct.unpack_from('<Q', n, voff)[0]     # a virtual oid: through the volume's object map
        else:
            break
    if level == 0 or child is None:
        return None
    return find_inode(c, vol_omap_tree, c.lookup(vol_omap_tree, child), ino)


def leaves(c, vol_omap_tree, addr):
    """Block numbers of every leaf of the catalog B-tree whose node is block ADDR."""
    n = c.block(addr)
    if struct.unpack_from('<H', n, 34)[0] == 0:
        yield addr
        return
    for koff, klen, voff, vlen in node_records(c, n):
        yield from leaves(c, vol_omap_tree, c.lookup(vol_omap_tree, struct.unpack_from('<Q', n, voff)[0]))


def write_node(c, f, addr, n):
    struct.pack_into('<Q', n, 0, av.fletcher64(bytes(n)))
    f.seek(addr * c.bs)
    f.write(n)


def dirs_internal_flags(c, f, vol, vol_tree, root, flags):
    """OR FLAGS into the internal_flags of every directory inode of the catalog whose root node is block ROOT."""
    dirs = changed = 0
    for addr in list(leaves(c, vol_tree, root)):
        n = bytearray(c.block(addr))
        if not av.valid(bytes(n)):
            sys.exit('bad checksum in catalog node %d' % addr)
        dirty = False
        for koff, klen, voff, vlen in node_records(c, n):
            if struct.unpack_from('<Q', n, koff)[0] >> 60 != TYPE_INODE:
                continue
            if struct.unpack_from('<H', n, voff + 80)[0] & S_IFMT != S_IFDIR:   # mode
                continue
            dirs += 1
            old = struct.unpack_from('<Q', n, voff + 48)[0]
            if old & flags != flags:
                struct.pack_into('<Q', n, voff + 48, old | flags)
                changed += 1
                dirty = True
        if dirty:
            write_node(c, f, addr, n)
    print('volume %d: internal_flags %#x set on %d of %d directories' % (vol, flags, changed, dirs))


def from_list(c, f, vol, vol_tree, root, want):
    """OR WANT[ino] into the bsd_flags of each listed inode; nothing is written unless every one is found."""
    nodes, found = [], set()
    for addr in list(leaves(c, vol_tree, root)):
        n = bytearray(c.block(addr))
        if not av.valid(bytes(n)):
            sys.exit('bad checksum in catalog node %d' % addr)
        dirty = False
        for koff, klen, voff, vlen in node_records(c, n):
            oid_type = struct.unpack_from('<Q', n, koff)[0]
            ino = oid_type & 0x0fffffffffffffff
            if oid_type >> 60 != TYPE_INODE or ino not in want:
                continue
            found.add(ino)
            old = struct.unpack_from('<I', n, voff + 68)[0]
            if old | want[ino] != old:
                struct.pack_into('<I', n, voff + 68, old | want[ino])
                dirty = True
        if dirty:
            nodes.append((addr, n))
    missing = sorted(set(want) - found)
    if missing:
        sys.exit('%d inode(s) not found in volume %d, nothing written: %s' % (len(missing), vol, missing[:20]))
    for addr, n in nodes:
        write_node(c, f, addr, n)
    print('volume %d: bsd_flags set on %d of %d inodes (%d nodes written)' % (vol, len(found), len(want), len(nodes)))


def main(argv):
    if argv[:1] == ['--from']:
        if len(argv) != 4:
            sys.exit('usage: apfs-inode-flags.py --from LIST IMAGE VOLUME')
        want = {}
        for line in open(argv[1]):
            if line.strip():
                ino, fl = line.split()
                want[int(ino, 0)] = want.get(int(ino, 0), 0) | int(fl, 0)
        with open(argv[2], 'r+b') as f:
            c = av.Container(f)
            v = c.block(c.volumes()[int(argv[3])]['block'])
            omap = c.block(struct.unpack_from('<Q', v, 128)[0])
            vol_tree = struct.unpack_from('<Q', omap, 48)[0]
            root = c.lookup(vol_tree, struct.unpack_from('<Q', v, 136)[0])
            from_list(c, f, int(argv[3]), vol_tree, root, want)
            f.flush()
            os.fsync(f.fileno())
        return
    dirs = argv[:1] == ['--dirs']
    if dirs:
        argv = argv[1:]
    if len(argv) < (3 if dirs else 4) or (dirs and len(argv) != 3):
        sys.exit('usage: apfs-inode-flags.py IMAGE VOLUME FLAGS INODE...\n'
                 '       apfs-inode-flags.py --dirs IMAGE VOLUME FLAGS\n'
                 '       apfs-inode-flags.py --from LIST IMAGE VOLUME')
    path, vol, flags, inos = argv[0], int(argv[1]), int(argv[2], 0), [int(x, 0) for x in argv[3:]]
    with open(path, 'r+b') as f:
        c = av.Container(f)
        vols = c.volumes()
        v = c.block(vols[vol]['block'])
        omap = c.block(struct.unpack_from('<Q', v, 128)[0])          # apfs_omap_oid (physical)
        vol_tree = struct.unpack_from('<Q', omap, 48)[0]
        # the volume's object map is looked up with the container's newest xid, as for the volume superblocks
        root = c.lookup(vol_tree, struct.unpack_from('<Q', v, 136)[0])   # apfs_root_tree_oid (virtual)
        if dirs:
            dirs_internal_flags(c, f, vol, vol_tree, root, flags)
        for ino in inos:
            found = find_inode(c, vol_tree, root, ino)
            if not found:
                sys.exit('inode %#x not found in volume %d' % (ino, vol))
            addr, voff = found
            n = bytearray(c.block(addr))
            if not av.valid(bytes(n)):
                sys.exit('bad checksum in catalog node %d' % addr)
            old = struct.unpack_from('<I', n, voff + 68)[0]
            struct.pack_into('<I', n, voff + 68, old | flags)
            write_node(c, f, addr, n)
            print('volume %d inode %#x: bsd_flags %#x -> %#x' % (vol, ino, old, old | flags))
        f.flush()
        os.fsync(f.fileno())


if __name__ == '__main__':
    main(sys.argv[1:])
