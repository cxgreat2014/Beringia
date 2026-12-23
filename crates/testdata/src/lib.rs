// SPDX-License-Identifier: GPL-2.0-only
//! Makes the tests' data: files in the formats of Apple's software updates, with made-up contents.
//!
//! The repository holds no file of Apple's and no piece of one, so every test builds what it reads. These writers
//! are for that only: they do the least that gives a well-formed file, and they let a test build a broken one.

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

/// A `pbzx` stream of these chunks, each xz-compressed (true) or stored as it is (false), every chunk's flags
/// saying more may follow (Apple's packages set 0x1000000 on all but the last; readers go by the length).
pub fn pbzx(chunks: &[(&[u8], bool)]) -> Vec<u8> {
    let mut out = b"pbzx".to_vec();
    out.extend((16u64 << 20).to_be_bytes());
    for (bytes, xz) in chunks {
        let stored = if *xz {
            let mut v = Vec::new();
            lzma_rs::xz_compress(&mut &bytes[..], &mut v).expect("xz into memory");
            v
        } else {
            bytes.to_vec()
        };
        out.extend((1u64 << 24).to_be_bytes());
        out.extend((stored.len() as u64).to_be_bytes());
        out.extend(stored);
    }
    out
}

/// A `cpio` archive in the portable ASCII format (odc) of (name, st_mode, data), with its trailer. A symlink's data
/// is its target.
pub fn cpio_odc(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let trailer: (&str, u32, &[u8]) = ("TRAILER!!!", 0, b"");
    for (ino, (name, mode, data)) in entries.iter().chain([&trailer]).enumerate() {
        out.extend(
            format!(
                "070707{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}",
                1,
                ino + 1,
                mode,
                0,
                0,
                1,
                0,
                1_700_000_000u64,
                name.len() + 1,
                data.len()
            )
            .as_bytes(),
        );
        out.extend(name.as_bytes());
        out.push(0);
        out.extend_from_slice(data);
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

/// One volume of [`apfs_container`]: its name, its role (APFS_VOL_ROLE_*: 1 system, 0x40 data, 0x10 preboot, 8 vm) and
/// the volume group it is in, if any.
pub struct ApfsVolume<'a> {
    pub name: &'a str,
    pub role: u16,
    pub group: Option<[u8; 16]>,
}

fn apfs_seal(block: &mut [u8]) {
    const M: u64 = 0xffff_ffff;
    let (mut s1, mut s2) = (0u64, 0u64);
    for w in block[8..].as_chunks::<4>().0 {
        s1 = (s1 + u32::from_le_bytes(*w) as u64) % M;
        s2 = (s2 + s1) % M;
    }
    let c1 = M - ((s1 + s2) % M);
    let c2 = M - ((s1 + c1) % M);
    block[..8].copy_from_slice(&((c2 << 32) | c1).to_le_bytes());
}

fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
    b[at..at + bytes.len()].copy_from_slice(bytes);
}

/// An APFS container of 4 KiB blocks with `volumes` in slots 0, 1, ..., holding only what a reader of the volume list
/// needs: block 0 an older container superblock (xid 1, no volumes), block 1 the checkpoint's newer one (xid 2) that
/// names them, block 2 the object map, block 3 its B-tree (one root leaf, with a mapping from a later transaction that
/// a reader must pass over), blocks 4... the volume superblocks.
pub fn apfs_container(volumes: &[ApfsVolume]) -> Vec<u8> {
    const BS: usize = 4096;
    let n = volumes.len();
    let mut img = vec![0u8; BS * (4 + n)];
    for (block, xid) in [(0usize, 1u64), (1, 2)] {
        let b = &mut img[block * BS..(block + 1) * BS];
        put(b, 8, &1u64.to_le_bytes());
        put(b, 16, &xid.to_le_bytes());
        put(b, 32, b"NXSB");
        put(b, 36, &(BS as u32).to_le_bytes());
        put(b, 104, &1u32.to_le_bytes()); // nx_xp_desc_blocks
        put(b, 112, &1u64.to_le_bytes()); // nx_xp_desc_base
        put(b, 160, &2u64.to_le_bytes()); // nx_omap_oid
        if xid == 2 {
            for i in 0..n {
                put(b, 184 + 8 * i, &(1026 + i as u64).to_le_bytes());
            }
        }
        apfs_seal(b);
    }
    let om = &mut img[2 * BS..3 * BS];
    put(om, 48, &3u64.to_le_bytes()); // om_tree_oid
    apfs_seal(om);
    // (oid, xid, paddr): each volume's mapping, and one for the first from transaction 3, after the checkpoint's
    let mut entries: Vec<(u64, u64, u64)> = (0..n).map(|i| (1026 + i as u64, 1, 4 + i as u64)).collect();
    if n > 0 {
        entries.push((1026, 3, 0));
    }
    let t = &mut img[3 * BS..4 * BS];
    put(t, 32, &7u16.to_le_bytes()); // root, leaf, fixed-size keys and values
    put(t, 36, &(entries.len() as u32).to_le_bytes());
    put(t, 42, &((4 * entries.len()) as u16).to_le_bytes());
    let (kstart, vend) = (56 + 4 * entries.len(), BS - 40);
    for (i, (oid, xid, paddr)) in entries.iter().enumerate() {
        put(t, 56 + 4 * i, &((16 * i) as u16).to_le_bytes());
        put(t, 58 + 4 * i, &((16 * (i + 1)) as u16).to_le_bytes());
        put(t, kstart + 16 * i, &oid.to_le_bytes());
        put(t, kstart + 16 * i + 8, &xid.to_le_bytes());
        put(t, vend - 16 * (i + 1) + 4, &(BS as u32).to_le_bytes());
        put(t, vend - 16 * (i + 1) + 8, &paddr.to_le_bytes());
    }
    apfs_seal(t);
    for (i, v) in volumes.iter().enumerate() {
        let b = &mut img[(4 + i) * BS..(5 + i) * BS];
        put(b, 32, b"APSB");
        put(b, 36, &(i as u32).to_le_bytes());
        let in_group = v.group.is_some();
        put(b, 40, &(if in_group { 0x10u64 } else { 0 }).to_le_bytes());
        let next = if in_group && v.role == 1 {
            0x0FFF_FFFF_0000_0000u64
        } else {
            16
        };
        put(b, 176, &next.to_le_bytes());
        put(b, 192, &1u64.to_le_bytes());
        put(b, 240, &[i as u8 + 1; 16]);
        put(b, 704, v.name.as_bytes());
        put(b, 964, &v.role.to_le_bytes());
        if let Some(g) = v.group {
            put(b, 1008, &g);
        }
        apfs_seal(b);
    }
    img
}

/// The volume group of the test containers: 7299f3a4-0ad5-40ee-acc2-aa47cb3affeb.
pub const APFS_GROUP: [u8; 16] = [
    0x72, 0x99, 0xf3, 0xa4, 0x0a, 0xd5, 0x40, 0xee, 0xac, 0xc2, 0xaa, 0x47, 0xcb, 0x3a, 0xff, 0xeb,
];

/// A container laid out as the golden image's: System and Data in one group, Preboot, VM.
pub fn apfs_golden() -> Vec<u8> {
    apfs_container(&[
        ApfsVolume {
            name: "BeringiaSystem",
            role: 1,
            group: Some(APFS_GROUP),
        },
        ApfsVolume {
            name: "BeringiaSystem - Data",
            role: 0x40,
            group: Some(APFS_GROUP),
        },
        ApfsVolume {
            name: "Preboot",
            role: 0x10,
            group: None,
        },
        ApfsVolume {
            name: "VM",
            role: 8,
            group: None,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_and_im4p_encode_short_and_long_lengths() {
        assert_eq!(der(0x04, b"hi"), vec![0x04, 2, b'h', b'i']);
        let big = vec![0x5a; 300];
        let encoded = der(0x04, &big);
        assert_eq!(&encoded[..4], &[0x04, 0x82, 0x01, 0x2c]);
        assert_eq!(encoded.len(), 4 + 300);

        let wrapped = im4p(b"krnl", "test", b"payload");
        assert_eq!(wrapped[0], 0x30);
        assert!(wrapped.windows(4).any(|w| w == b"IM4P"));
        assert!(wrapped.windows(4).any(|w| w == b"krnl"));
    }

    #[test]
    fn pbze_pbzx_cpio_aar_manifest_and_apfs_golden_are_well_formed() {
        let n1 = noise(1024, 42);
        let n2 = noise(1024, 42);
        assert_eq!(n1, n2);
        assert_ne!(n1, noise(1024, 43));

        let z = pbze(b"hello world hello world hello world", 16);
        assert_eq!(&z[..4], b"pbze");

        let x = pbzx(&[(b"raw", false), (b"compressed-payload-data", true)]);
        assert_eq!(&x[..4], b"pbzx");

        let cpio = cpio_odc(&[("usr/bin/hello", 0o100755, b"hi")]);
        assert!(cpio.starts_with(b"070707"));
        assert!(cpio.windows(10).any(|w| w == b"TRAILER!!!"));

        let mut aar = Aar::new();
        aar.dir("Library");
        aar.file("Library/a.txt", b"abc", &[("com.apple.quarantine", b"0081")]);
        aar.symlink("Library/link", "a.txt");
        let aar_bytes = aar.finish();
        assert!(aar_bytes.starts_with(b"AA01"));

        let man = manifest(b"./etc/hosts type=file\n");
        assert!(man.windows(4).any(|w| w == b"xmtr"));

        let apfs = apfs_golden();
        assert_eq!(apfs.len(), 4096 * 8);
        assert_eq!(&apfs[32..36], b"NXSB");
        assert_eq!(&apfs[4096 + 32..4096 + 36], b"NXSB");
        assert_eq!(&apfs[4 * 4096 + 32..4 * 4096 + 36], b"APSB");
        assert_eq!(&apfs[4 * 4096 + 704..4 * 4096 + 718], b"BeringiaSystem");
    }
}
