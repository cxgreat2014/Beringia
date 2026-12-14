// SPDX-License-Identifier: GPL-2.0-only
//! extract: an update's payload (an Apple Archive) and its links.txt written into a directory.
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use beringia_formats::FormatError;
use beringia_image::extract::{self, ExtractError, Options};
use beringia_testdata::{Aar, Field};

fn opts() -> Options {
    Options {
        xattr_prefix: "user.".into(),
        owners: false,
        subtree: None,
    }
}

fn entry(kind: u8, path: &str, mode: u64, flags: u64, mtime: u64) -> Vec<Field> {
    vec![
        Field::Int("TYP", 1, u64::from(kind)),
        Field::Text("PAT", path.as_bytes().to_vec()),
        Field::Int("UID", 1, 0),
        Field::Int("GID", 1, 0),
        Field::Int("MOD", 2, mode),
        Field::Int("FLG", 4, flags),
        Field::Raw("MTM", b'S', mtime.to_le_bytes().to_vec()),
    ]
}

fn archive() -> Vec<u8> {
    let mut a = Aar::new();
    a.entry(&entry(b'D', "", 0o755, 0, 1_700_000_000));
    a.entry(&entry(b'D', "System", 0o755, 0x80000, 1_700_000_001));
    a.entry(&entry(b'D', "System/ro", 0o555, 0, 1_700_000_002));
    let mut f = entry(b'F', "System/ro/tool", 0o4755, 0x80020, 1_700_000_003);
    f.push(Field::Blob(
        "XAT",
        b'A',
        xat(&[("com.example.tag", b"v1"), ("com.apple.decmpfs", b"fpmc")]),
    ));
    f.push(Field::Blob("DAT", b'B', b"#!/bin/sh\n".to_vec()));
    a.entry(&f);
    let mut g = entry(b'F', "System/data", 0o644, 0, 1_700_000_004);
    g.push(Field::Blob("DAT", b'A', b"shared".to_vec()));
    a.entry(&g);
    let mut l = entry(b'L', "System/link", 0o755, 0, 1_700_000_005);
    l.insert(2, Field::Text("LNK", b"ro/tool".to_vec()));
    a.entry(&l);
    a.finish()
}

fn xat(attrs: &[(&str, &[u8])]) -> Vec<u8> {
    let mut blob = Vec::new();
    for (name, value) in attrs {
        blob.extend((4 + name.len() as u32 + 1 + value.len() as u32).to_le_bytes());
        blob.extend_from_slice(name.as_bytes());
        blob.push(0);
        blob.extend_from_slice(value);
    }
    blob
}

const LINKS: &[u8] = b"=System/data\n+System/ro/data2\n+System/data3\n";

#[test]
fn writes_the_tree_with_modes_times_xattrs_and_hard_links() {
    let dir = tempdir();
    let root = dir.path();
    let links = extract::parse_links(LINKS).unwrap();
    let w = extract::extract(&archive()[..], &links, root, &opts()).unwrap();
    assert_eq!((w.dirs, w.files, w.symlinks, w.links), (3, 2, 1, 2));
    let tool = root.join("System/ro/tool");
    assert_eq!(fs::read(&tool).unwrap(), b"#!/bin/sh\n");
    assert_eq!(fs::metadata(&tool).unwrap().permissions().mode() & 0o7777, 0o4755);
    assert_eq!(fs::metadata(&tool).unwrap().mtime(), 1_700_000_003);
    assert_eq!(
        fs::metadata(root.join("System/ro")).unwrap().permissions().mode() & 0o7777,
        0o555
    );
    assert_eq!(fs::metadata(root.join("System/ro")).unwrap().mtime(), 1_700_000_002);
    assert_eq!(fs::metadata(root.join("System")).unwrap().mtime(), 1_700_000_001);
    assert_eq!(
        xattr::get(&tool, "user.com.example.tag").unwrap().as_deref(),
        Some(&b"v1"[..])
    );
    // the contents are written decompressed: the compression's attribute does not come along
    assert_eq!(xattr::get(&tool, "user.com.apple.decmpfs").unwrap(), None);
    assert_eq!(fs::read_link(root.join("System/link")).unwrap(), Path::new("ro/tool"));
    let data = fs::metadata(root.join("System/data")).unwrap();
    assert_eq!(data.nlink(), 3);
    assert_eq!(fs::metadata(root.join("System/ro/data2")).unwrap().ino(), data.ino());
    assert_eq!(fs::read(root.join("System/data3")).unwrap(), b"shared");
    // BSD flags for the offline step, by inode; UF_COMPRESSED (0x20) dropped
    let sys = fs::metadata(root.join("System")).unwrap().ino();
    let tino = fs::metadata(&tool).unwrap().ino();
    assert!(w.flags.contains(&(sys, 0x80000)));
    assert!(w.flags.contains(&(tino, 0x80000)));
    assert_eq!(w.flags.len(), 2);
}

#[test]
fn a_link_to_a_name_the_archive_lacks_is_an_error() {
    let dir = tempdir();
    let links = extract::parse_links(b"=System/missing\n+System/x\n").unwrap();
    match extract::extract(&archive()[..], &links, dir.path(), &opts()) {
        Err(ExtractError::Link { path, .. }) => assert_eq!(path, "System/x"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn links_txt_that_lies() {
    assert!(extract::parse_links(b"+System/x\n").is_err(), "a + before any =");
    assert!(extract::parse_links(b"=../etc/passwd\n+x\n").is_err());
    assert!(extract::parse_links(b"=/abs\n+x\n").is_err());
    assert!(extract::parse_links(b"?what\n").is_err());
    assert_eq!(extract::parse_links(b"=a\n+b\n\n=c\n+d\n+e\n").unwrap().len(), 2);
}

#[test]
fn a_broken_archive_stops_with_the_format_error() {
    let mut bytes = archive();
    bytes.truncate(bytes.len() - 3);
    let dir = tempdir();
    match extract::extract(&bytes[..], &[], dir.path(), &opts()) {
        Err(ExtractError::Format(FormatError::Truncated { .. })) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_payload_chunks_are_read_in_order_as_one_stream() {
    let dir = tempdir();
    let bytes = archive();
    let (a, b) = bytes.split_at(bytes.len() / 2);
    // payload.000 and payload.001 as pbzx streams of stored chunks; an .ecc file beside them is not a chunk
    for (i, part) in [a, b].iter().enumerate() {
        let mut p = b"pbzx".to_vec();
        p.extend((1u64 << 24).to_be_bytes());
        p.extend((part.len() as u64).to_be_bytes());
        p.extend((part.len() as u64).to_be_bytes());
        p.extend_from_slice(part);
        fs::write(dir.path().join(format!("payload.{i:03}")), p).unwrap();
        fs::write(dir.path().join(format!("payload.{i:03}.ecc")), b"ecc").unwrap();
    }
    let out = tempdir();
    let w = extract::extract(extract::payload_reader(dir.path()).unwrap(), &[], out.path(), &opts()).unwrap();
    assert_eq!(w.files, 2);
}

struct TempDir(std::path::PathBuf);
impl TempDir {
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        // read-only directories inside: make them writable before removing
        let _ = std::process::Command::new("chmod")
            .arg("-R")
            .arg("u+w")
            .arg(&self.0)
            .status();
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "beringia-extract-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&p).unwrap();
    TempDir(p)
}

#[test]
fn only_a_subtree_rerooted() {
    // the Data volume is written from the System volume's template of it, System/Library/Templates/Data
    let mut a = Aar::new();
    a.dir("");
    a.dir("System");
    a.dir("System/ro");
    a.dir("System/ro/t");
    a.file("System/ro/t/inside", b"in", &[]);
    a.dir("System/ro/t/sub");
    a.file("System/ro/tx", b"a sibling whose name starts the same", &[]);
    a.file("System/outside", b"out", &[]);
    let dir = tempdir();
    let links =
        extract::parse_links(b"=System/ro/t/inside\n+System/ro/t/sub/again\n=System/outside\n+System/o2\n").unwrap();
    let o = Options {
        subtree: Some(b"System/ro/t".to_vec()),
        ..opts()
    };
    let w = extract::extract(&a.finish()[..], &links, dir.path(), &o).unwrap();
    assert_eq!((w.dirs, w.files, w.links), (2, 1, 1));
    assert_eq!(fs::read(dir.path().join("inside")).unwrap(), b"in");
    assert!(dir.path().join("sub").is_dir());
    assert_eq!(fs::read(dir.path().join("sub/again")).unwrap(), b"in");
    assert!(!dir.path().join("System").exists() && !dir.path().join("tx").exists() && !dir.path().join("o2").exists());
}
