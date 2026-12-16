// SPDX-License-Identifier: GPL-2.0-only
//! `beringia debug dyldsym CACHE [--slide SLIDE] [ADDR...]` (was tools/debug/dyldsym.py): user-space addresses that
//! point into macOS's dyld shared cache (x86_64) named.
//!
//! ```text
//! beringia debug dyldsym CACHE --slide 0x3a4000 0x7ff802eba5c6   each address named
//! beringia debug dyldsym CACHE < dump.txt                         a "BERINGIA dump" (beringia_xnu.ko dump=NAME),
//!                                                                 annotated
//! ```
//!
//! CACHE is the main cache file (…/System/Library/dyld/dyld_shared_cache_x86_64h); its subcaches (CACHE.01, .02, …)
//! and CACHE.map must be next to it. In dump mode the slide is taken from each "task image … cache_slide …" line, and
//! each "user rip" line is followed by a line per address in it. Names come from the images' symbol tables in the
//! cache (exported and other global symbols; the local ones live in a .symbols file Apple does not ship in the OTA),
//! so a frame inside a static function shows the nearest global symbol before it: read "+offset" with that in mind.
//! An address in no image of the cache but within 64 MiB of the task's image is "main+OFFSET".
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use beringia_perf::py;
use regex::Regex;

const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x2;
const MH_MAGIC_64: u32 = 0xfeed_facf;

/// The cache's files and what they map: an address is i128 so that one below every mapping (an address less its
/// slide) is just not found.
pub struct Cache {
    files: Vec<Vec<u8>>,
    /// (address, size, file, offset in the file), sorted
    mappings: Vec<(i128, i128, usize, i128)>,
    /// (start, end, path) of each image's __TEXT, sorted
    images: Vec<(i128, i128, String)>,
    symtabs: HashMap<i128, Vec<(i128, String)>>,
}

/// A struct of `size` bytes at `at` in `b`, or the error Python's struct.unpack_from gives for one that runs past
/// the end (a broken cache, image header or load command).
fn unpack(b: &[u8], at: usize, size: usize) -> Result<&[u8], String> {
    b.get(at..at + size).ok_or_else(|| {
        format!(
            "unpack_from requires a buffer of at least {} bytes for unpacking {size} bytes at offset {at} (actual buffer size is {})",
            at + size,
            b.len()
        )
    })
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

impl Cache {
    /// The cache at `path`, its subcaches and its .map.
    pub fn open(path: &str) -> Result<Cache, String> {
        let dir = Path::new(path).parent().map_or("", |p| p.to_str().unwrap_or(""));
        let listed = fs::read_dir(if dir.is_empty() { "." } else { dir })
            .map_err(|e| py::os_error(&e, if dir.is_empty() { "." } else { dir }))?;
        let mut subs: Vec<String> = listed
            .flatten()
            .map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                if dir.is_empty() {
                    n
                } else if dir.ends_with('/') {
                    format!("{dir}{n}")
                } else {
                    format!("{dir}/{n}")
                }
            })
            .filter(|p| {
                p.strip_prefix(path)
                    .and_then(|r| r.strip_prefix('.'))
                    .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
            })
            .collect();
        subs.sort();
        let mut c = Cache {
            files: Vec::new(),
            mappings: Vec::new(),
            images: Vec::new(),
            symtabs: HashMap::new(),
        };
        for (i, p) in std::iter::once(path.to_string()).chain(subs).enumerate() {
            let m = fs::read(&p).map_err(|e| py::os_error(&e, &p))?;
            if m.is_empty() {
                return Err("cannot mmap an empty file".to_string());
            }
            if !m.starts_with(b"dyld") {
                return Err(format!("{p}: not a dyld shared cache"));
            }
            let h = unpack(&m, 0x10, 8)?;
            let (moff, mcount) = (u32_at(h, 0) as usize, u32_at(h, 4));
            for j in 0..mcount as usize {
                let e = unpack(&m, moff + 32 * j, 32)?;
                let (addr, size, foff) = (u64_at(e, 0), u64_at(e, 8), u64_at(e, 16));
                c.mappings.push((addr as i128, size as i128, i, foff as i128));
            }
            c.files.push(m);
        }
        c.mappings.sort();
        c.images = read_map(&format!("{path}.map"))?;
        Ok(c)
    }

    /// `n` bytes at `addr`: None outside every mapping; fewer than `n` where the file ends first.
    fn read(&self, addr: i128, n: usize) -> Option<&[u8]> {
        let i = self.mappings.partition_point(|m| m.0 <= addr).checked_sub(1)?;
        let (a, size, fi, foff) = self.mappings[i];
        if addr + n as i128 > a + size {
            return None;
        }
        let m = &self.files[fi];
        let start = (foff + addr - a).clamp(0, m.len() as i128) as usize;
        let end = (foff + addr - a + n as i128).clamp(0, m.len() as i128) as usize;
        Some(&m[start..end.max(start)])
    }

    fn image_of(&self, addr: i128) -> Option<&(i128, i128, String)> {
        let i = self.images.partition_point(|m| m.0 <= addr).checked_sub(1)?;
        let img = &self.images[i];
        (img.0 <= addr && addr < img.1).then_some(img)
    }

    /// The sorted (address, name) of the symbol table of the image whose Mach-O header is at `start`.
    fn symbols(&mut self, start: i128) -> Result<&[(i128, String)], String> {
        if !self.symtabs.contains_key(&start) {
            let syms = self.read_symbols(start)?;
            self.symtabs.insert(start, syms);
        }
        Ok(&self.symtabs[&start])
    }

    fn read_symbols(&self, start: i128) -> Result<Vec<(i128, String)>, String> {
        let mut syms = Vec::new();
        let hdr = self.read(start, 32).unwrap_or(&[]);
        if !hdr.is_empty() && u32_at(unpack(hdr, 0, 4)?, 0) == MH_MAGIC_64 {
            let h = unpack(hdr, 16, 8)?;
            let (ncmds, sizeofcmds) = (u32_at(h, 0), u32_at(h, 4));
            let cmds = self.read(start + 32, sizeofcmds as usize).unwrap_or(&[]);
            let (mut linkedit, mut symtab) = (None, None);
            let mut off = 0usize;
            for _ in 0..ncmds {
                let c = unpack(cmds, off, 8)?;
                let (cmd, size) = (u32_at(c, 0), u32_at(c, 4));
                let segname = cmds.get(off + 8..(off + 24).min(cmds.len())).unwrap_or(&[]);
                let segname = &segname[..segname.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1)];
                if cmd == LC_SEGMENT_64 && segname == b"__LINKEDIT" {
                    let v = unpack(cmds, off + 24, 24)?;
                    let (vmaddr, fileoff) = (u64_at(v, 0), u64_at(v, 16));
                    linkedit = Some((vmaddr as i128, fileoff as i128));
                } else if cmd == LC_SYMTAB {
                    let t = unpack(cmds, off + 8, 16)?;
                    symtab = Some((u32_at(t, 0), u32_at(t, 4), u32_at(t, 8), u32_at(t, 12)));
                }
                off += size as usize;
            }
            if let (Some((vmaddr, fileoff)), Some((symoff, nsyms, stroff, strsize))) = (linkedit, symtab) {
                let to_va = |o: u32| vmaddr + o as i128 - fileoff;
                let nl = self.read(to_va(symoff), nsyms as usize * 16).unwrap_or(&[]);
                let strs = self.read(to_va(stroff), strsize as usize).unwrap_or(&[]);
                for e in nl.as_chunks::<16>().0 {
                    let strx = u32::from_le_bytes(e[0..4].try_into().unwrap()) as usize;
                    let (ntype, sect) = (e[4], e[5]);
                    let value = u64::from_le_bytes(e[8..16].try_into().unwrap());
                    if ntype & 0xe0 != 0 || sect == 0 || value == 0 {
                        continue; // stabs, undefined
                    }
                    // the name to its NUL; with none, to the table's last byte but one (Python's [strx:-1])
                    let end = match strs.get(strx..).and_then(|s| s.iter().position(|&b| b == 0)) {
                        Some(i) => strx + i,
                        None => strs.len().saturating_sub(1),
                    };
                    let name = strs.get(strx..end.max(strx)).unwrap_or(&[]);
                    syms.push((value as i128, String::from_utf8_lossy(name).into_owned()));
                }
            }
        }
        syms.sort();
        Ok(syms)
    }

    /// `addr` named: `library`symbol+0xOFF`, or `library+0xOFF` before the image's first symbol; None outside every
    /// image.
    pub fn symbolize(&mut self, addr: i128, slide: i128) -> Result<Option<String>, String> {
        let u = addr - slide;
        let Some((start, _, path)) = self.image_of(u).cloned() else {
            return Ok(None);
        };
        let lib = path.rsplit('/').next().unwrap_or(&path).to_string();
        let syms = self.symbols(start)?;
        let i = syms.partition_point(|s| s.0 <= u);
        Ok(Some(match i.checked_sub(1) {
            Some(i) => format!("{lib}`{}+{:#x}", syms[i].1, u - syms[i].0),
            None => format!("{lib}+{:#x}", u - start),
        }))
    }
}

/// [(start, end, image path)] of every image's __TEXT, from the .map dyld writes next to the cache.
fn read_map(path: &str) -> Result<Vec<(i128, i128, String)>, String> {
    static TEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[\s\x1c-\x1f]+__TEXT[\s\x1c-\x1f]+0x([0-9A-Fa-f]+)[\s\x1c-\x1f]*->[\s\x1c-\x1f]*0x([0-9A-Fa-f]+)")
            .unwrap()
    });
    let data = fs::read(path).map_err(|e| py::os_error(&e, path))?;
    let text = py::newlines(&String::from_utf8_lossy(&data));
    let mut out = Vec::new();
    let mut image: Option<String> = None;
    for line in py::lines_keep(&text) {
        if line.starts_with('/') {
            image = Some(py::strip(line).to_string());
            continue;
        }
        if let (Some(m), Some(img)) = (TEXT.captures(line), image.as_ref()) {
            let hex = |s: &str| i128::from_str_radix(s.trim_start_matches('0'), 16).unwrap_or(0);
            if !img.is_empty() {
                out.push((hex(&m[1]), hex(&m[2]), img.clone()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// A hex number of a dump line: None for one too large to be an address.
fn hex(tok: &str) -> Option<i128> {
    let d = tok[2..].trim_start_matches('0');
    if d.is_empty() {
        Some(0)
    } else {
        i128::from_str_radix(d, 16).ok()
    }
}

/// A "BERINGIA dump" annotated: each line, and after a "user rip" line one line per address in it.
pub fn annotate(c: &mut Cache, text: &str, out: &mut dyn Write) -> Result<(), String> {
    static TASK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"task image (0x[0-9a-f]+) cache_slide (0x[0-9a-f]+)").unwrap());
    static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"0x[0-9a-f]+").unwrap());
    let (mut slide, mut image): (Option<i128>, Option<i128>) = (None, None);
    for line in py::lines_keep(text) {
        let line = line.trim_end_matches('\n');
        if let Some(m) = TASK.captures(line) {
            // an address too large for one: no image and no slide that names anything
            image = Some(hex(&m[1]).unwrap_or(i128::MAX));
            slide = Some(hex(&m[2]).unwrap_or(i128::MAX));
        }
        let _ = writeln!(out, "{line}");
        let Some(slide) = slide.filter(|_| line.contains("user rip")) else {
            continue;
        };
        let (head, tail) = match line.split_once(" bt ") {
            Some((h, t)) => (h, Some(t)),
            None => (line, None),
        };
        let head = head.split("rsp").next().unwrap_or("");
        let toks = HEX
            .find_iter(head)
            .chain(tail.into_iter().flat_map(|t| HEX.find_iter(t)));
        for tok in toks.map(|m| m.as_str()) {
            let x = hex(tok);
            if x == Some(0) {
                continue;
            }
            let mut s = match x {
                Some(x) => c.symbolize(x, slide)?,
                None => None,
            };
            // an image at 0 is none, as the script's truth test had it
            if let (None, Some(img), Some(x)) = (&s, image.filter(|&i| i != 0), x) {
                if img <= x && x < img.saturating_add(64 << 20) {
                    s = Some(format!("main+{:#x}", x - img));
                }
            }
            let _ = writeln!(out, "      {tok} {}", s.as_deref().unwrap_or("?"));
        }
    }
    Ok(())
}

/// `beringia debug dyldsym`: the addresses given, or else the dump on `input`.
pub fn main(
    cache: &str,
    slide: Option<i128>,
    addrs: &[i128],
    input: &mut dyn FnMut() -> Vec<u8>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let fail = |err: &mut dyn Write, m: String| {
        let _ = writeln!(err, "dyldsym: {m}");
        1
    };
    let mut c = match Cache::open(cache) {
        Ok(c) => c,
        // the script's own refusal, as it said it (SystemExit)
        Err(e) if e.ends_with(": not a dyld shared cache") => {
            let _ = writeln!(err, "{e}");
            return 1;
        }
        Err(e) => return fail(err, e),
    };
    if !addrs.is_empty() {
        for &x in addrs {
            match c.symbolize(x, slide.unwrap_or(0)) {
                Ok(s) => {
                    let shown = if x < 0 {
                        format!("-{:#x}", -x)
                    } else {
                        format!("{x:#x}")
                    };
                    let _ = writeln!(out, "{shown} {}", s.as_deref().unwrap_or("?"));
                }
                Err(e) => return fail(err, e),
            }
        }
        return 0;
    }
    let data = input();
    // stdin is read as Python reads it on POSIX: split at \n alone, \r kept
    let text = match py::utf8(&data) {
        Ok(t) => t,
        Err(e) => return fail(err, e),
    };
    match annotate(&mut c, text, out) {
        Ok(()) => 0,
        Err(e) => fail(err, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x7ff8_0000_0000;

    fn put(m: &mut [u8], at: usize, b: &[u8]) {
        m[at..at + b.len()].copy_from_slice(b);
    }

    /// A cache of two mappings: libfoo at BASE+0x1000 with _foo, _bar (and a stab, an undefined symbol and one at 0,
    /// none of them names), libbar at BASE+0x4000 with no symbol table.
    fn cache() -> Vec<u8> {
        let mut m = vec![0u8; 0x10000];
        put(&mut m, 0, b"dyld");
        put(&mut m, 0x10, &[0x20u32.to_le_bytes(), 2u32.to_le_bytes()].concat());
        put(
            &mut m,
            0x20,
            &[BASE.to_le_bytes(), 0x8000u64.to_le_bytes(), 0u64.to_le_bytes()].concat(),
        );
        let second = [
            (BASE + 0x8000).to_le_bytes(),
            0x8000u64.to_le_bytes(),
            0x8000u64.to_le_bytes(),
        ]
        .concat();
        put(&mut m, 0x40, &second);
        // libfoo's header and load commands: __TEXT, __LINKEDIT (vm BASE+0x8000 = file 0x8000), LC_SYMTAB
        let seg = |name: &[u8], vm: u64, off: u64| {
            let mut s = [0x19u32.to_le_bytes(), 72u32.to_le_bytes()].concat();
            let mut n = name.to_vec();
            n.resize(16, 0);
            s.extend(n);
            for v in [vm, 0x1000, off, 0x1000] {
                s.extend(v.to_le_bytes());
            }
            s.extend([0u8; 16]);
            s
        };
        let symtab: Vec<u8> = [2u32, 24, 0x8000, 5, 0x8100, 0x20]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let cmds = [seg(b"__TEXT", 0, 0), seg(b"__LINKEDIT", BASE + 0x8000, 0x8000), symtab].concat();
        let hdr: Vec<u8> = [0xfeed_facfu32, 7, 3, 6, 3, cmds.len() as u32, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        put(&mut m, 0x1000, &[hdr, cmds].concat());
        let strs = b"\0_foo\0_bar\0_stab\0_undef\0_zero\0";
        for (k, (strx, ntype, sect, value)) in [
            (1u32, 0x0fu8, 1u8, BASE + 0x1100),
            (6, 0x0f, 1, BASE + 0x1200),
            (11, 0x24, 1, BASE + 0x1300),
            (17, 0x01, 0, BASE + 0x1400),
            (24, 0x0f, 1, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let e = [
                strx.to_le_bytes().as_slice(),
                &[ntype, sect, 0, 0],
                &value.to_le_bytes(),
            ]
            .concat();
            put(&mut m, 0x8000 + 16 * k, &e);
        }
        put(&mut m, 0x8100, strs);
        put(&mut m, 0x4000, &0xfeed_facfu32.to_le_bytes());
        m
    }

    const MAP: &str = "/usr/lib/libfoo.dylib\n      __TEXT 0x7FF800001000 -> 0x7FF800004000\n\
                       /usr/lib/libbar.dylib\n\t__TEXT 0x7FF800004000->0x7FF800005000\n";

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(name: &str, main: &[u8], map: Option<&str>) -> Dir {
            let d = std::env::temp_dir().join(format!("beringia-dyldsym-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("cache"), main).unwrap();
            if let Some(m) = map {
                fs::write(d.join("cache.map"), m).unwrap();
            }
            Dir(d)
        }

        fn cache(&self) -> String {
            self.0.join("cache").to_string_lossy().into_owned()
        }

        fn run(&self, slide: Option<i128>, addrs: &[i128], input: &str) -> (i32, String, String) {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let input = input.as_bytes().to_vec();
            let code = main(&self.cache(), slide, addrs, &mut || input.clone(), &mut out, &mut err);
            (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn addresses_named_by_the_nearest_global_symbol_before_them() {
        let d = Dir::new("addrs", &cache(), Some(MAP));
        let b = BASE as i128;
        let addrs = [b + 0x1100, b + 0x1250, b + 0x1050, b + 0x4010, b - 1, -5];
        let (code, out, err) = d.run(None, &addrs, "");
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "0x7ff800001100 libfoo.dylib`_foo+0x0\n0x7ff800001250 libfoo.dylib`_bar+0x50\n\
             0x7ff800001050 libfoo.dylib+0x50\n0x7ff800004010 libbar.dylib+0x10\n0x7ff7ffffffff ?\n-0x5 ?\n"
        );
        // with a slide, the address less it
        let (_, out, _) = d.run(Some(0x1000), &[b + 0x2100], "");
        assert_eq!(out, "0x7ff800002100 libfoo.dylib`_foo+0x0\n");
    }

    #[test]
    fn a_dump_annotated_line_by_line() {
        // every hex number before "rsp" and after " bt " but 0, the thread's own number too (as the script did)
        let d = Dir::new("dump", &cache(), Some(MAP));
        let dump = "BERINGIA dump: 1 thread\npid 1 proc launchd task image 0x100000000 cache_slide 0x10000\n  \
                    thread 0x1 user rip 0x7ff800011150 rsp 0x7ffeefbff000 0x7ff800011210 bt 0x7ff800011210 0x0 \
                    0x100000500 0xdeadbeef\n  thread 0x2 kernel rip 0xffffff8000200000\n";
        let (code, out, _) = d.run(None, &[], dump);
        assert_eq!(code, 0);
        let want = format!(
            "{}      0x1 ?\n      0x7ff800011150 libfoo.dylib`_foo+0x50\n      0x7ff800011210 libfoo.dylib`_bar+0x10\n      \
             0x100000500 main+0x500\n      0xdeadbeef ?\n  thread 0x2 kernel rip 0xffffff8000200000\n",
            dump.lines().take(3).map(|l| format!("{l}\n")).collect::<String>()
        );
        assert_eq!(out, want);
        // before any task line there is no slide: nothing named
        let (_, out, _) = d.run(None, &[], "  thread user rip 0x7ff800001100\n");
        assert_eq!(out, "  thread user rip 0x7ff800001100\n");
    }

    #[test]
    fn subcaches_are_read_and_sorted() {
        let d = Dir::new(
            "subs",
            &cache(),
            Some(&format!(
                "{MAP}/usr/lib/libsub.dylib\n  __TEXT 0x7FF900000000 -> 0x7FF900001000\n"
            )),
        );
        let mut sub = vec![0u8; 0x1000];
        put(&mut sub, 0, b"dyld");
        put(&mut sub, 0x10, &[0x20u32.to_le_bytes(), 1u32.to_le_bytes()].concat());
        put(
            &mut sub,
            0x20,
            &[
                (BASE + 0x1_0000_0000).to_le_bytes(),
                0x1000u64.to_le_bytes(),
                0u64.to_le_bytes(),
            ]
            .concat(),
        );
        fs::write(d.0.join("cache.01"), &sub).unwrap();
        fs::write(d.0.join("cache.1x"), b"not one").unwrap();
        let (code, out, _) = d.run(None, &[BASE as i128 + 0x1_0000_0010], "");
        assert_eq!((code, out.as_str()), (0, "0x7ff900000010 libsub.dylib+0x10\n"));
    }

    #[test]
    fn errors_in_python_words() {
        let d = Dir::new("notcache", b"MZ\0\0", Some(MAP));
        assert_eq!(
            d.run(None, &[1], ""),
            (1, String::new(), format!("{}: not a dyld shared cache\n", d.cache()))
        );
        let d = Dir::new("empty", b"", Some(MAP));
        assert_eq!(d.run(None, &[1], "").2, "dyldsym: cannot mmap an empty file\n");
        let d = Dir::new("short", &[b"dyld".as_slice(), &[0; 12]].concat(), Some(MAP));
        assert_eq!(
            d.run(None, &[1], "").2,
            "dyldsym: unpack_from requires a buffer of at least 24 bytes for unpacking 8 bytes at offset 16 (actual \
             buffer size is 16)\n"
        );
        let d = Dir::new("nomap", &cache(), None);
        let (code, _, err) = d.run(None, &[1], "");
        assert_eq!(code, 1);
        assert!(
            err.starts_with("dyldsym: [Errno 2] No such file or directory: '") && err.ends_with("cache.map'\n"),
            "{err}"
        );
        let d = Dir::new("utf8", &cache(), Some(MAP));
        assert_eq!(d.run(None, &[], "\u{fffd}").0, 0, "text that is UTF-8 is read");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = main(&d.cache(), None, &[], &mut || b"\xff\n".to_vec(), &mut out, &mut err);
        assert_eq!(code, 1);
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "dyldsym: 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte\n"
        );
    }
}
