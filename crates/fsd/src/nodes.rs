// SPDX-License-Identifier: GPL-2.0-only
//! Nodes: a path from its drive's root, one node per (drive, inode, type), counted by lookups. Paths, not descriptors,
//! because on drvfs (9p) a descriptor follows the name it was opened by (after a rename it fails with ENOENT, checked
//! 2026-12-02). A rename moves the paths in the table; a node whose name went (unlinked, renamed over, renamed in
//! Windows) answers ENOENT until it is looked up again. The roots are nodes 1 + the drive's index, never forgotten.
use std::collections::HashMap;
use std::sync::Mutex;

pub const FIRST_ID: u64 = 1000;
const PATH_MAX: usize = libc::PATH_MAX as usize;

/// What does not change in a node's life.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub id: u64,
    pub drive: usize,
    /// S_IFMT bits
    pub typ: u32,
    pub root: bool,
}

struct Node {
    info: Info,
    dev: u64,
    ino: u64,
    /// from the drive's root (empty for the root); None once the name is gone
    path: Option<Vec<u8>>,
    nlookup: u64,
    /// workers using it now
    refs: u32,
}

type Key = (usize, u64, u64, u32);

#[derive(Default)]
struct Inner {
    by_id: HashMap<u64, Node>,
    by_ino: HashMap<Key, u64>,
    next_id: u64,
}

impl Inner {
    fn free(&mut self, id: u64) {
        if let Some(n) = self.by_id.remove(&id) {
            let k = (n.info.drive, n.dev, n.ino, n.info.typ);
            if self.by_ino.get(&k) == Some(&id) {
                self.by_ino.remove(&k);
            }
        }
    }
}

pub struct Table(Mutex<Inner>);

/// `dir` + "/" + `name` (no slash after the root's empty path); None past PATH_MAX.
pub fn join(dir: &[u8], name: &[u8]) -> Option<Vec<u8>> {
    if dir.len() + name.len() + 2 > PATH_MAX {
        return None;
    }
    let mut p = dir.to_vec();
    if !dir.is_empty() {
        p.push(b'/');
    }
    p.extend_from_slice(name);
    Some(p)
}

fn under(path: &[u8], dir: &[u8]) -> bool {
    path.len() > dir.len() && path.starts_with(dir) && path[dir.len()] == b'/'
}

impl Default for Table {
    fn default() -> Self {
        Table::new()
    }
}

impl Table {
    pub fn new() -> Table {
        Table(Mutex::new(Inner {
            next_id: FIRST_ID,
            ..Default::default()
        }))
    }

    /// Drive `drive`'s root, node 1 + drive.
    pub fn add_root(&self, drive: usize, dev: u64, ino: u64) {
        let mut g = self.0.lock().unwrap();
        let id = 1 + drive as u64;
        let typ = libc::S_IFDIR;
        g.by_ino.insert((drive, dev, ino, typ), id);
        g.by_id.insert(
            id,
            Node {
                info: Info {
                    id,
                    drive,
                    typ,
                    root: true,
                },
                dev,
                ino,
                path: Some(Vec::new()),
                nlookup: 0,
                refs: 0,
            },
        );
    }

    /// The node with this id, held (put when done).
    pub fn get(&self, id: u64) -> Option<Info> {
        let mut g = self.0.lock().unwrap();
        let n = g.by_id.get_mut(&id)?;
        n.refs += 1;
        Some(n.info)
    }

    pub fn put(&self, id: u64) {
        let mut g = self.0.lock().unwrap();
        let Some(n) = g.by_id.get_mut(&id) else { return };
        n.refs -= 1;
        if n.refs == 0 && n.nlookup == 0 && !n.info.root {
            g.free(id);
        }
    }

    /// A copy of the node's path, or None when its name is gone.
    pub fn path(&self, id: u64) -> Option<Vec<u8>> {
        self.0.lock().unwrap().by_id.get(&id)?.path.clone()
    }

    /// `path` and its stat become a node, or one more lookup of the node that already has that inode, which takes
    /// the new path: the name just found is one that exists (another case of it, a hard link, or the name after a
    /// rename made in Windows).
    pub fn add(&self, drive: usize, path: Vec<u8>, dev: u64, ino: u64, mode: u32) -> u64 {
        let typ = mode & libc::S_IFMT;
        let key = (drive, dev, ino, typ);
        let mut g = self.0.lock().unwrap();
        if let Some(&id) = g.by_ino.get(&key) {
            let n = g.by_id.get_mut(&id).expect("by_ino names a node");
            if n.path.is_none() {
                // the node of a file whose name went: its inode number is another file's now (ext4 reuses them);
                // it stays reachable by id (answering ENOENT) until forgotten, and the new file gets a node of its own
                n.ino = 0;
                n.dev = 0;
                g.by_ino.remove(&key);
            } else {
                if !n.info.root {
                    n.nlookup += 1;
                    n.path = Some(path);
                }
                return id;
            }
        }
        let id = g.next_id;
        g.next_id += 1;
        g.by_ino.insert(key, id);
        g.by_id.insert(
            id,
            Node {
                info: Info {
                    id,
                    drive,
                    typ,
                    root: false,
                },
                dev,
                ino,
                path: Some(path),
                nlookup: 1,
                refs: 0,
            },
        );
        id
    }

    pub fn forget(&self, id: u64, count: u64) {
        let mut g = self.0.lock().unwrap();
        let Some(n) = g.by_id.get_mut(&id) else { return };
        if n.info.root {
            return;
        }
        n.nlookup = n.nlookup.saturating_sub(count);
        if n.nlookup == 0 && n.refs == 0 {
            g.free(id);
        }
    }

    /// Every name in the drive: the node at `to` (if any, and not the one moving) is gone, and `from` and
    /// everything under it are now under `to`.
    pub fn renamed(&self, drive: usize, from: &[u8], to: &[u8]) {
        let mut g = self.0.lock().unwrap();
        for n in g.by_id.values_mut() {
            if n.info.drive != drive || n.info.root {
                continue;
            }
            if from != to && n.path.as_deref() == Some(to) {
                n.path = None;
            }
        }
        for n in g.by_id.values_mut() {
            if n.info.drive != drive || n.info.root {
                continue;
            }
            let Some(p) = &n.path else { continue };
            if p == from {
                n.path = Some(to.to_vec());
            } else if under(p, from) {
                n.path = join(to, &p[from.len() + 1..]); // None if too long: the node is gone for us
            }
        }
    }

    pub fn removed(&self, drive: usize, path: &[u8]) {
        let mut g = self.0.lock().unwrap();
        for n in g.by_id.values_mut() {
            if n.info.drive == drive && !n.info.root && n.path.as_deref().is_some_and(|p| p == path || under(p, path)) {
                n.path = None;
            }
        }
    }

    /// A new stream: every node but the roots goes, and ids start again.
    pub fn forget_all(&self) {
        let mut g = self.0.lock().unwrap();
        g.by_id.retain(|_, n| n.info.root);
        let keep: Vec<(Key, u64)> = g
            .by_id
            .values()
            .map(|n| ((n.info.drive, n.dev, n.ino, n.info.typ), n.info.id))
            .collect();
        g.by_ino = keep.into_iter().collect();
        g.next_id = FIRST_ID;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const REG: u32 = libc::S_IFREG | 0o644;
    const DIR: u32 = libc::S_IFDIR | 0o755;

    #[test]
    fn one_node_per_inode() {
        let t = Table::new();
        let a = t.add(0, b"File.txt".to_vec(), 1, 42, REG);
        let b = t.add(0, b"file.TXT".to_vec(), 1, 42, REG); // another case, the same NTFS file id
        assert_eq!(a, b);
        assert_eq!(t.path(a).unwrap(), b"file.TXT", "the newest name that exists");
        assert_ne!(
            t.add(1, b"File.txt".to_vec(), 1, 42, REG),
            a,
            "another drive is another node"
        );
        t.forget(a, 1);
        assert!(t.path(a).is_some(), "two lookups, one forgotten");
        t.forget(a, 1);
        assert!(t.path(a).is_none() && t.get(a).is_none());
    }

    #[test]
    fn a_rename_moves_the_paths_below() {
        let t = Table::new();
        let a = t.add(0, b"a".to_vec(), 1, 1, DIR);
        let f = t.add(0, b"a/b/f".to_vec(), 1, 2, REG);
        let victim = t.add(0, b"z".to_vec(), 1, 3, REG);
        let other = t.add(0, b"ab".to_vec(), 1, 4, REG);
        t.renamed(0, b"a", b"z");
        assert_eq!(t.path(a).unwrap(), b"z");
        assert_eq!(t.path(f).unwrap(), b"z/b/f");
        assert!(t.path(victim).is_none(), "renamed over");
        assert_eq!(t.path(other).unwrap(), b"ab", "a name that only starts the same");
    }

    #[test]
    fn a_removed_path_answers_enoent_until_looked_up() {
        let t = Table::new();
        let d = t.add(0, b"d".to_vec(), 1, 1, DIR);
        let f = t.add(0, b"d/f".to_vec(), 1, 2, REG);
        t.removed(0, b"d");
        assert!(t.path(d).is_none() && t.path(f).is_none());
        // a new file with the reused inode number gets a node of its own; the old id stays (ENOENT) until forgotten
        let g = t.add(0, b"g".to_vec(), 1, 2, REG);
        assert_ne!(g, f);
        assert!(t.get(f).is_some());
        t.put(f);
        // the same name looked up again is a node again
        let d2 = t.add(0, b"d".to_vec(), 1, 1, DIR);
        assert_ne!(d2, d);
        assert_eq!(t.path(d2).unwrap(), b"d");
    }

    #[test]
    fn forget_all_keeps_the_roots() {
        let t = Table::new();
        t.add_root(0, 1, 100);
        let f = t.add(0, b"f".to_vec(), 1, 2, REG);
        t.forget_all();
        assert!(t.get(f).is_none());
        assert!(t.get(1).unwrap().root);
        assert_eq!(t.add(0, b"f".to_vec(), 1, 2, REG), FIRST_ID);
    }
}
