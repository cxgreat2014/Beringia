// SPDX-License-Identifier: GPL-2.0-only
//! Handles: open files, and directory snapshots (offsets are indexes into the snapshot, stable whatever happens to the
//! directory meanwhile). A handle lives while the open does (RELEASE) and while a worker uses it.
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};

use crate::nodes;

pub struct Ent {
    pub name: Vec<u8>,
    pub typ: u8,
    pub ino: u64,
}

pub struct Handle {
    /// an open file; None for a directory
    pub fd: Option<OwnedFd>,
    pub drive: usize,
    /// a directory: its node, held while the handle lives (READDIRPLUS looks names up in it)
    pub dir: Option<nodes::Info>,
    pub ents: Vec<Ent>,
    pub nodes: &'static nodes::Table,
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(d) = self.dir {
            self.nodes.put(d.id);
        }
    }
}

#[derive(Default)]
pub struct Table(Mutex<(HashMap<u64, Arc<Handle>>, u64)>);

impl Table {
    pub fn add(&self, h: Handle) -> u64 {
        let mut g = self.0.lock().unwrap();
        g.1 += 1;
        let fh = g.1;
        g.0.insert(fh, Arc::new(h));
        fh
    }

    pub fn get(&self, fh: u64) -> Option<Arc<Handle>> {
        self.0.lock().unwrap().0.get(&fh).cloned()
    }

    /// RELEASE: the open's hold goes; the handle with it once no worker uses it.
    pub fn release(&self, fh: u64) {
        let h = self.0.lock().unwrap().0.remove(&fh);
        drop(h); // outside the lock: a directory's drop puts its node
    }

    /// A new stream: every handle goes (the workers are idle).
    pub fn forget_all(&self) {
        let all: Vec<Arc<Handle>> = self.0.lock().unwrap().0.drain().map(|(_, h)| h).collect();
        drop(all);
    }
}
