#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""List the volumes of an APFS container image or device: name, role, volume group, features (read-only).

    apfs-volumes.py [--json] IMAGE
    apfs-volumes.py --require ROLE[,ROLE...] IMAGE
    apfs-volumes.py --boot-group IMAGE
    apfs-volumes.py --at ROLE[,ROLE...] IMAGE

--require prints nothing and exits 0 when the container has a volume of each ROLE (role names as listed: system,
data, preboot, vm, ...), and otherwise exits 1 with what is missing and what the volumes are: scripts/run/disk-copy.sh
refuses a golden image without a Preboot volume this way.

--at prints nothing and exits 0 when the container's first slots hold volumes of these roles in this order (slot N is
the volume linux-apfs-rw mounts with vol=N: nx_fs_oid[N], build/stock-apfs-v0.3.22/super.c:619), and otherwise exits 1
with the slot that differs: tools/disk/build-native.sh --update writes System, Data and Preboot by slot, and must not
empty a Data volume it took for the System one.

--boot-group prints the UUID of the volume group of the container's one system volume and nothing else: what the
booter of a Mac names in /chosen as boot-uuid, and scripts/run/boot.sh hands to the loader. A container with no system
volume, with several, or with one that is in no volume group has no such UUID: exit 1 with the reason.

Reads the container superblock of the newest valid checkpoint, the container's object map, and each volume's
superblock, and checks their Fletcher-64 checksums, without mounting anything: for the golden image (chattr +i), a
run's disk, or a container that tools/disk/build-apfsprogs.sh's mkapfs made (docs/adr/0011-apfs-container-image.md).
A volume is in the volume group when it has APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE; its next_obj_id shows which inode
number space its new files get (a system volume in a group: from 0x0FFFFFFF00000000, the group's
system space; a data volume: from 16).
"""
import json
import struct
import sys

ROLES = {0: 'none', 1: 'system', 2: 'user', 4: 'recovery', 8: 'vm', 0x10: 'preboot', 0x20: 'installer',
         0x40: 'data', 0x80: 'baseband', 0xc0: 'update', 0x100: 'xart', 0x140: 'hardware', 0x180: 'backup',
         0x240: 'enterprise', 0x2c0: 'prelogin'}
VOLGRP = 0x10                      # APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE


def fletcher64(block):
    s1 = s2 = 0
    for (w,) in struct.iter_unpack('<I', block[8:]):
        s1 = (s1 + w) % 0xffffffff
        s2 = (s2 + s1) % 0xffffffff
    c1 = 0xffffffff - ((s1 + s2) % 0xffffffff)
    c2 = 0xffffffff - ((s1 + c1) % 0xffffffff)
    return (c2 << 32) | c1


def valid(block):
    return fletcher64(block) == struct.unpack_from('<Q', block, 0)[0]


def uuid(b):
    h = b.hex()
    return '%s-%s-%s-%s-%s' % (h[:8], h[8:12], h[12:16], h[16:20], h[20:])


class Container:
    def __init__(self, f):
        self.f = f
        b0 = self.block(0, 4096)
        if b0[32:36] != b'NXSB':
            raise SystemExit('not an APFS container (no NXSB in block 0)')
        self.bs = struct.unpack_from('<I', b0, 36)[0]
        # the newest valid container superblock in the checkpoint descriptor area (block 0 may be older)
        best = (struct.unpack_from('<Q', b0, 16)[0], b0)
        base = struct.unpack_from('<Q', b0, 112)[0]
        nblk = struct.unpack_from('<I', b0, 104)[0] & 0x7fffffff
        for i in range(nblk):
            b = self.block(base + i)
            if b[32:36] == b'NXSB' and valid(b) and struct.unpack_from('<Q', b, 16)[0] > best[0]:
                best = (struct.unpack_from('<Q', b, 16)[0], b)
        self.xid, self.sb = best
        omap = self.block(struct.unpack_from('<Q', self.sb, 160)[0])
        self.omap_tree = struct.unpack_from('<Q', omap, 48)[0]

    def block(self, n, bs=None):
        bs = bs or self.bs
        self.f.seek(n * bs)
        return self.f.read(bs)

    def lookup(self, addr, oid):
        """The physical address of virtual object OID in the object map's B-tree, newest xid not past ours."""
        n = self.block(addr)
        flags, level, nkeys = struct.unpack_from('<HHI', n, 32)
        kstart = 56 + struct.unpack_from('<H', n, 42)[0]
        vend = self.bs - (40 if flags & 1 else 0)          # a root node ends with the tree's info
        found = None
        for i in range(nkeys):
            if flags & 4:                                    # fixed-size keys and values (object maps)
                k_off, v_off = struct.unpack_from('<HH', n, 56 + 4 * i)
            else:
                k_off, _, v_off, _ = struct.unpack_from('<HHHH', n, 56 + 8 * i)
            k_oid, k_xid = struct.unpack_from('<QQ', n, kstart + k_off)
            v = vend - v_off
            if level == 0:
                if k_oid == oid and k_xid <= self.xid and (found is None or k_xid > found[0]):
                    found = (k_xid, struct.unpack_from('<Q', n, v + 8)[0])
            elif k_oid <= oid:
                found = struct.unpack_from('<Q', n, v)[0]
        if level:
            return self.lookup(found, oid) if found is not None else None
        return found[1] if found else None

    def volumes(self):
        out = []
        for slot, oid in ((s, o) for s, o in enumerate(struct.unpack_from('<100Q', self.sb, 184)) if o):
            pa = self.lookup(self.omap_tree, oid)
            if pa is None:
                raise SystemExit('volume oid %d is not in the object map' % oid)
            v = self.block(pa)
            if v[32:36] != b'APSB' or not valid(v):
                raise SystemExit('bad volume superblock at block %d' % pa)
            role = struct.unpack_from('<H', v, 964)[0]
            features = struct.unpack_from('<Q', v, 40)[0]
            group = v[1008:1024]
            out.append({
                'name': v[704:960].split(b'\0')[0].decode('utf-8', 'replace'),
                'index': struct.unpack_from('<I', v, 36)[0], 'slot': slot,
                'oid': oid, 'block': pa,
                'role': role, 'role_name': ROLES.get(role, 'unknown'),
                'features': features, 'in_group': bool(features & VOLGRP),
                'group': None if group == bytes(16) else uuid(group),
                'uuid': uuid(v[240:256]),
                'next_obj_id': struct.unpack_from('<Q', v, 176)[0],
                'files': struct.unpack_from('<Q', v, 184)[0],
                'directories': struct.unpack_from('<Q', v, 192)[0],
            })
        return out


def missing_roles(vols, roles):
    """The ROLES (role names) that no volume of VOLS, as volumes() lists them, has."""
    have = {v['role_name'] for v in vols}
    return [r for r in roles if r not in have]


def roles_at(vols, roles):
    """None when slot i of the container holds a volume of roles[i] for each i; else what differs."""
    by_slot = {v['slot']: v for v in vols}
    for i, want in enumerate(roles):
        v = by_slot.get(i)
        if v is None or v['role_name'] != want:
            have = 'no volume' if v is None else '%r (%s)' % (v['name'], v['role_name'])
            return 'slot %d holds %s, not a %s volume' % (i, have, want)
    return None


def boot_group(vols):
    """(UUID, None) of the volume group a Mac's booter names for the container whose volumes are VOLS, as volumes()
    lists them: the group of its one system volume. (None, why) when there is no such group."""
    systems = [v for v in vols if v['role_name'] == 'system']
    if not systems:
        return None, 'no system volume'
    if len(systems) > 1:
        return None, '%d system volumes' % len(systems)
    if not systems[0].get('group'):
        return None, 'the system volume %r is in no volume group' % systems[0]['name']
    return systems[0]['group'], None


def main(argv):
    as_json = bool(argv) and argv[0] == '--json'
    boot = bool(argv) and argv[0] == '--boot-group'
    if as_json or boot:
        argv = argv[1:]
    require = at = None
    if len(argv) == 3 and argv[0] == '--require':
        require, argv = argv[1].split(','), argv[2:]
    elif len(argv) == 3 and argv[0] == '--at':
        at, argv = argv[1].split(','), argv[2:]
    if len(argv) != 1:
        sys.exit('usage: apfs-volumes.py [--json] IMAGE | --require ROLE[,ROLE...] IMAGE | --at ROLE[,ROLE...] IMAGE'
                 ' | --boot-group IMAGE')
    with open(argv[0], 'rb') as f:
        c = Container(f)
        vols = c.volumes()
    if require is not None:
        missing = missing_roles(vols, require)
        if missing:
            sys.exit('%s: no %s volume (its volumes: %s)' % (
                argv[0], ', '.join(missing),
                ', '.join('%r %s' % (v['name'], v['role_name']) for v in vols) or 'none'))
        return
    if at is not None:
        why = roles_at(vols, at)
        if why:
            sys.exit('%s: %s' % (argv[0], why))
        return
    if boot:
        group, why = boot_group(vols)
        if group is None:
            sys.exit('%s: %s' % (argv[0], why))
        print(group)
        return
    if as_json:
        print(json.dumps({'xid': c.xid, 'block_size': c.bs, 'volumes': vols}, indent=1))
        return
    print('container: xid %d, block size %d, %d volume(s)' % (c.xid, c.bs, len(vols)))
    for v in vols:
        print('  %d %-24r role %-8s %s next_obj_id %#x files %d dirs %d' % (
            v['index'], v['name'], v['role_name'], ('group ' + v['group']) if v['in_group'] else 'no group',
            v['next_obj_id'], v['files'], v['directories']))


if __name__ == '__main__':
    main(sys.argv[1:])
