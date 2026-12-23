// SPDX-License-Identifier: GPL-2.0-only
//! Apple `MH_FILESET` Kernel Collection (`BootKernelExtensions.kc` / `SystemKernelExtensions.kc`) parser,
//! kext slice extractor, and static KPI ABI symbol gate (v1.1.0).
//!
//! Enables re-linking Beringia's open-source XNU against Apple kexts extracted directly from an updated
//! macOS system volume / Preboot KC without requiring a separate 5 GB KDK download, and rejects
//! incompatible major-version OTA snapshots before boot if any kext imports a symbol missing from XNU.

use std::collections::HashSet;

use crate::macho::{
    align, load_commands, put_u32, put_u64, segments, thin_x86_64, u32_at, u64_at, LC_SYMTAB, MH_KEXT_BUNDLE,
    MH_MAGIC_64, PAGE, SECT_SIZE, SEG_SIZE,
};

pub const MH_FILESET: u32 = 0xC;
pub const LC_FILESET_ENTRY: u32 = 0x8000_0035;

/// One embedded entry inside an `MH_FILESET` kernel collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesetEntry {
    pub bundle_id: String,
    pub vmaddr: u64,
    pub fileoff: u64,
}

/// Result of static KPI ABI verification across extracted Apple kexts against a Beringia XNU kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbiCheckResult {
    pub ok: bool,
    pub kexts_checked: usize,
    pub missing_symbols: Vec<(String, String)>,
}

/// If `raw` is wrapped in a DER IM4P container (`SEQUENCE { IA5 "IM4P", IA5 kind, IA5 desc, OCTET payload }`),
/// return the inner payload slice; otherwise return `raw` unchanged.
pub fn unwrap_im4p(raw: &[u8]) -> &[u8] {
    fn read_der(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let tag = *buf.first()?;
        let len_b = *buf.get(1)?;
        let (len, hdr) = if len_b < 0x80 {
            (len_b as usize, 2usize)
        } else {
            let n = (len_b & 0x7f) as usize;
            if n == 0 || n > 8 || buf.len() < 2 + n {
                return None;
            }
            let mut l = 0usize;
            for &b in &buf[2..2 + n] {
                l = (l << 8) | b as usize;
            }
            (l, 2 + n)
        };
        let content = buf.get(hdr..hdr + len)?;
        let rest = buf.get(hdr + len..)?;
        Some((tag, content, rest))
    }
    if raw.first() != Some(&0x30) {
        return raw;
    }
    let Some((_, seq, _)) = read_der(raw) else {
        return raw;
    };
    let Some((0x16, magic, r1)) = read_der(seq) else {
        return raw;
    };
    if magic != b"IM4P" {
        return raw;
    }
    let Some((0x16, _kind, r2)) = read_der(r1) else {
        return raw;
    };
    let Some((0x16, _desc, r3)) = read_der(r2) else {
        return raw;
    };
    let Some((0x04, payload, _)) = read_der(r3) else {
        return raw;
    };
    payload
}

/// List all `LC_FILESET_ENTRY` members inside an x86_64 `MH_FILESET` kernel collection.
pub fn list_entries(raw: &[u8], name: &str) -> Result<Vec<FilesetEntry>, String> {
    let payload = unwrap_im4p(raw);
    let (thin, filetype) = thin_x86_64(payload, name)?;
    if filetype != MH_FILESET {
        return Err(format!(
            "{name}: expected MH_FILESET (0x{MH_FILESET:x}), got 0x{filetype:x}"
        ));
    }
    let mut out = Vec::new();
    for (cmd, off, size) in load_commands(&thin) {
        if cmd != LC_FILESET_ENTRY || size < 32 || off + size > thin.len() {
            continue;
        }
        let vmaddr = u64_at(&thin, off + 8);
        let fileoff = u64_at(&thin, off + 16);
        let id_off = u32_at(&thin, off + 24) as usize;
        if id_off < 32 || id_off >= size {
            continue;
        }
        let raw_id = &thin[off + id_off..off + size];
        let nul = raw_id.iter().position(|&b| b == 0).unwrap_or(raw_id.len());
        let bundle_id = String::from_utf8_lossy(&raw_id[..nul]).into_owned();
        if !bundle_id.is_empty() {
            out.push(FilesetEntry {
                bundle_id,
                vmaddr,
                fileoff,
            });
        }
    }
    Ok(out)
}

/// Extract a single embedded kext Mach-O from an `MH_FILESET` kernel collection, rebasing its segment and
/// symtab file offsets into a standalone x86_64 `MH_KEXT_BUNDLE` image suitable for `kpibind` + `kcinject`.
pub fn extract_kext_slice(raw: &[u8], entry: &FilesetEntry) -> Result<Vec<u8>, String> {
    let payload = unwrap_im4p(raw);
    let (thin, filetype) = thin_x86_64(payload, &entry.bundle_id)?;
    if filetype != MH_FILESET {
        return Err(format!("{}: not an MH_FILESET container", entry.bundle_id));
    }
    let start = entry.fileoff as usize;
    if start + 32 > thin.len() || u32_at(&thin, start) != MH_MAGIC_64 {
        return Err(format!(
            "{}: invalid embedded Mach-O header at fileoff {:#x}",
            entry.bundle_id, entry.fileoff
        ));
    }
    let sizeofcmds = u32_at(&thin, start + 20) as usize;
    let hdr_len = 32 + sizeofcmds;
    if start + hdr_len > thin.len() {
        return Err(format!("{}: truncated Mach-O load commands", entry.bundle_id));
    }
    let sub = &thin[start..];
    let segs = segments(sub);
    let cmds = load_commands(sub);

    // Copy header + load commands, then pack every segment's backing bytes page-aligned and rebase offsets.
    let mut out = vec![0u8; align(hdr_len as u64, PAGE) as usize];
    out[..hdr_len].copy_from_slice(&sub[..hdr_len]);
    // Normalize filetype to MH_KEXT_BUNDLE so downstream relink tools accept it uniformly.
    put_u32(&mut out, 12, MH_KEXT_BUNDLE);

    for seg in &segs {
        let src_off = seg.fileoff as usize;
        let fsz = seg.filesize as usize;
        if fsz == 0 {
            put_u64(&mut out, seg.off + 40, 0);
            continue;
        }
        let end = src_off
            .checked_add(fsz)
            .ok_or_else(|| format!("{}: segment {} offset overflow", entry.bundle_id, seg.name))?;
        let data = thin.get(src_off..end).ok_or_else(|| {
            format!(
                "{}: segment {} ({:#x}..{:#x}) outside KC",
                entry.bundle_id, seg.name, src_off, end
            )
        })?;
        let new_off = align(out.len() as u64, PAGE) as usize;
        out.resize(new_off, 0);
        out.extend_from_slice(data);
        put_u64(&mut out, seg.off + 40, new_off as u64);

        // Rebase section file offsets inside this segment command.
        let delta = new_off as i64 - src_off as i64;
        for si in 0..seg.nsects as usize {
            let so = seg.off + SEG_SIZE + si * SECT_SIZE;
            if so + SECT_SIZE <= hdr_len {
                let s_off = u32_at(&out, so + 48);
                if s_off != 0 {
                    let rebased = (s_off as i64 + delta).max(0) as u32;
                    put_u32(&mut out, so + 48, rebased);
                }
            }
        }
    }

    // Rebase LC_SYMTAB if present inside the KC.
    for (cmd, off, size) in cmds {
        if cmd == LC_SYMTAB && size >= 24 {
            let symoff = u32_at(sub, off + 8) as usize;
            let nsyms = u32_at(sub, off + 12) as usize;
            let stroff = u32_at(sub, off + 16) as usize;
            let strsize = u32_at(sub, off + 20) as usize;
            if nsyms > 0 && symoff + nsyms * 16 <= thin.len() && stroff + strsize <= thin.len() {
                let new_symoff = align(out.len() as u64, 8) as usize;
                out.resize(new_symoff, 0);
                out.extend_from_slice(&thin[symoff..symoff + nsyms * 16]);
                let new_stroff = out.len();
                out.extend_from_slice(&thin[stroff..stroff + strsize]);
                put_u32(&mut out, off + 8, new_symoff as u32);
                put_u32(&mut out, off + 16, new_stroff as u32);
            }
        }
    }

    Ok(out)
}

/// Static KPI ABI gate: verify that every undefined external symbol imported by every Apple kext is
/// satisfied by `available_exports` (Beringia XNU kernel exports + peer kext exports).
///
/// Returns `AbiCheckResult { ok: false, missing_symbols, .. }` when a major macOS OTA introduces a
/// kernel ABI break so the boot preflight can safely roll back to the previous Sealed Snapshot.
pub fn verify_kpi_abi(available_exports: &HashSet<String>, kext_imports: &[(&str, Vec<String>)]) -> AbiCheckResult {
    let mut missing = Vec::new();
    for (bundle, imports) in kext_imports {
        for sym in imports {
            if !available_exports.contains(sym) {
                missing.push(((*bundle).to_string(), sym.clone()));
            }
        }
    }
    AbiCheckResult {
        ok: missing.is_empty(),
        kexts_checked: kext_imports.len(),
        missing_symbols: missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macho::{CPU_TYPE_X86_64, LC_SEGMENT_64};

    /// Build a minimal valid x86_64 `MH_FILESET` KC containing one embedded kext at page 1.
    fn synthetic_fileset_kc(bundle_id: &str, text_bytes: &[u8]) -> Vec<u8> {
        let mut kc = vec![0u8; 0x3000];
        // Outer MH_FILESET header (32 bytes)
        put_u32(&mut kc, 0, MH_MAGIC_64);
        put_u32(&mut kc, 4, CPU_TYPE_X86_64);
        put_u32(&mut kc, 12, MH_FILESET);
        put_u32(&mut kc, 16, 1); // ncmds = 1 (LC_FILESET_ENTRY)

        let id_bytes = bundle_id.as_bytes();
        let cmd_size = align((32 + id_bytes.len() + 1) as u64, 8) as usize;
        put_u32(&mut kc, 20, cmd_size as u32);
        put_u32(&mut kc, 32, LC_FILESET_ENTRY);
        put_u32(&mut kc, 36, cmd_size as u32);
        put_u64(&mut kc, 40, 0xffff_ff80_0020_0000); // vmaddr
        put_u64(&mut kc, 48, 0x1000); // fileoff
        put_u32(&mut kc, 56, 32); // entry_id offset
        kc[64..64 + id_bytes.len()].copy_from_slice(id_bytes);

        // Embedded kext Mach-O at 0x1000 with one __TEXT segment pointing to 0x2000
        let k = 0x1000;
        put_u32(&mut kc, k, MH_MAGIC_64);
        put_u32(&mut kc, k + 4, CPU_TYPE_X86_64);
        put_u32(&mut kc, k + 12, MH_KEXT_BUNDLE);
        put_u32(&mut kc, k + 16, 1); // ncmds = 1 (LC_SEGMENT_64)
        put_u32(&mut kc, k + 20, SEG_SIZE as u32);

        let seg = k + 32;
        put_u32(&mut kc, seg, LC_SEGMENT_64);
        put_u32(&mut kc, seg + 4, SEG_SIZE as u32);
        kc[seg + 8..seg + 14].copy_from_slice(b"__TEXT");
        put_u64(&mut kc, seg + 24, 0xffff_ff80_0020_0000);
        put_u64(&mut kc, seg + 32, PAGE);
        put_u64(&mut kc, seg + 40, 0x2000); // fileoff inside KC
        put_u64(&mut kc, seg + 48, text_bytes.len() as u64);

        kc[0x2000..0x2000 + text_bytes.len()].copy_from_slice(text_bytes);
        kc
    }

    #[test]
    fn list_and_extract_fileset_kext_from_raw_and_im4p() {
        let kc = synthetic_fileset_kc("com.apple.filesystems.apfs", b"\x90\x90\xc3");
        let entries = list_entries(&kc, "test.kc").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].bundle_id, "com.apple.filesystems.apfs");
        assert_eq!(entries[0].fileoff, 0x1000);

        let extracted = extract_kext_slice(&kc, &entries[0]).unwrap();
        let (thin, ft) = thin_x86_64(&extracted, "extracted").unwrap();
        assert_eq!(ft, MH_KEXT_BUNDLE);
        let segs = segments(&thin);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].name, "__TEXT");
        let off = segs[0].fileoff as usize;
        assert_eq!(&thin[off..off + 3], b"\x90\x90\xc3");

        // Also verify IM4P unwrapping works seamlessly
        let wrapped = beringia_testdata::im4p(b"krnl", "BootKC", &kc);
        let entries2 = list_entries(&wrapped, "wrapped.kc").unwrap();
        assert_eq!(entries2, entries);
    }

    #[test]
    fn kpi_abi_gate_passes_minor_update_and_blocks_major_abi_break() {
        let exports: HashSet<String> = ["_vnode_lookup", "_vfs_fsadd", "_kalloc_external", "_IOLog"]
            .into_iter()
            .map(String::from)
            .collect();

        let minor_ok = verify_kpi_abi(
            &exports,
            &[(
                "com.apple.filesystems.apfs",
                vec!["_vnode_lookup".into(), "_vfs_fsadd".into()],
            )],
        );
        assert!(minor_ok.ok);
        assert!(minor_ok.missing_symbols.is_empty());

        let major_break = verify_kpi_abi(
            &exports,
            &[(
                "com.apple.filesystems.apfs",
                vec!["_vnode_lookup".into(), "_xnu27_new_private_kpi".into()],
            )],
        );
        assert!(!major_break.ok);
        assert_eq!(
            major_break.missing_symbols,
            vec![("com.apple.filesystems.apfs".into(), "_xnu27_new_private_kpi".into())]
        );
    }
}
