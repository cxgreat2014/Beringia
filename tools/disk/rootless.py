#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""SIP's file protection on a macOS System volume, as the volume's own rootless.conf gives it.

    rootless.py xattrs CONF ROOT                      the com.apple.rootless attributes, on a mounted volume (root)
    rootless.py flags CONF IMAGE VOLUME               SF_RESTRICTED on each inode CONF protects (unmounted image, root)
    rootless.py check CONF IMAGE VOLUME [PATH...]     read only: both are as CONF says (exit 1 if not); PATHs' flags

CONF is the volume's /System/Library/Sandbox/rootless.conf. Each line is "CLASS<TAB>PATH": CLASS `*` exempts PATH, an
empty CLASS protects it, and any other CLASS protects it for the holders of that storage class. An entry covers PATH
and everything below it, unless a more specific entry says otherwise; "PATH/*" covers what is below PATH but not PATH
itself. A path no entry covers is not protected.

What macOS has on such a volume, and what this tool writes:
- SF_RESTRICTED (0x00080000, the BSD flag) on every inode the configuration protects. With SIP's file system protection
  on (CSR_ALLOW_UNRESTRICTED_FS clear), XNU maps a dyld shared cache file and a pageable or auxiliary kernel collection
  only if it has this flag (xnu-12377.1.9 bsd/vm/vm_unix.c:1436-1469, libkern/c++/OSKext.cpp:13558-13579).
- The attribute com.apple.rootless, whose value is the entry's CLASS (empty for none), on the inode each protecting
  entry names: PATH itself, or each entry directly in PATH for "PATH/*".
Both are what 25A353's own files carry (docs/research/2026-12-07-system-image-root-fix.md, section 9): the rule above
gives the flag Apple's system payload (FLG) records for 213 938 of its 213 939 entries, and all of the OS and App
cryptex images' 7 651 and 3 205; the attributes are where that payload has its 752 but one. The one is
/System/Library/Templates/Data/usr, which Apple flags although the configuration exempts the template tree.

`xattrs` writes through linux-apfs-rw's osx. prefix, as an inline value (DATA_EMBEDDED, the record Apple's images
have); `flags` changes only the bsd_flags of inode records in an unmounted image, as tools/disk/apfs-inode-flags.py
does, and recomputes each changed node's checksum. `check` reads the catalog: every inode's SF_RESTRICTED and every
com.apple.rootless record must be what CONF says; `tools/disk/build-container.sh` runs it on the image it built.
"""
import collections
import importlib.util
import os
import struct
import sys

here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('apfs_inode_flags', os.path.join(here, 'apfs-inode-flags.py'))
aif = importlib.util.module_from_spec(spec)
spec.loader.exec_module(aif)
av = aif.av

SF_RESTRICTED = 0x00080000
XATTR = 'com.apple.rootless'
TYPE_INODE, TYPE_XATTR, TYPE_DREC = 3, 4, 9
ROOT_INO = 2
INCOMPAT_CASE_INSENSITIVE, INCOMPAT_SEALED, INCOMPAT_NORM_INSENSITIVE = 0x1, 0x20, 0x8
XATTR_DATA_EMBEDDED = 0x2
S_IFMT, S_IFDIR = 0o170000, 0o040000


class Conf:
    """rootless.conf: exact[PATH] and contents[PATH] (the "PATH/*" lines), each a CLASS."""

    def __init__(self, text):
        self.exact, self.contents = {}, {}
        for line in text.splitlines():
            if not line.strip() or line.lstrip().startswith('#'):
                continue
            cls, _, path = line.partition('\t')
            cls, path = cls.strip(), path.strip()
            if not path.startswith('/'):
                raise ValueError('rootless.conf: no absolute path in %r' % line)
            if path.endswith('/*'):
                self.contents[path[:-2] or '/'] = cls
            else:
                self.exact[path.rstrip('/') or '/'] = cls

    def covering(self, path):
        """The CLASS of the most specific entry that covers absolute PATH, or None."""
        if path in self.exact:
            return self.exact[path]
        q = path
        while q != '/':
            q = q.rsplit('/', 1)[0] or '/'
            if q in self.contents:
                return self.contents[q]
            if q in self.exact:
                return self.exact[q]
        return None

    def protects(self, path):
        cls = self.covering(path)
        return cls is not None and cls != '*'

    def attributes(self, exists, listdir):
        """{path: CLASS}: the com.apple.rootless attributes on the paths EXISTS finds (LISTDIR lists a directory)."""
        out = {}
        for path, cls in self.exact.items():
            if cls != '*' and exists(path):
                out[path] = cls
        for path, cls in self.contents.items():
            if cls != '*' and exists(path):
                for name in listdir(path):
                    out[(path.rstrip('/') + '/' + name)] = cls
        return out


class Volume:
    """The catalog of one volume of an APFS image: every inode with its names, flags and com.apple.rootless value."""

    def __init__(self, f, vol):
        self.c = c = av.Container(f)
        vols = c.volumes()
        if vol >= len(vols):
            sys.exit('no volume %d (the container has %d)' % (vol, len(vols)))
        v = c.block(vols[vol]['block'])
        incompat = struct.unpack_from('<Q', v, 56)[0]
        self.sealed = bool(incompat & INCOMPAT_SEALED)
        hashed = bool(incompat & (INCOMPAT_CASE_INSENSITIVE | INCOMPAT_NORM_INSENSITIVE))
        omap = c.block(struct.unpack_from('<Q', v, 128)[0])          # apfs_omap_oid (physical)
        self.vol_tree = struct.unpack_from('<Q', omap, 48)[0]
        self.root_oid = struct.unpack_from('<Q', v, 136)[0]           # apfs_root_tree_oid (virtual)
        root = c.lookup(self.vol_tree, self.root_oid)
        if root is None:
            sys.exit('no catalog root for volume %d' % vol)
        self.inodes = {}                         # ino: [leaf block, value offset, bsd_flags, mode]
        self.children = collections.defaultdict(list)
        self.xattr = {}                          # ino: (record flags, value) of com.apple.rootless
        for addr in self._leaves(root):
            n = c.block(addr)
            for koff, klen, voff, vlen in aif.node_records(c, n):
                oid_type = struct.unpack_from('<Q', n, koff)[0]
                t, oid = oid_type >> 60, oid_type & 0x0fffffffffffffff
                if t == TYPE_INODE:
                    self.inodes[oid] = [addr, voff, struct.unpack_from('<I', n, voff + 68)[0],
                                        struct.unpack_from('<H', n, voff + 80)[0]]
                elif t == TYPE_DREC:
                    if hashed:                   # j_drec_hashed_key_t: name_len_and_hash, the length in its low 10 bits
                        nl, at = struct.unpack_from('<I', n, koff + 8)[0] & 0x3ff, koff + 12
                    else:                        # j_drec_key_t: name_len
                        nl, at = struct.unpack_from('<H', n, koff + 8)[0], koff + 10
                    name = n[at:at + nl].rstrip(b'\0').decode('utf-8', 'surrogateescape')
                    self.children[oid].append((name, struct.unpack_from('<Q', n, voff)[0]))
                elif t == TYPE_XATTR:
                    nl = struct.unpack_from('<H', n, koff + 8)[0]
                    if n[koff + 10:koff + 10 + nl].rstrip(b'\0').decode('utf-8', 'replace') == XATTR:
                        flags, ln = struct.unpack_from('<HH', n, voff)
                        self.xattr[oid] = (flags, bytes(n[voff + 4:voff + 4 + ln]))
        self.paths = collections.defaultdict(list)   # ino: its absolute paths
        self.ino_of = {'/': ROOT_INO}
        self.paths[ROOT_INO].append('/')
        stack = [(ROOT_INO, '')]
        while stack:
            ino, path = stack.pop()
            for name, child in self.children.get(ino, ()):
                p = path + '/' + name
                self.paths[child].append(p)
                self.ino_of[p] = child
                r = self.inodes.get(child)
                if r is not None and r[3] & S_IFMT == S_IFDIR:
                    stack.append((child, p))

    def _leaves(self, addr):
        n = self.c.block(addr)
        if struct.unpack_from('<H', n, 34)[0] == 0:
            yield addr
            return
        for koff, klen, voff, vlen in aif.node_records(self.c, n):
            child = struct.unpack_from('<Q', n, voff)[0]
            if self.sealed:                      # a sealed catalog counts its child ids from its root's oid
                child += self.root_oid           # (linux-apfs-rw 0.3.22 btree.c:43-51)
            pa = self.c.lookup(self.vol_tree, child)
            if pa is None:
                sys.exit('catalog node %#x is not in the object map' % child)
            yield from self._leaves(pa)

    def listdir(self, path):
        return [name for name, _ in self.children.get(self.ino_of[path], ())]

    def protected(self, conf):
        """The inodes CONF protects: any of an inode's names that it protects counts."""
        return {ino for ino, ps in self.paths.items() if ino in self.inodes and any(conf.protects(p) for p in ps)}


def differences(conf, vol):
    """What in VOL's catalog CONF does not say: lines, and the count of each kind."""
    out, count = [], collections.Counter()
    want = vol.protected(conf)
    for ino, (addr, voff, bsd, mode) in sorted(vol.inodes.items()):
        has = bool(bsd & SF_RESTRICTED)
        if has != (ino in want):
            kind = 'unflagged' if ino in want else 'flagged'
            count[kind] += 1
            if count[kind] <= 20:
                out.append('%s: %s (inode %#x, bsd_flags %#x)' % (
                    'protected without SF_RESTRICTED' if ino in want else 'SF_RESTRICTED but not protected',
                    (vol.paths.get(ino) or ['?'])[0], ino, bsd))
    attrs = conf.attributes(lambda p: p in vol.ino_of, vol.listdir)
    want_x = {vol.ino_of[p]: (p, cls) for p, cls in attrs.items()}
    for ino, (p, cls) in sorted(want_x.items()):
        got = vol.xattr.get(ino)
        if got is None or got[1] != cls.encode():
            count['attribute'] += 1
            if count['attribute'] <= 20:
                out.append('%s on %s: %r expected' % (XATTR, p, cls) + ('' if got is None else ', %r found' % got[1]))
        elif not got[0] & XATTR_DATA_EMBEDDED:
            count['attribute'] += 1
            out.append('%s on %s: record flags %#x, not an inline value' % (XATTR, p, got[0]))
    for ino in sorted(set(vol.xattr) - set(want_x)):
        count['extra attribute'] += 1
        if count['extra attribute'] <= 20:
            out.append('%s on %s, which no entry names' % (XATTR, (vol.paths.get(ino) or ['inode %#x' % ino])[0]))
    return out, count, len(want), len(want_x)


def cmd_xattrs(conf, root):
    def real(p):
        return os.path.join(root, p.lstrip('/'))
    attrs = conf.attributes(lambda p: os.path.lexists(real(p)), lambda p: sorted(os.listdir(real(p))))
    for p, cls in sorted(attrs.items()):
        os.setxattr(real(p), 'osx.' + XATTR, cls.encode(), follow_symlinks=False)
    print('%s set on %d entries (%d with a storage class)' % (XATTR, len(attrs), sum(1 for c in attrs.values() if c)))


def cmd_flags(conf, image, vol):
    with open(image, 'r+b') as f:
        v = Volume(f, vol)
        if v.sealed:
            sys.exit('volume %d is sealed: not changing it' % vol)
        want = v.protected(conf)
        byleaf = collections.defaultdict(list)
        for ino in want:
            addr, voff, bsd, mode = v.inodes[ino]
            if not bsd & SF_RESTRICTED:
                byleaf[addr].append(voff)
        for addr, offs in byleaf.items():
            n = bytearray(v.c.block(addr))
            if not av.valid(bytes(n)):
                sys.exit('bad checksum in catalog node %d' % addr)
            for voff in offs:
                struct.pack_into('<I', n, voff + 68, struct.unpack_from('<I', n, voff + 68)[0] | SF_RESTRICTED)
            aif.write_node(v.c, f, addr, n)
        f.flush()
        os.fsync(f.fileno())
    print('volume %d: SF_RESTRICTED set on %d of the %d protected inodes (%d inodes)' % (
        vol, sum(len(o) for o in byleaf.values()), len(want), len(v.inodes)))


def cmd_check(conf, image, vol, paths):
    with open(image, 'rb') as f:
        v = Volume(f, vol)
    out, count, nprot, nattr = differences(conf, v)
    for p in paths:
        ino = v.ino_of.get(p)
        if ino is None or ino not in v.inodes:
            print('%s: not in volume %d' % (p, vol))
            continue
        bsd = v.inodes[ino][2]
        x = v.xattr.get(ino)
        print('%s: inode %#x bsd_flags %#010x SF_RESTRICTED %s%s' % (
            p, ino, bsd, 'yes' if bsd & SF_RESTRICTED else 'no',
            '' if x is None else ', %s %r' % (XATTR, x[1].decode('utf-8', 'replace'))))
    for line in out:
        print(line)
    print('volume %d: %d inodes, %d protected, %d %s attributes; differences: %s' % (
        vol, len(v.inodes), nprot, nattr, XATTR, dict(count) or 'none'))
    return 1 if count else 0


def read_conf(path):
    with open(path, encoding='utf-8') as f:
        return Conf(f.read())


def main(argv):
    if len(argv) == 3 and argv[0] == 'xattrs':
        return cmd_xattrs(read_conf(argv[1]), argv[2])
    if len(argv) == 4 and argv[0] == 'flags':
        return cmd_flags(read_conf(argv[1]), argv[2], int(argv[3]))
    if len(argv) >= 4 and argv[0] == 'check':
        return cmd_check(read_conf(argv[1]), argv[2], int(argv[3]), argv[4:])
    sys.exit(__doc__.split('\n\n')[1])


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
