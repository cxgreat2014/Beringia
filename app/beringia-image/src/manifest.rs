// SPDX-License-Identifier: GPL-2.0-only
//! The manifest of the sealed system volume, as a full update carries it beside the volume's root hash
//! (`*.dmg.aea.x86.mtree`): an IM4P of type `xmtr`; in it a `pbze` stream; in that an Apple Archive with the
//! manifest's text, `mtree.txt`, and the files' digests, `digest.db` (not read here).
use std::io::BufReader;

use beringia_formats::mtree::{self, Record};
use beringia_formats::{aar, im4p, pbze, FormatError};

/// The manifest's records, read as they are asked for.
pub struct Records<'a>(mtree::Records<BufReader<aar::IntoData<pbze::Reader<&'a [u8]>>>>);

impl Iterator for Records<'_> {
    type Item = Result<Record, FormatError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}

/// Opens the manifest file's bytes.
pub fn records(file: &[u8]) -> Result<Records<'_>, FormatError> {
    let container = im4p::parse(file)?;
    if &container.kind != b"xmtr" {
        let detail = format!(
            "an IM4P of type {:?}, not \"xmtr\"",
            String::from_utf8_lossy(&container.kind)
        );
        return Err(FormatError::invalid("system volume manifest", 0, detail));
    }
    let mut archive = aar::Reader::new(pbze::Reader::new(container.payload)?);
    while let Some(entry) = archive.next_entry()? {
        if entry.kind == aar::EntryKind::File && entry.path == b"mtree.txt" {
            return Ok(Records(mtree::records(BufReader::new(archive.into_data()))));
        }
    }
    Err(FormatError::invalid(
        "system volume manifest",
        0,
        "no mtree.txt in its archive",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use beringia_testdata::{im4p, manifest, pbze, Aar};

    #[test]
    fn the_chain_from_the_file_to_the_records() {
        let text: String = std::iter::once(". type=dir inode=2\n/set type=file\n".to_string())
            .chain((0..5000).map(|i| format!("file\\040{i} inode={}\n", 100 + i)))
            .collect();
        let file = manifest(text.as_bytes());
        let all: Vec<Record> = records(&file).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(all.len(), 5001);
        assert_eq!((all[0].path.as_slice(), all[0].inode), (&b""[..], Some(2)));
        assert_eq!(
            (all[5000].path.as_slice(), all[5000].inode),
            (&b"file 4999"[..], Some(5099))
        );
    }

    #[test]
    fn files_that_are_not_a_manifest() {
        let mut archive = Aar::new();
        archive.file("digest.db", b"x", &[]);
        archive.dir("mtree.txt");
        let without = im4p(b"xmtr", "0", &pbze(&archive.finish(), 4096));
        let no_text = |r: Result<Records, FormatError>| matches!(r, Err(FormatError::Invalid { detail, .. }) if detail.contains("mtree.txt"));
        assert!(no_text(records(&without)));
        let other = im4p(b"krnl", "0", b"a kernel");
        assert!(matches!(records(&other), Err(FormatError::Invalid { detail, .. }) if detail.contains("krnl")));
        assert!(records(b"not DER at all").is_err());
        let cut = manifest(b". type=dir\n");
        assert!(matches!(
            records(&cut[..cut.len() - 20]),
            Err(FormatError::Truncated { .. })
        ));
    }

    #[test]
    fn a_line_that_is_not_mtree_ends_the_records_with_its_error() {
        let file = manifest(b". type=dir inode=2\nf inode=3\ng inode=three\nh inode=4\n");
        let got: Vec<_> = records(&file).unwrap().collect();
        assert_eq!(got.len(), 3);
        assert!(got[0].is_ok() && got[1].is_ok());
        assert!(matches!(
            &got[2],
            Err(FormatError::Invalid {
                what: "mtree inode",
                ..
            })
        ));
    }
}
