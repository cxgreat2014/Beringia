// SPDX-License-Identifier: GPL-2.0-only
//! A tree against Apple's manifest of the system volume: what is missing, what is there besides, what differs.
//!
//! The manifest ([`crate::manifest`]) names every path of the sealed volume with its type, the number of the file
//! behind it and how many extended attributes it has. So this finds: paths the tree lacks; paths the manifest does
//! not have; a path of another type; names that are one file on Apple's volume and several here, or the other way
//! round; and, when asked, another number of extended attributes. It reads the tree and changes nothing. Owners,
//! modes, flags, sizes and contents are not in the manifest and are not compared here.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use beringia_formats::mtree::{Kind, Record};
use beringia_formats::FormatError;
use serde::{Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    /// In the manifest, not in the tree.
    Missing,
    /// In the tree, not in the manifest. Of a directory only its own path is given, with a count of what is below.
    Extra,
    /// A directory where the manifest has a file, and the like.
    Type,
    /// Names of one file that are several files, or files of their own that are one.
    Links,
    /// Another number of extended attributes.
    Xattrs,
    /// The tree would not say.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// From the tree's root; the root itself is the empty path.
    #[serde(serialize_with = "lossy")]
    pub path: Vec<u8>,
    pub what: What,
    pub expected: String,
    pub found: String,
}

fn lossy<S: Serializer>(path: &[u8], to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&String::from_utf8_lossy(path))
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// The manifest's entries, those under an ignored path left out.
    pub entries: u64,
    /// How many of them the tree has, of whatever type.
    pub present: u64,
    pub missing: Vec<Finding>,
    pub extra: Vec<Finding>,
    pub differing: Vec<Finding>,
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty() && self.differing.is_empty()
    }
}

#[derive(Debug, Default, Clone)]
pub struct Options {
    /// Count extended attributes too. Names in Linux's own namespaces (`security.`, `system.`, `trusted.`) are not
    /// counted; `osx.` and `user.` are taken off the others; the two attributes macOS keeps to itself and does not
    /// list, a symbolic link's target and a compressed file's header, are not counted either.
    pub xattrs: bool,
    /// Paths, from the root, that are left out with everything below them, in both directions.
    pub ignore: Vec<Vec<u8>>,
}

#[derive(Debug)]
pub enum AuditError {
    Manifest(FormatError),
    /// The tree's root itself could not be read.
    Root(PathBuf, io::Error),
    /// The tree's file system has no extended attributes to count.
    NoXattrs(PathBuf, io::Error),
}

impl fmt::Display for AuditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuditError::Manifest(e) => write!(f, "the manifest: {e}"),
            AuditError::Root(path, e) => write!(f, "{}: {e}", path.display()),
            AuditError::NoXattrs(path, e) => {
                write!(
                    f,
                    "{}: no extended attributes to count on this file system ({e})",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for AuditError {}

fn kind_of(meta: &Metadata) -> &'static str {
    let kind = meta.file_type();
    if kind.is_dir() {
        "dir"
    } else if kind.is_symlink() {
        "link"
    } else if kind.is_file() {
        "file"
    } else {
        "other"
    }
}

fn join(root: &Path, path: &[u8]) -> PathBuf {
    if path.is_empty() {
        root.to_path_buf()
    } else {
        root.join(OsStr::from_bytes(path))
    }
}

fn ignored(options: &Options, path: &[u8]) -> bool {
    let below = |dir: &Vec<u8>| {
        path.strip_prefix(dir.as_slice())
            .is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
    };
    options.ignore.iter().any(below)
}

/// The extended attributes macOS would list for this path, by name.
fn listed_xattrs(path: &Path) -> io::Result<BTreeSet<String>> {
    const HIDDEN: [&str; 2] = ["com.apple.fs.symlink", "com.apple.decmpfs"];
    let mut names = BTreeSet::new();
    for name in xattr::list(path)? {
        let name = name.to_string_lossy();
        if ["security.", "system.", "trusted."]
            .iter()
            .any(|own| name.starts_with(own))
        {
            continue;
        }
        let name = name
            .strip_prefix("osx.")
            .or_else(|| name.strip_prefix("user."))
            .unwrap_or(&name);
        if !HIDDEN.contains(&name) {
            names.insert(name.to_string());
        }
    }
    Ok(names)
}

/// One name of a file in the manifest, and the file it is here.
struct Name {
    path: Vec<u8>,
    here: Option<(u64, u64)>,
}

pub fn compare(
    records: impl IntoIterator<Item = Result<Record, FormatError>>,
    root: &Path,
    options: &Options,
) -> Result<Report, AuditError> {
    let root_meta = fs::metadata(root).map_err(|e| AuditError::Root(root.to_path_buf(), e))?;
    let mut report = Report::default();
    let mut known: HashSet<Vec<u8>> = HashSet::new();
    let mut names_of: HashMap<u64, Vec<Name>> = HashMap::new();
    let mut manifest_of: HashMap<(u64, u64), (u64, Vec<u8>)> = HashMap::new();

    for record in records {
        let record = record.map_err(AuditError::Manifest)?;
        if ignored(options, &record.path) {
            continue;
        }
        report.entries += 1;
        let path = join(root, &record.path);
        let expected = record.kind.as_ref().map_or("?", Kind::name);
        let finding = |what, expected: &str, found: String| Finding {
            path: record.path.clone(),
            what,
            expected: expected.to_string(),
            found,
        };
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                report.missing.push(finding(What::Missing, expected, String::new()));
                None
            }
            // a file where the manifest has a directory: what is below it is not there
            Err(e) if e.kind() == io::ErrorKind::NotADirectory => {
                report.missing.push(finding(What::Missing, expected, String::new()));
                None
            }
            Err(e) => {
                report
                    .differing
                    .push(finding(What::Unreadable, expected, e.to_string()));
                None
            }
        };
        let file = record.kind == Some(Kind::File);
        if let Some(meta) = &meta {
            report.present += 1;
            let found = kind_of(meta);
            if record.kind.is_some() && found != expected {
                report.differing.push(finding(What::Type, expected, found.to_string()));
            }
            if options.xattrs {
                if let Some(count) = record.nxattr {
                    match listed_xattrs(&path) {
                        Ok(names) if names.len() as u64 == u64::from(count) => {}
                        Ok(names) => {
                            let list: Vec<&str> = names.iter().map(String::as_str).collect();
                            let found = format!("{} {}", names.len(), list.join(" "));
                            report.differing.push(finding(
                                What::Xattrs,
                                &count.to_string(),
                                found.trim_end().to_string(),
                            ));
                        }
                        // nothing on this file system has any
                        Err(e) if e.kind() == io::ErrorKind::Unsupported => return Err(AuditError::NoXattrs(path, e)),
                        Err(e) => {
                            report
                                .differing
                                .push(finding(What::Xattrs, &count.to_string(), format!("unreadable: {e}")))
                        }
                    }
                }
            }
        }
        if let (true, Some(inode)) = (file, record.inode) {
            let here = meta
                .as_ref()
                .filter(|meta| meta.is_file())
                .map(|meta| (meta.dev(), meta.ino()));
            if let Some(here) = here {
                let (first, first_path) = manifest_of.entry(here).or_insert_with(|| (inode, record.path.clone()));
                if *first != inode {
                    let found = format!("a hard link to {}", String::from_utf8_lossy(first_path));
                    report.differing.push(finding(What::Links, "a file of its own", found));
                }
            }
            names_of.entry(inode).or_default().push(Name {
                path: record.path.clone(),
                here,
            });
        }
        known.insert(record.path);
    }

    for names in names_of.values_mut().filter(|names| names.len() > 1) {
        names.sort_by(|a, b| a.path.cmp(&b.path));
        let here: Vec<(u64, u64)> = names.iter().filter_map(|name| name.here).collect();
        let files: HashSet<(u64, u64)> = here.iter().copied().collect();
        if files.len() > 1 {
            report.differing.push(Finding {
                path: names[0].path.clone(),
                what: What::Links,
                expected: format!("{} names of one file", names.len()),
                found: format!("{} files behind the {} names that are here", files.len(), here.len()),
            });
        }
    }

    extra(root, root_meta.dev(), &known, options, &mut report);
    for list in [&mut report.missing, &mut report.extra, &mut report.differing] {
        list.sort_by(|a, b| (&a.path, a.what).cmp(&(&b.path, b.what)));
    }
    Ok(report)
}

/// The names in a directory, sorted; what could not be read is a finding.
fn names_in(root: &Path, dir: &[u8], report: Option<&mut Report>) -> Vec<Vec<u8>> {
    let read = fs::read_dir(join(root, dir)).and_then(|entries| entries.collect::<io::Result<Vec<_>>>());
    match read {
        Ok(entries) => {
            let mut names: Vec<Vec<u8>> = entries
                .iter()
                .map(|entry| entry.file_name().as_bytes().to_vec())
                .collect();
            names.sort();
            names
        }
        Err(e) => {
            if let Some(report) = report {
                report.differing.push(Finding {
                    path: dir.to_vec(),
                    what: What::Unreadable,
                    expected: "dir".to_string(),
                    found: e.to_string(),
                });
            }
            Vec::new()
        }
    }
}

fn below(dir: &[u8], name: &[u8]) -> Vec<u8> {
    if dir.is_empty() {
        name.to_vec()
    } else {
        [dir, b"/", name].concat()
    }
}

/// What the tree has that the manifest does not. It stays on the root's file system.
fn extra(root: &Path, device: u64, known: &HashSet<Vec<u8>>, options: &Options, report: &mut Report) {
    let mut dirs = vec![Vec::new()];
    while let Some(dir) = dirs.pop() {
        for name in names_in(root, &dir, Some(report)) {
            let path = below(&dir, &name);
            if ignored(options, &path) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(join(root, &path)) else {
                continue;
            };
            let inside = meta.is_dir() && meta.dev() == device;
            if known.contains(&path) {
                if inside {
                    dirs.push(path);
                }
                continue;
            }
            let found = if inside {
                format!("dir with {} below", count_below(root, &path, device))
            } else if meta.is_dir() {
                "dir, another file system".to_string()
            } else {
                kind_of(&meta).to_string()
            };
            report.extra.push(Finding {
                path,
                what: What::Extra,
                expected: String::new(),
                found,
            });
        }
    }
}

fn count_below(root: &Path, dir: &[u8], device: u64) -> u64 {
    let mut count = 0;
    let mut dirs = vec![dir.to_vec()];
    while let Some(dir) = dirs.pop() {
        for name in names_in(root, &dir, None) {
            count += 1;
            let path = below(&dir, &name);
            if fs::symlink_metadata(join(root, &path)).is_ok_and(|meta| meta.is_dir() && meta.dev() == device) {
                dirs.push(path);
            }
        }
    }
    count
}
