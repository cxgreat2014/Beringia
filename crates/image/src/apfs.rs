// SPDX-License-Identifier: GPL-2.0-only
//! The volumes of an APFS container image or device, read without mounting it (was tools/disk/apfs-volumes.py): the
//! container superblock of the newest valid checkpoint, the container's object map and each volume's superblock, with
//! their Fletcher-64 checksums. For the golden image (chattr +i), a run's disk, or a container mkapfs made
//! (tools/disk/build-apfsprogs.sh, docs/adr/0011-apfs-container-image.md). Offsets are Apple's APFS Reference's
//! (nx_superblock_t, omap_phys_t, btree_node_phys_t, apfs_superblock_t).
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::Serialize;

/// APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE: the volume is in a volume group (its new files take the group's inode space).
pub const VOLGRP_SYSTEM_INO_SPACE: u64 = 0x10;

/// The name of an APFS_VOL_ROLE_* value.
pub fn role_name(role: u16) -> &'static str {
    match role {
        0 => "none",
        1 => "system",
        2 => "user",
        4 => "recovery",
        8 => "vm",
        0x10 => "preboot",
        0x20 => "installer",
        0x40 => "data",
        0x80 => "baseband",
        0xc0 => "update",
        0x100 => "xart",
        0x140 => "hardware",
        0x180 => "backup",
        0x240 => "enterprise",
        0x2c0 => "prelogin",
        _ => "unknown",
    }
}

/// One volume, as its superblock says. `slot` is its place in the container's nx_fs_oid: linux-apfs-rw's vol=N.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Volume {
    pub name: String,
    pub index: u32,
    pub slot: usize,
    pub oid: u64,
    pub block: u64,
    pub role: u16,
    pub role_name: String,
    pub features: u64,
    pub in_group: bool,
    pub group: Option<String>,
    pub uuid: String,
    pub next_obj_id: u64,
    pub files: u64,
    pub directories: u64,
}

#[derive(Debug, Serialize)]
pub struct Container {
    pub xid: u64,
    pub block_size: u32,
    pub volumes: Vec<Volume>,
}

/// APFS's checksum of an object: Fletcher-64 over its 32-bit words after the checksum field.
pub fn fletcher64(block: &[u8]) -> u64 {
    const M: u64 = 0xffff_ffff;
    let (mut s1, mut s2) = (0u64, 0u64);
    for w in block[8..].as_chunks::<4>().0 {
        s1 = (s1 + u32::from_le_bytes(*w) as u64) % M;
        s2 = (s2 + s1) % M;
    }
    let c1 = M - ((s1 + s2) % M);
    let c2 = M - ((s1 + c1) % M);
    (c2 << 32) | c1
}

pub(crate) fn valid(block: &[u8]) -> bool {
    block.len() >= 8 && fletcher64(block) == u64_at(block, 0)
}

pub(crate) fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |s| u16::from_le_bytes(s.try_into().unwrap()))
}

pub(crate) fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

pub(crate) fn u64_at(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8).map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

fn uuid(b: &[u8]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

pub(crate) struct Reader {
    pub(crate) f: File,
    pub(crate) bs: u64,
}

impl Reader {
    pub(crate) fn block(&mut self, n: u64) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; self.bs as usize];
        let at = n
            .checked_mul(self.bs)
            .ok_or_else(|| format!("block {n} is past any disk"))?;
        self.f
            .seek(SeekFrom::Start(at))
            .and_then(|_| self.f.read_exact(&mut b))
            .map_err(|e| format!("block {n}: {e}"))?;
        Ok(b)
    }

    /// The physical address of virtual object `oid` in the object map's B-tree at `addr`: the newest mapping whose xid
    /// is not past `xid`.
    pub(crate) fn lookup(&mut self, addr: u64, oid: u64, xid: u64, depth: u32) -> Result<Option<u64>, String> {
        if depth > 16 {
            return Err("the object map's B-tree is deeper than 16 levels".into());
        }
        let n = self.block(addr)?;
        let (flags, level, nkeys) = (u16_at(&n, 32), u16_at(&n, 34), u32_at(&n, 36) as usize);
        let kstart = 56 + u16_at(&n, 42) as usize;
        let vend = self.bs as usize - if flags & 1 != 0 { 40 } else { 0 }; // a root node ends with the tree's info
        let fixed = flags & 4 != 0; // fixed-size keys and values (object maps)
        if nkeys > n.len() / 4 {
            return Err(format!("B-tree node at block {addr} has {nkeys} keys"));
        }
        let mut leaf: Option<(u64, u64)> = None;
        let mut child: Option<u64> = None;
        for i in 0..nkeys {
            let (k_off, v_off) = if fixed {
                (u16_at(&n, 56 + 4 * i) as usize, u16_at(&n, 58 + 4 * i) as usize)
            } else {
                (u16_at(&n, 56 + 8 * i) as usize, u16_at(&n, 60 + 8 * i) as usize)
            };
            let (k_oid, k_xid) = (u64_at(&n, kstart + k_off), u64_at(&n, kstart + k_off + 8));
            let v = vend.wrapping_sub(v_off);
            if level == 0 {
                if k_oid == oid && k_xid <= xid && leaf.is_none_or(|(x, _)| k_xid > x) {
                    leaf = Some((k_xid, u64_at(&n, v + 8))); // omap_val_t: flags, size, paddr
                }
            } else if k_oid <= oid {
                child = Some(u64_at(&n, v));
            }
        }
        if level != 0 {
            return match child {
                Some(c) => self.lookup(c, oid, xid, depth + 1),
                None => Ok(None),
            };
        }
        Ok(leaf.map(|(_, paddr)| paddr))
    }
}

/// The container at `path` and its volumes.
pub fn read(path: &Path) -> Result<Container, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    open(f).map(|(_, c)| c)
}

/// The APFS container's UUID (`nx_uuid` at offset 72..88 of the newest valid `NXSB` container superblock).
pub fn container_uuid(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut b0 = vec![0u8; 4096];
    f.read_exact(&mut b0)
        .map_err(|_| "not an APFS container (shorter than a block)".to_string())?;
    if &b0[32..36] != b"NXSB" {
        return Err("not an APFS container (no NXSB in block 0)".into());
    }
    let bs = u32_at(&b0, 36);
    if !(4096..=65536).contains(&bs) || !bs.is_power_of_two() {
        return Err(format!("not an APFS container (block size {bs})"));
    }
    let mut r = Reader { f, bs: bs as u64 };
    let (mut xid, mut sb) = (u64_at(&b0, 16), b0.clone());
    let (base, nblk) = (u64_at(&b0, 112), u32_at(&b0, 104) & 0x7fff_ffff);
    for i in 0..nblk as u64 {
        if let Ok(b) = r.block(base + i) {
            if &b[32..36] == b"NXSB" && valid(&b) && u64_at(&b, 16) > xid {
                (xid, sb) = (u64_at(&b, 16), b);
            }
        }
    }
    Ok(uuid(&sb[72..88]))
}

/// The container in `f` (read from its start) and a reader of its blocks.
pub(crate) fn open(mut f: File) -> Result<(Reader, Container), String> {
    let mut b0 = vec![0u8; 4096];
    f.read_exact(&mut b0)
        .map_err(|_| "not an APFS container (shorter than a block)".to_string())?;
    if &b0[32..36] != b"NXSB" {
        return Err("not an APFS container (no NXSB in block 0)".into());
    }
    let bs = u32_at(&b0, 36);
    if !(4096..=65536).contains(&bs) || !bs.is_power_of_two() {
        return Err(format!("not an APFS container (block size {bs})"));
    }
    let mut r = Reader { f, bs: bs as u64 };
    // the newest valid container superblock in the checkpoint descriptor area (block 0 may be older)
    let (mut xid, mut sb) = (u64_at(&b0, 16), b0.clone());
    let (base, nblk) = (u64_at(&b0, 112), u32_at(&b0, 104) & 0x7fff_ffff);
    for i in 0..nblk as u64 {
        let b = r.block(base + i)?;
        if &b[32..36] == b"NXSB" && valid(&b) && u64_at(&b, 16) > xid {
            (xid, sb) = (u64_at(&b, 16), b);
        }
    }
    let omap = r.block(u64_at(&sb, 160))?;
    let tree = u64_at(&omap, 48);
    let mut volumes = Vec::new();
    for slot in 0..100 {
        let oid = u64_at(&sb, 184 + 8 * slot);
        if oid == 0 {
            continue;
        }
        let pa = r
            .lookup(tree, oid, xid, 0)?
            .ok_or_else(|| format!("volume oid {oid} is not in the object map"))?;
        let v = r.block(pa)?;
        if &v[32..36] != b"APSB" || !valid(&v) {
            return Err(format!("bad volume superblock at block {pa}"));
        }
        let (role, features, group) = (u16_at(&v, 964), u64_at(&v, 40), &v[1008..1024]);
        let name = &v[704..960];
        let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())];
        volumes.push(Volume {
            name: String::from_utf8_lossy(name).into_owned(),
            index: u32_at(&v, 36),
            slot,
            oid,
            block: pa,
            role,
            role_name: role_name(role).to_string(),
            features,
            in_group: features & VOLGRP_SYSTEM_INO_SPACE != 0,
            group: (group != [0u8; 16]).then(|| uuid(group)),
            uuid: uuid(&v[240..256]),
            next_obj_id: u64_at(&v, 176),
            files: u64_at(&v, 184),
            directories: u64_at(&v, 192),
        });
    }
    Ok((
        r,
        Container {
            xid,
            block_size: bs,
            volumes,
        },
    ))
}

/// The `roles` (role names) that no volume has.
pub fn missing_roles(volumes: &[Volume], roles: &[impl AsRef<str>]) -> Vec<String> {
    roles
        .iter()
        .map(|r| r.as_ref())
        .filter(|r| !volumes.iter().any(|v| v.role_name == *r))
        .map(str::to_string)
        .collect()
}

/// Each volume as `'Name' role`, for a message.
pub fn names_and_roles(volumes: &[Volume]) -> String {
    if volumes.is_empty() {
        return "none".into();
    }
    volumes
        .iter()
        .map(|v| format!("'{}' {}", v.name, v.role_name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// None when slot i holds a volume of roles[i] for each i; else the slot that differs.
pub fn roles_at(volumes: &[Volume], roles: &[impl AsRef<str>]) -> Option<String> {
    for (i, want) in roles.iter().map(|r| r.as_ref()).enumerate() {
        match volumes.iter().find(|v| v.slot == i) {
            Some(v) if v.role_name == want => {}
            v => {
                let have = v.map_or("no volume".to_string(), |v| format!("'{}' ({})", v.name, v.role_name));
                return Some(format!("slot {i} holds {have}, not a {want} volume"));
            }
        }
    }
    None
}

/// The volume group a Mac's booter names in /chosen as boot-uuid for this container: the group of its one system
/// volume; else why there is none.
pub fn boot_group(volumes: &[Volume]) -> Result<String, String> {
    let systems: Vec<&Volume> = volumes.iter().filter(|v| v.role_name == "system").collect();
    match systems.as_slice() {
        [] => Err("no system volume".into()),
        [one] => one
            .group
            .clone()
            .ok_or_else(|| format!("the system volume '{}' is in no volume group", one.name)),
        many => Err(format!("{} system volumes", many.len())),
    }
}

/// The container as lines of text: the checkpoint, then one line per volume.
pub fn listing(c: &Container) -> String {
    let mut out = format!(
        "container: xid {}, block size {}, {} volume(s)\n",
        c.xid,
        c.block_size,
        c.volumes.len()
    );
    for v in &c.volumes {
        let group = match (&v.group, v.in_group) {
            (Some(g), true) => format!("group {g}"),
            (None, true) => "group None".into(),
            _ => "no group".into(),
        };
        out += &format!(
            "  {} {:<24} role {:<8} {group} next_obj_id {:#x} files {} dirs {}\n",
            v.index,
            format!("'{}'", v.name),
            v.role_name,
            v.next_obj_id,
            v.files,
            v.directories
        );
    }
    out
}
