// SPDX-License-Identifier: GPL-2.0-only
//! Snapshots of the system disk (G3.3): a chain of differencing VHDX files in the disk's folder. F0 is the disk the
//! user made; taking a snapshot (macOS off) freezes the file macOS writes and makes a child of it, so snapshot i is the
//! state frozen in Fi and macOS writes the last file. Restoring snapshot i removes the files above Fi and makes a fresh
//! child of it; deleting snapshot i merges F(i+1) into Fi (MergeVirtualDisk from the leaf: the files above are
//! re-linked). The record is `<stem>.snapshots.json` beside F0; children are `<stem>-<id>.avhdx`. beringia config's
//! disk.vhdx names the last file (the GPT GUID is the disk's, so WSL's side finds it the same way).
//!
//! Everything here is a plan of steps ([`Op`]); [`run`] carries them out on Windows.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    /// when it was taken, as `YYYYMMDD-HHMMSS` (local time): its children's file names carry it
    pub id: String,
    /// "manual", "daily" or "update" (the page names them)
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chain {
    /// F0 … Fn: F0 the user's disk, Fn the one macOS writes; snapshot i is frozen in files[i]
    pub files: Vec<String>,
    pub snaps: Vec<Snap>,
}

/// One step on the files.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// a differencing child of `parent` at `child`
    Child {
        child: String,
        parent: String,
    },
    /// the file `source` levels up from `leaf` (1: the leaf) merged into the one `target` levels up
    Merge {
        leaf: String,
        source: u32,
        target: u32,
    },
    Remove(String),
}

/// `dir\stem` and the extension of a Windows path.
fn split(path: &str) -> (&str, &str) {
    match path.rfind('.') {
        Some(i) if i > path.rfind('\\').map(|j| j + 1).unwrap_or(0) => (&path[..i], &path[i..]),
        _ => (path, ""),
    }
}

/// The record beside the user's disk.
pub fn record_path(base: &str) -> String {
    format!("{}.snapshots.json", split(base).0)
}

/// The user's disk of a chain's file: a child `<stem>-<id>.avhdx` belongs to `<stem>.vhdx`.
pub fn base_of(file: &str) -> String {
    let (stem, ext) = split(file);
    if ext.eq_ignore_ascii_case(".avhdx") {
        if let Some(i) = stem.rfind('-') {
            // the id is YYYYMMDD-HHMMSS: the stem ends before its date
            if let Some(j) = stem[..i].rfind('-') {
                if stem[j + 1..].chars().filter(|c| c.is_ascii_digit()).count() == 14 {
                    return format!("{}.vhdx", &stem[..j]);
                }
            }
        }
    }
    file.to_string()
}

impl Chain {
    pub fn new(base: &str) -> Chain {
        Chain {
            files: vec![base.to_string()],
            snaps: Vec::new(),
        }
    }

    /// The file macOS writes.
    pub fn top(&self) -> &str {
        self.files.last().map(String::as_str).unwrap_or("")
    }

    fn child_name(&self, id: &str) -> String {
        format!("{}-{id}.avhdx", split(&self.files[0]).0)
    }

    /// How many levels up from the leaf files[j] is (the leaf: 1).
    fn depth(&self, j: usize) -> u32 {
        (self.files.len() - j) as u32
    }

    /// Freeze the file macOS writes as a snapshot of `kind`, taken at `id`.
    pub fn take(&mut self, id: &str, kind: &str) -> Vec<Op> {
        let child = self.child_name(id);
        let ops = vec![Op::Child {
            child: child.clone(),
            parent: self.top().to_string(),
        }];
        self.snaps.push(Snap {
            id: id.into(),
            kind: kind.into(),
        });
        self.files.push(child);
        ops
    }

    /// Back to snapshot `i`: what was written after it is gone; macOS writes a fresh child of it (named by `id`).
    pub fn restore(&mut self, i: usize, id: &str) -> Vec<Op> {
        let mut ops: Vec<Op> = self.files[i + 1..].iter().rev().cloned().map(Op::Remove).collect();
        self.files.truncate(i + 1);
        self.snaps.truncate(i + 1);
        let child = self.child_name(id);
        ops.push(Op::Child {
            child: child.clone(),
            parent: self.files[i].clone(),
        });
        self.files.push(child);
        ops
    }

    /// Snapshot `i` no longer kept: the changes after it go into its file.
    pub fn delete(&mut self, i: usize) -> Vec<Op> {
        let ops = vec![
            Op::Merge {
                leaf: self.top().to_string(),
                source: self.depth(i + 1),
                target: self.depth(i),
            },
            Op::Remove(self.files[i + 1].clone()),
        ];
        self.files.remove(i + 1);
        self.snaps.remove(i);
        ops
    }

    /// The automatic snapshots beyond the newest `keep`, deleted oldest first.
    pub fn prune(&mut self, keep: usize) -> Vec<Op> {
        let mut ops = Vec::new();
        while self.snaps.iter().filter(|s| s.kind != "manual").count() > keep {
            let Some(i) = self.snaps.iter().position(|s| s.kind != "manual") else {
                break;
            };
            ops.extend(self.delete(i));
        }
        ops
    }

    /// Whether today (`YYYYMMDD`) still wants its daily snapshot.
    pub fn wants_daily(&self, today: &str) -> bool {
        !self.snaps.iter().any(|s| s.kind == "daily" && s.id.starts_with(today))
    }

    /// The same chain in the folder `dir` (after a move: the file names kept).
    pub fn moved_to(&self, dir: &str) -> Chain {
        let dir = dir.trim_end_matches('\\');
        Chain {
            files: self
                .files
                .iter()
                .map(|f| format!("{dir}\\{}", f.rsplit('\\').next().unwrap_or(f)))
                .collect(),
            snaps: self.snaps.clone(),
        }
    }

    /// The record's text.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// A record read back; None when it is not one or does not hold together.
    pub fn from_json(text: &str) -> Option<Chain> {
        let c: Chain = serde_json::from_str(text).ok()?;
        (c.files.len() == c.snaps.len() + 1).then_some(c)
    }
}

/// A snapshot's time as the page shows it: `2026-12-14 09:30`.
pub fn when(id: &str) -> String {
    let d: String = id.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() < 12 {
        return id.to_string();
    }
    format!("{}-{}-{} {}:{}", &d[0..4], &d[4..6], &d[6..8], &d[8..10], &d[10..12])
}

/// The chain whose last file is `top` (beringia config's disk.vhdx), from its record; a record that does not end in
/// `top` (the disk replaced or moved by hand) gives a chain of `top` alone.
pub fn chain_of(top: &str, record: Option<&str>) -> Chain {
    match record.and_then(Chain::from_json) {
        Some(c) if c.top() == top => c,
        _ => Chain::new(top),
    }
}

/// Carry out the steps (Windows: virtdisk; the files must not be attached).
#[cfg(windows)]
pub fn run(ops: &[Op]) -> Result<(), String> {
    use std::path::Path;
    for op in ops {
        match op {
            Op::Child { child, parent } => crate::vhdx::create_child(Path::new(child), Path::new(parent))?,
            Op::Merge { leaf, source, target } => crate::vhdx::merge(Path::new(leaf), *source, *target)?,
            Op::Remove(f) => std::fs::remove_file(f).map_err(|e| format!("{f}: {e}"))?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r"D:\Beringia\我的 Mac.vhdx";
    fn f(id: &str) -> String {
        format!(r"D:\Beringia\我的 Mac-{id}.avhdx")
    }

    #[test]
    fn names() {
        assert_eq!(record_path(BASE), r"D:\Beringia\我的 Mac.snapshots.json");
        assert_eq!(base_of(&f("20261214-093000")), BASE);
        assert_eq!(base_of(BASE), BASE);
        assert_eq!(
            base_of(r"D:\a.b\disk-1.avhdx"),
            r"D:\a.b\disk-1.avhdx",
            "not one of ours"
        );
    }

    #[test]
    fn take_restore_delete() {
        let (a, b, c) = ("20261214-090000", "20261214-100000", "20261214-110000");
        let mut ch = Chain::new(BASE);
        assert_eq!(
            ch.take(a, "daily"),
            vec![Op::Child {
                child: f(a),
                parent: BASE.into()
            }]
        );
        ch.take(b, "manual");
        ch.take(c, "update");
        assert_eq!(ch.files, vec![BASE.to_string(), f(a), f(b), f(c)]);
        assert_eq!(ch.top(), f(c));
        // back to the second: the two newer files go, a fresh child of F1
        let mut r = ch.clone();
        assert_eq!(
            r.restore(1, "20261214-120000"),
            vec![
                Op::Remove(f(c)),
                Op::Remove(f(b)),
                Op::Child {
                    child: f("20261214-120000"),
                    parent: f(a)
                }
            ]
        );
        assert_eq!(r.snaps.len(), 2);
        assert_eq!(r.files, vec![BASE.to_string(), f(a), f("20261214-120000")]);
        // delete the oldest: F1 into F0 (levels 3 and 4 from the leaf F3)
        let mut d = ch.clone();
        assert_eq!(
            d.delete(0),
            vec![
                Op::Merge {
                    leaf: f(c),
                    source: 3,
                    target: 4
                },
                Op::Remove(f(a))
            ]
        );
        assert_eq!(d.files, vec![BASE.to_string(), f(b), f(c)]);
        assert_eq!(d.snaps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), [b, c]);
        // delete the newest: the leaf into its parent, which macOS writes from then on
        let mut n = ch.clone();
        assert_eq!(
            n.delete(2),
            vec![
                Op::Merge {
                    leaf: f(c),
                    source: 1,
                    target: 2
                },
                Op::Remove(f(c))
            ]
        );
        assert_eq!(n.top(), f(b));
        assert!(Chain::from_json(&n.to_json()) == Some(n.clone()));
        assert!(Chain::from_json(r#"{"files": [], "snaps": []}"#).is_none());
    }

    #[test]
    fn the_record_and_the_time() {
        assert_eq!(when("20261214-093012"), "2026-12-14 09:30");
        let mut ch = Chain::new(BASE);
        ch.take("20261214-090000", "daily");
        let rec = ch.to_json();
        assert_eq!(chain_of(ch.top(), Some(&rec)), ch);
        assert_eq!(chain_of(BASE, Some(&rec)), Chain::new(BASE), "a record of another top");
        assert_eq!(chain_of(BASE, None), Chain::new(BASE));
    }

    #[test]
    fn moved() {
        let mut ch = Chain::new(BASE);
        ch.take("20261214-090000", "daily");
        let m = ch.moved_to(r"E:\macOS\");
        assert_eq!(
            m.files,
            vec![
                r"E:\macOS\我的 Mac.vhdx".to_string(),
                r"E:\macOS\我的 Mac-20261214-090000.avhdx".into()
            ]
        );
        assert_eq!(record_path(&m.files[0]), r"E:\macOS\我的 Mac.snapshots.json");
    }

    #[test]
    fn keep_seven_automatic() {
        let mut ch = Chain::new(BASE);
        ch.take("20261201-090000", "manual");
        for d in 2..=9 {
            ch.take(&format!("202612{d:02}-090000"), "daily");
        }
        assert!(!ch.wants_daily("20261209"));
        assert!(ch.wants_daily("20261210"));
        let ops = ch.prune(7);
        assert_eq!(ops.len(), 2, "one merge and one removal");
        assert_eq!(ch.snaps.len(), 8);
        assert_eq!(ch.snaps[0].kind, "manual", "a manual snapshot is never pruned");
        assert_eq!(ch.snaps[1].id, "20261203-090000");
    }
}
