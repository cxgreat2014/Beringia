// SPDX-License-Identifier: GPL-2.0-only
//! A built XNU kernel turned into an empty legacy (kextcache-style, pre-macOS 11) x86_64 prelinked kernel (was
//! tools/kc/skeleton.py). The layout is the one 10.15's prelinkedkernel has and OpenCorePkg's legacy injection path
//! expects:
//!
//!   __TEXT ... __LINKEDIT | __PRELINK_TEXT | __PRELINK_INFO        (file and memory order; each starts on a page)
//!
//! - __PRELINK_TEXT starts at the first page after the kernel, in the file and in memory, and holds the KPI symbol
//!   sets (Mach-Os with only a symbol table: the KPI names and aliases such as _IOMalloc -> _IOMalloc_external, which
//!   a linker needs). XNU registers them as interface kexts.
//! - __PRELINK_INFO, last in the file, holds the plist XNU reads in readPrelinkedExtensions(): a <dict> with
//!   _PrelinkInfoDictionary, one entry per kext (its Info.plist plus where its executable is), and _PrelinkKCID.
//!
//! Every executable has two addresses: its source address in __PRELINK_TEXT and its load address in the kext
//! basement, where XNU copies it at boot. They are consecutive in both, so kcinject (OpenCorePkg) appends the next
//! kext at the end of each. Addresses in the plist are unslid; XNU adds vm_kernel_slide, as for any prelinked kernel.
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::macho::*;

/// A plist value as the prelink info writes it: Info.plist values, and addresses written in hex like kextcache does.
enum V<'a> {
    Plist(&'a plist::Value),
    Hex(u64),
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// A plist value serialized the way XNU's OSUnserializeXML reads prelink info.
fn xml(v: V, indent: usize) -> Result<String, String> {
    let pad = "\t".repeat(indent);
    let v = match v {
        V::Hex(x) => return Ok(format!("{pad}<integer size=\"64\">{x:#x}</integer>")),
        V::Plist(v) => v,
    };
    Ok(match v {
        plist::Value::Boolean(b) => format!("{pad}{}", if *b { "<true/>" } else { "<false/>" }),
        plist::Value::Integer(i) => match i.as_signed() {
            Some(n) => format!("{pad}<integer>{n}</integer>"),
            None => format!("{pad}<integer>{}</integer>", i.as_unsigned().unwrap_or(0)),
        },
        plist::Value::String(s) => format!("{pad}<string>{}</string>", escape(s)),
        plist::Value::Data(d) => format!("{pad}<data>{}</data>", base64(d)),
        plist::Value::Dictionary(d) => dict(d.iter().map(|(k, x)| (k.as_str(), V::Plist(x))), indent)?,
        plist::Value::Array(a) => {
            if a.is_empty() {
                format!("{pad}<array/>")
            } else {
                let mut s = format!("{pad}<array>\n");
                for x in a {
                    s += &xml(V::Plist(x), indent + 1)?;
                    s.push('\n');
                }
                s + &format!("{pad}</array>")
            }
        }
        other => return Err(format!("cannot serialize {other:?} in an Info.plist")),
    })
}

fn dict<'a>(items: impl Iterator<Item = (&'a str, V<'a>)>, indent: usize) -> Result<String, String> {
    let pad = "\t".repeat(indent);
    let mut body = String::new();
    for (k, x) in items {
        body += &format!("{pad}\t<key>{}</key>\n{}\n", escape(k), xml(x, indent + 1)?);
    }
    Ok(if body.is_empty() {
        format!("{pad}<dict/>")
    } else {
        format!("{pad}<dict>\n{body}{pad}</dict>")
    })
}

/// A Python-like truth value: an empty container, string, zero or false is false.
fn truthy(v: &plist::Value) -> bool {
    match v {
        plist::Value::Dictionary(d) => !d.is_empty(),
        plist::Value::Array(a) => !a.is_empty(),
        plist::Value::String(s) => !s.is_empty(),
        plist::Value::Boolean(b) => *b,
        plist::Value::Integer(i) => i.as_signed() != Some(0),
        plist::Value::Data(d) => !d.is_empty(),
        _ => true,
    }
}

/// One entry of _PrelinkInfoDictionary: the Info.plist's keys in order, then the prelink keys.
struct Entry {
    info: plist::Dictionary,
    extra: Vec<(&'static str, ExtraV)>,
}
enum ExtraV {
    Str(String),
    Hex(u64),
}

fn place(
    buf: &mut [u8],
    segs: &[Segment],
    name: &str,
    vmaddr: u64,
    size: u64,
    fileoff: u64,
    sect: &str,
) -> Result<(), String> {
    let mut s = segment(segs, name)
        .cloned()
        .ok_or_else(|| format!("kernel has no {name} segment (not an XNU kernel?)"))?;
    if s.nsects != 1 {
        return Err(format!("{name} has {} sections, expected 1", s.nsects));
    }
    (s.vmaddr, s.vmsize, s.fileoff, s.filesize) = (vmaddr, size, fileoff, size);
    put_segment(buf, &s);
    let so = s.off + SEG_SIZE;
    let raw = &buf[so..so + 16];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(16);
    let got = String::from_utf8_lossy(&raw[..end]).into_owned();
    if got != sect {
        return Err(format!("{name} section is {got:?}, expected {sect}"));
    }
    put_u64(buf, so + 32, vmaddr);
    put_u64(buf, so + 40, size);
    put_u32(buf, so + 48, fileoff as u32);
    Ok(())
}

/// The prelinked kernel's bytes from the kernel's and the KDK's System.kext/PlugIns (the kernel's pseudo-extensions),
/// and the line that says what it holds.
pub fn skeleton(kernel_path: &Path, kpi_dir: &Path) -> Result<(Vec<u8>, String), String> {
    let mut kernel = std::fs::read(kernel_path).map_err(|e| format!("{}: {e}", kernel_path.display()))?;
    if kernel.len() < 32
        || u32_at(&kernel, 0) != MH_MAGIC_64
        || u32_at(&kernel, 4) != CPU_TYPE_X86_64
        || u32_at(&kernel, 12) != MH_EXECUTE
    {
        return Err(format!(
            "{}: not an x86_64 kernel Mach-O (MH_EXECUTE)",
            kernel_path.display()
        ));
    }
    let segs = segments(&kernel);
    for name in ["__PRELINK_TEXT", "__PRELINK_INFO"] {
        if segment(&segs, name).is_some_and(|s| s.vmsize != 0) {
            return Err(format!(
                "{} is already prelinked ({name} is not empty)",
                kernel_path.display()
            ));
        }
    }
    let text_seg = segment(&segs, "__TEXT").ok_or("kernel has no __TEXT segment")?.clone();
    // where the kernel ends, in memory and in the file
    let vm_end = align(segs.iter().map(|s| s.vmaddr + s.vmsize).max().unwrap_or(0), PAGE);
    let file_end = align(kernel.len() as u64, PAGE);
    let base = text_seg.vmaddr.wrapping_sub(text_seg.fileoff);
    // The kext basement (osfmk/kern/kext_alloc.c, CONFIG_KEXT_BASEMENT): 2 GB below the end of __TEXT, so kext code
    // reaches the kernel with 32-bit displacements. Prelinked kexts run there: XNU allocates each one at its
    // _PrelinkExecutableLoadAddr in the kext map and copies it from _PrelinkExecutableSourceAddr (in __PRELINK_TEXT,
    // freed afterwards); post-boot kexts start after __PRELINK_TEXT's size.
    let load_base = align(text_seg.vmaddr + text_seg.vmsize, PAGE).wrapping_sub(0x8000_0000);

    // the pseudo-extensions: symbol sets go into __PRELINK_TEXT, codeless ones are plist-only
    let mut names: Vec<String> = std::fs::read_dir(kpi_dir)
        .map_err(|e| format!("{}: {e}", kpi_dir.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut entries = Vec::new();
    let mut text: Vec<u8> = Vec::new();
    for bundle in names {
        let path = kpi_dir.join(&bundle);
        let info_path = path.join("Info.plist");
        if !bundle.ends_with(".kext") || !info_path.is_file() {
            continue;
        }
        let mut info = read_dict(&info_path)?;
        if info.get("IOKitPersonalities").is_some_and(|v| !truthy(v)) {
            // removed without disturbing the other keys' order
            info = info.into_iter().filter(|(k, _)| k != "IOKitPersonalities").collect();
        }
        let mut extra = vec![(
            "_PrelinkBundlePath",
            ExtraV::Str(format!("/System/Library/Extensions/System.kext/PlugIns/{bundle}")),
        )];
        let exe = info
            .get("CFBundleExecutable")
            .and_then(|v| v.as_string())
            .map(str::to_string);
        if let Some(exe) = exe.filter(|e| !e.is_empty() && path.join(e).is_file()) {
            let raw = std::fs::read(path.join(&exe)).map_err(|e| format!("{bundle}/{exe}: {e}"))?;
            let (image, ftype) = thin_x86_64(&raw, &format!("{bundle}/{exe}"))?;
            if ftype != MH_KEXT_BUNDLE {
                return Err(format!("{bundle}/{exe}: not a kext bundle Mach-O"));
            }
            let size = align(image.len() as u64, PAGE);
            extra.push(("_PrelinkExecutableRelativePath", ExtraV::Str(exe)));
            extra.push(("_PrelinkExecutableSourceAddr", ExtraV::Hex(vm_end + text.len() as u64)));
            extra.push((
                "_PrelinkExecutableLoadAddr",
                ExtraV::Hex(load_base.wrapping_add(text.len() as u64)),
            ));
            text.extend_from_slice(&image);
            text.resize(text.len() + (size as usize - image.len()), 0);
            extra.push(("_PrelinkExecutableSize", ExtraV::Hex(size)));
            extra.push(("_PrelinkKmodInfo", ExtraV::Hex(0)));
        }
        entries.push(Entry { info, extra });
    }
    if !entries
        .iter()
        .any(|e| e.extra.iter().any(|(k, _)| *k == "_PrelinkExecutableLoadAddr"))
    {
        return Err(format!(
            "{}: no KPI symbol sets (expected the KDK System.kext/PlugIns)",
            kpi_dir.display()
        ));
    }

    let mut h = Sha256::new();
    h.update(&kernel);
    h.update(&text);
    let kcid = plist::Value::Data(h.finalize()[..16].to_vec());
    // the plist: entries' own keys in their order, a prelink key already in an Info.plist keeps its place
    let mut s = String::from("<dict>\n\t<key>_PrelinkInfoDictionary</key>\n");
    if entries.is_empty() {
        s += "\t<array/>\n";
    } else {
        s += "\t<array>\n";
        let strings: Vec<Vec<(String, plist::Value)>> = entries
            .iter()
            .map(|e| {
                e.extra
                    .iter()
                    .filter_map(|(k, v)| match v {
                        ExtraV::Str(x) => Some((k.to_string(), plist::Value::String(x.clone()))),
                        ExtraV::Hex(_) => None,
                    })
                    .collect()
            })
            .collect();
        for (e, strs) in entries.iter().zip(&strings) {
            let mut items: Vec<(&str, V)> = Vec::new();
            for (k, v) in e.info.iter() {
                let over = e.extra.iter().find(|(x, _)| x == k);
                items.push((k.as_str(), over.map_or(V::Plist(v), |(_, x)| extra_v(x, strs, k))));
            }
            for (k, x) in &e.extra {
                if !e.info.contains_key(k) {
                    items.push((k, extra_v(x, strs, k)));
                }
            }
            s += &dict(items.into_iter(), 2)?;
            s.push('\n');
        }
        s += "\t</array>\n";
    }
    s += &format!("\t<key>_PrelinkKCID</key>\n{}\n</dict>\n", xml(V::Plist(&kcid), 1)?);
    let mut info = s.into_bytes();
    info.push(0);
    info.resize(align(info.len() as u64, PAGE) as usize, 0);

    let tl = text.len() as u64;
    place(&mut kernel, &segs, "__PRELINK_TEXT", vm_end, tl, file_end, "__text")?;
    place(
        &mut kernel,
        &segs,
        "__PRELINK_INFO",
        vm_end + tl,
        info.len() as u64,
        file_end + tl,
        "__info",
    )?;
    let n = entries.len();
    let il = info.len();
    kernel.resize(file_end as usize, 0);
    kernel.extend_from_slice(&text);
    kernel.extend_from_slice(&info);
    // signed, as Python prints it (-0x...)
    let delta = file_end as i128 - (vm_end as i128 - base as i128);
    let delta = if delta < 0 {
        format!("-{:#x}", -delta)
    } else {
        format!("{delta:#x}")
    };
    let line = format!(
        "{n} pseudo-extensions; __PRELINK_TEXT {vm_end:#x}+{tl:#x} (file {file_end:#x}, delta {delta}), kexts run from \
         {load_base:#x}; __PRELINK_INFO {il:#x} bytes"
    );
    Ok((kernel, line))
}

fn extra_v<'a>(x: &ExtraV, strs: &'a [(String, plist::Value)], k: &str) -> V<'a> {
    match x {
        ExtraV::Hex(h) => V::Hex(*h),
        ExtraV::Str(_) => V::Plist(&strs.iter().find(|(n, _)| n == k).unwrap().1),
    }
}
