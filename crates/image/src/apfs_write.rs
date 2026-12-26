// SPDX-License-Identifier: GPL-2.0-only
//! Fields of one volume's catalog records written in an unmounted APFS container (`beringia image inode-flags`,
//! `image xattr-flags`; were tools/disk/apfs-inode-flags.py and apfs-xattr-flags.py): the image builder sets what
//! linux-apfs-rw cannot (tools/disk/build-native.sh). Each walk goes over the catalog B-tree's leaves once, changes
//! only the named fields, recomputes each changed node's Fletcher-64 checksum and writes it back in place; nothing
//! else of the container changes. Never on a mounted container, never on the golden image. Offsets are Apple's APFS
//! Reference's (btree_node_phys_t, j_inode_val_t, j_xattr_key_t, j_xattr_val_t, apfs_superblock_t).
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use crate::apfs::{fletcher64, open, u16_at, u32_at, u64_at, valid, Reader};

const TYPE_INODE: u64 = 3;
const TYPE_XATTR: u64 = 4;
const S_IFMT: u16 = 0o170000;
const S_IFDIR: u16 = 0o040000;
/// j_inode_val_t: internal_flags (u64) and bsd_flags (u32), and mode (u16).
const INTERNAL_FLAGS: usize = 48;
const BSD_FLAGS: usize = 68;
const MODE: usize = 80;

/// One record of a node: (key offset, key length, value offset) in the node.
fn records(n: &[u8], bs: usize) -> Vec<(usize, usize, usize)> {
    let (flags, nkeys) = (u16_at(n, 32), u32_at(n, 36) as usize);
    let kstart = 56 + u16_at(n, 42) as usize;
    let vend = bs - if flags & 1 != 0 { 40 } else { 0 }; // a root node ends with the tree's info
    (0..nkeys.min(n.len() / 8))
        .map(|i| {
            let t = 56 + 8 * i;
            (
                kstart + u16_at(n, t) as usize,
                u16_at(n, t + 2) as usize,
                vend.wrapping_sub(u16_at(n, t + 4) as usize),
            )
        })
        .collect()
}

/// One volume's catalog, opened for writing: its object map's B-tree and its catalog's root node.
struct Catalog {
    r: Reader,
    xid: u64,
    vol: usize,
    omap_tree: u64,
    root: u64,
}

impl Catalog {
    /// Volume `vol` (its place among the container's volumes, as `beringia image volumes` lists them).
    fn open(path: &Path, vol: usize) -> Result<Catalog, String> {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let (mut r, c) = open(f)?;
        let v = c
            .volumes
            .get(vol)
            .ok_or_else(|| format!("no volume {vol} (the container has {})", c.volumes.len()))?;
        let sb = r.block(v.block)?;
        let omap = r.block(u64_at(&sb, 128))?; // apfs_omap_oid (physical)
        let omap_tree = u64_at(&omap, 48);
        // the volume's object map is looked up with the container's newest xid, as for the volume superblocks
        let root = r
            .lookup(omap_tree, u64_at(&sb, 136), c.xid, 0)? // apfs_root_tree_oid (virtual)
            .ok_or_else(|| format!("no catalog root for volume {vol}"))?;
        Ok(Catalog {
            r,
            xid: c.xid,
            vol,
            omap_tree,
            root,
        })
    }

    /// The block numbers of every leaf of the catalog under node `addr`.
    fn leaves(&mut self, addr: u64, depth: u32, out: &mut Vec<u64>) -> Result<(), String> {
        if depth > 16 {
            return Err("the catalog's B-tree is deeper than 16 levels".into());
        }
        let n = self.r.block(addr)?;
        if u16_at(&n, 34) == 0 {
            out.push(addr);
            return Ok(());
        }
        let bs = self.r.bs as usize;
        for (_, _, v) in records(&n, bs) {
            let child = u64_at(&n, v); // a virtual oid: through the volume's object map
            let pa = self
                .r
                .lookup(self.omap_tree, child, self.xid, 0)?
                .ok_or_else(|| format!("catalog node {child} is not in the volume's object map"))?;
            self.leaves(pa, depth + 1, out)?;
        }
        Ok(())
    }

    /// Every leaf, checked, with `edit` called on it; the nodes it changed (it returns true), checksums recomputed.
    fn walk(&mut self, mut edit: impl FnMut(&mut [u8], usize) -> bool) -> Result<Vec<(u64, Vec<u8>)>, String> {
        let mut leaves = Vec::new();
        self.leaves(self.root, 0, &mut leaves)?;
        let bs = self.r.bs as usize;
        let mut changed = Vec::new();
        for addr in leaves {
            let mut n = self.r.block(addr)?;
            if !valid(&n) {
                return Err(format!("bad checksum in catalog node {addr}"));
            }
            if edit(&mut n, bs) {
                let sum = fletcher64(&n);
                n[..8].copy_from_slice(&sum.to_le_bytes());
                changed.push((addr, n));
            }
        }
        Ok(changed)
    }

    fn write(&mut self, nodes: &[(u64, Vec<u8>)]) -> Result<(), String> {
        let f: &mut File = &mut self.r.f;
        for (addr, n) in nodes {
            f.seek(SeekFrom::Start(addr * self.r.bs))
                .and_then(|_| f.write_all(n))
                .map_err(|e| format!("block {addr}: {e}"))?;
        }
        f.sync_all().map_err(|e| e.to_string())
    }
}

fn key_type(n: &[u8], k: usize) -> (u64, u64) {
    let oid_type = u64_at(n, k);
    (oid_type & 0x0fff_ffff_ffff_ffff, oid_type >> 60)
}

/// OR each listed inode's own flags into its bsd_flags (`beringia image extract --flags` lists them: hundreds of
/// thousands on the native System volume), each node written at most once; if any listed inode is not in the volume,
/// nothing is written.
pub fn inode_flags_from(path: &Path, vol: usize, want: &BTreeMap<u64, u32>) -> Result<String, String> {
    let mut c = Catalog::open(path, vol)?;
    let mut found = BTreeSet::new();
    let nodes = c.walk(|n, bs| {
        let mut dirty = false;
        for (k, _, v) in records(n, bs) {
            let (ino, t) = key_type(n, k);
            let Some(&fl) = want.get(&ino).filter(|_| t == TYPE_INODE) else {
                continue;
            };
            found.insert(ino);
            let old = u32_at(n, v + BSD_FLAGS);
            if old | fl != old {
                n[v + BSD_FLAGS..v + BSD_FLAGS + 4].copy_from_slice(&(old | fl).to_le_bytes());
                dirty = true;
            }
        }
        dirty
    })?;
    let missing: Vec<u64> = want.keys().filter(|i| !found.contains(i)).copied().collect();
    if !missing.is_empty() {
        return Err(format!(
            "{} inode(s) not found in volume {}, nothing written: {:?}",
            missing.len(),
            c.vol,
            &missing[..missing.len().min(20)]
        ));
    }
    c.write(&nodes)?;
    Ok(format!(
        "volume {}: bsd_flags set on {} of {} inodes ({} nodes written)",
        c.vol,
        found.len(),
        want.len(),
        nodes.len()
    ))
}

/// "INODE FLAGS" lines (`beringia image extract --flags`), numbers decimal or 0x hex; flags of one inode ORed.
pub fn parse_flag_list(text: &str) -> Result<BTreeMap<u64, u32>, String> {
    let num = |s: &str| match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16),
        None => s.parse(),
    };
    let mut want = BTreeMap::new();
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let w: Vec<&str> = l.split_whitespace().collect();
        let bad = || format!("line {}: {l:?} is not INODE FLAGS", i + 1);
        let [ino, fl] = w[..] else { return Err(bad()) };
        let (ino, fl) = (num(ino).map_err(|_| bad())?, num(fl).map_err(|_| bad())?);
        let fl = u32::try_from(fl).map_err(|_| bad())?;
        *want.entry(ino).or_insert(0) |= fl;
    }
    Ok(want)
}

/// OR `flags` into the internal_flags of every directory inode (INODE_NO_RSRC_FORK, 0x8000: Apple's fsck_apfs wants it
/// on every directory; mkapfs leaves it off the root and private directories).
pub fn dirs_internal_flags(path: &Path, vol: usize, flags: u64) -> Result<String, String> {
    let mut c = Catalog::open(path, vol)?;
    let (mut dirs, mut set) = (0, 0);
    let nodes = c.walk(|n, bs| {
        let mut dirty = false;
        for (k, _, v) in records(n, bs) {
            if key_type(n, k).1 != TYPE_INODE || u16_at(n, v + MODE) & S_IFMT != S_IFDIR {
                continue;
            }
            dirs += 1;
            let old = u64_at(n, v + INTERNAL_FLAGS);
            if old & flags != flags {
                n[v + INTERNAL_FLAGS..v + INTERNAL_FLAGS + 8].copy_from_slice(&(old | flags).to_le_bytes());
                set += 1;
                dirty = true;
            }
        }
        dirty
    })?;
    c.write(&nodes)?;
    Ok(format!(
        "volume {}: internal_flags {flags:#x} set on {set} of {dirs} directories",
        c.vol
    ))
}

/// OR `flags` into the flags word of every extended attribute record named `name` (j_xattr_val_t): linux-apfs-rw
/// writes an inline attribute with DATA_EMBEDDED (0x2) only, and the firmlink attribute is the file system's own
/// (FILE_SYSTEM_OWNED, 0x4, as com.apple.fs.symlink has it; with 0x2 alone Finder's GetFirmlinks resolved all 18 to
/// ENOENT, run 20261203-152123).
pub fn xattr_flags(path: &Path, vol: usize, name: &str, flags: u16) -> Result<String, String> {
    let mut c = Catalog::open(path, vol)?;
    let (mut seen, mut set) = (0, 0);
    let nodes = c.walk(|n, bs| {
        let mut dirty = false;
        for (k, _, v) in records(n, bs) {
            if key_type(n, k).1 != TYPE_XATTR {
                continue;
            }
            let nl = u16_at(n, k + 8) as usize;
            let Some(raw) = n.get(k + 10..k + 10 + nl) else {
                continue;
            };
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            if &raw[..end] != name.as_bytes() {
                continue;
            }
            seen += 1;
            let old = u16_at(n, v);
            if old & flags != flags {
                n[v..v + 2].copy_from_slice(&(old | flags).to_le_bytes());
                set += 1;
                dirty = true;
            }
        }
        dirty
    })?;
    c.write(&nodes)?;
    Ok(format!(
        "volume {}: {name} flags {flags:#x} set on {set} of {seen} records",
        c.vol
    ))
}

/// Clear `mask` bits from the flags word of every extended attribute record named `name` (`j_xattr_val_t`).
///
/// Apple's `apfs.kext` `_handle_firmlink_ctl(SET)` writes `com.apple.fs.firmlink` with `XATTR_DATA_EMBEDDED` (`0x2`)
/// only — never `XATTR_FILE_SYSTEM_OWNED` (`0x4`). When `0x4` is erroneously set, `apfs.kext`'s own
/// `_handle_firmlink_ctl(CLEAR)` calls `fs_remove_xattr(..., allow_fs_owned=0)` which returns `EINVAL`, aborting
/// Apple `UpdateBrainService`'s `[LPStaticAPFSVolume eraseVolumeWithError:]` during native macOS Software Updates.
pub fn clear_xattr_flags(path: &Path, vol: usize, name: &str, mask: u16) -> Result<String, String> {
    let mut c = Catalog::open(path, vol)?;
    let (mut seen, mut cleared) = (0, 0);
    let nodes = c.walk(|n, bs| {
        let mut dirty = false;
        for (k, _, v) in records(n, bs) {
            if key_type(n, k).1 != TYPE_XATTR {
                continue;
            }
            let nl = u16_at(n, k + 8) as usize;
            let Some(raw) = n.get(k + 10..k + 10 + nl) else {
                continue;
            };
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            if &raw[..end] != name.as_bytes() {
                continue;
            }
            seen += 1;
            let old = u16_at(n, v);
            let next = old & !mask;
            if next != old {
                n[v..v + 2].copy_from_slice(&next.to_le_bytes());
                cleared += 1;
                dirty = true;
            }
        }
        dirty
    })?;
    c.write(&nodes)?;
    Ok(format!(
        "volume {}: {name} flags {mask:#x} cleared on {cleared} of {seen} records",
        c.vol
    ))
}

/// Normalize hidden `private-dir` (inode 3) mode from Linux `mkapfs`'s `0o40755` to Apple `newfs_apfs`'s `0o40644`.
///
/// Apple's `apfs_sealvolume` hashes inode 3 into the Sealed System Volume Merkle root hash, and neither
/// `UpdateBrainService` nor `mtree` ever touches inode 3. Matching Apple's `0o40644` mode makes Beringia APFS System
/// volumes produce bit-exact Apple SSV root hashes during native macOS Software Updates.
pub fn fix_private_dir_mode(path: &Path, vol: usize) -> Result<String, String> {
    const PRIV_DIR_INO_NUM: u64 = 3;
    const MKAPFS_MODE: u16 = 0o40755;
    const APPLE_MODE: u16 = 0o40644;
    let mut c = Catalog::open(path, vol)?;
    let mut changed = false;
    let mut seen_mode = None;
    let nodes = c.walk(|n, bs| {
        let mut dirty = false;
        for (k, _, v) in records(n, bs) {
            if key_type(n, k) != (PRIV_DIR_INO_NUM, TYPE_INODE) {
                continue;
            }
            let old = u16_at(n, v + MODE);
            seen_mode = Some(old);
            if old == MKAPFS_MODE {
                n[v + MODE..v + MODE + 2].copy_from_slice(&APPLE_MODE.to_le_bytes());
                changed = true;
                dirty = true;
            }
        }
        dirty
    })?;
    c.write(&nodes)?;
    Ok(if changed {
        format!(
            "volume {}: private-dir (inode 3) mode {:#o} -> {:#o} ({} node written)",
            c.vol,
            MKAPFS_MODE,
            APPLE_MODE,
            nodes.len()
        )
    } else {
        format!(
            "volume {}: private-dir (inode 3) mode already {} (unchanged)",
            c.vol,
            seen_mode.map_or_else(|| "missing".into(), |m| format!("{m:#o}"))
        )
    })
}

/// If APFS volume `vol` is a Sealed System Volume (`APFS_INCOMPAT_SEALED_VOLUME = 0x20`) whose `apfs_root_to_xid`
/// (superblock offset 968) was cleared to `0` (as Apple's `ramrod` `macos_clear_root_snapshot` does at the end of a
/// native Software Update), point `apfs_root_to_xid` at the newest `com.apple.os.update-<64HEX>` snapshot in
/// `apfs_snap_meta_tree_oid` and recompute the volume superblock's Fletcher-64 checksum.
///
/// Returns `Ok(Some((snap_xid, root_hash_lower_hex, updated)))` when a `com.apple.os.update-<64HEX>` snapshot exists
/// on a sealed volume, or `Ok(None)` if the volume is unsealed or has no sealed update snapshot.
pub fn ensure_sealed_root_snapshot_xid(path: &Path, vol: usize) -> Result<Option<(u64, String, bool)>, String> {
    const APFS_INCOMPAT_SEALED_VOLUME: u64 = 0x20;
    const APFS_ROOT_TO_XID_OFF: usize = 968;
    const APFS_SNAP_META_OID_OFF: usize = 152;
    const TYPE_SNAP_NAME: u64 = 11;
    const PREFIX: &str = "com.apple.os.update-";

    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let (mut r, c) = open(f)?;
    let v = c
        .volumes
        .get(vol)
        .ok_or_else(|| format!("no volume {vol} (the container has {})", c.volumes.len()))?;
    let mut sb = r.block(v.block)?;
    if !valid(&sb) {
        return Err(format!("bad checksum in volume {vol} superblock {}", v.block));
    }
    let incompat = u64_at(&sb, 56);
    if incompat & APFS_INCOMPAT_SEALED_VOLUME == 0 {
        return Ok(None);
    }
    let snap_tree_oid = u64_at(&sb, APFS_SNAP_META_OID_OFF);
    if snap_tree_oid == 0 {
        return Ok(None);
    }

    // Walk the physical snap_meta_tree B-tree leaves to locate the newest `com.apple.os.update-<64HEX>` snapshot.
    fn collect_snap_leaves(r: &mut Reader, addr: u64, depth: u32, out: &mut Vec<u64>) -> Result<(), String> {
        if depth > 16 {
            return Err("snap_meta_tree deeper than 16 levels".into());
        }
        let n = r.block(addr)?;
        if u16_at(&n, 34) == 0 {
            out.push(addr);
            return Ok(());
        }
        let bs = r.bs as usize;
        for (_, _, v_off) in records(&n, bs) {
            let child_pa = u64_at(&n, v_off);
            if child_pa != 0 {
                collect_snap_leaves(r, child_pa, depth + 1, out)?;
            }
        }
        Ok(())
    }

    let mut leaves = Vec::new();
    collect_snap_leaves(&mut r, snap_tree_oid, 0, &mut leaves)?;
    let bs = r.bs as usize;
    let mut best: Option<(u64, String)> = None;
    for leaf_addr in leaves {
        let n = r.block(leaf_addr)?;
        for (k, kl, v_off) in records(&n, bs) {
            if kl < 10 || k + kl > n.len() || v_off + 8 > n.len() {
                continue;
            }
            if key_type(&n, k).1 != TYPE_SNAP_NAME {
                continue;
            }
            let nlen = u16_at(&n, k + 8) as usize;
            let Some(raw_name) = n.get(k + 10..k + 10 + nlen) else {
                continue;
            };
            let end = raw_name.iter().position(|&b| b == 0).unwrap_or(raw_name.len());
            let Ok(name) = std::str::from_utf8(&raw_name[..end]) else {
                continue;
            };
            let Some(hex_part) = name.strip_prefix(PREFIX) else {
                continue;
            };
            if hex_part.len() != 64 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let sxid = u64_at(&n, v_off);
            if best.as_ref().is_none_or(|(bx, _)| sxid > *bx) {
                best = Some((sxid, hex_part.to_ascii_lowercase()));
            }
        }
    }

    let Some((sxid, hash)) = best else {
        return Ok(None);
    };
    let cur = u64_at(&sb, APFS_ROOT_TO_XID_OFF);
    if cur == sxid {
        return Ok(Some((sxid, hash, false)));
    }
    if cur != 0 {
        // Keep an already-blessed non-zero root snapshot xid (e.g. `com.apple.bless.*`), only updating when cleared.
        return Ok(Some((cur, hash, false)));
    }
    sb[APFS_ROOT_TO_XID_OFF..APFS_ROOT_TO_XID_OFF + 8].copy_from_slice(&sxid.to_le_bytes());
    let sum = fletcher64(&sb);
    sb[..8].copy_from_slice(&sum.to_le_bytes());
    let f: &mut File = &mut r.f;
    f.seek(SeekFrom::Start(v.block * r.bs))
        .and_then(|_| f.write_all(&sb))
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("write vol {vol} superblock {}: {e}", v.block))?;
    Ok(Some((sxid, hash, true)))
}

/// The bsd_flags and internal_flags of inode `ino` in volume `vol`, if the catalog has it (for checks).
pub fn inode_fields(path: &Path, vol: usize, ino: u64) -> Result<Option<(u32, u64)>, String> {
    let mut c = Catalog::open(path, vol)?;
    let mut got = None;
    c.walk(|n, bs| {
        for (k, _, v) in records(n, bs) {
            if key_type(n, k) == (ino, TYPE_INODE) {
                got = Some((u32_at(n, v + BSD_FLAGS), u64_at(n, v + INTERNAL_FLAGS)));
            }
        }
        false
    })?;
    Ok(got)
}

/// The POSIX mode (`j_inode_val_t.mode`) of inode `ino` in volume `vol`, if present (for checks).
pub fn inode_mode(path: &Path, vol: usize, ino: u64) -> Result<Option<u16>, String> {
    let mut c = Catalog::open(path, vol)?;
    let mut got = None;
    c.walk(|n, bs| {
        for (k, _, v) in records(n, bs) {
            if key_type(n, k) == (ino, TYPE_INODE) {
                got = Some(u16_at(n, v + MODE));
            }
        }
        false
    })?;
    Ok(got)
}

/// The paths an update's firmlinks_payload (an Apple Archive) makes firmlinks, each with a leading /: each entry's PAT
/// field is "PATP", a little-endian 16-bit length and the path. A Mac's System volume has exactly these (17 in 25A353;
/// the system's /usr/share/firmlinks lists /AppleInternal too, which the update does not make: docs/research/
/// 2026-12-12-image-audit.md, section 3, row 4). Was tools/disk/firmlinks-payload.py.
pub fn firmlink_paths(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = data[i..].windows(4).position(|w| w == b"PATP") {
        let at = i + p;
        if at + 6 > data.len() {
            break;
        }
        let n = u16::from_le_bytes([data[at + 4], data[at + 5]]) as usize;
        if let Some(name) = data.get(at + 6..at + 6 + n) {
            if n > 0 && !name.contains(&0) {
                out.push(format!("/{}", String::from_utf8_lossy(name)));
            }
        }
        i = at + 6 + n;
        if i >= data.len() {
            break;
        }
    }
    out
}
