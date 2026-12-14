// SPDX-License-Identifier: GPL-2.0-only
//! Just enough x86_64 Mach-O for the prelinked kernel: slices, load commands, segments, symbol tables.
use std::path::{Path, PathBuf};

pub const PAGE: u64 = 0x1000;
pub const MH_MAGIC_64: u32 = 0xFEED_FACF;
pub const CPU_TYPE_X86_64: u32 = 0x0100_0007;
pub const MH_EXECUTE: u32 = 2;
pub const MH_KEXT_BUNDLE: u32 = 0xB;
pub const LC_SYMTAB: u32 = 0x2;
pub const LC_DYSYMTAB: u32 = 0xB;
pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_CODE_SIGNATURE: u32 = 0x1D;
/// segment_command_64 and section_64 sizes
pub const SEG_SIZE: usize = 72;
pub const SECT_SIZE: usize = 80;
pub const NLIST_SIZE: usize = 16;
pub const N_STAB: u8 = 0xE0;
pub const N_TYPE: u8 = 0x0E;
pub const N_EXT: u8 = 0x01;
pub const N_UNDF: u8 = 0x0;
pub const N_ABS: u8 = 0x2;
pub const N_SECT: u8 = 0xE;
pub const N_INDR: u8 = 0xA;

pub fn align(x: u64, a: u64) -> u64 {
    (x + a - 1) & !(a - 1)
}

pub fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
pub fn u64_at(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
pub fn put_u32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
pub fn put_u64(d: &mut [u8], o: usize, v: u64) {
    d[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn be32(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(d[o..o + 4].try_into().unwrap())
}
fn be64(d: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(d[o..o + 8].try_into().unwrap())
}

/// (x86_64 Mach-O bytes, filetype) from a thin or fat file; `name` names it in the error.
pub fn thin_x86_64(data: &[u8], name: &str) -> Result<(Vec<u8>, u32), String> {
    let short = || format!("{name}: not an x86_64 Mach-O");
    if data.len() < 16 {
        return Err(short());
    }
    let magic = be32(data, 0);
    let mut slice = data;
    if magic == 0xCAFE_BABE || magic == 0xCAFE_BABF {
        let n = be32(data, 4) as usize;
        let wide = magic == 0xCAFE_BABF;
        let mut found = None;
        for i in 0..n {
            let (cpu, off, size) = if wide {
                let b = 8 + 32 * i;
                if b + 32 > data.len() {
                    break;
                }
                (be32(data, b), be64(data, b + 8) as usize, be64(data, b + 16) as usize)
            } else {
                let b = 8 + 20 * i;
                if b + 20 > data.len() {
                    break;
                }
                (be32(data, b), be32(data, b + 8) as usize, be32(data, b + 12) as usize)
            };
            if cpu == CPU_TYPE_X86_64 {
                found = data.get(off..off + size);
                break;
            }
        }
        slice = found.ok_or_else(|| format!("{name}: no x86_64 slice"))?;
    }
    if slice.len() < 32 || u32_at(slice, 0) != MH_MAGIC_64 || u32_at(slice, 4) != CPU_TYPE_X86_64 {
        return Err(short());
    }
    Ok((slice.to_vec(), u32_at(slice, 12)))
}

/// (cmd, offset, size) of each load command.
pub fn load_commands(d: &[u8]) -> Vec<(u32, usize, usize)> {
    let n = u32_at(d, 16);
    let mut off = 32;
    let mut out = Vec::new();
    for _ in 0..n {
        if off + 8 > d.len() {
            break;
        }
        let (cmd, size) = (u32_at(d, off), u32_at(d, off + 4) as usize);
        out.push((cmd, off, size));
        if size == 0 {
            break;
        }
        off += size;
    }
    out
}

pub fn find_command(d: &[u8], which: u32) -> Option<(usize, usize)> {
    load_commands(d).into_iter().find(|c| c.0 == which).map(|c| (c.1, c.2))
}

/// One LC_SEGMENT_64: where its load command is and its fields.
#[derive(Clone, Debug)]
pub struct Segment {
    pub off: usize,
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub nsects: u32,
}

/// The segments, in load-command order; a later segment of the same name replaces an earlier one (as a dict would).
pub fn segments(d: &[u8]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for (cmd, off, _) in load_commands(d) {
        if cmd != LC_SEGMENT_64 {
            continue;
        }
        let raw = &d[off + 8..off + 24];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(16);
        let s = Segment {
            off,
            name: String::from_utf8_lossy(&raw[..end]).into_owned(),
            vmaddr: u64_at(d, off + 24),
            vmsize: u64_at(d, off + 32),
            fileoff: u64_at(d, off + 40),
            filesize: u64_at(d, off + 48),
            nsects: u32_at(d, off + 64),
        };
        if let Some(i) = out.iter().position(|x| x.name == s.name) {
            out[i] = s;
        } else {
            out.push(s);
        }
    }
    out
}

pub fn segment<'a>(segs: &'a [Segment], name: &str) -> Option<&'a Segment> {
    segs.iter().find(|s| s.name == name)
}

/// Writes a segment's vmaddr, vmsize, fileoff and filesize back into its load command.
pub fn put_segment(d: &mut [u8], s: &Segment) {
    put_u64(d, s.off + 24, s.vmaddr);
    put_u64(d, s.off + 32, s.vmsize);
    put_u64(d, s.off + 40, s.fileoff);
    put_u64(d, s.off + 48, s.filesize);
}

/// One nlist_64 entry: its index, name, n_type, n_sect, n_desc, n_value, and an indirect symbol's target.
#[derive(Clone, Debug)]
pub struct Sym {
    pub index: usize,
    pub name: String,
    pub typ: u8,
    pub sect: u8,
    pub desc: u16,
    pub value: u64,
    pub indr: Option<String>,
}

fn cstr(t: &[u8], x: usize) -> String {
    let t = t.get(x..).unwrap_or(&[]);
    let end = t.iter().position(|&b| b == 0).unwrap_or(t.len());
    String::from_utf8_lossy(&t[..end]).into_owned()
}

/// The symbols of the LC_SYMTAB (none without one).
pub fn symbols(d: &[u8]) -> Vec<Sym> {
    let Some((lc, _)) = find_command(d, LC_SYMTAB) else {
        return Vec::new();
    };
    let (symoff, nsyms) = (u32_at(d, lc + 8) as usize, u32_at(d, lc + 12) as usize);
    let (stroff, strsize) = (u32_at(d, lc + 16) as usize, u32_at(d, lc + 20) as usize);
    let strtab = &d[stroff.min(d.len())..(stroff + strsize).min(d.len())];
    (0..nsyms)
        .filter_map(|i| {
            let o = symoff + i * NLIST_SIZE;
            let e = d.get(o..o + NLIST_SIZE)?;
            let typ = e[4];
            let value = u64::from_le_bytes(e[8..16].try_into().unwrap());
            let indr = ((typ & N_TYPE) == N_INDR && typ & N_STAB == 0).then(|| cstr(strtab, value as usize));
            Some(Sym {
                index: i,
                name: cstr(strtab, u32::from_le_bytes(e[0..4].try_into().unwrap()) as usize),
                typ,
                sect: e[5],
                desc: u16::from_le_bytes(e[6..8].try_into().unwrap()),
                value,
                indr,
            })
        })
        .collect()
}

/// A kext bundle's Info.plist and executable (flat or Contents/ layout): None when it has no Info.plist; the
/// executable None when it names none or the file is not there.
pub fn kext_executable(bundle: &Path) -> Result<Option<(plist::Dictionary, Option<PathBuf>)>, String> {
    for (info, macos) in [
        (bundle.join("Contents/Info.plist"), bundle.join("Contents/MacOS")),
        (bundle.join("Info.plist"), bundle.to_path_buf()),
    ] {
        if info.is_file() {
            let d = read_dict(&info)?;
            let exe = d
                .get("CFBundleExecutable")
                .and_then(|v| v.as_string())
                .filter(|s| !s.is_empty())
                .map(|e| macos.join(e))
                .filter(|p| p.is_file());
            return Ok(Some((d, exe)));
        }
    }
    Ok(None)
}

/// A plist file whose top is a dictionary.
pub fn read_dict(p: &Path) -> Result<plist::Dictionary, String> {
    match plist::Value::from_file(p) {
        Ok(plist::Value::Dictionary(d)) => Ok(d),
        Ok(_) => Err(format!("{}: not a dictionary", p.display())),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// A kext's dependency list as XNU reads it on x86_64 (OSKext::getPropertyForHostArch): OSBundleLibraries_x86_64
/// when it is there and not empty, else OSBundleLibraries.
pub fn libraries(info: &plist::Dictionary) -> Vec<String> {
    for key in ["OSBundleLibraries_x86_64", "OSBundleLibraries"] {
        if let Some(d) = info.get(key).and_then(|v| v.as_dictionary()) {
            if !d.is_empty() {
                return d.keys().cloned().collect();
            }
        }
    }
    Vec::new()
}
