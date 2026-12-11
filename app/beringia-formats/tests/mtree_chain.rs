// SPDX-License-Identifier: GPL-2.0-only
//! The readers stacked as the manifest of a system volume stacks the formats: IM4P, pbze, Apple Archive, mtree.
use std::io::{BufReader, Read};

use beringia_formats::{aar, im4p, mtree, pbze};

#[test]
fn each_reader_reads_from_the_one_before() {
    let text = ". type=dir inode=2\n/set type=file\nusr type=dir inode=3\nfile\\040one inode=4\n..\n..\n";
    let file = beringia_testdata::manifest(text.as_bytes());

    let container = im4p::parse(&file).unwrap();
    assert_eq!((&container.kind, container.description), (b"xmtr", "0"));
    let mut archive = aar::Reader::new(pbze::Reader::new(container.payload).unwrap());

    let first = archive.next_entry().unwrap().unwrap();
    assert_eq!((first.path.as_slice(), first.size), (&b"digest.db"[..], 3000));
    // its contents are not read: the next entry is found all the same
    let second = archive.next_entry().unwrap().unwrap();
    assert_eq!(
        (second.path.as_slice(), second.size),
        (&b"mtree.txt"[..], text.len() as u64)
    );

    let mut whole = String::new();
    archive.data().read_to_string(&mut whole).unwrap();
    assert_eq!(whole, text);
    assert!(archive.next_entry().unwrap().is_none());

    let paths: Vec<Vec<u8>> = mtree::records(BufReader::new(text.as_bytes()))
        .map(|r| r.unwrap().path)
        .collect();
    assert_eq!(paths, [&b""[..], b"usr", b"usr/file one"]);
}
