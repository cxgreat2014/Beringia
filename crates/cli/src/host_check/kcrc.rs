// SPDX-License-Identifier: GPL-2.0-only
//! The symbol versions (CONFIG_MODVERSIONS) a Linux kernel image exports, and the ones a module asks for (moved from
//! tools/beringia/kcrc.py, migration step 5).
//!
//! A module loads only when every kernel symbol it imports has, in the running kernel, the CRC the module was built
//! with. vermagic's release string does not show that: two configurations of one release share it and differ in
//! thousands of CRCs (docs/research/2026-12-09-launcher-phase0.md, I1). The running kernel does not hand its CRCs to an
//! unprivileged reader; its image on the Windows side does, and the image that is the running kernel is the one that
//! holds /proc/version's text.
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    b.get(o..o + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| "truncated".into())
}
fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| "truncated".into())
}
fn u64_at(b: &[u8], o: usize) -> Result<u64, String> {
    b.get(o..o + 8)
        .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| "truncated".into())
}
fn cstr(b: &[u8], start: usize) -> Result<String, String> {
    let rest = b.get(start..).ok_or("truncated")?;
    let end = rest.iter().position(|c| *c == 0).ok_or("unterminated string")?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// name -> (address, file offset, size) of a little-endian ELF64's sections.
pub fn sections(elf: &[u8]) -> Result<HashMap<String, (u64, u64, u64)>, String> {
    if elf.get(..6) != Some(b"\x7fELF\x02\x01".as_slice()) {
        return Err("not a little-endian ELF64".into());
    }
    let shoff = u64_at(elf, 0x28)? as usize;
    let (shentsize, shnum, shstrndx) = (
        u16_at(elf, 0x3a)? as usize,
        u16_at(elf, 0x3c)? as usize,
        u16_at(elf, 0x3e)? as usize,
    );
    if shnum == 0 || shstrndx >= shnum {
        return Err("no section headers".into());
    }
    let header = |i: usize| -> Result<(u32, u64, u64, u64), String> {
        let h = shoff + i * shentsize;
        Ok((
            u32_at(elf, h)?,
            u64_at(elf, h + 16)?,
            u64_at(elf, h + 24)?,
            u64_at(elf, h + 32)?,
        ))
    };
    let stroff = header(shstrndx)?.2 as usize;
    let mut out = HashMap::new();
    for i in 0..shnum {
        let (name, addr, off, size) = header(i)?;
        out.insert(cstr(elf, stroff + name as usize)?, (addr, off, size));
    }
    Ok(out)
}

fn tool(argv: &[&str], data: &[u8]) -> Vec<u8> {
    let Ok(mut c) = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let mut input = c.stdin.take().unwrap();
    let data = data.to_vec();
    let w = std::thread::spawn(move || {
        use std::io::Write;
        let _ = input.write_all(&data);
    });
    let mut out = Vec::new();
    let _ = c.stdout.take().unwrap().read_to_end(&mut out);
    let _ = c.wait();
    let _ = w.join();
    out
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// The ELF inside a bzImage (as the kernel's scripts/extract-vmlinux finds it), the image itself when it is one, None
/// when there is none.
pub fn extract_vmlinux(image: &[u8]) -> Option<Vec<u8>> {
    if image.starts_with(b"\x7fELF") {
        return Some(image.to_vec());
    }
    type Decode = fn(&[u8]) -> Vec<u8>;
    let gzip: Decode = |d| {
        let mut out = Vec::new();
        let _ = flate2::read::MultiGzDecoder::new(d).read_to_end(&mut out);
        out
    };
    let xz: Decode = |d| {
        let mut out = Vec::new();
        let _ = lzma_rs::xz_decompress(&mut std::io::BufReader::new(d), &mut out);
        out
    };
    let bz2: Decode = |d| tool(&["bzip2", "-dc"], d);
    let zstd: Decode = |d| tool(&["zstd", "-dc"], d);
    for (magic, decode) in [
        (&b"\x1f\x8b\x08"[..], gzip),
        (b"\xfd7zXZ\x00", xz),
        (b"BZh", bz2),
        (b"\x28\xb5\x2f\xfd", zstd),
    ] {
        let mut pos = find(image, magic, 0);
        while let Some(p) = pos {
            let out = decode(&image[p..]);
            if out.starts_with(b"\x7fELF") {
                return Some(out);
            }
            pos = find(image, magic, p + 1);
        }
    }
    None
}

/// symbol -> CRC for everything the image exports. The export tables hold 32-bit place-relative references (x86_64:
/// struct kernel_symbol's value, name and namespace offsets), the CRC tables one u32 an entry, in the same order.
pub fn kernel_crcs(vmlinux: &[u8]) -> Result<BTreeMap<String, u32>, String> {
    let secs = sections(vmlinux)?;
    let get = |n: &str| {
        secs.get(n)
            .copied()
            .ok_or_else(|| format!("no {n} section (a kernel without CONFIG_MODVERSIONS?)"))
    };
    let (str_addr, str_off, _) = get("__ksymtab_strings")?;
    let tables = [
        (get("__ksymtab")?, get("__kcrctab")?),
        (get("__ksymtab_gpl")?, get("__kcrctab_gpl")?),
    ];
    let mut out = BTreeMap::new();
    for ((addr, off, size), (_, crc_off, crc_size)) in tables {
        if size / 12 != crc_size / 4 {
            return Err("the export table and the CRC table differ in length".into());
        }
        for i in 0..size / 12 {
            let rel = u32_at(vmlinux, (off + 12 * i + 4) as usize)? as i32 as i64;
            let start = str_off as i64 + (addr + 12 * i + 4) as i64 + rel - str_addr as i64;
            let name = cstr(vmlinux, usize::try_from(start).map_err(|_| "a name outside the image")?)?;
            out.insert(name, u32_at(vmlinux, (crc_off + 4 * i) as usize)?);
        }
    }
    Ok(out)
}

/// (vermagic, {symbol: CRC}) of a module: .modinfo's vermagic= and the __versions records (struct modversion_info: an
/// unsigned long and a 56-byte name).
pub fn module_info(ko: &[u8]) -> Result<(String, BTreeMap<String, u32>), String> {
    let secs = sections(ko)?;
    let mut vermagic = String::new();
    if let Some((_, off, size)) = secs.get(".modinfo") {
        let b = ko.get(*off as usize..(off + size) as usize).ok_or("truncated")?;
        for f in b.split(|c| *c == 0) {
            if let Some(v) = f.strip_prefix(b"vermagic=") {
                vermagic = String::from_utf8_lossy(v).trim().to_string();
            }
        }
    }
    let mut versions = BTreeMap::new();
    if let Some((_, off, size)) = secs.get("__versions") {
        for i in 0..size / 64 {
            let r = (off + 64 * i) as usize;
            let crc = u64_at(ko, r)? as u32;
            versions.insert(cstr(ko, r + 8)?.chars().take(56).collect(), crc);
        }
    }
    Ok((vermagic, versions))
}

/// drive letter -> where WSL mounts it, from /proc/mounts ("C:\134 /mnt/c 9p ...").
pub fn drive_mounts(mounts: &str) -> BTreeMap<char, String> {
    let mut out = BTreeMap::new();
    for line in mounts.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 2 {
            continue;
        }
        let src = f[0].as_bytes();
        let letter = src.first().copied().filter(u8::is_ascii_alphabetic);
        let tail = f[0].get(2..).unwrap_or("x");
        if let (Some(l), true, true) = (
            letter,
            src.get(1) == Some(&b':'),
            ["", "\\134", "\\", "/"].contains(&tail),
        ) {
            out.entry(l.to_ascii_lowercase() as char)
                .or_insert_with(|| f[1].replace("\\040", " "));
        }
    }
    out
}

/// A Windows path as WSL sees it, None when its drive is not mounted.
pub fn windows_path(path: &str, drives: &BTreeMap<char, String>) -> Option<String> {
    let p = path.trim();
    let b = p.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !(b[2] == b'\\' || b[2] == b'/') {
        return None;
    }
    let base = drives.get(&(b[0].to_ascii_lowercase() as char))?;
    let rest: Vec<&str> = p[2..].split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    Some(format!("{}/{}", base.trim_end_matches('/'), rest.join("/")))
}

/// Where the running kernel's image can be: the kernel= of a .wslconfig (the value is written with doubled
/// backslashes), then the kernel WSL installs, the store package's and the inbox one's.
pub fn candidate_images(mounts: &str) -> Vec<String> {
    let drives = drive_mounts(mounts);
    let mut out: Vec<String> = Vec::new();
    let Some(c) = drives.get(&'c') else { return out };
    let c = c.trim_end_matches('/');
    let mut configs: Vec<_> = std::fs::read_dir(format!("{c}/Users"))
        .map(|d| {
            d.flatten()
                .map(|e| e.path().join(".wslconfig"))
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default();
    configs.sort();
    for cfg in configs {
        let Ok(bytes) = std::fs::read(&cfg) else { continue };
        let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).into_owned();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            if k.trim() != "kernel" {
                continue;
            }
            if let Some(p) = windows_path(&v.trim().replace("\\\\", "\\"), &drives) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out.push(format!("{c}/Program Files/WSL/tools/kernel"));
    out.push(format!("{c}/Windows/System32/lxss/tools/kernel"));
    out
}

/// (CRCs, the image they came from), or (None, why not).
pub fn running_kernel_crcs(proc_version: &str, mounts: &str) -> (Option<BTreeMap<String, u32>>, String) {
    let banner = proc_version.trim().as_bytes();
    if banner.is_empty() {
        return (None, "/proc/version is empty".into());
    }
    let tried = candidate_images(mounts);
    for path in &tried {
        let Ok(image) = std::fs::read(Path::new(path)) else {
            continue;
        };
        let Some(vmlinux) = extract_vmlinux(&image) else {
            continue;
        };
        if find(&vmlinux, banner, 0).is_none() {
            continue;
        }
        return match kernel_crcs(&vmlinux) {
            Ok(c) => (Some(c), path.clone()),
            Err(e) => (None, format!("{path}: {e}")),
        };
    }
    let list = if tried.is_empty() {
        "(no Windows drive C: mounted)".to_string()
    } else {
        tried.join(", ")
    };
    (None, format!("no image of the running kernel among {list}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A little-endian ELF64 with these sections: (name, address, bytes).
    fn elf(sections: &[(&str, u64, Vec<u8>)]) -> Vec<u8> {
        let mut names = vec![0u8];
        let mut offs = Vec::new();
        for (n, _, _) in sections {
            offs.push(names.len() as u32);
            names.extend_from_slice(n.as_bytes());
            names.push(0);
        }
        let shstr = names.len() as u32;
        names.extend_from_slice(b".shstrtab\0");
        let mut body = Vec::new();
        let mut placed = Vec::new();
        for (_, addr, data) in sections {
            placed.push((*addr, 64 + body.len() as u64, data.len() as u64));
            body.extend_from_slice(data);
        }
        let str_off = 64 + body.len() as u64;
        body.extend_from_slice(&names);
        let shoff = 64 + body.len() as u64;
        let mut hdr = vec![0u8; 64];
        hdr[..6].copy_from_slice(b"\x7fELF\x02\x01");
        hdr[0x28..0x30].copy_from_slice(&shoff.to_le_bytes());
        hdr[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        hdr[0x3c..0x3e].copy_from_slice(&(sections.len() as u16 + 2).to_le_bytes());
        hdr[0x3e..0x40].copy_from_slice(&(sections.len() as u16 + 1).to_le_bytes());
        let sh = |name: u32, kind: u32, addr: u64, off: u64, size: u64| {
            let mut v = Vec::new();
            v.extend_from_slice(&name.to_le_bytes());
            v.extend_from_slice(&kind.to_le_bytes());
            v.extend_from_slice(&0u64.to_le_bytes());
            v.extend_from_slice(&addr.to_le_bytes());
            v.extend_from_slice(&off.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&[0u8; 8]);
            v.extend_from_slice(&1u64.to_le_bytes());
            v.extend_from_slice(&0u64.to_le_bytes());
            v
        };
        let mut out = hdr;
        out.extend(body);
        out.extend(vec![0u8; 64]);
        for (n, (addr, off, size)) in offs.iter().zip(placed) {
            out.extend(sh(*n, 1, addr, off, size));
        }
        out.extend(sh(shstr, 3, 0, str_off, names.len() as u64));
        out
    }

    fn kernel(exports: &[(&str, u32)], gpl: &[(&str, u32)], banner: &str) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut at = HashMap::new();
        for (n, _) in exports.iter().chain(gpl) {
            at.insert(*n, strings.len() as i64);
            strings.extend_from_slice(n.as_bytes());
            strings.push(0);
        }
        let str_addr = 0x9000i64;
        let mut secs = vec![(".rodata", 0x1000u64, [banner.as_bytes(), b"\n\0"].concat())];
        let mut addr = 0x2000u64;
        for (tab, ctab, syms) in [
            ("__ksymtab", "__kcrctab", exports),
            ("__ksymtab_gpl", "__kcrctab_gpl", gpl),
        ] {
            let (mut t, mut c) = (Vec::new(), Vec::new());
            for (i, (n, crc)) in syms.iter().enumerate() {
                let field = addr as i64 + 12 * i as i64 + 4;
                t.extend_from_slice(&0i32.to_le_bytes());
                t.extend_from_slice(&((str_addr + at[n] - field) as i32).to_le_bytes());
                t.extend_from_slice(&0i32.to_le_bytes());
                c.extend_from_slice(&crc.to_le_bytes());
            }
            secs.push((tab, addr, t));
            secs.push((ctab, addr + 0x800, c));
            addr += 0x1000;
        }
        secs.push(("__ksymtab_strings", str_addr as u64, strings));
        elf(&secs)
    }

    fn gz(b: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    const BANNER: &str = "Linux version 6.18.58.1-test (a@b) #1";

    #[test]
    fn kernel_crcs_reads_both_export_tables_and_needs_them() {
        let k = kernel(
            &[("printk", 0x11111111), ("kfree", 0x22222222)],
            &[("module_layout", 0xdeadbeef)],
            BANNER,
        );
        let want: BTreeMap<String, u32> = [
            ("printk", 0x11111111),
            ("kfree", 0x22222222),
            ("module_layout", 0xdeadbeef),
        ]
        .iter()
        .map(|(n, c)| (n.to_string(), *c))
        .collect();
        assert_eq!(kernel_crcs(&k).unwrap(), want);
        assert!(kernel_crcs(&elf(&[(".rodata", 0x1000, b"x".to_vec())])).is_err());
    }

    #[test]
    fn module_info_reads_vermagic_and_versions() {
        let vm = "6.18.58.1-test SMP preempt mod_unload modversions";
        let mut recs = Vec::new();
        for (n, c) in [("printk", 0x11111111u64), ("bh_alloc", 5)] {
            recs.extend_from_slice(&c.to_le_bytes());
            let mut name = n.as_bytes().to_vec();
            name.resize(56, 0);
            recs.extend(name);
        }
        let m = elf(&[
            (
                ".modinfo",
                0,
                [b"license=GPL\0vermagic=".as_slice(), vm.as_bytes(), b"\0"].concat(),
            ),
            ("__versions", 0, recs),
        ]);
        let (v, s) = module_info(&m).unwrap();
        assert_eq!(v, vm);
        assert_eq!(s.get("printk"), Some(&0x11111111));
        assert_eq!(s.get("bh_alloc"), Some(&5));
        assert_eq!(
            module_info(&elf(&[(".text", 0, b"x".to_vec())])).unwrap(),
            (String::new(), BTreeMap::new())
        );
        assert!(module_info(b"KO").is_err());
    }

    #[test]
    fn extract_vmlinux_finds_the_gzip_stream_inside_an_image() {
        let k = kernel(&[("printk", 1)], &[], BANNER);
        let mut junk = b"MZ".to_vec();
        for _ in 0..3 {
            junk.extend(0..=255u8);
        }
        junk.extend([0x1f, 0x8b, 0x08, 0xff]);
        let image = [junk.clone(), gz(&k), b"trailer".to_vec()].concat();
        assert_eq!(extract_vmlinux(&image), Some(k.clone()));
        assert_eq!(extract_vmlinux(&k), Some(k));
        assert_eq!(extract_vmlinux(&junk), None);
    }

    #[test]
    fn drive_mounts_and_windows_paths() {
        let d =
            drive_mounts("none /usr/lib/wsl/lib overlay ro 0 0\nC:\\134 /mnt/c 9p rw 0 0\nE:\\134 /mnt/e 9p rw 0 0\n");
        assert_eq!(
            d.iter().map(|(k, v)| (*k, v.as_str())).collect::<Vec<_>>(),
            [('c', "/mnt/c"), ('e', "/mnt/e")]
        );
        assert_eq!(
            windows_path("C:\\Users\\me\\k\\bzImage", &d).as_deref(),
            Some("/mnt/c/Users/me/k/bzImage")
        );
        assert_eq!(windows_path("D:\\k", &d), None);
        assert_eq!(windows_path("relative\\k", &d), None);
    }

    #[test]
    fn running_kernel_is_the_image_that_holds_proc_version() {
        let root = std::env::temp_dir().join(format!("beringia-kcrc-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Users/me")).unwrap();
        std::fs::create_dir_all(root.join("Program Files/WSL/tools")).unwrap();
        let other = kernel(&[("printk", 0xaaaa)], &[], "Linux version 6.18.58.1-test (x@custom) #2");
        let stock = kernel(&[("printk", 0xbbbb)], &[], "Linux version 6.18.58.1-test (root@ms) #1");
        std::fs::write(root.join("Users/me/bzImage"), [b"MZ".to_vec(), gz(&other)].concat()).unwrap();
        std::fs::write(
            root.join("Program Files/WSL/tools/kernel"),
            [b"MZ".to_vec(), gz(&stock)].concat(),
        )
        .unwrap();
        std::fs::write(
            root.join("Users/me/.wslconfig"),
            "[wsl2]\nkernel=C:\\\\Users\\\\me\\\\bzImage\n",
        )
        .unwrap();
        let mounts = format!("C:\\134 {} 9p rw 0 0\n", root.display());
        let (c, where_) = running_kernel_crcs("Linux version 6.18.58.1-test (root@ms) #1\n", &mounts);
        assert_eq!(c.unwrap().get("printk"), Some(&0xbbbb));
        assert!(where_.ends_with("/Program Files/WSL/tools/kernel"));
        let (c, _) = running_kernel_crcs("Linux version 6.18.58.1-test (x@custom) #2\n", &mounts);
        assert_eq!(c.unwrap().get("printk"), Some(&0xaaaa));
        let (c, why) = running_kernel_crcs("Linux version 6.99 (someone@else) #9\n", &mounts);
        assert!(c.is_none() && why.contains("no image of the running kernel"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
