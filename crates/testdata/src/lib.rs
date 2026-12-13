// SPDX-License-Identifier: GPL-2.0-only
//! Makes the tests' data: files in the formats of Apple's software updates, with made-up contents.
//!
//! The repository holds no file of Apple's and no piece of one, so every test builds what it reads. These writers
//! are for that only: they do the least that gives a well-formed file, and they let a test build a broken one.

pub mod apfs;

/// One DER element: the tag, the length in its shortest form, the content.
pub fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let significant = &bytes[bytes.iter().position(|&b| b != 0).expect("len is not 0")..];
        out.push(0x80 | significant.len() as u8);
        out.extend_from_slice(significant);
    }
    out.extend_from_slice(content);
    out
}

/// An Image4 payload container around `payload`.
pub fn im4p(kind: &[u8; 4], description: &str, payload: &[u8]) -> Vec<u8> {
    let fields = [
        der(0x16, b"IM4P"),
        der(0x16, kind),
        der(0x16, description.as_bytes()),
        der(0x04, payload),
    ];
    der(0x30, &fields.concat())
}

/// `data` as a `pbze` stream with blocks of `block` bytes: LZFSE where that is smaller, else stored as it is.
pub fn pbze(data: &[u8], block: usize) -> Vec<u8> {
    let mut out = b"pbze".to_vec();
    out.extend((block as u64).to_be_bytes());
    for chunk in data.chunks(block) {
        let mut packed = Vec::new();
        lzfse_rust::encode_bytes(chunk, &mut packed).expect("LZFSE into memory");
        let stored = if packed.len() < chunk.len() { &packed[..] } else { chunk };
        out.extend((chunk.len() as u64).to_be_bytes());
        out.extend((stored.len() as u64).to_be_bytes());
        out.extend_from_slice(stored);
    }
    out
}

/// `len` bytes no compressor shrinks, the same for the same `seed`.
pub fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

/// One field of an Apple Archive entry's header. Keys are three letters.
pub enum Field {
    /// A key that is its own value (shape `*`).
    Flag(&'static str),
    /// An integer of 1, 2, 4 or 8 bytes.
    Int(&'static str, u8, u64),
    /// Text (shape `P`).
    Text(&'static str, Vec<u8>),
    /// A value of a fixed size under the shape letter given: a checksum, a time.
    Raw(&'static str, u8, Vec<u8>),
    /// A blob under the shape letter given (`A`, `B` or `C`: its length in 2, 4 or 8 bytes).
    Blob(&'static str, u8, Vec<u8>),
}

/// An Apple Archive, entry by entry.
pub struct Aar {
    magic: [u8; 4],
    bytes: Vec<u8>,
}

impl Default for Aar {
    fn default() -> Self {
        Aar::new()
    }
}

impl Aar {
    pub fn new() -> Self {
        Aar::with_magic(b"AA01")
    }

    pub fn with_magic(magic: &[u8; 4]) -> Self {
        Aar {
            magic: *magic,
            bytes: Vec::new(),
        }
    }

    /// An entry of exactly these fields, in this order; the blobs follow the header in the same order.
    pub fn entry(&mut self, fields: &[Field]) {
        let (mut header, mut blobs) = (Vec::new(), Vec::new());
        for field in fields {
            let (key, shape) = match field {
                Field::Flag(key) => (key, b'*'),
                Field::Int(key, size, _) => (key, b'0' + size),
                Field::Text(key, _) => (key, b'P'),
                Field::Raw(key, shape, _) | Field::Blob(key, shape, _) => (key, *shape),
            };
            assert_eq!(key.len(), 3, "{key}");
            header.extend_from_slice(key.as_bytes());
            header.push(shape);
            match field {
                Field::Flag(_) => {}
                Field::Int(_, size, value) => header.extend_from_slice(&value.to_le_bytes()[..usize::from(*size)]),
                Field::Text(_, text) => {
                    header.extend((text.len() as u16).to_le_bytes());
                    header.extend_from_slice(text);
                }
                Field::Raw(_, _, bytes) => header.extend_from_slice(bytes),
                Field::Blob(_, shape, blob) => {
                    let width = match shape {
                        b'A' => 2,
                        b'B' => 4,
                        b'C' => 8,
                        other => panic!("blob shape {}", *other as char),
                    };
                    header.extend_from_slice(&(blob.len() as u64).to_le_bytes()[..width]);
                    blobs.extend_from_slice(blob);
                }
            }
        }
        self.bytes.extend_from_slice(&self.magic);
        self.bytes.extend(
            u16::try_from(6 + header.len())
                .expect("a header of at most 64 KiB")
                .to_le_bytes(),
        );
        self.bytes.extend(header);
        self.bytes.extend(blobs);
    }

    fn common(kind: u8, path: &str, mode: u64) -> Vec<Field> {
        vec![
            Field::Int("TYP", 1, u64::from(kind)),
            Field::Text("PAT", path.as_bytes().to_vec()),
            Field::Int("UID", 1, 0),
            Field::Int("GID", 1, 0),
            Field::Int("MOD", 2, mode),
            Field::Int("FLG", 4, 0),
        ]
    }

    /// A directory, root:wheel 0755. The archive's root is the empty path.
    pub fn dir(&mut self, path: &str) {
        self.entry(&Aar::common(b'D', path, 0o755));
    }

    /// A file, root:wheel 0644, with these extended attributes.
    pub fn file(&mut self, path: &str, data: &[u8], xattrs: &[(&str, &[u8])]) {
        let mut fields = Aar::common(b'F', path, 0o644);
        if !xattrs.is_empty() {
            let mut blob = Vec::new();
            for (name, value) in xattrs {
                blob.extend((4 + name.len() as u32 + 1 + value.len() as u32).to_le_bytes());
                blob.extend_from_slice(name.as_bytes());
                blob.push(0);
                blob.extend_from_slice(value);
            }
            fields.push(Field::Blob("XAT", b'A', blob));
        }
        fields.push(Field::Blob("DAT", b'B', data.to_vec()));
        self.entry(&fields);
    }

    pub fn symlink(&mut self, path: &str, target: &str) {
        let mut fields = Aar::common(b'L', path, 0o755);
        fields.insert(2, Field::Text("LNK", target.as_bytes().to_vec()));
        self.entry(&fields);
    }

    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

/// A system volume's manifest as an update carries it: an IM4P of type `xmtr` around a `pbze` stream of an Apple
/// Archive that holds `mtree.txt` (this text) and `digest.db`.
pub fn manifest(mtree: &[u8]) -> Vec<u8> {
    let mut archive = Aar::new();
    archive.file("digest.db", &noise(3000, 7), &[]);
    archive.file("mtree.txt", mtree, &[]);
    im4p(b"xmtr", "0", &pbze(&archive.finish(), 1 << 14))
}
